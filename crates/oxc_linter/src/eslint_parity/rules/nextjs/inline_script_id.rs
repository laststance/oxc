use oxc_ast::{
    AstKind,
    ast::{Expression, JSXAttributeItem, JSXElement, ObjectPropertyKind, PropertyKey},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        estree_nodes::specifiers_of,
        nextjs::{attribute_name, element_name},
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct InlineScriptId;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires an `id` on a `<Script />` of `next/script` with inline code.
    ///
    /// ### Why is this bad?
    ///
    /// Next.js needs the `id` to run the script once.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// import Script from 'next/script'
    /// const a = <Script>{`console.log(1)`}</Script>
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// import Script from 'next/script'
    /// const a = <Script id="a">{`console.log(1)`}</Script>
    /// ```
    InlineScriptId,
    nextjs,
    correctness,
    version = "1.100.0",
    short_description = "Require `id` on inline `next/script` components.",
);

impl Rule for InlineScriptId {
    fn run_once(&self, ctx: &LintContext<'_>) {
        // The local name that the last `import` of `next/script` gave, as the original remembers it
        let mut script = None;
        for node in ctx.nodes() {
            match node.kind() {
                // The original throws on an import without specifiers
                AstKind::ImportDeclaration(import) if import.source.value == "next/script" => {
                    script = specifiers_of(import).first().map(|first| first.local().name.as_str());
                }
                AstKind::JSXElement(element)
                    if script.is_some()
                        && element_name(&element.opening_element.name) == script
                        && lacks_id(element) =>
                {
                    ctx.diagnostic(
                            OxcDiagnostic::warn(
                                "`next/script` components with inline content must specify an `id` attribute. See: https://nextjs.org/docs/messages/inline-script-id",
                            )
                            .with_label(element.span),
                        );
                }
                _ => {}
            }
        }
    }
}

/// Whether the element has inline code and surely no `id`.
fn lacks_id(element: &JSXElement<'_>) -> bool {
    let mut has_id = false;
    let mut has_html = false;
    let mut see = |name: Option<&str>| {
        has_id |= name == Some("id");
        has_html |= name == Some("dangerouslySetInnerHTML");
    };
    for item in &element.opening_element.attributes {
        match item {
            JSXAttributeItem::Attribute(attribute) => see(attribute_name(attribute)),
            JSXAttributeItem::SpreadAttribute(spread) => {
                // Nothing is known about the other spreads
                let Expression::ObjectExpression(object) = spread.argument.without_parentheses()
                else {
                    return false;
                };
                for property in &object.properties {
                    let key = match property {
                        ObjectPropertyKind::ObjectProperty(property) => &property.key,
                        ObjectPropertyKind::MethodProperty(method) => &method.key,
                        // The original throws here
                        ObjectPropertyKind::SpreadProperty(_) => return false,
                    };
                    // `property.key.name`, which `[id]` has and `'id'` has not
                    see(match key {
                        PropertyKey::StaticIdentifier(identifier) => Some(identifier.name.as_str()),
                        _ => match key.as_expression().map(Expression::without_parentheses) {
                            Some(Expression::Identifier(identifier)) => {
                                Some(identifier.name.as_str())
                            }
                            _ => None,
                        },
                    });
                }
            }
        }
    }
    (!element.children.is_empty() || has_html) && !has_id
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<InlineScriptId>();
}
