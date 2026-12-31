//! The core `no-loop-func`, which both versions of the rule call.

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        estree_nodes::{self},
        scope_manager::{DefinitionKind, ReferenceIndex, ScopeManager},
    },
};
use oxc_ast::{AstKind, ast::VariableDeclarationKind};
use oxc_diagnostics::OxcDiagnostic;
use oxc_semantic::NodeId;
use oxc_span::GetSpan;
use rustc_hash::FxHashSet;

/// What a `no-loop-func` rule does beyond finding unsafe references.
#[derive(Debug, Clone, Copy)]
pub struct LoopFunctionOptions {
    /// The TypeScript rule lets a reference from a type pass.
    pub allows_type_references: bool,
    /// The core rule names each variable once.
    pub names_once: bool,
}

/// `no-loop-func`: reports functions in loops that read a variable which the loop may change.
///
/// Both versions of the rule call it once per file.
pub fn check_loop_functions(options: LoopFunctionOptions, ctx: &LintContext) {
    let mut skipped = FxHashSet::default();
    // Source order, so an immediately invoked function is skipped before its inner ones
    for node in ctx.nodes() {
        match node.kind() {
            AstKind::Function(function) if function.body.is_some() => {}
            AstKind::ArrowFunctionExpression(_) => {}
            _ => continue,
        }
        check_loop_function(node, options, &mut skipped, ctx);
    }
}

/// Closest loop around a node, within its function.
fn containing_loop<'c, 'a>(
    node: NodeId,
    skipped: &FxHashSet<NodeId>,
    ctx: &'c LintContext<'a>,
) -> Option<&'c AstNode<'a>> {
    let mut current = ctx.nodes().get_node(node);
    while !matches!(current.kind(), AstKind::Program(_)) {
        let parent = ctx.nodes().parent_node(current.id());
        let span = current.span();
        match parent.kind() {
            AstKind::WhileStatement(_) | AstKind::DoWhileStatement(_) => return Some(parent),
            AstKind::ForStatement(it) => {
                if it.init.as_ref().is_none_or(|init| init.span() != span) {
                    return Some(parent);
                }
            }
            AstKind::ForInStatement(it) => {
                if it.right.span() != span {
                    return Some(parent);
                }
            }
            AstKind::ForOfStatement(it) => {
                if it.right.span() != span {
                    return Some(parent);
                }
            }
            AstKind::ArrowFunctionExpression(_) if !skipped.contains(&parent.id()) => {
                return None;
            }
            AstKind::Function(function)
                if function.body.is_some() && !skipped.contains(&parent.id()) =>
            {
                return None;
            }
            _ => {}
        }
        current = parent;
    }
    None
}

fn check_loop_function<'a>(
    node: &AstNode<'a>,
    options: LoopFunctionOptions,
    skipped: &mut FxHashSet<NodeId>,
    ctx: &LintContext<'a>,
) {
    let Some(loop_node) = containing_loop(node.id(), skipped, ctx) else { return };
    let manager = ctx.scope_manager();
    let through = &manager.scopes[manager.scope_of(node.id(), ctx)].through;
    let (is_plain, id) = match node.kind() {
        AstKind::Function(function) => (
            !function.r#async && !function.generator,
            function.is_expression().then_some(function.id.as_ref()).flatten(),
        ),
        AstKind::ArrowFunctionExpression(arrow) => (!arrow.r#async, None),
        _ => return,
    };
    let is_iife = matches!(estree_nodes::parent(node.id(), ctx).kind(), AstKind::CallExpression(call)
        if call.callee.without_parentheses().span() == node.span());
    if is_plain && is_iife {
        let calls_itself = id.is_some_and(|id| {
            through
                .iter()
                .any(|reference| manager.references[*reference].identifier.name == id.name)
        });
        if !calls_itself {
            skipped.insert(node.id());
            return;
        }
    }
    let mut names: Vec<&str> = through
        .iter()
        .copied()
        .filter(|reference| {
            manager.references[*reference].resolved.is_some()
                && !is_safe(loop_node, *reference, options, skipped, manager, ctx)
        })
        .map(|reference| manager.references[reference].identifier.name)
        .collect();
    if options.names_once {
        let mut seen = FxHashSet::default();
        names.retain(|name| seen.insert(*name));
    }
    if names.is_empty() {
        return;
    }
    ctx.diagnostic(
        OxcDiagnostic::warn(format!(
            "Function declared in a loop contains unsafe references to variable(s) '{}'.",
            names.join("', '")
        ))
        .with_label(node.span()),
    );
}

/// Whether the variable keeps its value while the function can run.
fn is_safe(
    loop_node: &AstNode,
    reference: ReferenceIndex,
    options: LoopFunctionOptions,
    skipped: &FxHashSet<NodeId>,
    manager: &ScopeManager,
    ctx: &LintContext,
) -> bool {
    let reference = &manager.references[reference];
    if options.allows_type_references && reference.is_type_reference() {
        return true;
    }
    let Some(variable) = reference.resolved else { return false };
    let variable = &manager.variables[variable];
    let declaration =
        variable.defs.first().filter(|def| def.kind == DefinitionKind::Variable).and_then(|def| {
            match ctx.nodes().parent_kind(def.node) {
                AstKind::VariableDeclaration(declaration) => Some(declaration),
                _ => None,
            }
        });
    let mut block_declaration = None;
    if let Some(declaration) = declaration {
        match declaration.kind {
            VariableDeclarationKind::Const
            | VariableDeclarationKind::Using
            | VariableDeclarationKind::AwaitUsing => return true,
            VariableDeclarationKind::Let => {
                let span = loop_node.span();
                if declaration.span.start > span.start && declaration.span.end < span.end {
                    return true;
                }
                block_declaration = Some(declaration.span);
            }
            VariableDeclarationKind::Var => {}
        }
    }
    // Start of the outermost loop that does not hold the `let`
    let border = block_declaration.map_or(0, |span| span.end);
    let mut top = loop_node;
    let mut current = Some(loop_node);
    while let Some(node) = current
        && node.span().start >= border
    {
        top = node;
        current = containing_loop(node.id(), skipped, ctx);
    }
    let border = top.span().start;
    let variable_scope = manager.scopes[variable.scope].variable_scope;
    variable.references.iter().all(|reference| {
        let reference = &manager.references[*reference];
        !reference.is_write
            || (variable_scope == manager.scopes[reference.from].variable_scope
                && reference.identifier.span.start < border)
    })
}
