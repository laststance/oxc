//! Quick looks at a file that tell whether a rule of `eslint-plugin-react` can report anything in it.
//!
//! `LintContext::react` copies the whole file into an ESTree view and looks for components. Most
//! files of a project have none, so a rule asks one of these first. An answer of `true` means nothing:
//! only the view knows. An answer of `false` is certain.

use memchr::memmem;

use oxc_ast::{
    AstKind, AstType,
    ast::{AssignmentTarget, BindingPattern, Expression, Function, FunctionType, Statement},
};

use super::{
    estree_nodes::parent,
    react::{is_first_letter_capitalized, react_setting},
};
use crate::{AstNode, context::LintContext};

/// Whether an identifier of the file can have this name.
///
/// An identifier can also be written with an escape such as `\u0061`, and then nobody knows. A string
/// has more ways to hide a name, see [`may_have_string`].
pub fn may_name(name: &str, ctx: &LintContext) -> bool {
    let text = ctx.source_text().as_bytes();
    memmem::find(text, name.as_bytes()).is_some() || memmem::find(text, b"\\u").is_some()
}

/// Whether a string of the file can have this text, such as `"prop\x54ypes"` for `propTypes`.
///
/// @param `text` - Letters and `-` only.
pub fn may_have_string(text: &str, ctx: &LintContext) -> bool {
    let code = ctx.source_text().as_bytes();
    // These escapes stand for a sign that is no letter
    let hides_letter =
        |at: usize| !code.get(at + 1).is_some_and(|next| b"nrt\\'\"`".contains(next));
    memmem::find(code, text.as_bytes()).is_some()
        || memchr::memchr_iter(b'\\', code).any(hides_letter)
}

/// Whether the file can create an element, with JSX or `createElement`.
pub fn may_have_elements(ctx: &LintContext) -> bool {
    has_jsx(ctx) || may_name("createElement", ctx)
}

/// Whether the file imports something from the package `react`.
pub fn imports_react(ctx: &LintContext) -> bool {
    ctx.nodes().program().body.iter().any(|statement| {
        matches!(statement, Statement::ImportDeclaration(import) if import.source.value == "react")
    })
}

fn has_jsx(ctx: &LintContext) -> bool {
    [AstType::JSXElement, AstType::JSXFragment].into_iter().any(|kind| ctx.nodes().contains(kind))
}

/// Whether the plugin can find a component in the file, even one it is not sure about.
///
/// `FileCache` keeps the answer, because most rules of the plugin ask. The checks follow
/// `React::detect_component` and the declarations of props that name a component.
pub fn find_may_have_components(ctx: &LintContext) -> bool {
    // A class can be a component, and so can what returns an element
    if ctx.nodes().contains(AstType::Class) || may_have_elements(ctx) {
        return true;
    }
    let settings = ctx.settings().json.as_ref();
    if settings.is_some_and(|settings| settings.get("componentWrapperFunctions").is_some())
        || react_setting(ctx, "createClass").is_some()
    {
        return true;
    }
    // `a.propTypes = ...` makes a component out of `a`
    let names = ["createReactClass", "propTypes", "defaultProps", "getDefaultProps"];
    if names.into_iter().any(|name| may_name(name, ctx)) {
        return true;
    }
    let may_have_wrapper = ["memo", "forwardRef"].into_iter().any(|name| may_name(name, ctx));
    // The plugin takes a function for a component if it returns `null` and has the right name
    let has_null = ctx.nodes().contains(AstType::NullLiteral);
    if !may_have_wrapper && !has_null {
        return false;
    }
    ctx.nodes().iter().any(|node| match node.kind() {
        AstKind::CallExpression(call) => may_have_wrapper && is_wrapper(&call.callee),
        AstKind::Function(function) => has_null && may_be_component(node, Some(function), ctx),
        AstKind::ArrowFunctionExpression(_) => has_null && may_be_component(node, None, ctx),
        _ => false,
    })
}

/// Whether a call has the name of `memo` or `forwardRef`.
fn is_wrapper(callee: &Expression<'_>) -> bool {
    let name = match callee.without_parentheses() {
        Expression::Identifier(identifier) => identifier.name.as_str(),
        Expression::StaticMemberExpression(member) => member.property.name.as_str(),
        // `React[memo]` counts too, and a private name
        Expression::ComputedMemberExpression(_) | Expression::PrivateFieldExpression(_) => {
            return true;
        }
        _ => return false,
    };
    matches!(name, "memo" | "forwardRef")
}

/// Whether a function that returns `null` can be a component because of its place and name.
///
/// It leaves out each place where `React::find_stateless_component` gives up, or wants JSX.
fn may_be_component<'a>(
    node: &AstNode<'a>,
    function: Option<&Function<'a>>,
    ctx: &LintContext<'a>,
) -> bool {
    let own_name = function.and_then(|function| function.id.as_ref()).map(|id| id.name.as_str());
    match function.map(|function| function.r#type) {
        Some(FunctionType::FunctionDeclaration) => {
            return own_name.is_none() || is_first_letter_capitalized(own_name);
        }
        Some(FunctionType::FunctionExpression) | None => {}
        // A function without a body is another node in ESTree
        Some(_) => return false,
    }
    match parent(node.id(), ctx).kind() {
        AstKind::VariableDeclarator(declarator) => {
            matches!(&declarator.id, BindingPattern::BindingIdentifier(id)
                if is_first_letter_capitalized(Some(&id.name)))
        }
        AstKind::AssignmentExpression(assignment) => match &assignment.left {
            AssignmentTarget::AssignmentTargetIdentifier(id) => {
                is_first_letter_capitalized(Some(&id.name))
            }
            AssignmentTarget::StaticMemberExpression(member) => {
                let name = member.property.name.as_str();
                // `module.exports` needs no upper case letter
                name == "exports"
                    || is_first_letter_capitalized(Some(name))
                    || is_first_letter_capitalized(own_name)
            }
            _ => true,
        },
        AstKind::ObjectProperty(property) => property.key.is_computed() || own_name.is_some(),
        AstKind::ObjectMethodProperty(property) => property.key.is_computed(),
        AstKind::SequenceExpression(_) => true,
        // An argument or a returned function needs JSX
        _ => false,
    }
}
