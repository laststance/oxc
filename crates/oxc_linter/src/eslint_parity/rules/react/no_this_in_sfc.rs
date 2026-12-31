use oxc_ast::AstType;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{context::LintContext, eslint_parity::utils::react::Kind, rule::Rule};

#[derive(Debug, Default, Clone)]
pub struct NoThisInSfc;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `this` in function components.
    ///
    /// ### Why is this bad?
    ///
    /// A function component gets its props as a parameter. `this` is `undefined` there, so code that comes from a class breaks.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// function Foo(props) {
    ///   return <div>{this.props.bar}</div>;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// function Foo(props) {
    ///   return <div>{props.bar}</div>;
    /// }
    /// ```
    NoThisInSfc,
    react,
    correctness,
    version = "1.100.0",
    short_description = "Disallow `this` in function components.",
);

impl Rule for NoThisInSfc {
    fn run_once(&self, ctx: &LintContext) {
        // It only reports what starts with `this`
        if !ctx.nodes().contains(AstType::ThisExpression) {
            return;
        }
        let react = ctx.react();
        for node in react.nodes_of([Kind::MemberExpression]) {
            if !node.get("object").is_some_and(|object| object.is(Kind::ThisExpression)) {
                continue;
            }
            let now = node.enter();
            let component = react
                .parent_stateless_component(node, now)
                .and_then(|component| react.component(component, now));
            let is_in_function = component.is_some_and(|component| {
                !component.parent().is_some_and(|parent| parent.is(Kind::Property))
            });
            if is_in_function {
                ctx.diagnostic(
                    OxcDiagnostic::warn("Stateless functional components should not use `this`")
                        .with_label(node.span()),
                );
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoThisInSfc>();
}
