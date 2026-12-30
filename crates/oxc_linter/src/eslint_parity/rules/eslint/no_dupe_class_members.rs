use rustc_hash::FxHashMap;

use oxc_ast::{
    AstKind,
    ast::{
        ClassElement, MethodDefinitionKind, MethodDefinitionType, PropertyDefinitionType,
        PropertyKey,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;

use crate::{
    AstNode, context::LintContext, eslint_parity::utils::ast_utils::get_static_property_name,
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoDupeClassMembers;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows two class members with one name.
    ///
    /// ### Why is this bad?
    ///
    /// The last one wins, and the others are dead code.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// class A { bar() {} bar() {} }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// class A { bar() {} qux() {} }
    /// ```
    NoDupeClassMembers,
    eslint,
    correctness,
    version = "1.100.0",
    short_description = "Disallow duplicate class members.",
);

/// What a name already stands for.
#[derive(Default, Clone, Copy)]
struct Seen {
    init: bool,
    get: bool,
    set: bool,
}

#[derive(Clone, Copy)]
enum Member {
    /// A method or a field.
    Init,
    Get,
    Set,
}

impl Rule for NoDupeClassMembers {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::ClassBody(body) = node.kind() else { return };
        if body.body.len() < 2 {
            return;
        }
        let mut seen: FxHashMap<(String, bool), Seen> = FxHashMap::default();
        for element in &body.body {
            // Abstract members, `accessor` fields and overloads have other names in ESTree
            let (key, is_static, member): (&PropertyKey, bool, Member) = match element {
                ClassElement::MethodDefinition(method)
                    if method.r#type == MethodDefinitionType::MethodDefinition
                        && method.value.body.is_some() =>
                {
                    let member = match method.kind {
                        MethodDefinitionKind::Constructor => continue,
                        MethodDefinitionKind::Method => Member::Init,
                        MethodDefinitionKind::Get => Member::Get,
                        MethodDefinitionKind::Set => Member::Set,
                    };
                    (&method.key, method.r#static, member)
                }
                ClassElement::PropertyDefinition(property)
                    if property.r#type == PropertyDefinitionType::PropertyDefinition =>
                {
                    (&property.key, property.r#static, Member::Init)
                }
                _ => continue,
            };
            let Some(name) = get_static_property_name(key) else { continue };
            let state = seen.entry((name, is_static)).or_default();
            let is_duplicate = match member {
                Member::Init => state.init || state.get || state.set,
                Member::Get => state.init || state.get,
                Member::Set => state.init || state.set,
            };
            match member {
                Member::Init => state.init = true,
                Member::Get => state.get = true,
                Member::Set => state.set = true,
            }
            if is_duplicate {
                let span = key
                    .as_expression()
                    .map_or_else(|| key.span(), |key| key.without_parentheses().span());
                let name = get_static_property_name(key).unwrap_or_default();
                ctx.diagnostic(
                    OxcDiagnostic::warn(format!("Duplicate name '{name}'.")).with_label(span),
                );
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoDupeClassMembers>();
}
