use rustc_hash::FxHashMap;

use oxc_ast::{
    AstKind,
    ast::{AssignmentTarget, Class, Expression, MethodDefinitionKind},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};
use oxc_syntax::operator::{AssignmentOperator, LogicalOperator};

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        code_path::{
            CodePathRule, CurrentPath, FinishedPath, SegmentId, SegmentWalk, Segments,
            analyze_code_paths,
        },
        estree_nodes::{is_expression, parent},
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct ConstructorSuper;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires a constructor of a class with `extends` to call `super()` once on every path, and
    /// reports `super()` if the parent cannot be constructed.
    ///
    /// ### Why is this bad?
    ///
    /// Both mistakes throw a `TypeError` or a `ReferenceError` when the class is constructed.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// class A extends B {
    ///   constructor() {}
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// class A extends B {
    ///   constructor() {
    ///     super();
    ///   }
    /// }
    /// ```
    ConstructorSuper,
    eslint,
    correctness,
    version = "1.100.0",
    short_description = "Require `super()` calls in constructors.",
);

/// Whether the value after `extends` can have a constructor at all.
fn is_possible_constructor(expression: &Expression) -> bool {
    match expression.without_parentheses() {
        Expression::ClassExpression(_)
        | Expression::FunctionExpression(_)
        | Expression::ThisExpression(_)
        | Expression::StaticMemberExpression(_)
        | Expression::ComputedMemberExpression(_)
        | Expression::PrivateFieldExpression(_)
        | Expression::CallExpression(_)
        | Expression::NewExpression(_)
        | Expression::ChainExpression(_)
        | Expression::YieldExpression(_)
        | Expression::TaggedTemplateExpression(_)
        | Expression::ImportMeta(_)
        | Expression::NewTarget(_) => true,
        Expression::Identifier(id) => id.name != "undefined",
        Expression::AssignmentExpression(assignment) => {
            let target = || is_possible_target(&assignment.left);
            match assignment.operator {
                AssignmentOperator::Assign | AssignmentOperator::LogicalAnd => {
                    is_possible_constructor(&assignment.right)
                }
                AssignmentOperator::LogicalOr | AssignmentOperator::LogicalNullish => {
                    target() || is_possible_constructor(&assignment.right)
                }
                _ => false,
            }
        }
        Expression::LogicalExpression(logical) => {
            is_possible_constructor(&logical.right)
                || (logical.operator != LogicalOperator::And
                    && is_possible_constructor(&logical.left))
        }
        Expression::ConditionalExpression(conditional) => {
            is_possible_constructor(&conditional.alternate)
                || is_possible_constructor(&conditional.consequent)
        }
        Expression::SequenceExpression(sequence) => {
            sequence.expressions.last().is_some_and(is_possible_constructor)
        }
        _ => false,
    }
}

/// Like [`is_possible_constructor`], for the left side of `||=` and `??=`.
fn is_possible_target(target: &AssignmentTarget) -> bool {
    match target {
        AssignmentTarget::AssignmentTargetIdentifier(id) => id.name != "undefined",
        target => target.as_member_expression().is_some(),
    }
}

/// What the original knows about one segment.
#[derive(Default)]
struct SegmentInfo {
    satisfied_in_every_path: bool,
    called_in_some_path: bool,
    satisfied_in_some_path: bool,
    /// `super()` calls that are fine unless a loop runs them again.
    valid_calls: Vec<Span>,
}

#[derive(Default)]
struct FunctionInfo {
    /// Set for the constructor of a class with `extends`.
    constructor: Option<Constructor>,
    /// Reachable segments that run now, in the order they started.
    current: Vec<SegmentId>,
}

#[derive(Clone, Copy)]
struct Constructor {
    super_is_constructor: bool,
}

struct Checker<'c, 'a> {
    functions: Vec<FunctionInfo>,
    segments: FxHashMap<SegmentId, SegmentInfo>,
    /// Segments that started since the last node was entered or left.
    started: Vec<SegmentId>,
    ctx: &'c LintContext<'a>,
}

impl<'a> Checker<'_, 'a> {
    /// The class of a constructor function, and the `MethodDefinition` that holds it.
    fn constructor_of(&self, node: NodeId) -> Option<(&'a Class<'a>, Span)> {
        let method = parent(node, self.ctx);
        let AstKind::MethodDefinition(definition) = method.kind() else { return None };
        if definition.kind != MethodDefinitionKind::Constructor
            || definition.value.node_id() != node
        {
            return None;
        }
        let body = parent(method.id(), self.ctx);
        let AstKind::Class(class) = parent(body.id(), self.ctx).kind() else { return None };
        Some((class, definition.span))
    }

    /// Set while the walk is in the constructor of a class with `extends`.
    fn current_constructor(&self) -> Option<Constructor> {
        self.functions.last().and_then(|function| function.constructor)
    }

    /// The update of a `for` counts as satisfied, because the loop body ran before it.
    fn mark_for_update(&mut self, node: AstKind<'a>) {
        let started = std::mem::take(&mut self.started);
        if started.is_empty() {
            return;
        }
        let around = parent(node.node_id(), self.ctx).kind();
        let AstKind::ForStatement(statement) = around else { return };
        if statement.update.as_ref().is_some_and(|update| is_expression(update, node.node_id())) {
            for segment in started {
                if let Some(info) = self.segments.get_mut(&segment) {
                    info.satisfied_in_every_path = true;
                }
            }
        }
    }

    /// Reports one of the four messages of the rule.
    fn report(&self, message: &'static str, span: Span) {
        self.ctx.diagnostic(OxcDiagnostic::warn(message).with_label(span));
    }

    /// Marks the current segments at the end of a `super()` call, and reports a second one.
    fn check_super_call(&mut self, span: Span) {
        let Some(constructor) = self.current_constructor() else { return };
        let function = self.functions.last().unwrap();
        let Some(&last) = function.current.last() else { return };
        let mut is_duplicate = false;
        for segment in &function.current {
            let info = self.segments.entry(*segment).or_default();
            is_duplicate |= info.called_in_some_path;
            info.called_in_some_path = true;
            info.satisfied_in_some_path = true;
            info.satisfied_in_every_path = true;
        }
        if is_duplicate {
            self.report("Unexpected duplicate 'super()'.", span);
        } else if !constructor.super_is_constructor {
            self.report("Unexpected 'super()' because 'super' is not a constructor.", span);
        } else {
            self.segments.entry(last).or_default().valid_calls.push(span);
        }
    }
}

impl<'a> CodePathRule<'a> for Checker<'_, 'a> {
    fn follows_loops(&self) -> bool {
        true
    }

    fn on_code_path_start(&mut self, node: AstKind<'a>) {
        let constructor = self.constructor_of(node.node_id()).and_then(|(class, _)| {
            let super_class = class.heritage_expression()?;
            Some(Constructor { super_is_constructor: is_possible_constructor(super_class) })
        });
        self.functions.push(FunctionInfo { constructor, current: vec![] });
    }

    fn on_code_path_finish(&mut self, node: AstKind<'a>, path: &FinishedPath<'_>) {
        let function = self.functions.pop().unwrap_or_default();
        if function.constructor.is_none() {
            return;
        }
        let is_satisfied = |segment: &SegmentId, every: bool| {
            path.segments.is_reachable(*segment)
                && self.segments.get(segment).is_some_and(|info| {
                    if every { info.satisfied_in_every_path } else { info.satisfied_in_some_path }
                })
        };
        let returned = path.ends.returned();
        if returned.iter().all(|segment| is_satisfied(segment, true)) {
            return;
        }
        let message = if returned.iter().any(|segment| is_satisfied(segment, false)) {
            "Lacked a call of 'super()' in some code paths."
        } else {
            "Expected to call 'super()'."
        };
        if let Some((_, span)) = self.constructor_of(node.node_id()) {
            self.report(message, span);
        }
    }

    fn on_segment_start(&mut self, segment: SegmentId, segments: &Segments) {
        let Some(function) = self.functions.last_mut() else { return };
        function.current.push(segment);
        if function.constructor.is_none() {
            return;
        }
        // In a loop of one segment, it comes before itself, without any flag yet
        self.segments.insert(segment, SegmentInfo::default());
        let mut info = SegmentInfo::default();
        let mut seen =
            segments.prev(segment).iter().filter_map(|prev| self.segments.get(prev)).peekable();
        if seen.peek().is_some() {
            info.satisfied_in_every_path = true;
            for prev in seen {
                info.called_in_some_path |= prev.called_in_some_path;
                info.satisfied_in_some_path |= prev.satisfied_in_some_path;
                info.satisfied_in_every_path &= prev.satisfied_in_every_path;
            }
        }
        self.segments.insert(segment, info);
        self.started.push(segment);
    }

    fn on_segment_end(&mut self, segment: SegmentId) {
        if let Some(function) = self.functions.last_mut() {
            function.current.retain(|current| *current != segment);
        }
    }

    fn on_segment_loop(&mut self, walk: &SegmentWalk) {
        if self.current_constructor().is_none() {
            return;
        }
        walk.visit(|step| {
            if !self.segments.contains_key(&step.segment) {
                return false;
            }
            let (mut called, mut satisfied_in_some, mut satisfied_in_every) = (false, false, true);
            for prev in step.prev.iter().filter_map(|prev| self.segments.get(prev)) {
                called |= prev.called_in_some_path;
                satisfied_in_some |= prev.satisfied_in_some_path;
                satisfied_in_every &= prev.satisfied_in_every_path;
            }
            let Some(info) = self.segments.get_mut(&step.segment) else { return false };
            info.called_in_some_path |= called;
            info.satisfied_in_some_path |= satisfied_in_some;
            // Without any segment before it, this is true, as `every` in the original
            info.satisfied_in_every_path |= satisfied_in_every;
            if called {
                for span in std::mem::take(&mut info.valid_calls) {
                    self.report("Unexpected duplicate 'super()'.", span);
                }
            }
            false
        });
    }

    fn enter_node(&mut self, node: AstKind<'a>, _path: &CurrentPath<'_>) {
        self.mark_for_update(node);
        let AstKind::ReturnStatement(statement) = node else { return };
        if statement.argument.is_none() || self.current_constructor().is_none() {
            return;
        }
        let Some(function) = self.functions.last() else { return };
        for segment in &function.current {
            let info = self.segments.entry(*segment).or_default();
            info.satisfied_in_some_path = true;
            info.satisfied_in_every_path = true;
        }
    }

    fn leave_node(&mut self, node: AstKind<'a>, _path: &CurrentPath<'_>) {
        self.mark_for_update(node);
        if let AstKind::CallExpression(call) = node
            && matches!(call.callee, Expression::Super(_))
        {
            self.check_super_call(call.span());
        }
    }
}

impl Rule for ConstructorSuper {
    fn run_once(&self, ctx: &LintContext) {
        // The code paths are only worth building for a class that extends another and constructs
        let has_constructor = ctx.nodes().iter().any(|node| {
            matches!(node.kind(), AstKind::Class(class) if class.heritage.is_some()
            && class.body.body.iter().any(|element| {
                element.method_definition_kind() == Some(MethodDefinitionKind::Constructor)
            }))
        });
        if !has_constructor {
            return;
        }
        let mut checker =
            Checker { functions: vec![], segments: FxHashMap::default(), started: vec![], ctx };
        analyze_code_paths(ctx.nodes().program(), &mut checker);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<ConstructorSuper>();
}
