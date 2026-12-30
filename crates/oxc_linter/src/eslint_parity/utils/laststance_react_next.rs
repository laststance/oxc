//! Helpers that the `@laststance/react-next` ESLint parity rules share.
//!
//! Each one rebuilds a function from `lib/utils/` of the original plugin.

use std::borrow::Cow;

use rustc_hash::FxHashSet;

use oxc_ast::{
    AstKind,
    ast::{
        AssignmentTarget, BindingPattern, CallExpression, ChainElement, Expression, FunctionBody,
        ImportDeclaration, ImportDeclarationSpecifier, JSXAttributeItem, JSXAttributeName,
        JSXAttributeValue, JSXElementName, JSXOpeningElement, MemberExpression, ModuleExportName,
        ObjectExpression, ObjectMethodKind, ObjectPattern, ObjectPropertyKind, PropertyKey,
        SimpleAssignmentTarget, Statement, StaticMemberExpression, TSModuleReference,
        VariableDeclarator,
    },
};
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};

use crate::{
    context::LintContext,
    eslint_parity::{
        source_code::is_whitespace,
        utils::{
            estree_nodes::identifier_name,
            js_text::{js_text, jsx_attribute_text},
            scope_manager::{DefinitionKind, ScopeIndex, ScopeKind, VariableIndex},
            variables::{find_variable, is_undeclared, scope_of},
        },
    },
};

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

/// The object literal that a variable starts with, the way `getVariableDefinitionNode` finds it.
///
/// Only the first declaration counts. A destructured name resolves to the whole initializer.
fn object_of_variable<'a>(
    name: &str,
    scope: ScopeIndex,
    ctx: &LintContext<'a>,
) -> Option<&'a ObjectExpression<'a>> {
    let definition = find_variable(name, scope, ctx)?.defs.first()?;
    let AstKind::VariableDeclarator(declarator) = ctx.nodes().kind(definition.node) else {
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
    scope: ScopeIndex,
    seen: &mut FxHashSet<&'a str>,
    ctx: &LintContext<'a>,
) -> bool {
    object.properties.iter().any(|property| match property {
        ObjectPropertyKind::ObjectProperty(property) => is_key_named(&property.key, name),
        ObjectPropertyKind::MethodProperty(property) => is_key_named(&property.key, name),
        ObjectPropertyKind::SpreadProperty(spread) => match spread.argument.without_parentheses() {
            Expression::Identifier(argument) => {
                seen.insert(argument.name.as_str())
                    && object_of_variable(&argument.name, scope, ctx)
                        .is_some_and(|object| has_property(name, object, scope, seen, ctx))
            }
            Expression::ObjectExpression(object) => has_property(name, object, scope, seen, ctx),
            _ => false,
        },
    })
}

/// `getJsxAttribute`: the last attribute that sets `name`, directly or through a spread.
///
/// Spreads count if they spread an object literal or a variable that starts with one.
///
/// @param `scope` - Scope of the element, where spread variables are looked up.
pub fn find_jsx_attribute<'a, 'b>(
    element: &'b JSXOpeningElement<'a>,
    name: &str,
    scope: ScopeIndex,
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
                    object_of_variable(&argument.name, scope, ctx)
                }
                _ => None,
            };
            object.is_some_and(|object| {
                has_property(name, object, scope, &mut FxHashSet::default(), ctx)
            })
        }
    })
}

/// `getStaticJsxAttributeStringValue`: the string that an attribute is written with.
pub fn static_attribute_string<'a>(
    attribute: &JSXAttributeItem<'a>,
    ctx: &LintContext<'a>,
) -> Option<Cow<'a, str>> {
    let JSXAttributeItem::Attribute(attribute) = attribute else { return None };
    match attribute.value.as_ref()? {
        JSXAttributeValue::StringLiteral(literal) => Some(jsx_attribute_text(literal, ctx)),
        JSXAttributeValue::ExpressionContainer(container) => {
            match container.expression.as_expression()?.without_parentheses() {
                Expression::StringLiteral(literal) => Some(js_text(literal.value)),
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

/// Which new values the `prefer-use*` rules want wrapped.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum StableKind {
    /// Objects and arrays, which `useMemo` keeps.
    Value,
    /// Functions, which `useCallback` keeps.
    Function,
}

impl StableKind {
    fn hook(self) -> &'static str {
        match self {
            Self::Value => "useMemo",
            Self::Function => "useCallback",
        }
    }

    fn is_inline(self, value: &Normalized<'_, '_>) -> bool {
        let Normalized::Expression(value) = value else { return false };
        match self {
            Self::Value => {
                matches!(value, Expression::ObjectExpression(_) | Expression::ArrayExpression(_))
            }
            Self::Function => matches!(
                value,
                Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_)
            ),
        }
    }
}

/// A prop that receives a new value on every render.
pub struct UnstableProp<'a> {
    pub component: &'a str,
    pub prop: &'a str,
    /// The variable that holds the value, `None` if it is written in place.
    pub variable: Option<&'a str>,
    pub span: Span,
}

/// An expression the way `normalizeExpression` of the original leaves it.
enum Normalized<'a, 'b> {
    Call(&'b CallExpression<'a>),
    Member(&'b MemberExpression<'a>),
    Expression(&'b Expression<'a>),
    Other,
}

/// Drops parentheses, `as`, `<T>` and `!`, then one optional chain. `satisfies` stays.
fn normalize<'a, 'b>(mut expression: &'b Expression<'a>) -> Normalized<'a, 'b> {
    loop {
        expression = match expression {
            Expression::ParenthesizedExpression(inner) => &inner.expression,
            Expression::TSAsExpression(inner) => &inner.expression,
            Expression::TSTypeAssertion(inner) => &inner.expression,
            Expression::TSNonNullExpression(inner) => &inner.expression,
            _ => break,
        };
    }
    match expression {
        Expression::CallExpression(call) => Normalized::Call(call),
        Expression::ChainExpression(chain) => match &chain.expression {
            ChainElement::CallExpression(call) => Normalized::Call(call),
            element => element.as_member_expression().map_or(Normalized::Other, Normalized::Member),
        },
        expression => expression
            .as_member_expression()
            .map_or(Normalized::Expression(expression), Normalized::Member),
    }
}

/// `object.name` or `object["name"]`.
fn written_property<'a>(member: &MemberExpression<'a>) -> Option<&'a str> {
    match member {
        MemberExpression::ComputedMemberExpression(member) => {
            match member.expression.without_parentheses() {
                Expression::StringLiteral(property) => property.value.as_str(),
                _ => None,
            }
        }
        MemberExpression::StaticMemberExpression(member) => Some(member.property.name.as_str()),
        MemberExpression::PrivateFieldExpression(_) => None,
    }
}

/// `require("react")`, whatever `require` is.
fn is_require_call(call: &CallExpression<'_>) -> bool {
    identifier_name(&call.callee) == Some("require")
        && call.arguments.len() == 1
        && matches!(
            call.arguments[0].as_expression().map(Expression::without_parentheses),
            Some(Expression::StringLiteral(source)) if source.value == "react"
        )
}

/// Whether an expression is the React namespace: `require("react")` or a variable that holds it.
///
/// `no-react-context` and `no-prop-drilling` call it.
///
/// @param is_strict - `no-react-context` also takes `import x = require("react")`, but no name that a
/// pattern takes out of React.
pub fn is_react_namespace<'a>(
    expression: &Expression<'a>,
    is_strict: bool,
    ctx: &LintContext<'a>,
) -> bool {
    is_react_value(expression, is_strict, &mut FxHashSet::default(), ctx)
}

fn is_react_value<'a>(
    expression: &Expression<'a>,
    is_strict: bool,
    visited: &mut FxHashSet<VariableIndex>,
    ctx: &LintContext<'a>,
) -> bool {
    match expression.without_parentheses() {
        Expression::CallExpression(call) => {
            // The file may have a `require` of its own
            is_require_call(call) && is_undeclared("require", scope_of(call.node_id(), ctx), ctx)
        }
        Expression::Identifier(name) => {
            is_react_variable(&name.name, name.node_id(), is_strict, visited, ctx)
        }
        _ => false,
    }
}

/// `isReactNamespaceIdentifier`: any declaration of the variable may bind React to it.
///
/// The originals also accept an undeclared global `React`, but that test can never pass: ESLint
/// knows such a global only as a variable, which then has no declaration.
pub fn is_react_variable<'a>(
    name: &str,
    node: NodeId,
    is_strict: bool,
    visited: &mut FxHashSet<VariableIndex>,
    ctx: &LintContext<'a>,
) -> bool {
    let scopes = ctx.scope_manager();
    let Some(variable) = scopes.variable_by_name(scope_of(node, ctx), name) else { return false };
    visited.insert(variable)
        && scopes.variables[variable].defs.iter().any(|definition| {
            match ctx.nodes().kind(definition.node) {
                AstKind::ImportDefaultSpecifier(_) | AstKind::ImportNamespaceSpecifier(_) => {
                    is_imported_from_react(definition.node, ctx)
                }
                AstKind::TSImportEqualsDeclaration(import) => {
                    is_strict
                        && matches!(&import.module_reference,
                            TSModuleReference::ExternalModuleReference(module)
                                if module.expression.value == "react")
                }
                AstKind::VariableDeclarator(declarator) => {
                    (!is_strict || declarator.id.is_binding_identifier())
                        && declarator
                            .init
                            .as_ref()
                            .is_some_and(|init| is_react_value(init, is_strict, visited, ctx))
                }
                _ => false,
            }
        })
}

/// Whether an import specifier takes something from `react`.
pub fn is_imported_from_react(specifier: NodeId, ctx: &LintContext<'_>) -> bool {
    matches!(ctx.nodes().parent_kind(specifier), AstKind::ImportDeclaration(import)
        if import.source.value == "react")
}

/// The names in a file that stand for React and some of its functions.
struct ReactNames<'a> {
    hook: &'static str,
    namespaces: FxHashSet<&'a str>,
    hooks: FxHashSet<&'a str>,
    create_element: FxHashSet<&'a str>,
    memo: FxHashSet<&'a str>,
}

impl<'a> ReactNames<'a> {
    fn new(hook: &'static str) -> Self {
        Self {
            hook,
            // `React` counts without an import
            namespaces: std::iter::once("React").collect(),
            hooks: FxHashSet::default(),
            create_element: FxHashSet::default(),
            memo: FxHashSet::default(),
        }
    }

    /// Notes that `local` names the export `exported` of React.
    fn add(&mut self, exported: &str, local: &'a str) {
        if exported == "memo" {
            self.memo.insert(local);
        } else if exported == self.hook {
            self.hooks.insert(local);
        } else if exported == "createElement" {
            self.create_element.insert(local);
        }
    }

    fn import(&mut self, import: &ImportDeclaration<'a>) {
        if import.source.value != "react" {
            return;
        }
        for specifier in import.specifiers.iter().flatten() {
            match specifier {
                ImportDeclarationSpecifier::ImportDefaultSpecifier(specifier) => {
                    self.namespaces.insert(specifier.local.name.as_str());
                }
                ImportDeclarationSpecifier::ImportNamespaceSpecifier(specifier) => {
                    self.namespaces.insert(specifier.local.name.as_str());
                }
                ImportDeclarationSpecifier::ImportSpecifier(specifier) => {
                    if !matches!(specifier.imported, ModuleExportName::StringLiteral(_)) {
                        self.add(&specifier.imported.name(), specifier.local.name.as_str());
                    }
                }
            }
        }
    }

    /// `const { useMemo: memoize = fallback } = React`
    fn destructure(&mut self, pattern: &ObjectPattern<'a>) {
        for property in &pattern.properties {
            let PropertyKey::StaticIdentifier(key) = &property.key else { continue };
            let local = match &property.value {
                BindingPattern::BindingIdentifier(local) => Some(local),
                BindingPattern::AssignmentPattern(pattern) => match &pattern.left {
                    BindingPattern::BindingIdentifier(local) => Some(local),
                    _ => None,
                },
                _ => None,
            };
            if let Some(local) = local {
                self.add(&key.name, local.name.as_str());
            }
        }
    }

    /// Follows `const x = React`, `require("react")` and their members.
    fn declarator(&mut self, declarator: &VariableDeclarator<'a>) {
        let Some(init) = &declarator.init else { return };
        let init = normalize(init);
        let local = match &declarator.id {
            BindingPattern::BindingIdentifier(local) => Some(local.name.as_str()),
            _ => None,
        };
        let pattern = match &declarator.id {
            BindingPattern::ObjectPattern(pattern) => Some(pattern),
            _ => None,
        };
        if matches!(init, Normalized::Call(call) if is_require_call(call)) {
            if let Some(local) = local {
                self.namespaces.insert(local);
            } else if let Some(pattern) = pattern {
                self.destructure(pattern);
            }
            return;
        }
        let is_react = |names: &Self, object: &Expression<'a>| {
            identifier_name(object).is_some_and(|name| names.namespaces.contains(name))
        };
        let is_required = |object: &Expression<'a>| matches!(object.without_parentheses(), Expression::CallExpression(call) if is_require_call(call));
        if let Some(local) = local
            && let Normalized::Member(member) = init
            && written_property(member) == Some("default")
            && (is_react(self, member.object()) || is_required(member.object()))
        {
            self.namespaces.insert(local);
            return;
        }
        let init_is_react = matches!(init, Normalized::Expression(init) if is_react(self, init));
        if let Some(pattern) = pattern {
            if init_is_react {
                self.destructure(pattern);
            }
            return;
        }
        let Some(local) = local else { return };
        if init_is_react {
            self.namespaces.insert(local);
        } else if let Normalized::Member(member) = init
            && let Some(property) = written_property(member)
            && (is_react(self, member.object()) || is_required(member.object()))
        {
            self.add(property, local);
        }
    }

    /// Whether a callee is one of `names`, or `React.export` behind at most one optional chain.
    fn is_callee(&self, callee: &Expression<'a>, names: &FxHashSet<&'a str>, export: &str) -> bool {
        let member = match callee.without_parentheses() {
            Expression::Identifier(identifier) => return names.contains(identifier.name.as_str()),
            Expression::ChainExpression(chain) => chain.expression.as_member_expression(),
            callee => callee.as_member_expression(),
        };
        member.is_some_and(|member| {
            identifier_name(member.object()).is_some_and(|name| self.namespaces.contains(name))
                && written_property(member) == Some(export)
        })
    }

    fn is_hook(&self, callee: &Expression<'a>) -> bool {
        self.is_callee(callee, &self.hooks, self.hook)
    }

    fn is_create_element(&self, callee: &Expression<'a>) -> bool {
        self.is_callee(callee, &self.create_element, "createElement")
    }

    fn is_memo_call(&self, value: &Expression<'a>) -> bool {
        matches!(normalize(value), Normalized::Call(call) if self.is_callee(&call.callee, &self.memo, "memo"))
    }

    /// The variable behind `name`, if it is a new value on every render.
    ///
    /// It has to be local, and not come from the hook.
    fn is_unstable_variable(
        &self,
        name: &str,
        scope: ScopeIndex,
        kind: StableKind,
        ctx: &LintContext<'a>,
    ) -> bool {
        let Some(variable) = find_variable(name, scope, ctx) else { return false };
        let initializers = || {
            variable.defs.iter().filter_map(|definition| match ctx.nodes().kind(definition.node) {
                AstKind::VariableDeclarator(declarator) => declarator.init.as_ref(),
                _ => None,
            })
        };
        if initializers().any(
            |init| matches!(normalize(init), Normalized::Call(call) if self.is_hook(&call.callee)),
        ) {
            return false;
        }
        // Module and global variables live as long as the file
        let kind_of_scope = ctx.scope_manager().scopes[variable.scope].kind;
        if matches!(kind_of_scope, ScopeKind::Module | ScopeKind::Global) {
            return false;
        }
        if kind == StableKind::Function
            && variable
                .defs
                .iter()
                .any(|definition| definition.kind == DefinitionKind::FunctionName)
        {
            return true;
        }
        initializers().any(|init| kind.is_inline(&normalize(init)))
    }
}

/// The shared body of the four `prefer-use*` rules, in source order.
///
/// @param `memoized_only` - Check components that the file wraps in `memo`, instead of every
/// component with a capital letter.
pub fn find_unstable_props<'a>(
    kind: StableKind,
    memoized_only: bool,
    ctx: &LintContext<'a>,
) -> Vec<UnstableProp<'a>> {
    let mut names = ReactNames::new(kind.hook());
    // Components wrapped in `memo` so far, a later one is not seen
    let mut memoized: FxHashSet<&str> = FxHashSet::default();
    let mut found = Vec::new();
    let is_checked = |component: &str, memoized: &FxHashSet<&str>| {
        if memoized_only {
            memoized.contains(component)
        } else {
            component.starts_with(|char: char| char.is_ascii_uppercase())
        }
    };
    // Reports a value written in place, or a local variable that holds one
    let check = |names: &ReactNames<'a>,
                 value: &Expression<'a>,
                 scope: ScopeIndex,
                 component: &'a str,
                 prop: &'a str,
                 span: Span,
                 found: &mut Vec<UnstableProp<'a>>| {
        let value = normalize(value);
        let variable = match &value {
            value if kind.is_inline(value) => None,
            Normalized::Expression(Expression::Identifier(identifier))
                if names.is_unstable_variable(&identifier.name, scope, kind, ctx) =>
            {
                Some(identifier.name.as_str())
            }
            _ => return,
        };
        found.push(UnstableProp { component, prop, variable, span });
    };
    for node in ctx.nodes() {
        match node.kind() {
            AstKind::ImportDeclaration(import) => names.import(import),
            AstKind::VariableDeclarator(declarator) => {
                names.declarator(declarator);
                if memoized_only
                    && let Some(name) = declarator.id.get_binding_identifier()
                    && declarator.init.as_ref().is_some_and(|init| names.is_memo_call(init))
                {
                    memoized.insert(name.name.as_str());
                }
            }
            AstKind::AssignmentExpression(assignment) => {
                if memoized_only
                    && let AssignmentTarget::AssignmentTargetIdentifier(target) = &assignment.left
                    && names.is_memo_call(&assignment.right)
                {
                    memoized.insert(target.name.as_str());
                }
            }
            AstKind::JSXOpeningElement(element) => {
                let component = match &element.name {
                    JSXElementName::Identifier(name) => name.name.as_str(),
                    JSXElementName::IdentifierReference(name) => name.name.as_str(),
                    _ => continue,
                };
                if !is_checked(component, &memoized) {
                    continue;
                }
                for attribute in &element.attributes {
                    let JSXAttributeItem::Attribute(attribute) = attribute else { continue };
                    let Some(JSXAttributeValue::ExpressionContainer(container)) = &attribute.value
                    else {
                        continue;
                    };
                    let prop = match &attribute.name {
                        JSXAttributeName::Identifier(name) => name.name.as_str(),
                        JSXAttributeName::NamespacedName(_) => "(unknown)",
                    };
                    if let Some(value) = container.expression.as_expression() {
                        check(
                            &names,
                            value,
                            scope_of(node.id(), ctx),
                            component,
                            prop,
                            container.span,
                            &mut found,
                        );
                    }
                }
            }
            AstKind::CallExpression(call) => {
                if !names.is_create_element(&call.callee) || call.arguments.len() < 2 {
                    continue;
                }
                let Some(component) = call.arguments[0].as_expression().and_then(identifier_name)
                else {
                    continue;
                };
                if !is_checked(component, &memoized) {
                    continue;
                }
                let Some(Expression::ObjectExpression(props)) =
                    call.arguments[1].as_expression().map(Expression::without_parentheses)
                else {
                    continue;
                };
                for property in &props.properties {
                    match property {
                        ObjectPropertyKind::ObjectProperty(property) => {
                            let Some(prop) = written_key(&property.key) else { continue };
                            let span = property.value.without_parentheses().span();
                            check(
                                &names,
                                &property.value,
                                scope_of(node.id(), ctx),
                                component,
                                prop,
                                span,
                                &mut found,
                            );
                        }
                        // A method is a function written in place, `get` and `set` are not
                        ObjectPropertyKind::MethodProperty(property)
                            if kind == StableKind::Function
                                && property.kind == ObjectMethodKind::Method =>
                        {
                            if let Some(prop) = written_key(&property.key) {
                                let span = property.value.span;
                                found.push(UnstableProp { component, prop, variable: None, span });
                            }
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    found
}

/// The name of a key that is not computed and not empty, bare or in quotes.
pub fn written_key<'a>(key: &PropertyKey<'a>) -> Option<&'a str> {
    let name = match key {
        PropertyKey::StaticIdentifier(key) => Some(key.name.as_str()),
        PropertyKey::StaticStringLiteral(key) => key.value.as_str(),
        _ => None,
    };
    name.filter(|name| !name.is_empty())
}

/// Whether a `return` directly in the body, not one inside an `if` or a loop, returns JSX.
///
/// `no-direct-use-effect` and `all-memo` tell components apart with it.
pub fn returns_jsx_directly(body: &FunctionBody<'_>) -> bool {
    body.statements.iter().any(|statement| {
        matches!(statement, Statement::ReturnStatement(statement) if statement.argument.as_ref().is_some_and(is_jsx))
    })
}
