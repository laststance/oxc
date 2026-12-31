use rustc_hash::{FxHashMap, FxHashSet};
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{AstKind, ast::ForStatementLeft};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};
use oxc_syntax::operator::AssignmentOperator;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        code_path::{CodePathRule, CurrentPath, SegmentId, Segments, analyze_code_paths},
        estree::annotated_span,
        estree_nodes::{default_value, is_expression, parent},
        scope_manager::{
            DefinitionKind, ReferenceIndex, ScopeIndex, ScopeKind, ScopeManager, VariableIndex,
        },
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct RequireAtomicUpdates {
    /// Allow assignments to properties.
    allow_properties: bool,
}

/// Variables that a segment has read.
#[derive(Debug, Default, Clone)]
struct ReadVariables {
    /// Read since the last `await` or `yield`.
    fresh: FxHashSet<VariableIndex>,
    /// Read before it, so the value can be old.
    outdated: FxHashSet<VariableIndex>,
}

/// The node around an assigned value, as ESTree sees it.
struct Assignment {
    span: Span,
    left: Span,
    is_plain: bool,
    /// Whether the value is `right`. A declaration calls it `init`.
    is_right: bool,
}

struct Checker<'c, 'a> {
    allow_properties: bool,
    ctx: &'c LintContext<'a>,
    scopes: &'c ScopeManager<'a>,
    segments: FxHashMap<SegmentId, ReadVariables>,
    /// References to check when the walk leaves the value that they get.
    assignments: FxHashMap<NodeId, Vec<ReferenceIndex>>,
    /// References of each function around the current node. `None` if it cannot pause.
    functions: Vec<Option<FxHashMap<NodeId, ReferenceIndex>>>,
}

impl<'a> CodePathRule<'a> for Checker<'_, 'a> {
    fn on_code_path_start(&mut self, node: AstKind<'a>) {
        let can_pause = match node {
            AstKind::Function(function) => function.r#async || function.generator,
            AstKind::ArrowFunctionExpression(arrow) => arrow.r#async,
            _ => false,
        };
        let references = can_pause.then(|| {
            let mut references = FxHashMap::default();
            let scope = self.scopes.scope_of(node.node_id(), self.ctx);
            self.collect_references(scope, &mut references);
            references
        });
        self.functions.push(references);
    }

    fn on_code_path_end(&mut self) {
        self.functions.pop();
    }

    fn reads_links(&self) -> bool {
        true
    }

    fn on_segment_start(&mut self, segment: SegmentId, segments: &Segments) {
        let mut variables = ReadVariables::default();
        for prev in segments.prev(segment) {
            if let Some(prev) = self.segments.get(prev) {
                variables.fresh.extend(&prev.fresh);
                variables.outdated.extend(&prev.outdated);
            }
        }
        self.segments.insert(segment, variables);
    }

    fn enter_node(&mut self, node: AstKind<'a>, path: &CurrentPath<'_>) {
        let (AstKind::IdentifierReference(_) | AstKind::BindingIdentifier(_)) = node else {
            return;
        };
        let Some(Some(references)) = self.functions.last() else { return };
        let Some(index) = references.get(&node.node_id()).copied() else { return };
        let reference = &self.scopes.references[index];
        let Some(variable) = reference.resolved else { return };
        let write = self.write_expression(index);
        let assignment = write.and_then(|write| self.assignment(write));

        if reference.is_read && !assignment.as_ref().is_some_and(|it| it.is_plain) {
            for segment in path.current_segments {
                if let Some(variables) = self.segments.get_mut(segment) {
                    variables.fresh.insert(variable);
                    variables.outdated.remove(&variable);
                }
            }
        }
        let is_member = matches!(
            parent(node.node_id(), self.ctx).kind(),
            AstKind::StaticMemberExpression(_)
                | AstKind::ComputedMemberExpression(_)
                | AstKind::PrivateFieldExpression(_)
        );
        if let Some(write) = write
            && assignment.is_some_and(|it| it.is_right)
            && !self.is_local_variable_without_escape(variable, is_member)
        {
            self.assignments.entry(write).or_default().push(index);
        }
    }

    fn leave_node(&mut self, node: AstKind<'a>, path: &CurrentPath<'_>) {
        if !matches!(self.functions.last(), Some(Some(_))) || !is_estree_expression(node) {
            return;
        }
        if matches!(node, AstKind::AwaitExpression(_) | AstKind::YieldExpression(_)) {
            for segment in path.current_segments {
                if let Some(variables) = self.segments.get_mut(segment) {
                    let fresh = std::mem::take(&mut variables.fresh);
                    variables.outdated.extend(fresh);
                }
            }
        }
        for index in self.assignments.remove(&node.node_id()).unwrap_or_default() {
            let reference = &self.scopes.references[index];
            let Some(variable) = reference.resolved else { continue };
            let is_outdated = path.current_segments.iter().any(|segment| {
                self.segments
                    .get(segment)
                    .is_some_and(|variables| variables.outdated.contains(&variable))
            });
            let Some(assignment) = self.assignment(node.node_id()).filter(|_| is_outdated) else {
                continue;
            };
            let name = self.scopes.variables[variable].name;
            let message = if assignment.left == reference.identifier.span {
                format!(
                    "Possible race condition: `{name}` might be reassigned based on an outdated value of `{name}`."
                )
            } else if self.allow_properties {
                continue;
            } else {
                let value = self.ctx.source_range(assignment.left);
                format!(
                    "Possible race condition: `{value}` might be assigned based on an outdated state of `{name}`."
                )
            };
            self.ctx.diagnostic(OxcDiagnostic::warn(message).with_label(assignment.span));
        }
    }
}

/// Matches the `:expression` selector. A JSX element does not count.
fn is_estree_expression(node: AstKind) -> bool {
    !matches!(node, AstKind::JSXElement(_) | AstKind::JSXFragment(_))
}

impl Checker<'_, '_> {
    /// Collects the references in a function, without those in nested functions.
    fn collect_references(
        &self,
        scope: ScopeIndex,
        references: &mut FxHashMap<NodeId, ReferenceIndex>,
    ) {
        let scope = &self.scopes.scopes[scope];
        for index in &scope.references {
            let reference = &self.scopes.references[*index];
            if reference.resolved.is_some() {
                references.insert(reference.identifier.node, *index);
            }
        }
        for child in &scope.child_scopes {
            if self.scopes.scopes[*child].kind != ScopeKind::Function {
                self.collect_references(*child, references);
            }
        }
    }

    /// Finds the value that a reference gets. For `a` in `a.b = c`, that is `c`.
    fn write_expression(&self, index: ReferenceIndex) -> Option<NodeId> {
        let reference = &self.scopes.references[index];
        if reference.write_expr.is_some() {
            return reference.write_expr;
        }
        let mut node = reference.identifier.node;
        loop {
            let around = parent(node, self.ctx);
            let object = match around.kind() {
                AstKind::AssignmentExpression(assignment) => {
                    let is_left = assignment.left.span() == self.ctx.nodes().get_node(node).span();
                    return is_left.then(|| assignment.right.without_parentheses().node_id());
                }
                AstKind::StaticMemberExpression(member) => &member.object,
                AstKind::ComputedMemberExpression(member) => &member.object,
                AstKind::PrivateFieldExpression(member) => &member.object,
                _ => return None,
            };
            if !is_expression(object, node) {
                return None;
            }
            node = around.id();
        }
    }

    fn assignment(&self, value: NodeId) -> Option<Assignment> {
        let around = parent(value, self.ctx);
        let default = |left: Span| {
            let right = self.ctx.nodes().get_node(value).span();
            let end = default_value(around.kind()).map_or(right.end, |value| value.span().end);
            Assignment { span: Span::new(left.start, end), left, is_plain: false, is_right: true }
        };
        let of_loop = |span: Span, left: &ForStatementLeft| Assignment {
            span,
            left: left.span(),
            is_plain: false,
            is_right: true,
        };
        Some(match around.kind() {
            AstKind::AssignmentExpression(assignment) => Assignment {
                span: assignment.span,
                left: assignment.left.span(),
                is_plain: assignment.operator == AssignmentOperator::Assign,
                is_right: true,
            },
            AstKind::ForInStatement(statement) => of_loop(statement.span, &statement.left),
            AstKind::ForOfStatement(statement) => of_loop(statement.span, &statement.left),
            AstKind::AssignmentPattern(pattern) => default(pattern.left.span()),
            AstKind::AssignmentTargetWithDefault(target) => default(target.binding.span()),
            AstKind::AssignmentTargetPropertyIdentifier(property) => default(property.binding.span),
            AstKind::FormalParameter(parameter) => {
                default(annotated_span(&parameter.pattern, parameter.type_annotation.as_deref()))
            }
            AstKind::VariableDeclarator(declarator) => Assignment {
                span: declarator.span,
                left: annotated_span(&declarator.id, declarator.type_annotation.as_deref()),
                is_plain: false,
                is_right: false,
            },
            _ => return None,
        })
    }

    /// Whether only the function itself can see the variable.
    fn is_local_variable_without_escape(&self, variable: VariableIndex, is_member: bool) -> bool {
        let variable = &self.scopes.variables[variable];
        // The caller holds the object that a parameter names
        if is_member && variable.defs.iter().any(|def| def.kind == DefinitionKind::Parameter) {
            return false;
        }
        let function = self.scopes.scopes[variable.scope].variable_scope;
        variable.references.iter().all(|reference| {
            let from = self.scopes.references[*reference].from;
            self.scopes.scopes[from].variable_scope == function
        })
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows an assignment whose value may be based on an old value of the same variable.
    ///
    /// ### Why is this bad?
    ///
    /// Code after `await` or `yield` runs later. Another function can change the variable in the
    /// meantime, and the assignment then overwrites that change.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// let result;
    ///
    /// async function foo() {
    ///   result += await something;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// let result;
    ///
    /// async function foo() {
    ///   const tmp = await something;
    ///   result += tmp;
    /// }
    /// ```
    RequireAtomicUpdates,
    eslint,
    nursery,
    config = RequireAtomicUpdates,
    version = "1.100.0",
    short_description =
        "Disallow assignments that can lead to race conditions due to usage of `await` or `yield`.",
);

impl Rule for RequireAtomicUpdates {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn run_once(&self, ctx: &LintContext) {
        let can_pause =
            |kind| matches!(kind, AstKind::AwaitExpression(_) | AstKind::YieldExpression(_));
        if !ctx.nodes().iter().any(|node| can_pause(node.kind())) {
            return;
        }
        let mut checker = Checker {
            allow_properties: self.allow_properties,
            ctx,
            scopes: ctx.scope_manager(),
            segments: FxHashMap::default(),
            assignments: FxHashMap::default(),
            functions: vec![],
        };
        analyze_code_paths(ctx.nodes().program(), &mut checker);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<RequireAtomicUpdates>();
}
