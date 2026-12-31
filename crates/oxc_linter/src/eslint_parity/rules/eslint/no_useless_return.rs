use rustc_hash::{FxHashMap, FxHashSet};

use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        code_path::{CodePathRule, CurrentPath, SegmentId, Segments, analyze_code_paths},
        estree_nodes::is_function,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoUselessReturn;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports a `return` without a value where the function ends anyway.
    ///
    /// ### Why is this bad?
    ///
    /// The code does the same without it.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// function log(text) {
    ///   console.log(text);
    ///   return;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// function log(text) {
    ///   if (!text) return;
    ///   console.log(text);
    /// }
    /// ```
    NoUselessReturn,
    eslint,
    pedantic,
    fix = fix,
    version = "1.100.0",
    short_description = "Disallow redundant return statements.",
);

/// A `return` without a value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Return {
    node: NodeId,
    span: Span,
}

#[derive(Default)]
struct SegmentInfo {
    /// Returns that lead here, and that nothing after them made useful so far.
    useless_returns: Vec<Return>,
    returned: bool,
}

#[derive(Default)]
struct FunctionInfo {
    useless_returns: Vec<Return>,
    /// `try` blocks that the walk left, while their `catch` or `finally` still runs.
    left_try_blocks: Vec<Span>,
}

struct Checker<'c, 'a> {
    ctx: &'c LintContext<'a>,
    functions: Vec<FunctionInfo>,
    segments: FxHashMap<SegmentId, SegmentInfo>,
}

impl Checker<'_, '_> {
    fn is_returned(&self, segment: SegmentId) -> bool {
        self.segments.get(&segment).is_none_or(|info| info.returned)
    }

    /// Collects the returns that lead to a segment, also across code that nothing reaches.
    fn collect_useless_returns(
        &self,
        prev: impl Iterator<Item = SegmentId>,
        segments: &Segments,
        traversed: &mut FxHashSet<SegmentId>,
        found: &mut Vec<Return>,
    ) {
        for segment in prev {
            if !segments.is_reachable(segment) {
                if traversed.insert(segment) {
                    let all_prev = segments.all_prev(segment).iter().copied();
                    let returned = all_prev.filter(|prev| self.is_returned(*prev));
                    let returned = returned.collect::<Vec<_>>().into_iter();
                    self.collect_useless_returns(returned, segments, traversed, found);
                }
            } else if let Some(info) = self.segments.get(&segment) {
                found.extend(&info.useless_returns);
            }
        }
    }

    /// Something runs after the returns that lead here, so they are useful.
    fn mark_as_used(
        &mut self,
        segment: SegmentId,
        segments: &Segments,
        traversed: &mut FxHashSet<SegmentId>,
    ) {
        if !segments.is_reachable(segment) {
            traversed.insert(segment);
            let prev: Vec<SegmentId> = segments
                .all_prev(segment)
                .iter()
                .copied()
                .filter(|prev| self.is_returned(*prev) && !traversed.contains(prev))
                .collect();
            for prev in prev {
                self.mark_as_used(prev, segments, traversed);
            }
            return;
        }
        let Some(info) = self.segments.get_mut(&segment) else { return };
        let Some(function) = self.functions.last_mut() else { return };
        info.useless_returns.retain(|found| {
            // `catch` and `finally` do not run because of a `return` in their `try`
            if function.left_try_blocks.iter().any(|block| block.contains_inclusive(found.span)) {
                return true;
            }
            if let Some(at) = function.useless_returns.iter().position(|other| other == found) {
                function.useless_returns.remove(at);
            }
            false
        });
    }

    fn mark_current_as_used(&mut self, path: &CurrentPath<'_>) {
        for segment in path.current_segments {
            self.mark_as_used(*segment, path.segments, &mut FxHashSet::default());
        }
    }

    /// Whether the place alone makes a `return` useful, in a loop or in `finally`.
    fn is_in_loop_or_finally(&self, node: NodeId) -> bool {
        let mut current = self.ctx.nodes().get_node(node).span();
        for around in self.ctx.nodes().ancestor_kinds(node) {
            match around {
                AstKind::ForStatement(_)
                | AstKind::ForInStatement(_)
                | AstKind::ForOfStatement(_)
                | AstKind::WhileStatement(_)
                | AstKind::DoWhileStatement(_) => return true,
                AstKind::TryStatement(statement)
                    if statement.finalizer.as_ref().is_some_and(|block| block.span == current) =>
                {
                    return true;
                }
                kind if is_function(kind) => return false,
                _ => {}
            }
            current = around.span();
        }
        false
    }

    fn report(&self, found: Return) {
        let ctx = self.ctx;
        let nodes = ctx.nodes();
        let diagnostic =
            OxcDiagnostic::warn("Unnecessary return statement.").with_label(found.span);
        let is_removable = matches!(
            nodes.parent_kind(found.node),
            AstKind::Program(_)
                | AstKind::BlockStatement(_)
                | AstKind::FunctionBody(_)
                | AstKind::StaticBlock(_)
                | AstKind::SwitchCase(_)
        ) && !ctx.has_comments_between(found.span);
        if !is_removable {
            ctx.diagnostic(diagnostic);
            return;
        }
        // The whole function, so that no other fix changes it at the same time
        let function = nodes
            .ancestor_kinds(found.node)
            .find(|kind| is_function(*kind))
            .map_or_else(|| nodes.program().span, |kind| kind.span());
        let before = ctx.source_range(Span::new(function.start, found.span.start));
        let after = ctx.source_range(Span::new(found.span.end, function.end));
        ctx.diagnostic_with_fix(diagnostic, |fixer| {
            fixer.replace(function, format!("{before}{after}"))
        });
    }
}

/// Whether the statement does something, so a `return` before it has a use.
fn is_statement(node: AstKind) -> bool {
    match node {
        AstKind::ContinueStatement(_)
        | AstKind::DebuggerStatement(_)
        | AstKind::DoWhileStatement(_)
        | AstKind::EmptyStatement(_)
        | AstKind::ExpressionStatement(_)
        | AstKind::Directive(_)
        | AstKind::ForInStatement(_)
        | AstKind::ForOfStatement(_)
        | AstKind::ForStatement(_)
        | AstKind::IfStatement(_)
        | AstKind::ImportDeclaration(_)
        | AstKind::LabeledStatement(_)
        | AstKind::SwitchStatement(_)
        | AstKind::ThrowStatement(_)
        | AstKind::TryStatement(_)
        | AstKind::VariableDeclaration(_)
        | AstKind::WhileStatement(_)
        | AstKind::WithStatement(_)
        | AstKind::ExportNamedDeclaration(_)
        | AstKind::ExportFromDeclaration(_)
        | AstKind::ExportDeclaration(_)
        | AstKind::ExportDefaultDeclaration(_)
        | AstKind::ExportAllDeclaration(_) => true,
        AstKind::Class(class) => class.is_declaration(),
        _ => false,
    }
}

impl<'a> CodePathRule<'a> for Checker<'_, 'a> {
    // `on_segment_start` reads the segments before a segment
    fn reads_links(&self) -> bool {
        true
    }

    fn on_code_path_start(&mut self, _node: AstKind<'a>) {
        self.functions.push(FunctionInfo::default());
    }

    fn on_code_path_end(&mut self) {
        for found in self.functions.pop().unwrap_or_default().useless_returns {
            self.report(found);
        }
    }

    fn on_segment_start(&mut self, segment: SegmentId, segments: &Segments) {
        let mut useless_returns = vec![];
        self.collect_useless_returns(
            segments.all_prev(segment).iter().copied(),
            segments,
            &mut FxHashSet::default(),
            &mut useless_returns,
        );
        self.segments.insert(segment, SegmentInfo { useless_returns, returned: false });
    }

    fn enter_node(&mut self, node: AstKind<'a>, path: &CurrentPath<'_>) {
        if is_statement(node) {
            self.mark_current_as_used(path);
            return;
        }
        let AstKind::ReturnStatement(statement) = node else { return };
        if statement.argument.is_some() {
            self.mark_current_as_used(path);
            return;
        }
        if !path.is_reachable() || self.is_in_loop_or_finally(node.node_id()) {
            return;
        }
        let found = Return { node: node.node_id(), span: statement.span };
        for segment in path.current_segments {
            if let Some(info) = self.segments.get_mut(segment) {
                info.useless_returns.push(found);
                info.returned = true;
            }
        }
        if let Some(function) = self.functions.last_mut() {
            function.useless_returns.push(found);
        }
    }

    fn leave_node(&mut self, node: AstKind<'a>, _path: &CurrentPath<'_>) {
        let Some(function) = self.functions.last_mut() else { return };
        match node {
            AstKind::BlockStatement(block) => {
                if let AstKind::TryStatement(statement) =
                    self.ctx.nodes().parent_kind(node.node_id())
                    && statement.block.span == block.span
                {
                    function.left_try_blocks.push(block.span);
                }
            }
            AstKind::TryStatement(_) => {
                function.left_try_blocks.pop();
            }
            _ => {}
        }
    }
}

impl Rule for NoUselessReturn {
    fn run_once(&self, ctx: &LintContext) {
        // Only a `return` without a value can be useless
        let has_return = ctx.nodes().iter().any(
            |node| matches!(node.kind(), AstKind::ReturnStatement(it) if it.argument.is_none()),
        );
        if has_return {
            let mut checker = Checker { ctx, functions: vec![], segments: FxHashMap::default() };
            analyze_code_paths(ctx.nodes().program(), &mut checker);
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUselessReturn>();
}
