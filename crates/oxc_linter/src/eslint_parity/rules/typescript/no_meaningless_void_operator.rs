use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use oxc_ast::{
    AstKind,
    ast::{ChainElement, UnaryExpression, UnaryOperator},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};
use oxc_type_aware::checker::TypeFlags;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        estree_nodes,
        ts_api_utils::{is_thenable_type, is_type_flag_set, union_constituents},
        type_utils::TypeText,
        typescript::unparenthesized,
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct NoMeaninglessVoidOperator(Config);

#[derive(Debug, Default, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Config {
    /// Whether to report `void` in front of a call that never returns.
    check_never: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `void` where there is no value to throw away.
    ///
    /// ### Why is this bad?
    ///
    /// `void` tells the reader that the result of a call is not used. In front of a call that gives
    /// nothing back, it says nothing.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// void console.log('Hello');
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// console.log('Hello');
    ///
    /// void fetch('/log');
    /// ```
    NoMeaninglessVoidOperator,
    typescript,
    correctness,
    fix_suggestion,
    tokens,
    types,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow the `void` operator except when used to discard a value.",
);

impl Rule for NoMeaninglessVoidOperator {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::error::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn to_configuration(&self) -> Option<Result<serde_json::Value, serde_json::Error>> {
        Some(serde_json::to_value(&self.0))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::UnaryExpression(unary) = node.kind() else { return };
        if unary.operator != UnaryOperator::Void {
            return;
        }
        let types = ctx.types();
        let inner = unwrap_void_argument(AstKind::from_expression(&unary.argument));
        if !matches!(inner, AstKind::CallExpression(_)) {
            // `void 0` stands for `undefined`, and `void (a = b)` hides the assigned value
            let is_idiom = match inner {
                AstKind::NumericLiteral(it) => it.value == 0.0,
                AstKind::AssignmentExpression(_) => true,
                _ => false,
            };
            if is_idiom {
                return;
            }
            let argument = types.ts_expression(&unary.argument);
            let ty = types.type_of(&unary.argument);
            // `no-floating-promises` asks for `void` there
            if is_thenable_type(&mut types.checker(), argument, ty) {
                return;
            }
            let diagnostic = OxcDiagnostic::warn(
                "void operator is useless here; it should only discard a call's return value",
            )
            .with_label(unary.span);
            let is_statement = matches!(
                estree_nodes::parent(node.id(), ctx).kind(),
                AstKind::ExpressionStatement(_)
            );
            if is_statement {
                ctx.diagnostic_with_fix(diagnostic, |fixer| {
                    fixer.delete_range(void_range(unary, ctx))
                });
            } else {
                ctx.diagnostic(diagnostic);
            }
            return;
        }

        let ty = types.type_of(&unary.argument);
        let is_all = |flags: TypeFlags| {
            union_constituents(&ty).iter().all(|part| is_type_flag_set(*part, flags))
        };
        let nothing = TypeFlags::Void | TypeFlags::Undefined;
        let is_nothing = is_all(nothing);
        let never_returns = self.0.check_never && is_all(nothing | TypeFlags::Never);
        if !is_nothing && !never_returns {
            return;
        }
        let text = types.checker().type_text(ty);
        let diagnostic = OxcDiagnostic::warn(format!(
            "void operator shouldn't be used on {text}; it should convey that a return value is being ignored"
        ))
        .with_label(unary.span);
        if is_nothing {
            ctx.diagnostic_with_fix(diagnostic, |fixer| fixer.delete_range(void_range(unary, ctx)));
        } else {
            ctx.diagnostic_with_suggestion(diagnostic, |fixer| {
                fixer.delete_range(void_range(unary, ctx)).with_message("Remove 'void'")
            });
        }
    }
}

/// From `void` to the next token.
fn void_range(unary: &UnaryExpression<'_>, ctx: &LintContext<'_>) -> Span {
    let start = unary.span.start;
    let next = ctx.source_code().token_after(start + 4);
    Span::new(start, next.map_or(unary.argument.span().start, oxc_parser::Token::start))
}

/// The expression whose value `void` throws away, without casts around it.
fn unwrap_void_argument(mut node: AstKind<'_>) -> AstKind<'_> {
    loop {
        let inner = match node {
            AstKind::ParenthesizedExpression(it) => &it.expression,
            AstKind::TSAsExpression(it) => &it.expression,
            AstKind::TSNonNullExpression(it) => &it.expression,
            AstKind::TSSatisfiesExpression(it) => &it.expression,
            AstKind::TSTypeAssertion(it) => &it.expression,
            AstKind::SequenceExpression(it) => match it.expressions.last() {
                Some(last) => last,
                None => return node,
            },
            AstKind::ChainExpression(it) => match &it.expression {
                ChainElement::CallExpression(it) => return AstKind::CallExpression(it),
                ChainElement::TSNonNullExpression(it) => &it.expression,
                _ => return node,
            },
            _ => return node,
        };
        node = AstKind::from_expression(unparenthesized(inner));
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoMeaninglessVoidOperator>();
}
