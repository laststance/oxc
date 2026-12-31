//! What a name stands for and who writes to it, for rules that ask ESLint's scopes.
//!
//! These are the steps that most originals write out around `sourceCode.getScope(node)`. The scopes
//! themselves are in `scope_manager`.

use oxc_ast::{AstKind, ast::*};
use oxc_semantic::NodeId;

use super::{
    estree_nodes::{default_value, is_expression, parent},
    scope_manager::{Definition, DefinitionKind, Reference, ScopeIndex, Variable, VariableIndex},
};
use crate::context::LintContext;

/// `sourceCode.getScope(node)`.
pub fn scope_of(node: NodeId, ctx: &LintContext<'_>) -> ScopeIndex {
    ctx.scope_manager().scope_of(node, ctx)
}

/// `scope.variables.find((variable) => variable.name === name)`, from a scope outwards.
pub fn find_variable<'c, 'a>(
    name: &str,
    scope: ScopeIndex,
    ctx: &'c LintContext<'a>,
) -> Option<&'c Variable<'a>> {
    let scopes = ctx.scope_manager();
    scopes.variable_by_name(scope, name).map(|index| &scopes.variables[index])
}

/// The variable that an identifier means.
pub fn variable_of<'c, 'a>(
    identifier: &IdentifierReference<'_>,
    ctx: &'c LintContext<'a>,
) -> Option<&'c Variable<'a>> {
    find_variable(&identifier.name, scope_of(identifier.node_id.get(), ctx), ctx)
}

/// The variable that an identifier means, if the code declares it exactly once.
pub fn single_variable<'c, 'a>(
    identifier: &IdentifierReference<'_>,
    ctx: &'c LintContext<'a>,
) -> Option<&'c Variable<'a>> {
    variable_of(identifier, ctx).filter(|variable| variable.defs.len() == 1)
}

/// The variable that an identifier means, if the code declares it. The index tells two variables
/// apart.
pub fn declared_variable(
    identifier: &IdentifierReference<'_>,
    ctx: &LintContext<'_>,
) -> Option<VariableIndex> {
    let scopes = ctx.scope_manager();
    let scope = scope_of(identifier.node_id.get(), ctx);
    scopes
        .variable_by_name(scope, &identifier.name)
        .filter(|index| !scopes.variables[*index].defs.is_empty())
}

/// Whether no code declares a name that is looked up from this scope.
pub fn is_undeclared(name: &str, scope: ScopeIndex, ctx: &LintContext<'_>) -> bool {
    find_variable(name, scope, ctx).is_none_or(|variable| variable.defs.is_empty())
}

/// Whether a name means something that the code never declares and the config knows, such as a
/// built-in.
///
/// Rules ask it where the original asks `variable && variable.identifiers.length === 0`. The scope
/// manager holds a configured global only if the file mentions it, so a missing one counts too.
pub fn is_known_global<'a>(name: &str, scope: ScopeIndex, ctx: &LintContext<'a>) -> bool {
    find_variable(name, scope, ctx).map_or_else(
        || ctx.scope_manager().has_undeclared_global(name, ctx),
        |variable| variable.identifiers.is_empty(),
    )
}

/// Whether the expression is the global `name`, not a local of the same name.
pub fn is_unshadowed_global(
    expression: &Expression<'_>,
    name: &str,
    ctx: &LintContext<'_>,
) -> bool {
    matches!(expression.without_parentheses(), Expression::Identifier(identifier)
        if identifier.name == name && declared_variable(identifier, ctx).is_none())
}

/// `variable.references`: every place that reads or writes the variable.
pub fn references<'c, 'a>(
    variable: &'c Variable<'a>,
    ctx: &'c LintContext<'a>,
) -> impl Iterator<Item = &'c Reference<'a>> {
    variable.references.iter().map(|index| &ctx.scope_manager().references[*index])
}

/// The references that write to a variable. The first value of a declaration is one.
pub fn writes<'c, 'a>(
    variable: &'c Variable<'a>,
    ctx: &'c LintContext<'a>,
) -> impl Iterator<Item = &'c Reference<'a>> {
    references(variable, ctx).filter(|reference| reference.is_write)
}

/// What a write gives the variable, `reference.writeExpr`. `x++` has none.
pub fn written_expression<'a>(
    write: &Reference<'a>,
    ctx: &LintContext<'a>,
) -> Option<&'a Expression<'a>> {
    let value = write.write_expr?;
    let expression = match parent(value, ctx).kind() {
        AstKind::VariableDeclarator(it) => it.init.as_ref()?,
        AstKind::AssignmentExpression(it) => &it.right,
        AstKind::ForOfStatement(it) => &it.right,
        AstKind::ForInStatement(it) => &it.right,
        other => default_value(other)?,
    };
    is_expression(expression, value).then(|| expression.without_parentheses())
}

/// The declarator of a variable that has only this one definition.
pub fn declarator_of<'a>(
    variable: &Variable<'a>,
    ctx: &LintContext<'a>,
) -> Option<&'a VariableDeclarator<'a>> {
    match variable.defs[..] {
        [Definition { kind: DefinitionKind::Variable, node, .. }] => match ctx.nodes().kind(node) {
            AstKind::VariableDeclarator(declarator) => Some(declarator),
            _ => None,
        },
        _ => None,
    }
}

/// The declarator and first value of a variable with one declaration and at most one write.
pub fn initializer_of<'a>(
    variable: &Variable<'a>,
    ctx: &LintContext<'a>,
) -> Option<(&'a VariableDeclarator<'a>, &'a Expression<'a>)> {
    let declarator = declarator_of(variable, ctx)?;
    if writes(variable, ctx).count() > 1 {
        return None;
    }
    Some((declarator, declarator.init.as_ref()?.without_parentheses()))
}

/// The function that declares the variable as a parameter, `def.node` in `eslint-scope`.
pub fn parameter_function(variable: &Variable<'_>) -> Option<NodeId> {
    variable
        .defs
        .first()
        .filter(|definition| definition.kind == DefinitionKind::Parameter)
        .map(|definition| definition.node)
}

/// The function that declares the variable as a parameter, and where in its list, if the parameter
/// is a plain name. ESTree counts `this` too.
///
/// @param with_default - Whether `name = value` counts as a plain name.
pub fn parameter_position(
    variable: &Variable<'_>,
    with_default: bool,
    ctx: &LintContext<'_>,
) -> Option<(NodeId, usize)> {
    let function = parameter_function(variable)?;
    let name = variable.defs[0].name;
    let (parameters, has_this) = match ctx.nodes().kind(function) {
        AstKind::Function(it) => (&it.params, it.this_param.is_some()),
        AstKind::ArrowFunctionExpression(it) => (&it.params, false),
        _ => return None,
    };
    let index = parameters.items.iter().position(|parameter| {
        !parameter.has_modifier()
            && (with_default || parameter.initializer.is_none())
            && matches!(&parameter.pattern, BindingPattern::BindingIdentifier(it)
                if it.span.start == name.start)
    })?;
    Some((function, index + usize::from(has_this)))
}
