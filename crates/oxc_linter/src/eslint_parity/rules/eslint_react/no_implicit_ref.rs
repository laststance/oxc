use oxc_ast::AstKind;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::{ContextHost, LintContext},
    eslint_parity::utils::eslint_react_types::{ImplicitProp, check_implicit_prop},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoImplicitRef;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows a spread that passes a `ref` to a component.
    ///
    /// ### Why is this bad?
    ///
    /// A `ref` gives another component access to the element. That should be easy to see in the code.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```tsx
    /// function Field(props: { ref: string }) {
    ///   return <input {...props} />;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```tsx
    /// function Field({ ref }: { ref: React.Ref<HTMLInputElement> }) {
    ///   return <input ref={ref} />;
    /// }
    /// ```
    NoImplicitRef,
    eslint_react,
    restriction,
    types,
    alias = "x-no-implicit-ref",
    version = "1.100.0",
    short_description = "Disallow passing the `ref` prop with a spread.",
);

const PROP: ImplicitProp = ImplicitProp {
    name: "ref",
    is_allowed_prop: |name| name.ends_with("attributes.ref"),
    is_allowed_type: |name| {
        ["react.ref", "react.legacyref", "react.refcallback", "react.refobject"]
            .iter()
            .any(|end| name.ends_with(end))
    },
    message: "This spread attribute implicitly passes the 'ref' prop to a component, this could lead to unexpected behavior. If you intend to pass the 'ref' prop, use 'ref={value}'.",
};

impl Rule for NoImplicitRef {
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
    crate::eslint_parity::tests::test_recorded_cases::<NoImplicitRef>();
}
