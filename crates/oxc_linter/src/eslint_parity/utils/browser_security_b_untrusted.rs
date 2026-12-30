//! Whether an expression holds text that someone else wrote: `untrusted-text` of
//! `no-unescaped-url-parameter`.

use oxc_ast::{AstKind, ast::*};
use oxc_semantic::{NodeId, Semantic};
use oxc_syntax::operator::BinaryOperator;

use super::browser_security_b::{
    Member, estree_ancestors, find_variable, identifier_name, is_unshadowed_global, module_binding,
    parameter_function, static_string,
};
use super::browser_security_b_navigation::{
    Seen, is_steerable_access, is_steerable_call, resolve_bound_initializer, static_key,
};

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

/// The function that declares the name as a parameter, when its first definition is one.
fn parameter_of(
    identifier: &IdentifierReference<'_>,
    semantic: &Semantic<'_>,
) -> Option<(NodeId, oxc_semantic::SymbolId)> {
    let symbol_id = find_variable(identifier, semantic)?;
    Some((parameter_function(symbol_id, semantic)?, symbol_id))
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
fn is_handler(function: NodeId, semantic: &Semantic<'_>) -> bool {
    match estree_ancestors(function, semantic).next() {
        Some(AstKind::CallExpression(call)) => Member::of(&call.callee)
            .is_some_and(|callee| static_key(&callee).is_some_and(|key| key == "addEventListener")),
        Some(AstKind::JSXExpressionContainer(container)) => matches!(
            semantic.nodes().parent_kind(container.node_id.get()),
            AstKind::JSXAttribute(_)
        ),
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
    semantic: &Semantic<'a>,
    seen: &mut Seen<'a>,
) -> bool {
    match expression.without_parentheses() {
        Expression::CallExpression(call) => module_binding(&call.callee, semantic)
            .is_some_and(|binding| matches!(binding.module.as_ref(), "react" | "preact/hooks")),
        Expression::Identifier(identifier) => {
            seen.insert(identifier.name.as_str())
                && resolve_bound_initializer(identifier, semantic)
                    .is_some_and(|init| is_react_ref(init, semantic, seen))
        }
        _ => false,
    }
}

/// Whether the expression is an element of the page.
fn is_dom_element<'a>(
    expression: &'a Expression<'a>,
    semantic: &Semantic<'a>,
    seen: &mut Seen<'a>,
) -> bool {
    let expression = expression.without_parentheses();
    if let Some(member) = Member::of(expression) {
        let Some(property) = static_key(&member) else {
            return is_dom_element(member.object, semantic, seen);
        };
        if property == "current" {
            return is_react_ref(member.object, semantic, seen);
        }
        if property != "target" && property != "currentTarget" {
            return false;
        }
        let Expression::Identifier(event) = member.object else { return false };
        return parameter_of(event, semantic)
            .is_some_and(|(function, _)| is_handler(function, semantic));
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
                && (is_unshadowed_global(callee.object, "document", semantic)
                    || is_dom_element(callee.object, semantic, seen))
        }
        Expression::Identifier(identifier) => {
            seen.insert(identifier.name.as_str())
                && resolve_bound_initializer(identifier, semantic)
                    .is_some_and(|init| is_dom_element(init, semantic, seen))
        }
        _ => false,
    }
}

/// Whether the expression is `new FormData(…)` or a variable holding one.
fn is_form_data<'a>(
    expression: &'a Expression<'a>,
    semantic: &Semantic<'a>,
    seen: &mut Seen<'a>,
) -> bool {
    match expression.without_parentheses() {
        Expression::NewExpression(new) => is_unshadowed_global(&new.callee, "FormData", semantic),
        Expression::Identifier(identifier) => {
            seen.insert(identifier.name.as_str())
                && resolve_bound_initializer(identifier, semantic)
                    .is_some_and(|init| is_form_data(init, semantic, seen))
        }
        _ => false,
    }
}

/// Whether the node is what an `export` statement exports.
fn is_exported(node_id: NodeId, semantic: &Semantic<'_>) -> bool {
    // Oxc's `ExportDeclaration` is the `export const …` form of ESTree's `ExportNamedDeclaration`
    matches!(
        estree_ancestors(node_id, semantic).next(),
        Some(AstKind::ExportDeclaration(_) | AstKind::ExportDefaultDeclaration(_))
    )
}

/// Whether other files can call the function: itself, its variable or its class is exported.
fn is_exported_function(function: NodeId, semantic: &Semantic<'_>) -> bool {
    if is_exported(function, semantic) {
        return true;
    }
    let mut ancestors = semantic
        .nodes()
        .ancestors(function)
        .filter(|node| !matches!(node.kind(), AstKind::ParenthesizedExpression(_)));
    let Some(parent) = ancestors.next() else { return false };
    match parent.kind() {
        AstKind::VariableDeclarator(_) => {
            ancestors.next().is_some_and(|declaration| is_exported(declaration.id(), semantic))
        }
        // The method sits in a `ClassBody` of the class
        AstKind::MethodDefinition(_) | AstKind::PropertyDefinition(_) => {
            ancestors.nth(1).is_some_and(|class| is_exported(class.id(), semantic))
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
fn is_unknowable_parameter(identifier: &IdentifierReference<'_>, semantic: &Semantic<'_>) -> bool {
    let Some((function, symbol_id)) = parameter_of(identifier, semantic) else { return false };
    if !is_exported_function(function, semantic) {
        return false;
    }
    let declaration = semantic.scoping().symbol_declaration(symbol_id);
    let annotation = match semantic.nodes().kind(declaration) {
        AstKind::FormalParameter(parameter)
            if matches!(parameter.pattern, BindingPattern::BindingIdentifier(_)) =>
        {
            parameter.type_annotation.as_ref()
        }
        _ => None,
    };
    !annotation.is_some_and(|annotation| is_closed_type(&annotation.type_annotation))
}

/// `carriesUntrustedText`.
pub fn carries_untrusted_text<'a>(
    expression: &'a Expression<'a>,
    semantic: &Semantic<'a>,
    seen: &mut Seen<'a>,
) -> bool {
    let expression = expression.without_parentheses();
    if let Some(member) = Member::of(expression) {
        return carries_untrusted_member(&member, semantic, seen);
    }
    match expression {
        Expression::CallExpression(call) => carries_untrusted_call(call, semantic, seen),
        Expression::Identifier(identifier) => {
            if !seen.insert(identifier.name.as_str()) {
                return false;
            }
            match resolve_bound_initializer(identifier, semantic) {
                Some(init) => carries_untrusted_text(init, semantic, seen),
                None => is_unknowable_parameter(identifier, semantic),
            }
        }
        Expression::BinaryExpression(binary) => {
            binary.operator == BinaryOperator::Addition
                && !is_arithmetic(binary)
                && (carries_untrusted_text(&binary.left, semantic, seen)
                    || carries_untrusted_text(&binary.right, semantic, seen))
        }
        Expression::TemplateLiteral(template) => {
            template.expressions.iter().any(|part| carries_untrusted_text(part, semantic, seen))
        }
        Expression::LogicalExpression(logical) => {
            carries_untrusted_text(&logical.left, semantic, seen)
                || carries_untrusted_text(&logical.right, semantic, seen)
        }
        Expression::ConditionalExpression(conditional) => {
            carries_untrusted_text(&conditional.consequent, semantic, seen)
                || carries_untrusted_text(&conditional.alternate, semantic, seen)
        }
        Expression::TSAsExpression(inner) => {
            carries_untrusted_text(&inner.expression, semantic, seen)
        }
        Expression::TSNonNullExpression(inner) => {
            carries_untrusted_text(&inner.expression, semantic, seen)
        }
        Expression::TSSatisfiesExpression(inner) => {
            carries_untrusted_text(&inner.expression, semantic, seen)
        }
        Expression::AwaitExpression(awaited) => {
            carries_untrusted_text(&awaited.argument, semantic, seen)
        }
        Expression::ChainExpression(chain) => match &chain.expression {
            ChainElement::CallExpression(call) => carries_untrusted_call(call, semantic, seen),
            ChainElement::TSNonNullExpression(inner) => {
                carries_untrusted_text(&inner.expression, semantic, seen)
            }
            element => Member::of_chain(element)
                .is_some_and(|member| carries_untrusted_member(&member, semantic, seen)),
        },
        _ => false,
    }
}

/// A part of the URL, or what the user typed into an element.
fn carries_untrusted_member<'a>(
    member: &Member<'a>,
    semantic: &Semantic<'a>,
    seen: &Seen<'a>,
) -> bool {
    if is_steerable_access(member, semantic, &Seen::default()) {
        return true;
    }
    let is_dom_text = static_key(member)
        .is_some_and(|property| matches!(property.as_ref(), "value" | "textContent" | "innerText"));
    is_dom_text && is_dom_element(member.object, semantic, &mut seen.clone())
}

/// A call that keeps the text of its receiver or argument.
fn carries_untrusted_call<'a>(
    call: &'a CallExpression<'a>,
    semantic: &Semantic<'a>,
    seen: &mut Seen<'a>,
) -> bool {
    if is_steerable_call(call, semantic, &mut Seen::default()) {
        return true;
    }
    let first = call.arguments.first().and_then(Argument::as_expression);
    if let Some(callee) = Member::of(&call.callee) {
        let Some(name) = callee.property_name() else { return false };
        if matches!(name.as_ref(), "get" | "getAll")
            && is_form_data(callee.object, semantic, &mut seen.clone())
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
        return keeps_text && carries_untrusted_text(callee.object, semantic, seen);
    }
    matches!(
        identifier_name(&call.callee),
        Some("decodeURI" | "decodeURIComponent" | "unescape" | "String")
    ) && first.is_some_and(|first| carries_untrusted_text(first, semantic, seen))
}
