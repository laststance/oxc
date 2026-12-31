//! Variables, functions and modules behind a name, as the originals of the `browser_security`
//! rules read them from ESLint's scopes.

use std::borrow::Cow;

use smallvec::SmallVec;

use oxc_ast::{AstKind, ast::*};
use oxc_semantic::NodeId;
use oxc_syntax::number::ToJsString;

use super::{
    browser_security::{Member, MemberKey, identifier, key_name},
    js_text::js_text,
    scope_manager::{Definition, DefinitionKind, ScopeIndex},
};
use crate::{
    context::LintContext,
    eslint_parity::utils::variables::{
        declarator_of, find_variable, initializer_of, is_undeclared, scope_of, variable_of, writes,
    },
};

/// `resolveInitializer` of the plugin: what a variable with one declaration and at most one write
/// was declared with.
///
/// Rules call it to follow one `const name = …` step. A destructured name gets the initializer
/// of the whole declarator, as in the original.
pub fn resolve_initializer<'a>(
    identifier: &IdentifierReference<'_>,
    ctx: &LintContext<'a>,
) -> Option<&'a Expression<'a>> {
    initializer_of(variable_of(identifier, ctx)?, ctx).map(|(_, init)| init)
}

/// A function that can be called, as `FunctionExpression` or an arrow.
#[derive(Clone, Copy)]
pub enum FunctionNode<'a> {
    Function(&'a Function<'a>),
    Arrow(&'a ArrowFunctionExpression<'a>),
}

impl<'a> FunctionNode<'a> {
    pub fn node_id(self) -> NodeId {
        match self {
            Self::Function(function) => function.node_id(),
            Self::Arrow(arrow) => arrow.node_id(),
        }
    }

    /// The value of a function that is nothing but a `return`, without parentheses.
    pub fn returned(self) -> Option<&'a Expression<'a>> {
        let body = match self {
            Self::Function(function) => function.body.as_deref()?,
            Self::Arrow(arrow) => {
                if let Some(expression) = arrow.get_expression() {
                    return Some(expression.without_parentheses());
                }
                arrow.get_function_body()?
            }
        };
        // ESTree counts `"use strict"` as a statement
        if !body.directives.is_empty() {
            return None;
        }
        let [Statement::ReturnStatement(statement)] = body.statements.as_slice() else {
            return None;
        };
        statement.argument.as_ref().map(Expression::without_parentheses)
    }
}

/// The function that a name declares, if it has no other definition.
pub fn single_function<'a>(
    identifier: &IdentifierReference<'_>,
    ctx: &LintContext<'a>,
) -> Option<&'a Function<'a>> {
    match variable_of(identifier, ctx)?.defs[..] {
        [Definition { kind: DefinitionKind::FunctionName, node, .. }] => {
            match ctx.nodes().kind(node) {
                AstKind::Function(function) => Some(function),
                _ => None,
            }
        }
        _ => None,
    }
}

/// The function a name stands for: a function declaration, or a variable holding a function.
pub fn resolve_function_node<'a>(
    identifier: &IdentifierReference<'_>,
    ctx: &LintContext<'a>,
) -> Option<FunctionNode<'a>> {
    if let Some(function) = single_function(identifier, ctx) {
        return (function.r#type == FunctionType::FunctionDeclaration)
            .then_some(FunctionNode::Function(function));
    }
    match resolve_initializer(identifier, ctx)? {
        Expression::FunctionExpression(function) => Some(FunctionNode::Function(function)),
        Expression::ArrowFunctionExpression(arrow) => Some(FunctionNode::Arrow(arrow)),
        _ => None,
    }
}

/// `resolveStringKey` of the plugin: a string, what a variable holds, or the variable's name.
pub fn resolve_string_key<'a>(
    expression: &'a Expression<'a>,
    ctx: &LintContext<'a>,
) -> Option<Cow<'a, str>> {
    match expression.without_parentheses() {
        Expression::StringLiteral(literal) => Some(js_text(literal.value)),
        Expression::Identifier(identifier) => match resolve_initializer(identifier, ctx) {
            Some(Expression::StringLiteral(literal)) => Some(js_text(literal.value)),
            _ => Some(Cow::Borrowed(identifier.name.as_str())),
        },
        _ => None,
    }
}

// #region `ast/module-binding.js` of the devkit

/// Where a value comes from: a module, and the names taken from it on the way.
pub struct ModuleBinding<'a> {
    /// The specifier without a `node:` prefix.
    pub module: Cow<'a, str>,
    /// The members read from the module, outermost first.
    pub path: Vec<Cow<'a, str>>,
}

impl<'a> ModuleBinding<'a> {
    fn new(specifier: Cow<'a, str>) -> Self {
        let module = match specifier.strip_prefix("node:") {
            Some(bare) => Cow::Owned(bare.to_string()),
            None => specifier,
        };
        Self { module, path: vec![] }
    }
}

/// `resolveModuleBinding(node, sourceCode.getScope(node))` of the devkit.
///
/// Follows imports, `require`, member accesses and variables that are written once.
pub fn module_binding<'a>(
    expression: &'a Expression<'a>,
    ctx: &LintContext<'a>,
) -> Option<ModuleBinding<'a>> {
    module_binding_from(expression, scope_of(expression.node_id(), ctx), ctx)
}

/// `resolveModuleBinding(node, scope)`.
///
/// @param scope - Every name in the chain is looked up from here.
pub fn module_binding_from<'a>(
    expression: &'a Expression<'a>,
    scope: ScopeIndex,
    ctx: &LintContext<'a>,
) -> Option<ModuleBinding<'a>> {
    follow_module(expression, scope, ctx, &mut SmallVec::new())
}

/// `isModuleBinding`: whether the value is exactly `path` taken from `module`.
pub fn is_module_binding<'a>(
    expression: &'a Expression<'a>,
    scope: ScopeIndex,
    ctx: &LintContext<'a>,
    module: &str,
    path: &[&str],
) -> bool {
    module_binding_from(expression, scope, ctx)
        .is_some_and(|binding| binding.module == module && binding.path == path)
}

fn follow_module<'a>(
    expression: &'a Expression<'a>,
    scope: ScopeIndex,
    ctx: &LintContext<'a>,
    seen: &mut SmallVec<NodeId, 8>,
) -> Option<ModuleBinding<'a>> {
    let expression = expression.without_parentheses();
    if seen.contains(&expression.node_id()) {
        return None;
    }
    seen.push(expression.node_id());
    if let Expression::CallExpression(call) = expression
        && let Some(binding) = required_module(call)
    {
        // The file may have a `require` of its own
        return is_undeclared("require", scope, ctx).then_some(binding);
    }
    if let Some(member) = Member::of(expression) {
        let property = member.property_name()?;
        let mut base = follow_module(member.object, scope, ctx, seen)?;
        base.path.push(property);
        return Some(base);
    }
    follow_name(&identifier(expression)?.name, scope, ctx, seen)
}

/// [`module_binding_from`] for a name that stands in a type, not in an expression.
pub fn module_binding_of_name<'a>(
    name: &str,
    scope: ScopeIndex,
    ctx: &LintContext<'a>,
) -> Option<ModuleBinding<'a>> {
    follow_name(name, scope, ctx, &mut SmallVec::new())
}

/// What `require("x")` gives, if `require` is the one of Node.js.
pub fn required_module<'a>(call: &'a CallExpression<'a>) -> Option<ModuleBinding<'a>> {
    if identifier(&call.callee).is_none_or(|callee| callee.name != "require") {
        return None;
    }
    let specifier = call.arguments.first()?.as_expression()?.without_parentheses();
    let Expression::StringLiteral(specifier) = specifier else { return None };
    Some(ModuleBinding::new(js_text(specifier.value)))
}

fn follow_name<'a>(
    name: &str,
    scope: ScopeIndex,
    ctx: &LintContext<'a>,
    seen: &mut SmallVec<NodeId, 8>,
) -> Option<ModuleBinding<'a>> {
    let variable = find_variable(name, scope, ctx)?;
    if variable.defs.first()?.kind == DefinitionKind::ImportBinding {
        return imported_module(variable.defs[0].node, ctx);
    }
    let declarator = declarator_of(variable, ctx)?;
    if writes(variable, ctx).any(|write| !write.is_init) {
        return None;
    }
    let mut base = follow_module(declarator.init.as_ref()?, scope, ctx, seen)?;
    base.path.extend(destructured_path(&declarator.id, name)?);
    Some(base)
}

/// What an `import` binds, from its specifier or `import x = require(…)`.
fn imported_module<'a>(node: NodeId, ctx: &LintContext<'a>) -> Option<ModuleBinding<'a>> {
    let kind = ctx.nodes().kind(node);
    if let AstKind::TSImportEqualsDeclaration(declaration) = kind {
        return match &declaration.module_reference {
            TSModuleReference::ExternalModuleReference(reference) => {
                Some(ModuleBinding::new(js_text(reference.expression.value)))
            }
            _ => None,
        };
    }
    let AstKind::ImportDeclaration(declaration) = ctx.nodes().parent_kind(node) else {
        return None;
    };
    let mut binding = ModuleBinding::new(js_text(declaration.source.value));
    if let AstKind::ImportSpecifier(specifier) = kind {
        binding.path.push(match &specifier.imported {
            ModuleExportName::IdentifierName(name) => Cow::Borrowed(name.name.as_str()),
            ModuleExportName::IdentifierReference(name) => Cow::Borrowed(name.name.as_str()),
            ModuleExportName::StringLiteral(name) => js_text(name.value),
        });
    }
    Some(binding)
}

/// The keys that a destructuring pattern reads before it binds `name`.
fn destructured_path<'a>(pattern: &'a BindingPattern<'a>, name: &str) -> Option<Vec<Cow<'a, str>>> {
    match pattern {
        BindingPattern::BindingIdentifier(identifier) => (identifier.name == name).then(Vec::new),
        BindingPattern::AssignmentPattern(assignment) => destructured_path(&assignment.left, name),
        BindingPattern::ArrayPattern(_) => None,
        BindingPattern::ObjectPattern(object) => {
            for property in &object.properties {
                if let Some(mut inner) = destructured_path(&property.value, name) {
                    inner.insert(0, key_name(&property.key)?);
                    return Some(inner);
                }
            }
            // A rest element keeps the path of the object it takes the rest of
            destructured_path(&object.rest.as_ref()?.argument, name)
        }
    }
}

// #endregion

// #region Constant tables, which the header rules and `no-clickjacking` read

/// `array.elements[String(index.value)]` for a literal index of an array literal.
pub fn element_at<'a>(
    array: &'a ArrayExpression<'a>,
    index: &Expression<'a>,
) -> Option<&'a Expression<'a>> {
    let key = match index {
        Expression::NumericLiteral(number) => number.value.to_js_string(),
        Expression::StringLiteral(text) => js_text(text.value).into_owned(),
        // `values[0n]` reads the first element
        Expression::BigIntLiteral(number) => number.value.as_str().to_string(),
        _ => return None,
    };
    let position: usize = key.parse().ok()?;
    if position.to_string() != key {
        return None;
    }
    array.elements.get(position)?.as_expression().map(Expression::without_parentheses)
}

/// The array literal that the expression stands for, through variables and other tables.
///
/// @param `seen` - Nodes already followed, which stops cycles.
pub fn fold_to_array<'a>(
    expression: &'a Expression<'a>,
    seen: &mut SmallVec<NodeId, 8>,
    ctx: &LintContext<'a>,
) -> Option<&'a ArrayExpression<'a>> {
    let expression = expression.without_parentheses();
    if seen.contains(&expression.node_id()) {
        return None;
    }
    seen.push(expression.node_id());
    match expression {
        Expression::ArrayExpression(array) => Some(array),
        Expression::Identifier(name) => fold_to_array(resolve_initializer(name, ctx)?, seen, ctx),
        _ => fold_to_array(table_element(expression, seen, ctx)?, seen, ctx),
    }
}

/// The element that `table[0]` reads.
pub fn table_element<'a>(
    expression: &'a Expression<'a>,
    seen: &mut SmallVec<NodeId, 8>,
    ctx: &LintContext<'a>,
) -> Option<&'a Expression<'a>> {
    let member = Member::of(expression)?;
    let MemberKey::Computed(index) = member.key else { return None };
    element_at(fold_to_array(member.object, seen, ctx)?, index)
}

// #endregion

// #region `ast/static-expression.js` of the devkit

/// `isStaticExpression` of the devkit: whether no runtime data can reach the value.
///
/// @param `scope` - Where names are looked up, the scope of the node in the original.
pub fn is_static_expression<'a>(
    expression: &'a Expression<'a>,
    scope: ScopeIndex,
    ctx: &LintContext<'a>,
) -> bool {
    evaluate_static(expression, scope, &mut SmallVec::new(), ctx)
}

fn evaluate_static<'a>(
    expression: &'a Expression<'a>,
    scope: ScopeIndex,
    seen: &mut SmallVec<NodeId, 8>,
    ctx: &LintContext<'a>,
) -> bool {
    let expression = expression.without_parentheses();
    let node_id = expression.node_id();
    if seen.contains(&node_id) {
        return false;
    }
    seen.push(node_id);
    let result = match expression {
        Expression::BooleanLiteral(_)
        | Expression::NullLiteral(_)
        | Expression::NumericLiteral(_)
        | Expression::BigIntLiteral(_)
        | Expression::RegExpLiteral(_)
        | Expression::StringLiteral(_) => true,
        Expression::TemplateLiteral(template) => template
            .expressions
            .iter()
            .all(|expression| evaluate_static(expression, scope, seen, ctx)),
        Expression::BinaryExpression(binary) => {
            !matches!(binary.operator, BinaryOperator::In | BinaryOperator::Instanceof)
                && evaluate_static(&binary.left, scope, seen, ctx)
                && evaluate_static(&binary.right, scope, seen, ctx)
        }
        Expression::UnaryExpression(unary) => evaluate_static(&unary.argument, scope, seen, ctx),
        Expression::ConditionalExpression(conditional) => {
            evaluate_static(&conditional.consequent, scope, seen, ctx)
                && evaluate_static(&conditional.alternate, scope, seen, ctx)
        }
        Expression::TSAsExpression(wrapper) => {
            evaluate_static(&wrapper.expression, scope, seen, ctx)
        }
        Expression::TSSatisfiesExpression(wrapper) => {
            evaluate_static(&wrapper.expression, scope, seen, ctx)
        }
        Expression::TSNonNullExpression(wrapper) => {
            evaluate_static(&wrapper.expression, scope, seen, ctx)
        }
        Expression::Identifier(identifier) => {
            is_static_name(identifier.name.as_str(), scope, seen, ctx)
        }
        Expression::StaticMemberExpression(_)
        | Expression::ComputedMemberExpression(_)
        | Expression::PrivateFieldExpression(_) => Member::of(expression).is_some_and(|member| {
            if matches!(member.object, Expression::ImportMeta(_)) {
                return member.is_named_one_of(&["url", "dirname", "filename"]);
            }
            is_path_member(expression, scope, &["sep", "delimiter"], ctx)
        }),
        Expression::CallExpression(call) => {
            let is_require_resolve = Member::of(&call.callee).is_some_and(|callee| {
                identifier(callee.object).is_some_and(|object| object.name == "require")
                    && callee.is_named_one_of(&["resolve"])
            }) && is_undeclared("require", scope, ctx);
            (is_require_resolve
                || is_path_member(
                    &call.callee,
                    scope,
                    &[
                        "basename",
                        "dirname",
                        "extname",
                        "join",
                        "normalize",
                        "relative",
                        "resolve",
                        "format",
                        "toNamespacedPath",
                    ],
                    ctx,
                ))
                && call.arguments.iter().all(|argument| {
                    argument
                        .as_expression()
                        .is_some_and(|argument| evaluate_static(argument, scope, seen, ctx))
                })
        }
        _ => false,
    };
    seen.pop();
    result
}

/// A name is static if it is `__dirname`, or written once with a static value.
fn is_static_name(
    name: &str,
    scope: ScopeIndex,
    seen: &mut SmallVec<NodeId, 8>,
    ctx: &LintContext<'_>,
) -> bool {
    if matches!(name, "__dirname" | "__filename") && is_undeclared(name, scope, ctx) {
        return true;
    }
    let Some(variable) = find_variable(name, scope, ctx) else { return false };
    writes(variable, ctx).count() == 1
        && variable
            .defs
            .first()
            .filter(|definition| definition.kind == DefinitionKind::Variable)
            .and_then(|definition| match ctx.nodes().kind(definition.node) {
                AstKind::VariableDeclarator(declarator) => declarator.init.as_ref(),
                _ => None,
            })
            .is_some_and(|init| evaluate_static(init, variable.scope, seen, ctx))
}

fn is_path_member<'a>(
    expression: &'a Expression<'a>,
    scope: ScopeIndex,
    members: &[&str],
    ctx: &LintContext<'a>,
) -> bool {
    let Some(binding) = module_binding_from(expression, scope, ctx) else { return false };
    if !matches!(binding.module.as_ref(), "path" | "path/posix" | "path/win32") {
        return false;
    }
    let mut path = binding.path.as_slice();
    if path.first().is_some_and(|first| matches!(first.as_ref(), "posix" | "win32")) {
        path = &path[1..];
    }
    matches!(path, [member] if members.contains(&member.as_ref()))
}

// #endregion
