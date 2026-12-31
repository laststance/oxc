//! What `no-shadow` and `no-use-before-define` ask about two variables of one name and about the first
//! value of a variable. Both versions of the rules call it.

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        estree_nodes::{self},
        scope_manager::{
            DefinitionKind, Reference, ScopeIndex, ScopeKind, ScopeManager, Variable, VariableIndex,
        },
    },
};
use oxc_ast::AstKind;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};

/// What a name means outside of the scope that declares it again.
pub struct OuterVariable {
    /// `None` for a global that only the config or `lib.d.ts` declares.
    pub variable: Option<VariableIndex>,
    pub is_value: bool,
    pub is_eslint_global: bool,
}

/// `isValueVariable` of the TypeScript scope manager, for a variable from code.
pub fn is_value_variable(variable: &Variable) -> bool {
    variable.defs.is_empty() || variable.defs.iter().any(|def| def.kind != DefinitionKind::Type)
}

/// `findVariable` from a scope outwards, also for globals that the file never mentions.
pub fn find_outer_variable<'a>(
    scope: ScopeIndex,
    name: &str,
    manager: &ScopeManager<'a>,
    ctx: &LintContext<'a>,
) -> Option<OuterVariable> {
    let variable = manager.variable_by_name(scope, name);
    let is_global =
        variable.is_none_or(|variable| manager.variables[variable].scope == ScopeManager::GLOBAL);
    let is_typescript = ctx.source_type().is_typescript();
    let lib = (is_global && is_typescript).then(|| ScopeManager::lib_global(name)).flatten();
    let is_configured = is_global && manager.configured_global(name, ctx).is_some();
    if variable.is_none() && lib.is_none() && !is_configured {
        return None;
    }
    // A variable from `lib.d.ts` keeps what that says, whatever the code adds to it
    let is_value = match lib {
        Some((is_value, _)) => is_value,
        None => variable.is_none_or(|variable| is_value_variable(&manager.variables[variable])),
    };
    Some(OuterVariable { variable, is_value, is_eslint_global: lib.is_some() || is_configured })
}

/// Whether the function of a parameter is only a type.
pub fn is_signature(function: NodeId, ctx: &LintContext) -> bool {
    match ctx.nodes().kind(function) {
        AstKind::TSCallSignatureDeclaration(_)
        | AstKind::TSFunctionType(_)
        | AstKind::TSMethodSignature(_)
        | AstKind::TSConstructSignatureDeclaration(_)
        | AstKind::TSConstructorType(_) => true,
        AstKind::Function(function) => function.body.is_none(),
        _ => false,
    }
}

/// Whether the inner name is the own name of a function or class expression that gives the outer
/// variable its value, as in `const a = function a() {}`.
///
/// `no-shadow` calls it, in both versions.
pub fn is_on_initializer(variable: &Variable, outer: &Variable, ctx: &LintContext) -> bool {
    let Some(inner) = variable.defs.first() else { return false };
    let is_own_name = match ctx.nodes().kind(inner.node) {
        AstKind::Function(function) => {
            inner.kind == DefinitionKind::FunctionName && function.is_expression()
        }
        AstKind::Class(class) => inner.kind == DefinitionKind::ClassName && class.is_expression(),
        _ => false,
    };
    if !is_own_name {
        return false;
    }
    let Some(identifier) = outer.identifiers.first() else { return false };
    let Some(initializer) = first_value_of(identifier.node, ctx) else { return false };
    // The function or class stands there alone, or as one of the operands of `||` and `?:`
    let mut current = inner.node;
    loop {
        let span = ctx.nodes().get_node(current).span();
        if span == initializer {
            return true;
        }
        let parent = estree_nodes::parent(current, ctx);
        match parent.kind() {
            AstKind::LogicalExpression(_) => current = parent.id(),
            AstKind::ConditionalExpression(it) if it.test.without_parentheses().span() != span => {
                current = parent.id();
            }
            _ => return false,
        }
    }
}

/// `init` of the declarator, or the default value, around a binding identifier.
fn first_value_of(identifier: NodeId, ctx: &LintContext) -> Option<Span> {
    let name = ctx.nodes().get_node(identifier).span();
    let value = match ctx.nodes().parent_kind(identifier) {
        AstKind::VariableDeclarator(declarator) if declarator.id.span() == name => {
            declarator.init.as_ref()
        }
        AstKind::FormalParameter(parameter) => parameter.initializer.as_deref(),
        AstKind::AssignmentPattern(pattern) if pattern.left.span() == name => Some(&pattern.right),
        _ => None,
    };
    value.map(|value| value.without_parentheses().span())
}

/// Whether the inner variable belongs to a callback that runs while the outer variable gets its
/// first value, as in `const a = find((a) => a)`.
///
/// `no-shadow` calls it for `ignoreOnInitialization`, in both versions.
///
/// @param `counts_new` - Whether a callback of `new` counts too, which only the core rule does.
pub fn is_init_pattern_node(
    variable: &Variable,
    outer: &Variable,
    counts_new: bool,
    manager: &ScopeManager,
    ctx: &LintContext,
) -> bool {
    if outer.defs.is_empty() {
        return false;
    }
    let scope = &manager.scopes[manager.scopes[variable.scope].variable_scope];
    let is_callback = match ctx.nodes().kind(scope.block) {
        AstKind::ArrowFunctionExpression(_) => true,
        AstKind::Function(function) => function.is_expression(),
        _ => false,
    };
    // A function expression with a name has one more scope around it
    let mut upper = scope.upper;
    if let Some(index) = upper
        && manager.scopes[index].kind == ScopeKind::FunctionExpressionName
    {
        upper = manager.scopes[index].upper;
    }
    if !is_callback || upper != Some(outer.scope) {
        return false;
    }
    let call = ctx.nodes().ancestors(scope.block).find_map(|node| match node.kind() {
        AstKind::CallExpression(call) => Some(call.span),
        AstKind::NewExpression(new) if counts_new => Some(new.span),
        _ => None,
    });
    let Some(call) = call else { return false };
    let holds = |span: Span| (span.start..=span.end).contains(&call.end);
    let Some(name) = outer.identifiers.first() else { return false };
    for node in ctx.nodes().ancestors(name.node) {
        match node.kind() {
            AstKind::VariableDeclarator(declarator) => {
                if declarator.init.as_ref().is_some_and(|init| holds(init.span())) {
                    return true;
                }
                let declaration = ctx.nodes().parent_id(node.id());
                return match ctx.nodes().parent_kind(declaration) {
                    AstKind::ForInStatement(it) => holds(it.right.span()),
                    AstKind::ForOfStatement(it) => holds(it.right.span()),
                    _ => false,
                };
            }
            AstKind::FormalParameter(parameter) => {
                if parameter.initializer.as_ref().is_some_and(|init| holds(init.span())) {
                    return true;
                }
            }
            AstKind::AssignmentPattern(pattern) => {
                if holds(pattern.right.span()) {
                    return true;
                }
            }
            kind if ends_search(kind) => return false,
            _ => {}
        }
    }
    false
}

/// Whether a read stands in what gives the variable its first value, so it comes too early.
///
/// `no-use-before-define` calls it, in both versions.
pub fn is_in_initializer(variable: &Variable, reference: &Reference, ctx: &LintContext) -> bool {
    variable.scope == reference.from
        && is_in_first_value(variable, reference.identifier.span.end, ctx)
}

/// Whether a position lies in what gives the variable its first value: its initializer, its default
/// value, or the right side of `for (const a of b)`.
pub fn is_in_first_value(variable: &Variable, end: u32, ctx: &LintContext) -> bool {
    let Some(first) = variable.identifiers.first() else { return false };
    let holds = |span: Span| span.start <= end && end <= span.end;
    for node in ctx.nodes().ancestors(first.node) {
        match node.kind() {
            AstKind::VariableDeclarator(declarator) => {
                if declarator.init.as_ref().is_some_and(|init| holds(init.span())) {
                    return true;
                }
                let declaration = ctx.nodes().parent_id(node.id());
                return match ctx.nodes().parent_kind(declaration) {
                    AstKind::ForInStatement(it) => holds(it.right.span()),
                    AstKind::ForOfStatement(it) => holds(it.right.span()),
                    _ => false,
                };
            }
            AstKind::FormalParameter(parameter) => {
                if parameter.initializer.as_ref().is_some_and(|init| holds(init.span())) {
                    return true;
                }
            }
            AstKind::AssignmentPattern(pattern) => {
                if holds(pattern.right.span()) {
                    return true;
                }
            }
            kind if ends_search(kind) => return false,
            _ => {}
        }
    }
    false
}

/// The node types in the `SENTINEL_TYPE` pattern of the originals.
fn ends_search(kind: AstKind) -> bool {
    match kind {
        // ESTree names a function without a body otherwise
        AstKind::Function(function) => function.body.is_some() && !function.declare,
        AstKind::Class(_)
        | AstKind::ArrowFunctionExpression(_)
        | AstKind::CatchClause(_)
        | AstKind::ImportDeclaration(_)
        | AstKind::ExportDeclaration(_)
        | AstKind::ExportNamedDeclaration(_)
        | AstKind::ExportFromDeclaration(_) => true,
        _ => false,
    }
}
