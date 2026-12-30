use rustc_hash::FxHashMap;

use oxc_ast::{
    AstKind,
    ast::{ObjectMethodKind, ObjectPropertyKind, PropertyKey},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;

use crate::{
    AstNode, context::LintContext, eslint_parity::utils::ast_utils::get_static_property_name,
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoDupeKeys;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows two properties with one name in an object literal.
    ///
    /// ### Why is this bad?
    ///
    /// The last one wins, and the others are dead code.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// const foo = { bar: "baz", bar: "qux" };
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const foo = { bar: "baz", quxx: "qux" };
    /// ```
    NoDupeKeys,
    eslint,
    correctness,
    version = "1.100.0",
    short_description = "Disallow duplicate keys in object literals.",
);

/// What a key already stands for.
#[derive(Default, Clone, Copy)]
struct Seen {
    get: bool,
    set: bool,
}

/// Whether the key is written without brackets.
fn is_plain_key(key: &PropertyKey) -> bool {
    matches!(
        key,
        PropertyKey::StaticIdentifier(_)
            | PropertyKey::StaticStringLiteral(_)
            | PropertyKey::StaticNumericLiteral(_)
            | PropertyKey::StaticBigIntLiteral(_)
    )
}

impl Rule for NoDupeKeys {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::ObjectExpression(object) = node.kind() else { return };
        if object.properties.len() < 2 {
            return;
        }
        let mut seen: FxHashMap<String, Seen> = FxHashMap::default();
        for property in &object.properties {
            // Whether the property reads, writes, or both
            let (key, gets, sets) = match property {
                ObjectPropertyKind::ObjectProperty(property) => (&property.key, true, true),
                ObjectPropertyKind::MethodProperty(method) => (
                    &method.key,
                    method.kind != ObjectMethodKind::Set,
                    method.kind != ObjectMethodKind::Get,
                ),
                ObjectPropertyKind::SpreadProperty(_) => continue,
            };
            let Some(name) = get_static_property_name(key) else { continue };
            // `__proto__: a` sets the prototype and makes no property
            if name == "__proto__"
                && matches!(property, ObjectPropertyKind::ObjectProperty(property) if !property.shorthand)
                && is_plain_key(key)
            {
                continue;
            }
            let state = seen.entry(name).or_default();
            let is_duplicate = (gets && state.get) || (sets && state.set);
            state.get |= gets;
            state.set |= sets;
            if is_duplicate {
                let span = key
                    .as_expression()
                    .map_or_else(|| key.span(), |key| key.without_parentheses().span());
                let name = get_static_property_name(key).unwrap_or_default();
                ctx.diagnostic(
                    OxcDiagnostic::warn(format!("Duplicate key '{name}'.")).with_label(span),
                );
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoDupeKeys>();
}
