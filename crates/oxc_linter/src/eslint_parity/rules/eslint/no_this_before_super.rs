use rustc_hash::{FxHashMap, FxHashSet};

use oxc_ast::{
    AstKind,
    ast::{Class, Expression, MethodDefinitionKind, UnaryOperator},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::Span;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        code_path::{
            CodePathRule, CurrentPath, FinishedPath, SegmentId, Segments, analyze_code_paths,
        },
        estree_nodes::{is_expression, parent},
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoThisBeforeSuper;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports `this` and `super.name` in a constructor before it calls `super()`.
    ///
    /// ### Why is this bad?
    ///
    /// In a class with `extends`, `this` does not exist until `super()` ran. Reading it earlier
    /// throws a `ReferenceError`.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// class Square extends Shape {
    ///   constructor(size) {
    ///     this.size = size;
    ///     super();
    ///   }
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// class Square extends Shape {
    ///   constructor(size) {
    ///     super();
    ///     this.size = size;
    ///   }
    /// }
    /// ```
    NoThisBeforeSuper,
    eslint,
    correctness,
    version = "1.100.0",
    short_description = "Disallow `this`/`super` before calling `super()` in constructors.",
);

/// A `this` or `super`, with the word for the message.
type Use = (Span, &'static str);

/// What the original knows about one segment.
#[derive(Default)]
struct SegmentInfo {
    super_called: bool,
    invalid_nodes: Vec<Use>,
}

#[derive(Default)]
struct FunctionInfo {
    is_derived_constructor: bool,
    /// Reachable segments that run now.
    current: Vec<SegmentId>,
}

struct Checker<'c, 'a> {
    functions: Vec<FunctionInfo>,
    segments: FxHashMap<SegmentId, SegmentInfo>,
    ctx: &'c LintContext<'a>,
}

/// Whether the class has a value after `extends` that can have a constructor.
fn has_super_class(class: &Class) -> bool {
    class.heritage.as_ref().is_some_and(|heritage| {
        match heritage.expression.without_parentheses() {
            Expression::NullLiteral(_) => false,
            Expression::Identifier(id) => id.name != "undefined",
            Expression::UnaryExpression(unary) => unary.operator != UnaryOperator::Void,
            _ => true,
        }
    })
}

impl Checker<'_, '_> {
    /// Whether the function is the constructor of a class with `extends`.
    fn is_derived_constructor(&self, node: NodeId) -> bool {
        let method = parent(node, self.ctx);
        let AstKind::MethodDefinition(definition) = method.kind() else { return false };
        definition.kind == MethodDefinitionKind::Constructor
            && definition.value.node_id() == node
            && matches!(
                parent(parent(method.id(), self.ctx).id(), self.ctx).kind(),
                AstKind::Class(class) if has_super_class(class)
            )
    }

    fn is_called(&self, segment: SegmentId) -> bool {
        self.segments.get(&segment).is_some_and(|info| info.super_called)
    }

    /// Whether some way to the current place has no `super()` call.
    fn is_before_super(&self) -> bool {
        self.functions.last().is_some_and(|function| {
            function.is_derived_constructor
                && !function.current.iter().all(|segment| self.is_called(*segment))
        })
    }

    fn update_current(&mut self, update: impl Fn(&mut SegmentInfo)) {
        for segment in self.functions.last().iter().flat_map(|function| &function.current) {
            update(self.segments.entry(*segment).or_default());
        }
    }
}

impl<'a> CodePathRule<'a> for Checker<'_, 'a> {
    fn on_code_path_start(&mut self, node: AstKind<'a>) {
        let is_derived_constructor = self.is_derived_constructor(node.node_id());
        self.functions.push(FunctionInfo { is_derived_constructor, current: vec![] });
    }

    fn on_code_path_finish(&mut self, _node: AstKind<'a>, path: &FinishedPath<'_>) {
        if !self.functions.pop().unwrap_or_default().is_derived_constructor {
            return;
        }
        // With a `finally`, two segments can hold the same node
        let mut reported = FxHashSet::default();
        path.walk().visit(|step| {
            let Some(info) = self.segments.get(&step.segment) else { return false };
            for (span, word) in &info.invalid_nodes {
                if reported.insert(*span) {
                    self.ctx.diagnostic(
                        OxcDiagnostic::warn(format!("'{word}' is not allowed before 'super()'."))
                            .with_label(*span),
                    );
                }
            }
            info.super_called
        });
    }

    // The original also marks a segment when all ways to it call `super()`. No report can come from
    // such a segment: the walk at the end of the code path stops at each call.
    fn on_segment_start(&mut self, segment: SegmentId, _segments: &Segments) {
        if let Some(function) = self.functions.last_mut() {
            function.current.push(segment);
        }
    }

    fn on_segment_end(&mut self, segment: SegmentId) {
        if let Some(function) = self.functions.last_mut() {
            function.current.retain(|current| *current != segment);
        }
    }

    fn enter_node(&mut self, node: AstKind<'a>, _path: &CurrentPath<'_>) {
        let found = match node {
            // `<this />` and `<this.name />` have no `ThisExpression` in ESTree
            AstKind::ThisExpression(this)
                if !matches!(
                    self.ctx.nodes().parent_kind(node.node_id()),
                    AstKind::JSXMemberExpression(_)
                        | AstKind::JSXOpeningElement(_)
                        | AstKind::JSXClosingElement(_)
                ) =>
            {
                (this.span, "this")
            }
            AstKind::Super(super_)
                if !matches!(
                    parent(node.node_id(), self.ctx).kind(),
                    AstKind::CallExpression(call) if is_expression(&call.callee, node.node_id())
                ) =>
            {
                (super_.span, "super")
            }
            _ => return,
        };
        if self.is_before_super() {
            self.update_current(|info| info.invalid_nodes.push(found));
        }
    }

    fn leave_node(&mut self, node: AstKind<'a>, _path: &CurrentPath<'_>) {
        if let AstKind::CallExpression(call) = node
            && matches!(call.callee.without_parentheses(), Expression::Super(_))
            && self.is_before_super()
        {
            self.update_current(|info| info.super_called = true);
        }
    }
}

impl Rule for NoThisBeforeSuper {
    fn run_once(&self, ctx: &LintContext) {
        // The code paths are only worth building for a class that extends another and constructs
        let has_constructor = ctx.nodes().iter().any(|node| {
            matches!(node.kind(), AstKind::Class(class) if class.heritage.is_some()
            && class.body.body.iter().any(|element| {
                element.method_definition_kind() == Some(MethodDefinitionKind::Constructor)
            }))
        });
        if has_constructor {
            let mut checker = Checker { functions: vec![], segments: FxHashMap::default(), ctx };
            analyze_code_paths(ctx.nodes().program(), &mut checker);
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoThisBeforeSuper>();
}
