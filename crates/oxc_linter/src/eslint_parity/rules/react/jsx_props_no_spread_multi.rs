use rustc_hash::FxHashSet;

use oxc_ast::{
    AstKind,
    ast::{Expression, JSXAttributeItem},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{AstNode, context::LintContext, rule::Rule};

#[derive(Debug, Default, Clone)]
pub struct JsxPropsNoSpreadMulti;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows spreading the same variable twice into one tag.
    ///
    /// ### Why is this bad?
    ///
    /// The second spread is a typo or overrides props in a way that is easy to miss.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <App {...props} {...props} />;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <App {...props} />;
    /// ```
    JsxPropsNoSpreadMulti,
    react,
    correctness,
    version = "1.100.0",
    short_description = "Disallow spreading the same expression twice in JSX.",
);

impl Rule for JsxPropsNoSpreadMulti {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXOpeningElement(element) = node.kind() else { return };
        if element.attributes.len() < 2 {
            return;
        }
        let mut seen = FxHashSet::default();
        for item in &element.attributes {
            let JSXAttributeItem::SpreadAttribute(spread) = item else { continue };
            let Expression::Identifier(identifier) = spread.argument.without_parentheses() else {
                continue;
            };
            if !seen.insert(identifier.name) {
                ctx.diagnostic(
                    OxcDiagnostic::warn(
                        "Spreading the same expression multiple times is forbidden",
                    )
                    .with_label(spread.span),
                );
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<JsxPropsNoSpreadMulti>();
}
