//! Names of properties that ESLint reads from a `MemberExpression`.

use std::borrow::Cow;

use oxc_ast::AstKind;
use oxc_semantic::AstNode;

use crate::eslint_parity::utils::ast_utils::static_string_value;

/// Name of the property that a member node reads, `astUtils.getStaticPropertyName`.
///
/// Rules with a `MemberExpression` listener call it for every node, so a written name is not copied.
///
/// @param `node` - A member expression. A qualified name counts too, which the caller has to
/// limit to the ones that ESTree reads as members.
///
/// @returns `None` if only running the code can tell, for `a.#b`, and for other nodes.
pub fn member_node_name<'a>(node: &AstNode<'a>) -> Option<Cow<'a, str>> {
    match node.kind() {
        AstKind::StaticMemberExpression(member) => {
            Some(Cow::Borrowed(member.property.name.as_str()))
        }
        AstKind::ComputedMemberExpression(member) => {
            static_string_value(&member.expression).map(Cow::Owned)
        }
        AstKind::TSQualifiedName(name) => Some(Cow::Borrowed(name.right.name.as_str())),
        _ => None,
    }
}
