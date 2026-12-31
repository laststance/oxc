use oxc_ast::AstKind;
use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::utils::react_jsx::{fragment_name, pragma},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct JsxUsesReact;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Marks `React`, or the pragma that the file or the settings name, as used in a file with
    /// JSX, so that `no-unused-vars` does not report it. It never reports anything.
    ///
    /// ### Why is this bad?
    ///
    /// The classic JSX transform calls `React.createElement`, which the source does not show.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for `no-unused-vars` with this rule:
    /// ```jsx
    /// var React = require('react');
    /// ```
    ///
    /// Examples of **correct** code for `no-unused-vars` with this rule:
    /// ```jsx
    /// var React = require('react');
    /// render(<div />);
    /// ```
    JsxUsesReact,
    react,
    correctness,
    version = "1.100.0",
    short_description = "Mark `React` as used in files with JSX.",
);

impl Rule for JsxUsesReact {
    fn run_once(&self, ctx: &LintContext) {
        let pragma = pragma(ctx);
        let fragment = fragment_name(ctx);
        for node in ctx.nodes() {
            match node.kind() {
                AstKind::JSXOpeningElement(_) | AstKind::JSXOpeningFragment(_) => {
                    ctx.mark_variable_as_used(pragma, node);
                }
                AstKind::JSXFragment(_) => ctx.mark_variable_as_used(fragment, node),
                _ => {}
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<JsxUsesReact>();
}
