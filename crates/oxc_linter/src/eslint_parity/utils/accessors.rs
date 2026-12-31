//! Getters and setters, as `accessor-pairs` and `grouped-accessor-pairs` look at them.

use oxc_ast::{AstKind, ast::*};
use oxc_parser::Kind;
use oxc_semantic::{AstNode, NodeId};
use oxc_span::GetSpan;

use super::{
    ast_utils::{get_function_name_with_kind, get_static_property_name},
    identifier_names::key_span,
};
use crate::context::LintContext;

/// The getters and setters of one property. Each has its place in the list of members and its
/// function, or its signature in a type.
#[derive(Default)]
pub struct Accessors {
    pub getters: Vec<(usize, NodeId)>,
    pub setters: Vec<(usize, NodeId)>,
}

/// The getters and setters of an object, a class or a type, by property.
///
/// Static and other members of one name are different properties. `accessor-pairs` and
/// `grouped-accessor-pairs` call it for the nodes that their options let them check.
pub fn accessors_of<'a>(node: &AstNode<'a>, ctx: &LintContext<'a>) -> Vec<Accessors> {
    let mut found: Vec<(bool, AccessorKey, Accessors)> = vec![];
    let mut add = |index, is_static, is_getter, key: &PropertyKey<'a>, node| {
        let key = accessor_key(key, ctx);
        let at = found.iter().position(|it| it.0 == is_static && it.1 == key);
        let at = at.unwrap_or_else(|| {
            found.push((is_static, key, Accessors::default()));
            found.len() - 1
        });
        let accessors = &mut found[at].2;
        if is_getter { &mut accessors.getters } else { &mut accessors.setters }.push((index, node));
    };
    match node.kind() {
        AstKind::ObjectExpression(object) => {
            for (index, property) in object.properties.iter().enumerate() {
                if let ObjectPropertyKind::MethodProperty(method) = property
                    && method.kind != ObjectMethodKind::Method
                {
                    let is_getter = method.kind == ObjectMethodKind::Get;
                    add(index, false, is_getter, &method.key, method.value.node_id());
                }
            }
        }
        AstKind::ClassBody(body) => {
            for (index, element) in body.body.iter().enumerate() {
                if let ClassElement::MethodDefinition(method) = element
                    && method.r#type == MethodDefinitionType::MethodDefinition
                    && matches!(method.kind, MethodDefinitionKind::Get | MethodDefinitionKind::Set)
                {
                    let is_getter = method.kind == MethodDefinitionKind::Get;
                    add(index, method.r#static, is_getter, &method.key, method.value.node_id());
                }
            }
        }
        kind => {
            let members = match kind {
                AstKind::TSTypeLiteral(literal) => &literal.members,
                AstKind::TSInterfaceBody(body) => &body.body,
                _ => return vec![],
            };
            for (index, member) in members.iter().enumerate() {
                if let TSSignature::TSMethodSignature(signature) = member
                    && signature.kind != TSMethodSignatureKind::Method
                {
                    let is_getter = signature.kind == TSMethodSignatureKind::Get;
                    add(index, false, is_getter, &signature.key, signature.node_id());
                }
            }
        }
    }
    found.into_iter().map(|(_, _, accessors)| accessors).collect()
}

/// What two accessors have to share to be a pair: a static name, or else the tokens of the key.
#[derive(PartialEq, Eq)]
enum AccessorKey<'a> {
    Name(String),
    Tokens(Vec<(Kind, &'a str)>),
}

/// The key of a getter or setter, as both rules compare it.
fn accessor_key<'a>(key: &PropertyKey<'a>, ctx: &LintContext<'a>) -> AccessorKey<'a> {
    if let Some(name) = get_static_property_name(key) {
        return AccessorKey::Name(name);
    }
    AccessorKey::Tokens(
        ctx.source_code()
            .tokens_in(key_span(key))
            .iter()
            .map(|token| (token.kind(), ctx.source_range(token.span())))
            .collect(),
    )
}

/// `getFunctionNameWithKind` of a function, or of a method signature in a type.
pub fn accessor_name<'a>(node: &AstNode<'a>, ctx: &LintContext<'a>) -> String {
    let AstKind::TSMethodSignature(signature) = node.kind() else {
        return get_function_name_with_kind(node, ctx);
    };
    let kind = match signature.kind {
        TSMethodSignatureKind::Get => "getter",
        TSMethodSignatureKind::Set => "setter",
        TSMethodSignatureKind::Method => "method",
    };
    // The original prints `null` for a key that it cannot name
    let name = get_static_property_name(&signature.key).unwrap_or_else(|| "null".to_string());
    format!("{kind} '{name}'")
}
