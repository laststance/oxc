use oxc_ast::{AstKind, ast::Expression};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_syntax::number::ToJsString;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{expo::is_process_env, js_text::js_text},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoDynamicEnvVar;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows a variable that reads `process.env` with brackets.
    ///
    /// ### Why is this bad?
    ///
    /// Expo replaces `process.env.NAME` with its value at build time. It cannot replace a read
    /// with brackets, so the app gets `undefined`.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// const key = process.env['API_KEY'];
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const key = process.env.API_KEY;
    /// ```
    NoDynamicEnvVar,
    expo,
    correctness,
    version = "1.100.0",
    short_description = "Disallow dynamic access to `process.env`.",
);

impl Rule for NoDynamicEnvVar {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::VariableDeclarator(declarator) = node.kind() else { return };
        let Some(Expression::ComputedMemberExpression(member)) =
            declarator.init.as_ref().map(Expression::without_parentheses)
        else {
            return;
        };
        if !is_process_env(&member.object) {
            return;
        }
        // The original names a variable or a literal, and prints nothing for other keys
        let value = match member.expression.without_parentheses() {
            Expression::Identifier(identifier) => identifier.name.to_string(),
            Expression::StringLiteral(literal) => js_text(literal.value).into_owned(),
            Expression::NumericLiteral(literal) => literal.value.to_js_string(),
            Expression::BigIntLiteral(literal) => literal.value.to_string(),
            Expression::BooleanLiteral(literal) => literal.value.to_string(),
            Expression::NullLiteral(_) => "null".to_string(),
            Expression::RegExpLiteral(literal) => literal.regex.to_string(),
            _ => String::new(),
        };
        ctx.diagnostic(
            OxcDiagnostic::warn(format!(
                "Unexpected dynamic access. Cannot dynamically access {value} from process.env"
            ))
            .with_label(declarator.span),
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoDynamicEnvVar>();
}
