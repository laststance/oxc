use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{Expression, LogicalOperator},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::estree_nodes::parent,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct NoUnsafeOptionalChaining(Config);

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct Config {
    /// Whether to report optional chains in calculations, which can give `NaN`.
    disallow_arithmetic_operators: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports an optional chain in a place that cannot take `undefined`.
    ///
    /// ### Why is this bad?
    ///
    /// `a?.b` gives `undefined` if `a` is missing. `(a?.b)()` and `new (a?.b)()` then throw a
    /// `TypeError`, which is what `?.` should prevent.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// (user?.getName)();
    /// const { name } = user?.profile;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// user?.getName?.();
    /// const { name } = user?.profile ?? {};
    /// ```
    NoUnsafeOptionalChaining,
    eslint,
    correctness,
    config = Config,
    version = "1.100.0",
    short_description =
        "Disallow use of optional chaining in contexts where the `undefined` value is not allowed.",
);

const UNSAFE_USAGE: &str = "Unsafe usage of optional chaining. If it short-circuits with \
                            'undefined' the evaluation will throw TypeError.";
const UNSAFE_ARITHMETIC: &str =
    "Unsafe arithmetic operation on optional chaining. It can result in NaN.";

/// Reports each optional chain that can be the value of the expression.
fn check(expression: &Expression, message: &'static str, ctx: &LintContext) {
    match expression.without_parentheses() {
        Expression::LogicalExpression(logical) => {
            // `a?.b || c` never gives the `undefined` of its left side
            if logical.operator == LogicalOperator::And {
                check(&logical.left, message, ctx);
            }
            check(&logical.right, message, ctx);
        }
        Expression::SequenceExpression(sequence) => {
            if let Some(last) = sequence.expressions.last() {
                check(last, message, ctx);
            }
        }
        Expression::ConditionalExpression(conditional) => {
            check(&conditional.consequent, message, ctx);
            check(&conditional.alternate, message, ctx);
        }
        Expression::AwaitExpression(expression) => check(&expression.argument, message, ctx),
        Expression::ChainExpression(chain) => {
            ctx.diagnostic(OxcDiagnostic::warn(message).with_label(chain.span));
        }
        _ => {}
    }
}

/// The expression that must not be `undefined` in this node.
fn required_value<'a>(node: &AstNode<'a>, ctx: &LintContext<'a>) -> Option<&'a Expression<'a>> {
    match node.kind() {
        AstKind::AssignmentExpression(assignment) => {
            assignment.left.is_assignment_target_pattern().then_some(&assignment.right)
        }
        AstKind::AssignmentTargetWithDefault(target) => {
            target.binding.is_assignment_target_pattern().then_some(&target.init)
        }
        AstKind::AssignmentPattern(pattern) => {
            pattern.left.is_destructuring_pattern().then_some(&pattern.right)
        }
        AstKind::FormalParameter(parameter) => parameter
            .initializer
            .as_deref()
            .filter(|_| parameter.pattern.is_destructuring_pattern()),
        AstKind::VariableDeclarator(declarator) => {
            declarator.init.as_ref().filter(|_| declarator.id.is_destructuring_pattern())
        }
        AstKind::Class(class) => class.heritage.as_ref().map(|heritage| &heritage.expression),
        AstKind::CallExpression(call) => (!call.optional).then_some(&call.callee),
        AstKind::NewExpression(expression) => Some(&expression.callee),
        AstKind::StaticMemberExpression(member) => (!member.optional).then_some(&member.object),
        AstKind::ComputedMemberExpression(member) => (!member.optional).then_some(&member.object),
        AstKind::PrivateFieldExpression(member) => (!member.optional).then_some(&member.object),
        AstKind::TaggedTemplateExpression(tagged) => Some(&tagged.tag),
        AstKind::ForOfStatement(statement) => Some(&statement.right),
        // `{ ...undefined }` is fine
        AstKind::SpreadElement(spread) => {
            (!matches!(parent(node.id(), ctx).kind(), AstKind::ObjectExpression(_)))
                .then_some(&spread.argument)
        }
        AstKind::YieldExpression(expression) => {
            expression.argument.as_ref().filter(|_| expression.delegate)
        }
        AstKind::BinaryExpression(binary) => {
            binary.operator.is_relational().then_some(&binary.right)
        }
        AstKind::PrivateInExpression(expression) => Some(&expression.right),
        AstKind::WithStatement(statement) => Some(&statement.object),
        _ => None,
    }
}

impl Rule for NoUnsafeOptionalChaining {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(config.into_inner()))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        if !matches!(
            node.kind(),
            AstKind::AssignmentExpression(_)
                | AstKind::AssignmentTargetWithDefault(_)
                | AstKind::AssignmentPattern(_)
                | AstKind::FormalParameter(_)
                | AstKind::VariableDeclarator(_)
                | AstKind::Class(_)
                | AstKind::CallExpression(_)
                | AstKind::NewExpression(_)
                | AstKind::StaticMemberExpression(_)
                | AstKind::ComputedMemberExpression(_)
                | AstKind::PrivateFieldExpression(_)
                | AstKind::TaggedTemplateExpression(_)
                | AstKind::ForOfStatement(_)
                | AstKind::SpreadElement(_)
                | AstKind::YieldExpression(_)
                | AstKind::BinaryExpression(_)
                | AstKind::PrivateInExpression(_)
                | AstKind::WithStatement(_)
                | AstKind::UnaryExpression(_)
        ) {
            return;
        }
        if let Some(value) = required_value(node, ctx) {
            check(value, UNSAFE_USAGE, ctx);
        }
        if !self.0.disallow_arithmetic_operators {
            return;
        }
        match node.kind() {
            AstKind::BinaryExpression(binary) if binary.operator.is_arithmetic() => {
                check(&binary.right, UNSAFE_ARITHMETIC, ctx);
                check(&binary.left, UNSAFE_ARITHMETIC, ctx);
            }
            AstKind::UnaryExpression(unary) if unary.operator.is_arithmetic() => {
                check(&unary.argument, UNSAFE_ARITHMETIC, ctx);
            }
            AstKind::AssignmentExpression(assignment) if assignment.operator.is_arithmetic() => {
                check(&assignment.right, UNSAFE_ARITHMETIC, ctx);
            }
            _ => {}
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUnsafeOptionalChaining>();
}
