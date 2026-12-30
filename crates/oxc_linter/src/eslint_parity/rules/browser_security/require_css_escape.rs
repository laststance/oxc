use oxc_ast::{AstKind, ast::Expression};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;
use oxc_syntax::operator::BinaryOperator;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::browser_security_a::{Member, identifier_name},
    rule::Rule,
};

const MESSAGE: &str = "🔒 CWE-74 CVSS:4.3 | A value inserted into a selector without CSS.escape() can contain quotes, brackets or commas that change what the selector matches, or make it throw. | MEDIUM\n   Fix: Pass the value through CSS.escape() before it enters the selector. | https://developer.mozilla.org/en-US/docs/Web/API/CSS/escape_static";

const SELECTOR_METHODS: [&str; 4] = ["querySelector", "querySelectorAll", "matches", "closest"];

#[derive(Debug, Default, Clone)]
pub struct RequireCssEscape;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires `CSS.escape()` around a dynamic value that goes into a DOM selector.
    ///
    /// ### Why is this bad?
    ///
    /// Quotes, brackets or commas in the value change what the selector matches, or make the
    /// call throw.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// document.querySelector(`[data-id="${id}"]`);
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// document.querySelector(`[data-id="${CSS.escape(id)}"]`);
    /// ```
    RequireCssEscape,
    browser_security,
    restriction,
    version = "1.100.0",
    short_description = "Require `CSS.escape()` for a value spliced into a DOM selector.",
);

impl Rule for RequireCssEscape {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::CallExpression(call) = node.kind() else { return };
        let Some(callee) = Member::of(&call.callee) else { return };
        if !callee.is_named_one_of(&SELECTOR_METHODS) {
            return;
        }
        let Some(argument) = call.arguments.first().and_then(|argument| argument.as_expression())
        else {
            return;
        };
        let mut parts = Vec::new();
        match argument.without_parentheses() {
            Expression::TemplateLiteral(template) => {
                parts.extend(template.expressions.iter());
            }
            Expression::BinaryExpression(binary) if binary.operator == BinaryOperator::Addition => {
                concatenated(&binary.left, &mut parts);
                concatenated(&binary.right, &mut parts);
            }
            _ => {}
        }
        for part in parts {
            let part = part.without_parentheses();
            if !is_css_escape_call(part) {
                ctx.diagnostic(OxcDiagnostic::warn(MESSAGE).with_label(part.span()));
            }
        }
    }
}

/// Collects what a chain of `+` joins, without the literals.
///
/// The rule calls it on both sides of a concatenated selector.
fn concatenated<'a, 'b>(expression: &'b Expression<'a>, parts: &mut Vec<&'b Expression<'a>>) {
    match expression.without_parentheses() {
        Expression::BinaryExpression(binary) if binary.operator == BinaryOperator::Addition => {
            concatenated(&binary.left, parts);
            concatenated(&binary.right, parts);
        }
        other if other.is_literal() => {}
        other => parts.push(other),
    }
}

/// Whether this is `CSS.escape(…)` or `window.CSS.escape(…)`.
fn is_css_escape_call<'a>(expression: &'a Expression<'a>) -> bool {
    let Expression::CallExpression(call) = expression else { return false };
    Member::of(&call.callee).is_some_and(|callee| {
        callee.is_named_one_of(&["escape"])
            && (identifier_name(callee.object) == Some("CSS")
                || Member::of(callee.object)
                    .is_some_and(|object| object.is_named_one_of(&["CSS"])))
    })
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<RequireCssEscape>();
}
