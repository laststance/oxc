//! Whether an expression holds text that someone else wrote: `untrusted-text` of
//! `no-unescaped-url-parameter`.

use oxc_ast::{AstKind, ast::*};
use oxc_semantic::NodeId;
use oxc_syntax::operator::BinaryOperator;

use super::browser_security_navigation::{
    Seen, is_steerable_access, is_steerable_call, resolve_bound_initializer, static_key,
};
use super::{
    browser_security::{Member, estree_ancestors, static_string},
    browser_security_scope::module_binding,
    estree_nodes::identifier_name,
    scope_manager::{Definition, DefinitionKind},
    variables::{is_unshadowed_global, variable_of},
};

use crate::context::LintContext;

/// Whether a `+` adds numbers and does not join text.
pub fn is_arithmetic(binary: &BinaryExpression<'_>) -> bool {
    let left = binary.left.without_parentheses();
    let right = binary.right.without_parentheses();
    let is_textual = |expression: &Expression<'_>| {
        static_string(expression).is_some() || matches!(expression, Expression::TemplateLiteral(_))
    };
    let is_number =
        |expression: &Expression<'_>| matches!(expression, Expression::NumericLiteral(_));
    (is_number(left) || is_number(right)) && !is_textual(left) && !is_textual(right)
}

/// The first definition of a name, if it is a parameter. Its node is the function.
fn parameter_of(identifier: &IdentifierReference<'_>, ctx: &LintContext<'_>) -> Option<Definition> {
    let definition = *variable_of(identifier, ctx)?.defs.first()?;
    (definition.kind == DefinitionKind::Parameter).then_some(definition)
}

/// The node of a function or arrow expression.
fn function_id(expression: &Expression<'_>) -> Option<NodeId> {
    match expression {
        Expression::FunctionExpression(function) => Some(function.node_id.get()),
        Expression::ArrowFunctionExpression(arrow) => Some(arrow.node_id.get()),
        _ => None,
    }
}

/// Whether the function handles an event, so its argument carries what the user typed.
fn is_handler(function: NodeId, ctx: &LintContext<'_>) -> bool {
    match estree_ancestors(function, ctx).next() {
        Some(AstKind::CallExpression(call)) => Member::of(&call.callee)
            .is_some_and(|callee| static_key(&callee).is_some_and(|key| key == "addEventListener")),
        Some(AstKind::JSXExpressionContainer(container)) => {
            matches!(ctx.nodes().parent_kind(container.node_id.get()), AstKind::JSXAttribute(_))
        }
        Some(AstKind::AssignmentExpression(assignment)) => {
            Member::of_target(&assignment.left).is_some()
                && function_id(assignment.right.without_parentheses()) == Some(function)
        }
        _ => false,
    }
}

/// Whether the expression is a ref that React or Preact made.
fn is_react_ref<'a>(
    expression: &'a Expression<'a>,
    ctx: &LintContext<'a>,
    seen: &mut Seen<'a>,
) -> bool {
    match expression.without_parentheses() {
        Expression::CallExpression(call) => module_binding(&call.callee, ctx)
            .is_some_and(|binding| matches!(binding.module.as_ref(), "react" | "preact/hooks")),
        Expression::Identifier(identifier) => {
            seen.insert(identifier.name.as_str())
                && resolve_bound_initializer(identifier, ctx)
                    .is_some_and(|init| is_react_ref(init, ctx, seen))
        }
        _ => false,
    }
}

/// Whether the expression is an element of the page.
fn is_dom_element<'a>(
    expression: &'a Expression<'a>,
    ctx: &LintContext<'a>,
    seen: &mut Seen<'a>,
) -> bool {
    let expression = expression.without_parentheses();
    if let Some(member) = Member::of(expression) {
        let Some(property) = static_key(&member) else {
            return is_dom_element(member.object, ctx, seen);
        };
        if property == "current" {
            return is_react_ref(member.object, ctx, seen);
        }
        if property != "target" && property != "currentTarget" {
            return false;
        }
        let Expression::Identifier(event) = member.object else { return false };
        return parameter_of(event, ctx).is_some_and(|definition| is_handler(definition.node, ctx));
    }
    match expression {
        Expression::CallExpression(call) => {
            let Some(callee) = Member::of(&call.callee) else { return false };
            let queries = static_key(&callee).is_some_and(|method| {
                matches!(
                    method.as_ref(),
                    "getElementById"
                        | "querySelector"
                        | "querySelectorAll"
                        | "getElementsByName"
                        | "getElementsByClassName"
                        | "getElementsByTagName"
                        | "closest"
                )
            });
            queries
                && (is_unshadowed_global(callee.object, "document", ctx)
                    || is_dom_element(callee.object, ctx, seen))
        }
        Expression::Identifier(identifier) => {
            seen.insert(identifier.name.as_str())
                && resolve_bound_initializer(identifier, ctx)
                    .is_some_and(|init| is_dom_element(init, ctx, seen))
        }
        _ => false,
    }
}

/// Whether the expression is `new FormData(…)` or a variable holding one.
fn is_form_data<'a>(
    expression: &'a Expression<'a>,
    ctx: &LintContext<'a>,
    seen: &mut Seen<'a>,
) -> bool {
    match expression.without_parentheses() {
        Expression::NewExpression(new) => is_unshadowed_global(&new.callee, "FormData", ctx),
        Expression::Identifier(identifier) => {
            seen.insert(identifier.name.as_str())
                && resolve_bound_initializer(identifier, ctx)
                    .is_some_and(|init| is_form_data(init, ctx, seen))
        }
        _ => false,
    }
}

/// Whether the node is what an `export` statement exports.
fn is_exported(node_id: NodeId, ctx: &LintContext<'_>) -> bool {
    // Oxc's `ExportDeclaration` is the `export const …` form of ESTree's `ExportNamedDeclaration`
    matches!(
        estree_ancestors(node_id, ctx).next(),
        Some(AstKind::ExportDeclaration(_) | AstKind::ExportDefaultDeclaration(_))
    )
}

/// Whether other files can call the function: itself, its variable or its class is exported.
fn is_exported_function(function: NodeId, ctx: &LintContext<'_>) -> bool {
    if is_exported(function, ctx) {
        return true;
    }
    let mut ancestors = ctx
        .nodes()
        .ancestors(function)
        .filter(|node| !matches!(node.kind(), AstKind::ParenthesizedExpression(_)));
    let Some(parent) = ancestors.next() else { return false };
    match parent.kind() {
        AstKind::VariableDeclarator(_) => {
            ancestors.next().is_some_and(|declaration| is_exported(declaration.id(), ctx))
        }
        // The method sits in a `ClassBody` of the class
        AstKind::MethodDefinition(_) | AstKind::PropertyDefinition(_) => {
            ancestors.nth(1).is_some_and(|class| is_exported(class.id(), ctx))
        }
        _ => false,
    }
}

/// Whether a type allows only values that cannot hold text of the caller's choosing.
fn is_closed_type(annotation: &TSType<'_>) -> bool {
    match annotation {
        // A template type is open, the other literals are fixed
        TSType::TSLiteralType(literal) => !matches!(
            literal.literal,
            TSLiteral::TemplateLiteral(_) | TSLiteral::UnaryExpression(_)
        ),
        TSType::TSNumberKeyword(_) | TSType::TSBooleanKeyword(_) | TSType::TSBigIntKeyword(_) => {
            true
        }
        TSType::TSUnionType(union) => union.types.iter().all(is_closed_type),
        TSType::TSParenthesizedType(inner) => is_closed_type(&inner.type_annotation),
        _ => false,
    }
}

/// A parameter of an exported function, with no type that narrows it to safe values.
fn is_unknowable_parameter(identifier: &IdentifierReference<'_>, ctx: &LintContext<'_>) -> bool {
    let Some(definition) = parameter_of(identifier, ctx) else { return false };
    if !is_exported_function(definition.node, ctx) {
        return false;
    }
    let parameters = match ctx.nodes().kind(definition.node) {
        AstKind::Function(function) => &function.params,
        AstKind::ArrowFunctionExpression(arrow) => &arrow.params,
        _ => return true,
    };
    // Only a plain name can have a type of its own
    let annotation = parameters
        .items
        .iter()
        .find(|parameter| {
            matches!(&parameter.pattern, BindingPattern::BindingIdentifier(name)
                if name.span.start == definition.name.start)
        })
        .and_then(|parameter| parameter.type_annotation.as_ref());
    !annotation.is_some_and(|annotation| is_closed_type(&annotation.type_annotation))
}

/// `carriesUntrustedText`.
pub fn carries_untrusted_text<'a>(
    expression: &'a Expression<'a>,
    ctx: &LintContext<'a>,
    seen: &mut Seen<'a>,
) -> bool {
    let expression = expression.without_parentheses();
    if let Some(member) = Member::of(expression) {
        return carries_untrusted_member(&member, ctx, seen);
    }
    match expression {
        Expression::CallExpression(call) => carries_untrusted_call(call, ctx, seen),
        Expression::Identifier(identifier) => {
            if !seen.insert(identifier.name.as_str()) {
                return false;
            }
            match resolve_bound_initializer(identifier, ctx) {
                Some(init) => carries_untrusted_text(init, ctx, seen),
                None => is_unknowable_parameter(identifier, ctx),
            }
        }
        Expression::BinaryExpression(binary) => {
            binary.operator == BinaryOperator::Addition
                && !is_arithmetic(binary)
                && (carries_untrusted_text(&binary.left, ctx, seen)
                    || carries_untrusted_text(&binary.right, ctx, seen))
        }
        Expression::TemplateLiteral(template) => {
            template.expressions.iter().any(|part| carries_untrusted_text(part, ctx, seen))
        }
        Expression::LogicalExpression(logical) => {
            carries_untrusted_text(&logical.left, ctx, seen)
                || carries_untrusted_text(&logical.right, ctx, seen)
        }
        Expression::ConditionalExpression(conditional) => {
            carries_untrusted_text(&conditional.consequent, ctx, seen)
                || carries_untrusted_text(&conditional.alternate, ctx, seen)
        }
        Expression::TSAsExpression(inner) => carries_untrusted_text(&inner.expression, ctx, seen),
        Expression::TSNonNullExpression(inner) => {
            carries_untrusted_text(&inner.expression, ctx, seen)
        }
        Expression::TSSatisfiesExpression(inner) => {
            carries_untrusted_text(&inner.expression, ctx, seen)
        }
        Expression::AwaitExpression(awaited) => {
            carries_untrusted_text(&awaited.argument, ctx, seen)
        }
        Expression::ChainExpression(chain) => match &chain.expression {
            ChainElement::CallExpression(call) => carries_untrusted_call(call, ctx, seen),
            ChainElement::TSNonNullExpression(inner) => {
                carries_untrusted_text(&inner.expression, ctx, seen)
            }
            element => Member::of_chain(element)
                .is_some_and(|member| carries_untrusted_member(&member, ctx, seen)),
        },
        _ => false,
    }
}

/// A part of the URL, or what the user typed into an element.
fn carries_untrusted_member<'a>(
    member: &Member<'a>,
    ctx: &LintContext<'a>,
    seen: &Seen<'a>,
) -> bool {
    if is_steerable_access(member, ctx, &Seen::default()) {
        return true;
    }
    let is_dom_text = static_key(member)
        .is_some_and(|property| matches!(property.as_ref(), "value" | "textContent" | "innerText"));
    is_dom_text && is_dom_element(member.object, ctx, &mut seen.clone())
}

/// A call that keeps the text of its receiver or argument.
fn carries_untrusted_call<'a>(
    call: &'a CallExpression<'a>,
    ctx: &LintContext<'a>,
    seen: &mut Seen<'a>,
) -> bool {
    if is_steerable_call(call, ctx, &mut Seen::default()) {
        return true;
    }
    let first = call.arguments.first().and_then(Argument::as_expression);
    if let Some(callee) = Member::of(&call.callee) {
        let Some(name) = callee.property_name() else { return false };
        if matches!(name.as_ref(), "get" | "getAll")
            && is_form_data(callee.object, ctx, &mut seen.clone())
        {
            return true;
        }
        let keeps_text = matches!(
            name.as_ref(),
            "slice"
                | "substring"
                | "substr"
                | "trim"
                | "trimStart"
                | "trimEnd"
                | "toString"
                | "toLowerCase"
                | "toUpperCase"
                | "normalize"
                | "valueOf"
                | "join"
                | "concat"
                | "padStart"
                | "padEnd"
                | "repeat"
        );
        return keeps_text && carries_untrusted_text(callee.object, ctx, seen);
    }
    matches!(
        identifier_name(&call.callee),
        Some("decodeURI" | "decodeURIComponent" | "unescape" | "String")
    ) && first.is_some_and(|first| carries_untrusted_text(first, ctx, seen))
}
