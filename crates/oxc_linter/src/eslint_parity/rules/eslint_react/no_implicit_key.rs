use oxc_ast::AstKind;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::{ContextHost, LintContext},
    eslint_parity::utils::eslint_react_types::{ImplicitProp, check_implicit_prop},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoImplicitKey;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows a spread that passes a `key` to a component.
    ///
    /// ### Why is this bad?
    ///
    /// React takes the `key` for itself, so the component does not get it. A reader does not see it in
    /// the spread either.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```tsx
    /// function Row(props: { key: string; name: string }) {
    ///   return <Cell {...props} />;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```tsx
    /// function Row({ id, name }: { id: string; name: string }) {
    ///   return <Cell key={id} name={name} />;
    /// }
    /// ```
    NoImplicitKey,
    eslint_react,
    restriction,
    types,
    alias = "x-no-implicit-key",
    version = "1.100.0",
    short_description = "Disallow passing the `key` prop with a spread.",
);

const PROP: ImplicitProp = ImplicitProp {
    name: "key",
    is_allowed_prop: |name| name.ends_with("react.attributes.key"),
    is_allowed_type: |name| name.ends_with("react.key"),
    message: "This spread attribute implicitly passes the 'key' prop to a component, this could lead to unexpected behavior. If you intend to pass the 'key' prop, use 'key={value}'.",
};

impl Rule for NoImplicitKey {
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
    crate::eslint_parity::tests::test_recorded_cases::<NoImplicitKey>();
}
