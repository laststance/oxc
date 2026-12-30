//! The part of the core ESLint rules that their `typescript` extension rules build on.
//!
//! An extension rule runs the core rule and adds what TypeScript needs. Both the `eslint` and the
//! `typescript` version of such a rule call the function here.

use oxc_ast::AstKind;
use oxc_semantic::AstNode;

use crate::context::LintContext;

use super::{
    ast_utils::is_default_this_binding,
    estree_nodes::{is_function, is_module},
    scope_manager::{has_strict_mode, language_option},
};

/// Whether the code of a function or of the file runs in strict mode.
fn is_strict<'a>(kind: AstKind<'a>, ctx: &LintContext<'a>) -> bool {
    let scope = match kind {
        AstKind::Function(function) => function.scope_id(),
        AstKind::Program(program) => program.scope_id(),
        _ => return true,
    };
    has_strict_mode(ctx) && (is_module(ctx) || ctx.scoping().scope_flags(scope).is_strict_mode())
}

/// Whether ESLint's `no-invalid-this` accepts the `this` at a node.
///
/// `eslint/no-invalid-this` and `typescript/no-invalid-this` call it for every `this`.
///
/// @param `node` - A `ThisExpression`.
/// @param `cap_is_constructor` - Whether a function with a capital name counts as a constructor.
pub fn is_valid_this<'a>(
    node: &AstNode<'a>,
    ctx: &LintContext<'a>,
    cap_is_constructor: bool,
) -> bool {
    // ESTree calls the `this` of `<this.a />` a `JSXIdentifier`
    if matches!(
        ctx.nodes().parent_kind(node.id()),
        AstKind::JSXOpeningElement(_)
            | AstKind::JSXClosingElement(_)
            | AstKind::JSXMemberExpression(_)
    ) {
        return true;
    }
    // Find the code that `this` belongs to. Arrow functions take it from the code around them.
    let mut child = node.id();
    for around in ctx.nodes().ancestors(node.id()) {
        return match around.kind() {
            AstKind::StaticBlock(_) => true,
            // The value of a field runs like a method, the key like the code around the class
            AstKind::PropertyDefinition(property)
                if property.value.as_ref().is_some_and(|value| value.node_id() == child) =>
            {
                true
            }
            AstKind::AccessorProperty(property)
                if property.value.as_ref().is_some_and(|value| value.node_id() == child) =>
            {
                true
            }
            AstKind::Program(_) => {
                // The top of a CommonJS file is a function too, but the original only knows that
                // from `globalReturn` and not from `sourceType`
                let has_global_return =
                    language_option(ctx, "/parserOptions/ecmaFeatures/globalReturn")
                        .is_some_and(|value| value == true);
                !(is_module(ctx) || (has_global_return && is_strict(around.kind(), ctx)))
            }
            kind if is_function(kind) && !matches!(kind, AstKind::ArrowFunctionExpression(_)) => {
                !is_strict(kind, ctx) || !is_default_this_binding(around, ctx, cap_is_constructor)
            }
            _ => {
                child = around.id();
                continue;
            }
        };
    }
    true
}
