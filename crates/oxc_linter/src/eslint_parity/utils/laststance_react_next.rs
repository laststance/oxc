//! Helpers that the `@laststance/react-next` ESLint parity rules share.
//!
//! Each one rebuilds a function from `lib/utils/` of the original plugin.

use std::borrow::Cow;

use rustc_hash::FxHashSet;

use oxc_allocator::Allocator;
use oxc_ast::{
    AstKind,
    ast::{
        BindingPattern, CallExpression, ChainElement, Expression, FunctionBody, JSXAttributeItem,
        JSXAttributeName, JSXAttributeValue, JSXElementName, JSXOpeningElement, ObjectExpression,
        ObjectPropertyKind, PropertyKey, SimpleAssignmentTarget, Statement, StaticMemberExpression,
        StringLiteral, VariableDeclarator,
    },
};
use oxc_semantic::{NodeId, ScopeId, SymbolId};
use oxc_span::{GetSpan, Span};
use oxc_syntax::xml_entities::decode_entities;

use crate::{context::LintContext, eslint_parity::source_code::is_whitespace};

/// `isCustomHookName`: the name matches `/^use[A-Z0-9]/`.
pub fn is_custom_hook_name(name: &str) -> bool {
    name.strip_prefix("use").is_some_and(|rest| {
        rest.starts_with(|char: char| char.is_ascii_uppercase() || char.is_ascii_digit())
    })
}

/// `isPascalCase`: the name matches `/^[A-Z][A-Za-z0-9]*$/`.
pub fn is_pascal_case(name: &str) -> bool {
    name.starts_with(|char: char| char.is_ascii_uppercase())
        && name.chars().all(|char| char.is_ascii_alphanumeric())
}

/// The `name` of a callee written as `name` or `object.name`, the shapes `isHookCallee` accepts.
pub fn callee_name<'a>(callee: &Expression<'a>) -> Option<&'a str> {
    match callee.without_parentheses() {
        Expression::Identifier(identifier) => Some(identifier.name.as_str()),
        Expression::StaticMemberExpression(member) => Some(member.property.name.as_str()),
        _ => None,
    }
}

/// The `object.name` behind a callee, also when it is `(object?.name)`.
///
/// This is `unwrapChainExpression` followed by a test for a member that is not computed.
pub fn static_callee<'a, 'b>(callee: &'b Expression<'a>) -> Option<&'b StaticMemberExpression<'a>> {
    match callee.without_parentheses() {
        Expression::StaticMemberExpression(member) => Some(member),
        Expression::ChainExpression(chain) => match &chain.expression {
            ChainElement::StaticMemberExpression(member) => Some(member),
            _ => None,
        },
        _ => None,
    }
}

/// `callee_name` after `unwrapChainExpression`, for checks that see through `(object?.name)`.
pub fn unchained_callee_name<'a>(callee: &Expression<'a>) -> Option<&'a str> {
    static_callee(callee)
        .map(|member| member.property.name.as_str())
        .or_else(|| callee_name(callee))
}

/// `property.name` of a member expression whose property is an `Identifier` in ESTree.
///
/// That is `object.name` and `object[name]`, but not `object.#name` or `object["name"]`.
pub fn identifier_property<'a>(member: &Expression<'a>) -> Option<&'a str> {
    match member {
        Expression::StaticMemberExpression(member) => Some(member.property.name.as_str()),
        Expression::ComputedMemberExpression(member) => {
            match member.expression.without_parentheses() {
                Expression::Identifier(property) => Some(property.name.as_str()),
                _ => None,
            }
        }
        _ => None,
    }
}

/// The name of a key that is an `Identifier` in ESTree, computed or not.
pub fn identifier_key<'a>(key: &PropertyKey<'a>) -> Option<&'a str> {
    if let PropertyKey::StaticIdentifier(key) = key {
        return Some(key.name.as_str());
    }
    match key.as_expression()?.without_parentheses() {
        Expression::Identifier(key) => Some(key.name.as_str()),
        _ => None,
    }
}

/// `isJSX`: an element or a fragment.
pub fn is_jsx(expression: &Expression<'_>) -> bool {
    matches!(
        expression.without_parentheses(),
        Expression::JSXElement(_) | Expression::JSXFragment(_)
    )
}

/// `collectReturnStatements`: arguments of the `return`s of this function, in source order.
///
/// Nested functions and classes are not entered. A `return` without a value is left out.
pub fn return_arguments<'a, 'b>(body: &'b FunctionBody<'a>) -> Vec<&'b Expression<'a>> {
    let mut found = Vec::new();
    for statement in &body.statements {
        collect_return_arguments(statement, &mut found);
    }
    found
}

fn collect_return_arguments<'a, 'b>(
    statement: &'b Statement<'a>,
    found: &mut Vec<&'b Expression<'a>>,
) {
    match statement {
        Statement::ReturnStatement(statement) => found.extend(statement.argument.as_ref()),
        Statement::BlockStatement(block) => {
            for statement in &block.body {
                collect_return_arguments(statement, found);
            }
        }
        Statement::IfStatement(statement) => {
            collect_return_arguments(&statement.consequent, found);
            if let Some(alternate) = &statement.alternate {
                collect_return_arguments(alternate, found);
            }
        }
        Statement::ForStatement(statement) => collect_return_arguments(&statement.body, found),
        Statement::ForInStatement(statement) => collect_return_arguments(&statement.body, found),
        Statement::ForOfStatement(statement) => collect_return_arguments(&statement.body, found),
        Statement::WhileStatement(statement) => collect_return_arguments(&statement.body, found),
        Statement::DoWhileStatement(statement) => collect_return_arguments(&statement.body, found),
        Statement::LabeledStatement(statement) => collect_return_arguments(&statement.body, found),
        Statement::WithStatement(statement) => collect_return_arguments(&statement.body, found),
        Statement::SwitchStatement(statement) => {
            for statement in statement.cases.iter().flat_map(|case| &case.consequent) {
                collect_return_arguments(statement, found);
            }
        }
        Statement::TryStatement(statement) => {
            let handler = statement.handler.as_ref().map(|handler| &handler.body);
            let blocks = [Some(&statement.block), handler, statement.finalizer.as_ref()];
            for statement in blocks.into_iter().flatten().flat_map(|block| &block.body) {
                collect_return_arguments(statement, found);
            }
        }
        _ => {}
    }
}

/// The parent that ESTree would give a node, which has no node for parentheses.
///
/// @returns the parent and the span that the node fills in it, parentheses included.
pub fn estree_parent(node_id: NodeId, ctx: &LintContext<'_>) -> (NodeId, Span) {
    let nodes = ctx.nodes();
    let mut child = nodes.kind(node_id).span();
    let mut parent_id = nodes.parent_id(node_id);
    while let AstKind::ParenthesizedExpression(parentheses) = nodes.kind(parent_id) {
        child = parentheses.span;
        parent_id = nodes.parent_id(parent_id);
    }
    (parent_id, child)
}

/// The node that `getFunctionId` returns.
pub struct FunctionId<'a> {
    pub span: Span,
    /// Set for an `Identifier`, and for a member expression that ends in one.
    pub name: Option<&'a str>,
}

/// `getFunctionId`: what a function, class or call is assigned to.
///
/// `no-forward-ref` points its report at it, and `no-nested-component-definitions` names
/// components after it.
pub fn function_id<'a>(node_id: NodeId, ctx: &LintContext<'a>) -> Option<FunctionId<'a>> {
    let id = |span, name| Some(FunctionId { span, name });
    match ctx.nodes().kind(node_id) {
        AstKind::Function(function) if function.id.is_some() => {
            let own = function.id.as_ref()?;
            return id(own.span, Some(own.name.as_str()));
        }
        AstKind::Class(class) if class.id.is_some() => {
            let own = class.id.as_ref()?;
            return id(own.span, Some(own.name.as_str()));
        }
        _ => {}
    }
    let (parent_id, child) = estree_parent(node_id, ctx);
    let pattern = |pattern: &BindingPattern<'a>, annotation: Option<Span>| {
        let name = pattern.get_identifier_name().map(|name| name.as_str());
        // A name with a type annotation includes it in ESTree
        id(annotation.map_or(pattern.span(), |end| pattern.span().merge(end)), name)
    };
    let key = |key: &PropertyKey<'a>| {
        // ESTree starts a computed key inside its parentheses
        let span = key.as_expression().map_or(key.span(), |it| it.without_parentheses().span());
        id(span, identifier_key(key))
    };
    match ctx.nodes().kind(parent_id) {
        AstKind::VariableDeclarator(parent) if parent.init.as_ref()?.span() == child => {
            pattern(&parent.id, parent.type_annotation.as_ref().map(|it| it.span))
        }
        AstKind::AssignmentExpression(parent)
            if parent.operator.is_assign() && parent.right.span() == child =>
        {
            let name = match parent.left.as_simple_assignment_target() {
                Some(SimpleAssignmentTarget::AssignmentTargetIdentifier(target)) => {
                    Some(target.name.as_str())
                }
                Some(SimpleAssignmentTarget::StaticMemberExpression(member)) => {
                    Some(member.property.name.as_str())
                }
                Some(SimpleAssignmentTarget::ComputedMemberExpression(member)) => {
                    match member.expression.without_parentheses() {
                        Expression::Identifier(property) => Some(property.name.as_str()),
                        _ => None,
                    }
                }
                _ => None,
            };
            id(parent.left.span(), name)
        }
        AstKind::ObjectProperty(parent)
            if !parent.key.is_computed() && parent.value.span() == child =>
        {
            key(&parent.key)
        }
        AstKind::ObjectMethodProperty(parent) if !parent.key.is_computed() => key(&parent.key),
        AstKind::MethodDefinition(parent) if parent.value.span == child => key(&parent.key),
        AstKind::PropertyDefinition(parent) if parent.value.as_ref()?.span() == child => {
            key(&parent.key)
        }
        AstKind::FormalParameter(parent) if parent.initializer.as_ref()?.span() == child => {
            pattern(&parent.pattern, parent.type_annotation.as_ref().map(|it| it.span))
        }
        AstKind::AssignmentPattern(parent) if parent.right.span() == child => {
            pattern(&parent.left, None)
        }
        AstKind::AssignmentTargetWithDefault(parent) if parent.init.span() == child => {
            let name = match parent.binding.as_simple_assignment_target() {
                Some(SimpleAssignmentTarget::AssignmentTargetIdentifier(target)) => {
                    Some(target.name.as_str())
                }
                Some(SimpleAssignmentTarget::StaticMemberExpression(member)) => {
                    Some(member.property.name.as_str())
                }
                _ => None,
            };
            id(parent.binding.span(), name)
        }
        AstKind::AssignmentTargetPropertyIdentifier(parent)
            if parent.init.as_ref()?.span() == child =>
        {
            id(parent.binding.span, Some(parent.binding.name.as_str()))
        }
        AstKind::TSAsExpression(_)
        | AstKind::TSTypeAssertion(_)
        | AstKind::TSNonNullExpression(_)
        | AstKind::TSSatisfiesExpression(_) => function_id(parent_id, ctx),
        _ => None,
    }
}

/// `isComponentNameLoose`: the name matches `/^_?[A-Z]/`.
pub fn is_component_name_loose(name: &str) -> bool {
    name.strip_prefix('_').unwrap_or(name).starts_with(|char: char| char.is_ascii_uppercase())
}

/// A `settings['react-x']` entry, if it is a string with more than whitespace.
///
/// Rules read `version` and `polymorphicPropName` through it.
pub fn react_setting<'c>(ctx: &'c LintContext<'_>, key: &str) -> Option<&'c str> {
    ctx.settings()
        .json
        .as_ref()?
        .get("react-x")?
        .get(key)?
        .as_str()
        .filter(|value| !value.chars().all(is_whitespace))
}

/// Whether `settings['react-x'].version` names React 19 or later. No version means 19.
///
/// `no-forward-ref` and `no-context-provider` only run then.
pub fn is_react_19_or_later(ctx: &LintContext<'_>) -> bool {
    let Some(version) = react_setting(ctx, "version") else { return true };
    // `Number.parseInt` of the text before the first dot
    let major = version.split('.').next().unwrap_or_default().trim_start_matches(is_whitespace);
    let digits = major.strip_prefix('+').unwrap_or(major);
    let end = digits.find(|char: char| !char.is_ascii_digit()).unwrap_or(digits.len());
    // A number too long for `u64` is still large enough, a minus sign leaves no digits here
    end > 0 && digits[..end].parse::<u64>().map_or(true, |major| major >= 19)
}

/// Text of a JSX attribute string. ESTree decodes `&#98;` and friends, Oxc keeps them.
pub fn jsx_string<'a>(literal: &StringLiteral<'a>) -> Cow<'a, str> {
    let raw = literal.value.as_str().unwrap_or_default();
    if !raw.contains('&') {
        return Cow::Borrowed(raw);
    }
    let allocator = Allocator::default();
    let mut decoded = None;
    decode_entities(raw, &mut decoded, raw.len(), &allocator);
    match decoded {
        Some(decoded) => Cow::Owned(decoded.into_js_str().display().to_string()),
        None => Cow::Borrowed(raw),
    }
}

/// `findVariableByName`: the nearest binding of `name`, seen from a scope.
pub fn find_variable(name: &str, scope_id: ScopeId, ctx: &LintContext<'_>) -> Option<SymbolId> {
    let scoping = ctx.scoping();
    for scope_id in scoping.scope_ancestors(scope_id) {
        if let Some(symbol_id) = scoping.get_binding(scope_id, name.into()) {
            return Some(symbol_id);
        }
        // Every function that is not an arrow has its own `arguments`
        let flags = scoping.scope_flags(scope_id);
        if name == "arguments" && flags.is_function() && !flags.is_arrow() {
            return None;
        }
    }
    None
}

/// The nodes that declare a variable, in source order. ESLint calls them `variable.defs`.
pub fn declarations(symbol_id: SymbolId, ctx: &LintContext<'_>) -> Vec<NodeId> {
    let scoping = ctx.scoping();
    let mut all = scoping.symbol_redeclarations(symbol_id).to_vec();
    if all.is_empty() {
        return vec![scoping.symbol_declaration(symbol_id)];
    }
    all.sort_by_key(|redeclaration| redeclaration.span.start);
    all.into_iter().map(|redeclaration| redeclaration.declaration).collect()
}

/// The object literal that a variable starts with, the way `getVariableDefinitionNode` finds it.
///
/// Only the first declaration counts. A destructured name resolves to the whole initializer.
fn object_of_variable<'a>(
    name: &str,
    scope_id: ScopeId,
    ctx: &LintContext<'a>,
) -> Option<&'a ObjectExpression<'a>> {
    let symbol_id = find_variable(name, scope_id, ctx)?;
    let declaration = *declarations(symbol_id, ctx).first()?;
    let AstKind::VariableDeclarator(declarator) = ctx.nodes().kind(declaration) else {
        return None;
    };
    match declarator.init.as_ref()?.without_parentheses() {
        Expression::ObjectExpression(object) => Some(object),
        _ => None,
    }
}

/// Whether a key that is not computed spells `name`, bare or in quotes.
fn is_key_named(key: &PropertyKey<'_>, name: &str) -> bool {
    match key {
        PropertyKey::StaticIdentifier(key) => key.name == name,
        PropertyKey::StaticStringLiteral(key) => key.value == name,
        _ => false,
    }
}

/// Whether an object literal sets `name`, also through spreads of other object literals.
fn has_property<'a>(
    name: &str,
    object: &ObjectExpression<'a>,
    scope_id: ScopeId,
    seen: &mut FxHashSet<&'a str>,
    ctx: &LintContext<'a>,
) -> bool {
    object.properties.iter().any(|property| match property {
        ObjectPropertyKind::ObjectProperty(property) => is_key_named(&property.key, name),
        ObjectPropertyKind::MethodProperty(property) => is_key_named(&property.key, name),
        ObjectPropertyKind::SpreadProperty(spread) => match spread.argument.without_parentheses() {
            Expression::Identifier(argument) => {
                seen.insert(argument.name.as_str())
                    && object_of_variable(&argument.name, scope_id, ctx)
                        .is_some_and(|object| has_property(name, object, scope_id, seen, ctx))
            }
            Expression::ObjectExpression(object) => has_property(name, object, scope_id, seen, ctx),
            _ => false,
        },
    })
}

/// `getJsxAttribute`: the last attribute that sets `name`, directly or through a spread.
///
/// Spreads count if they spread an object literal or a variable that starts with one.
///
/// @param `scope_id` - Scope of the element, where spread variables are looked up.
pub fn find_jsx_attribute<'a, 'b>(
    element: &'b JSXOpeningElement<'a>,
    name: &str,
    scope_id: ScopeId,
    ctx: &LintContext<'a>,
) -> Option<&'b JSXAttributeItem<'a>> {
    element.attributes.iter().rev().find(|attribute| match attribute {
        JSXAttributeItem::Attribute(attribute) => {
            matches!(&attribute.name, JSXAttributeName::Identifier(identifier) if identifier.name == name)
        }
        JSXAttributeItem::SpreadAttribute(spread) => {
            let object = match spread.argument.without_parentheses() {
                Expression::ObjectExpression(object) => Some(&**object),
                Expression::Identifier(argument) => {
                    object_of_variable(&argument.name, scope_id, ctx)
                }
                _ => None,
            };
            object.is_some_and(|object| {
                has_property(name, object, scope_id, &mut FxHashSet::default(), ctx)
            })
        }
    })
}

/// `getStaticJsxAttributeStringValue`: the string that an attribute is written with.
pub fn static_attribute_string<'a>(attribute: &JSXAttributeItem<'a>) -> Option<Cow<'a, str>> {
    let JSXAttributeItem::Attribute(attribute) = attribute else { return None };
    match attribute.value.as_ref()? {
        JSXAttributeValue::StringLiteral(literal) => Some(jsx_string(literal)),
        JSXAttributeValue::ExpressionContainer(container) => {
            match container.expression.as_expression()?.without_parentheses() {
                Expression::StringLiteral(literal) => literal.value.as_str().map(Cow::Borrowed),
                _ => None,
            }
        }
        _ => None,
    }
}

/// The name in `const name = useMemo(...)`, for the given hook.
///
/// The `no-deopt-use-*` rules collect these names while they walk the file.
pub fn hook_variable<'a>(declarator: &VariableDeclarator<'a>, hook: &str) -> Option<&'a str> {
    let Some(Expression::CallExpression(call)) =
        declarator.init.as_ref().map(Expression::without_parentheses)
    else {
        return None;
    };
    if callee_name(&call.callee) != Some(hook) {
        return None;
    }
    declarator.id.get_identifier_name().map(|name| name.as_str())
}

/// Whether an element name is a plain name that starts with `a` to `z`, such as `div`.
pub fn is_intrinsic_name(name: &JSXElementName<'_>) -> bool {
    match name {
        JSXElementName::Identifier(name) => name.name.starts_with(|c: char| c.is_ascii_lowercase()),
        JSXElementName::IdentifierReference(name) => {
            name.name.starts_with(|c: char| c.is_ascii_lowercase())
        }
        JSXElementName::ThisExpression(_) => true,
        _ => false,
    }
}

/// The props object of `createElement("div", {...})` or `anything.createElement(...)`.
pub fn intrinsic_element_props<'a, 'b>(
    call: &'b CallExpression<'a>,
) -> Option<&'b ObjectExpression<'a>> {
    let callee = call.callee.without_parentheses();
    let name = match callee {
        Expression::Identifier(identifier) => Some(identifier.name.as_str()),
        _ => identifier_property(callee),
    };
    if name != Some("createElement") {
        return None;
    }
    let Expression::StringLiteral(element) =
        call.arguments.first()?.as_expression()?.without_parentheses()
    else {
        return None;
    };
    if !element.value.as_bytes().first().is_some_and(u8::is_ascii_lowercase) {
        return None;
    }
    match call.arguments.get(1)?.as_expression()?.without_parentheses() {
        Expression::ObjectExpression(props) => Some(props),
        _ => None,
    }
}
