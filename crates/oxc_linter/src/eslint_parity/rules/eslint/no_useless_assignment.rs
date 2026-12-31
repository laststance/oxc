use rustc_hash::{FxHashMap, FxHashSet};
use smallvec::SmallVec;

use oxc_ast::{
    AstKind,
    ast::{
        AssignmentTarget, AssignmentTargetMaybeDefault, AssignmentTargetProperty,
        SimpleAssignmentTarget,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        code_path::{
            CodePathRule, CurrentPath, FinishedPath, SegmentId, Segments, analyze_code_paths,
        },
        comments::exported_names,
        estree_nodes::estree_span,
        identifier_names::identifiers_of,
        scope_manager::{
            DefinitionKind, ScopeIndex, ScopeKind, ScopeManager, Variable, VariableIndex,
        },
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoUselessAssignment;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports a value that a variable gets and that nothing reads before the next one.
    ///
    /// ### Why is this bad?
    ///
    /// The assignment does nothing. It can also mean that the code uses the wrong variable.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// function load() {
    ///   let result = null;
    ///   result = read();
    ///   return result;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// function load() {
    ///   const result = read();
    ///   return result;
    /// }
    /// ```
    NoUselessAssignment,
    eslint,
    correctness,
    version = "1.100.0",
    short_description = "Disallow variable assignments when the value is not used.",
);

/// One place that gives a variable a value.
struct Assignment<'a> {
    name: &'a str,
    identifier: Span,
    /// The new value. `a++` has none.
    expression: Option<Span>,
    segments: SmallVec<SegmentId, 2>,
}

impl Assignment<'_> {
    /// Whether the code at `span` runs after the variable got the value.
    fn is_before(&self, span: Span) -> bool {
        span.start >= self.identifier.end
            // The value itself is worked out first
            && !self.expression.is_some_and(|expression| expression.contains_inclusive(span))
    }

    /// Whether the code at `span` stands between the name and the `=`, as in `[a, b = a] = list`.
    fn is_between_name_and_value(&self, span: Span) -> bool {
        self.expression.is_some_and(|expression| {
            self.identifier.end <= span.start && span.end <= expression.start
        })
    }
}

/// A function, or the program, with what the walk found in it.
struct Path<'a> {
    scope: ScopeIndex,
    /// Range from the first to the last identifier in each segment.
    segments: FxHashMap<SegmentId, Option<Span>>,
    /// Reachable segments that run now.
    current: SmallVec<SegmentId, 2>,
    assignments: FxHashMap<VariableIndex, Vec<Assignment<'a>>>,
    try_blocks: Vec<Span>,
}

struct Checker<'c, 'a> {
    ctx: &'c LintContext<'a>,
    scopes: &'c ScopeManager<'a>,
    paths: Vec<Path<'a>>,
    /// Scopes of all functions that the walk has entered so far.
    path_scopes: FxHashSet<ScopeIndex>,
    exported: FxHashSet<&'a str>,
}

type Names<'a> = Vec<(NodeId, &'a str, Span)>;

/// Collects the variables that an assignment pattern writes to.
fn names_in_target<'a>(target: &AssignmentTarget<'a>, names: &mut Names<'a>) {
    match target {
        AssignmentTarget::AssignmentTargetIdentifier(id) => {
            names.push((id.node_id.get(), id.name.as_str(), id.span));
        }
        AssignmentTarget::ArrayAssignmentTarget(pattern) => {
            for element in &pattern.elements {
                if let Some(target) = element.as_assignment_target_maybe_default() {
                    names_in_element(target, names);
                }
            }
            if let Some(rest) = &pattern.rest {
                names_in_target(&rest.target, names);
            }
        }
        AssignmentTarget::ObjectAssignmentTarget(pattern) => {
            for property in &pattern.properties {
                match property {
                    AssignmentTargetProperty::AssignmentTargetPropertyIdentifier(property) => {
                        let id = &property.binding;
                        names.push((id.node_id.get(), id.name.as_str(), id.span));
                    }
                    AssignmentTargetProperty::AssignmentTargetPropertyProperty(property) => {
                        names_in_element(&property.binding, names);
                    }
                }
            }
            if let Some(rest) = &pattern.rest {
                names_in_target(&rest.target, names);
            }
        }
        _ => {}
    }
}

/// Same for a part of a pattern, which can have a default value.
fn names_in_element<'a>(target: &AssignmentTargetMaybeDefault<'a>, names: &mut Names<'a>) {
    match target {
        AssignmentTargetMaybeDefault::AssignmentTargetWithDefault(target) => {
            names_in_target(&target.binding, names);
        }
        target => {
            if let Some(target) = target.as_assignment_target() {
                names_in_target(target, names);
            }
        }
    }
}

/// Whether other files can read the variable.
fn is_exported(variable: &Variable, scopes: &ScopeManager, ctx: &LintContext) -> bool {
    let nodes = ctx.nodes();
    variable.defs.iter().any(|definition| {
        let node = match definition.kind {
            DefinitionKind::Variable => nodes.parent_id(definition.node),
            DefinitionKind::FunctionName | DefinitionKind::ClassName => definition.node,
            _ => return false,
        };
        match nodes.parent_kind(node) {
            AstKind::ExportDeclaration(_) => true,
            AstKind::ExportDefaultDeclaration(_) => definition.kind != DefinitionKind::Variable,
            _ => false,
        }
    }) || variable.references.iter().any(|reference| {
        let node = scopes.references[*reference].identifier.node;
        matches!(nodes.parent_kind(node), AstKind::ExportSpecifier(_))
    })
}

impl<'a> Checker<'_, 'a> {
    /// Closest scope around this one, or itself, that belongs to a function or the program.
    fn path_scope(&self, scope: ScopeIndex) -> Option<ScopeIndex> {
        let mut scope = Some(scope);
        while let Some(current) = scope {
            if self.path_scopes.contains(&current) {
                return Some(current);
            }
            scope = self.scopes.scopes[current].upper;
        }
        None
    }

    /// Whether the rule can follow every use of the variable.
    ///
    /// @param `end` - Where the assignment ends. Uses that another rule marks count from there on.
    fn is_tracked(&self, index: VariableIndex, end: u32, path: &Path) -> bool {
        let variable = &self.scopes.variables[index];
        let kind = self.scopes.scopes[variable.scope].kind;
        if kind == ScopeKind::Global
            && (variable.defs.is_empty() || self.exported.contains(variable.name))
        {
            return false;
        }
        self.path_scope(variable.scope) == Some(path.scope)
            && !self.ctx.is_marked_as_used(variable, end)
            && !(kind == ScopeKind::Module && is_exported(variable, self.scopes, self.ctx))
    }

    fn add_assignments(&mut self, names: &Names<'a>, expression: Option<Span>, end: u32) {
        let Some(path) = self.paths.last() else { return };
        // Nothing reaches this code
        if path.current.is_empty() {
            return;
        }
        for (node, name, identifier) in names {
            let scope = self.scopes.scope_of(*node, self.ctx);
            let Some(index) = self.scopes.variable_by_name(scope, name) else { continue };
            let Some(path) = self.paths.last() else { return };
            if !self.is_tracked(index, end, path) {
                continue;
            }
            let segments = path.current.clone();
            let assignment = Assignment { name, identifier: *identifier, expression, segments };
            if let Some(path) = self.paths.last_mut() {
                path.assignments.entry(index).or_default().push(assignment);
            }
        }
    }

    /// Whether something reads the value of one assignment, or the rule cannot tell.
    fn is_used(
        &self,
        target: &Assignment,
        index: usize,
        all: &[Assignment],
        variable: &Variable,
        path: &Path,
        segments: &Segments,
    ) -> bool {
        // An error can lead from anywhere in the block to its `catch`
        if path.try_blocks.iter().any(|block| block.contains_inclusive(target.identifier)) {
            return true;
        }
        let mut reads = variable
            .references
            .iter()
            .map(|reference| &self.scopes.references[*reference])
            .filter(|reference| reference.is_read)
            .peekable();
        // `no-unused-vars` reports a variable that nothing reads
        if reads.peek().is_none() {
            return true;
        }
        let is_in_segment = |segment: &SegmentId, span: Span| {
            path.segments
                .get(segment)
                .is_some_and(|range| range.is_some_and(|range| range.contains_inclusive(span)))
        };
        // The next assignment in the same segment
        let next = all.iter().enumerate().find(|(other_index, other)| {
            *other_index != index
                && (other.segments.is_empty()
                    || other.segments.iter().any(|segment| target.segments.contains(segment)))
                && (target.is_before(other.identifier)
                    // `x = (x = 1)` writes the inner one first
                    || other.expression.is_some_and(|expression| {
                        expression.contains_inclusive(target.identifier)
                    }))
        });
        let mut later = None;
        for reference in reads {
            // A function can run at any time
            if self.path_scope(reference.from) != Some(path.scope) {
                return true;
            }
            let span = reference.identifier.span;
            if target.is_before(span)
                && (target.is_between_name_and_value(span)
                    || target.segments.iter().any(|segment| is_in_segment(segment, span)))
            {
                if next.is_some_and(|(_, next)| next.is_before(span)) {
                    continue;
                }
                return true;
            }
            if next.is_some() {
                continue;
            }
            let later = later.get_or_insert_with(|| later_segments(target, all, segments));
            if later.iter().any(|(segment, overwritten_by)| {
                is_in_segment(segment, span)
                    && !overwritten_by.is_some_and(|assignment| assignment.is_before(span))
            }) {
                return true;
            }
        }
        false
    }

    fn verify(&self, path: &mut Path, segments: &Segments) {
        let mut assignments = std::mem::take(&mut path.assignments);
        for (index, assignments) in &mut assignments {
            assignments.sort_by_key(|assignment| assignment.identifier.start);
            let variable = &self.scopes.variables[*index];
            for (at, assignment) in assignments.iter().enumerate() {
                if !self.is_used(assignment, at, assignments, variable, path, segments) {
                    self.ctx.diagnostic(
                        OxcDiagnostic::warn(format!(
                            "The value assigned to '{}' is not used in subsequent statements.",
                            assignment.name
                        ))
                        .with_label(assignment.identifier),
                    );
                }
            }
        }
    }
}

/// Segments that can still see the value, each with the assignment in it that replaces the value.
fn later_segments<'s, 'a>(
    target: &Assignment,
    all: &'s [Assignment<'a>],
    segments: &Segments,
) -> Vec<(SegmentId, Option<&'s Assignment<'a>>)> {
    let mut found = vec![];
    let mut seen = FxHashSet::default();
    let mut queue: std::collections::VecDeque<SegmentId> =
        target.segments.iter().flat_map(|segment| segments.next(*segment)).copied().collect();
    while let Some(segment) = queue.pop_front() {
        if !seen.insert(segment) {
            continue;
        }
        let assignment = all.iter().find(|other| {
            other.segments.contains(&segment) && !other.is_between_name_and_value(target.identifier)
        });
        if assignment.is_none() {
            queue.extend(segments.next(segment));
        }
        found.push((segment, assignment));
    }
    found
}

impl<'a> CodePathRule<'a> for Checker<'_, 'a> {
    fn on_code_path_start(&mut self, node: AstKind<'a>) {
        let scope = self.scopes.scope_of(node.node_id(), self.ctx);
        self.path_scopes.insert(scope);
        self.paths.push(Path {
            scope,
            segments: FxHashMap::default(),
            current: SmallVec::new(),
            assignments: FxHashMap::default(),
            try_blocks: vec![],
        });
    }

    fn on_code_path_finish(&mut self, _node: AstKind<'a>, path: &FinishedPath<'_>) {
        if let Some(mut own) = self.paths.pop() {
            self.verify(&mut own, path.segments);
        }
    }

    fn on_segment_start(&mut self, segment: SegmentId, _segments: &Segments) {
        if let Some(path) = self.paths.last_mut() {
            path.segments.insert(segment, None);
            path.current.push(segment);
        }
    }

    fn on_segment_end(&mut self, segment: SegmentId) {
        if let Some(path) = self.paths.last_mut() {
            path.current.retain(|current| *current != segment);
        }
    }

    fn enter_node(&mut self, node: AstKind<'a>, _path: &CurrentPath<'_>) {
        let span = match node {
            AstKind::TryStatement(statement) => {
                if let Some(path) = self.paths.last_mut() {
                    path.try_blocks.push(statement.block.span);
                }
                return;
            }
            // `JSXIdentifier` counts as well
            AstKind::IdentifierReference(id) => id.span,
            AstKind::JSXIdentifier(id) => id.span,
            // Two identifiers in ESTree
            AstKind::ImportMeta(meta) => meta.span,
            AstKind::NewTarget(target) => target.span,
            _ => {
                let node = self.ctx.nodes().get_node(node.node_id());
                match identifiers_of(node, self.ctx).next() {
                    Some(identifier) if !identifier.is_private => identifier.span,
                    _ => return,
                }
            }
        };
        let Some(path) = self.paths.last_mut() else { return };
        for segment in &path.current {
            let range = path.segments.entry(*segment).or_default();
            // From the first one that the walk visits to the last one
            *range = Some(range.map_or(span, |range| Span::new(range.start, span.end)));
        }
    }

    fn leave_node(&mut self, node: AstKind<'a>, _path: &CurrentPath<'_>) {
        let mut names = vec![];
        let expression = match node {
            AstKind::VariableDeclarator(declarator) => {
                let Some(init) = &declarator.init else { return };
                for id in declarator.id.get_binding_identifiers() {
                    let node = id.node_id.get();
                    let span = estree_span(self.ctx, self.ctx.nodes().get_node(node));
                    names.push((node, id.name.as_str(), span));
                }
                Some(init.without_parentheses().span())
            }
            AstKind::AssignmentExpression(assignment) => {
                names_in_target(&assignment.left, &mut names);
                Some(assignment.right.without_parentheses().span())
            }
            AstKind::UpdateExpression(update) => {
                if let SimpleAssignmentTarget::AssignmentTargetIdentifier(id) = &update.argument {
                    names.push((id.node_id.get(), id.name.as_str(), id.span));
                }
                None
            }
            _ => return,
        };
        self.add_assignments(&names, expression, node.span().end);
    }
}

impl Rule for NoUselessAssignment {
    fn run_once(&self, ctx: &LintContext) {
        let mut checker = Checker {
            ctx,
            scopes: ctx.scope_manager(),
            paths: vec![],
            path_scopes: FxHashSet::default(),
            exported: exported_names(ctx).collect(),
        };
        analyze_code_paths(ctx.nodes().program(), &mut checker);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUselessAssignment>();
}
