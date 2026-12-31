use oxc_ast::AstKind;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::{ContextHost, LintContext},
    eslint_parity::utils::eslint_react_types::{ImplicitProp, check_implicit_prop},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoImplicitChildren;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows a spread that passes `children` to a component.
    ///
    /// ### Why is this bad?
    ///
    /// Nobody sees in the code that the element has content.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```tsx
    /// function Card(props: { children: string }) {
    ///   return <div {...props} />;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```tsx
    /// function Card({ children }: { children: string }) {
    ///   return <div>{children}</div>;
    /// }
    /// ```
    NoImplicitChildren,
    eslint_react,
    restriction,
    types,
    alias = "x-no-implicit-children",
    version = "1.100.0",
    short_description = "Disallow passing the `children` prop with a spread.",
);

const PROP: ImplicitProp = ImplicitProp {
    name: "children",
    is_allowed_prop: |name| {
        name.ends_with("attributes.children") || name.ends_with("propswithchildren.children")
    },
    is_allowed_type: |name| {
        name == "jsx.element"
            || ["react.reactnode", "react.reactelement", "react.reactportal"]
                .iter()
                .any(|end| name.ends_with(end))
    },
    message: "This spread attribute implicitly passes the 'children' prop to a component, this could lead to unexpected behavior. If you intend to pass the 'children' prop, use 'children={value}'.",
};

impl Rule for NoImplicitChildren {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        if let AstKind::JSXSpreadAttribute(it) = node.kind() {
            check_implicit_prop(it, &PROP, ctx);
        }
    }

    fn should_run(&self, ctx: &ContextHost) -> bool {
        ctx.source_text().contains("...")
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoImplicitChildren>();
}
