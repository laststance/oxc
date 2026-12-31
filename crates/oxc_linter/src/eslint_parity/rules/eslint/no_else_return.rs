use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{IfStatement, Statement},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Kind;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        ast_utils::is_in_statement_list,
        estree_nodes::is_function,
        scope_manager::{ScopeIndex, ScopeKind},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct NoElseReturn(NoElseReturnConfig);

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct NoElseReturnConfig {
    /// Allow `else if` after a `return`.
    allow_else_if: bool,
}

impl Default for NoElseReturnConfig {
    fn default() -> Self {
        Self { allow_else_if: true }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `else` after an `if` branch that returns.
    ///
    /// ### Why is this bad?
    ///
    /// The code after the `if` only runs when the branch did not return, so `else` adds nothing.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// function foo() {
    ///   if (x) {
    ///     return y;
    ///   } else {
    ///     return z;
    ///   }
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// function foo() {
    ///   if (x) {
    ///     return y;
    ///   }
    ///   return z;
    /// }
    /// ```
    NoElseReturn,
    eslint,
    pedantic,
    tokens,
    fix,
    config = NoElseReturnConfig,
    version = "1.100.0",
    short_description = "Disallow `else` blocks after `return` statements in `if` statements.",
);

/// Whether the last statement of a branch is `return`.
fn ends_in_return(statement: &Statement) -> bool {
    match statement {
        Statement::BlockStatement(block) => {
            matches!(block.body.last(), Some(Statement::ReturnStatement(_)))
        }
        statement => matches!(statement, Statement::ReturnStatement(_)),
    }
}

/// `return`, or an `if` whose two branches end in one.
fn is_return_or_if(statement: &Statement) -> bool {
    match statement {
        Statement::ReturnStatement(_) => true,
        Statement::IfStatement(inner) => inner.alternate.as_ref().is_some_and(|alternate| {
            ends_in_return(alternate) && ends_in_return(&inner.consequent)
        }),
        _ => false,
    }
}

fn always_returns(statement: &Statement) -> bool {
    match statement {
        Statement::BlockStatement(block) => block.body.iter().any(is_return_or_if),
        statement => is_return_or_if(statement),
    }
}

/// Characters that would join the line before them.
fn is_unsafe_start(token: &str) -> bool {
    token.starts_with(['(', '[', '/', '+', '`', '-'])
}

impl Rule for NoElseReturn {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<NoElseReturnConfig>>(value)
            .map(|config| Self(config.into_inner()))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::IfStatement(statement) = node.kind() else { return };
        if statement.alternate.is_none() || !is_in_statement_list(node.id(), ctx) {
            return;
        }
        // The last `if` of the chain, and its `else`
        let mut last: &IfStatement = statement;
        if self.0.allow_else_if {
            loop {
                let Some(alternate) = &last.alternate else { return };
                if !always_returns(&last.consequent) {
                    return;
                }
                match alternate {
                    Statement::IfStatement(next) => last = next,
                    _ => break,
                }
            }
        } else if !always_returns(&last.consequent) {
            return;
        }
        let Some(alternate) = &last.alternate else { return };
        report(node, last, alternate, ctx);
    }
}

fn report<'a>(
    node: &AstNode<'a>,
    parent: &IfStatement<'a>,
    alternate: &Statement<'a>,
    ctx: &LintContext<'a>,
) {
    let diagnostic =
        OxcDiagnostic::warn("Unnecessary 'else' after 'return'.").with_label(alternate.span());
    match fix(node, parent, alternate, ctx) {
        Some((range, replacement)) => {
            ctx.diagnostic_with_fix(diagnostic, |fixer| fixer.replace(range, replacement));
        }
        None => ctx.diagnostic(diagnostic),
    }
}

/// The text without `else` and its braces, unless that would change what the code means.
fn fix<'a>(
    node: &AstNode<'a>,
    parent: &IfStatement<'a>,
    alternate: &Statement<'a>,
    ctx: &LintContext<'a>,
) -> Option<(Span, String)> {
    if !is_safe_from_name_collisions(node, alternate, ctx) {
        return None;
    }
    let source_code = ctx.source_code();
    let span = alternate.span();
    let start = source_code.first_token(span)?;
    let else_token = source_code.token_before(start.start())?;
    let last_if_token = source_code.token_before(else_token.start())?;
    let is_braced = start.kind() == Kind::LCurly;
    let first_inside = if is_braced { source_code.token_after(start.end())? } else { start };

    // Without braces and `;`, the `if` branch could swallow the next line
    if !matches!(parent.consequent, Statement::BlockStatement(_))
        && source_code.value(last_if_token) != ";"
        && is_unsafe_start(source_code.value(first_inside))
    {
        return None;
    }

    let end = source_code.last_token(span)?;
    let last_inside = source_code.token_before(end.start())?;
    if source_code.value(last_inside) != ";"
        && let Some(next) = source_code.token_after(end.end())
    {
        let value = source_code.value(next);
        if is_unsafe_start(value)
            || (value != "}" && source_code.is_same_line(next.start(), last_inside.start()))
        {
            return None;
        }
    }

    let text = source_code.text_of(span);
    let inside = if is_braced { &text[1..text.len() - 1] } else { text };

    // The original replaces the whole function, so that one pass fixes it only once
    let function = std::iter::once(node)
        .chain(ctx.nodes().ancestors(node.id()))
        .find(|around| is_function(around.kind()))
        .map_or_else(|| ctx.nodes().program().span, GetSpan::span);
    let removed = Span::new(else_token.start(), span.end);
    let range = Span::new(function.start.min(removed.start), function.end.max(removed.end));
    let replacement = format!(
        "{}{inside}{}",
        source_code.text_of(Span::new(range.start, removed.start)),
        source_code.text_of(Span::new(removed.end, range.end)),
    );
    Some((range, replacement))
}

/// Whether the names of the `else` block can move into the scope around the `if`.
fn is_safe_from_name_collisions<'a>(
    node: &AstNode<'a>,
    alternate: &Statement<'a>,
    ctx: &LintContext<'a>,
) -> bool {
    let block = match alternate {
        // A function in an `if` hoists differently between engines
        Statement::FunctionDeclaration(function) => return function.body.is_none(),
        Statement::BlockStatement(block) => block,
        _ => return true,
    };
    let scopes = ctx.scope_manager();
    let current = scopes.scope_of(node.id(), ctx);
    let inner = scopes.scope_of(block.node_id(), ctx);
    // Before ES2015 a block has no scope
    if inner == current {
        return true;
    }
    let names: Vec<&str> = scopes.scopes[inner]
        .variables
        .iter()
        .map(|variable| scopes.variables[*variable].name)
        .collect();
    names.is_empty() || is_safe_to_declare(&names, current, node, ctx)
}

/// Whether `let` can declare the names in this scope without changing anything.
fn is_safe_to_declare<'a>(
    names: &[&str],
    scope: ScopeIndex,
    node: &AstNode<'a>,
    ctx: &LintContext<'a>,
) -> bool {
    let scopes = ctx.scope_manager();
    let current = &scopes.scopes[scope];
    let function_scope = current.variable_scope;

    // Declared here, or an implicit one such as `arguments` that the code reads
    let is_taken = current.variables.iter().any(|variable| {
        let variable = &scopes.variables[*variable];
        names.contains(&variable.name)
            && (!variable.defs.is_empty() || !variable.references.is_empty())
    });
    // A name that means something from further out
    let is_used = current
        .through
        .iter()
        .any(|reference| names.contains(&scopes.references[*reference].identifier.name));
    if is_taken || is_used {
        return false;
    }
    if scope == function_scope {
        return true;
    }
    // Redeclaring the variable of a `catch` is an error
    if let Some(upper) = current.upper
        && scopes.scopes[upper].kind == ScopeKind::Catch
        && names.iter().any(|name| scopes.variable_in(upper, name).is_some())
    {
        return false;
    }
    // A `var` inside this block, which the function scope holds
    let block = std::iter::once(node)
        .chain(ctx.nodes().ancestors(node.id()))
        .take_while(|around| scopes.scope_of(around.id(), ctx) == scope)
        .last()
        .map_or_else(|| node.span(), GetSpan::span);
    !names.iter().any(|name| {
        scopes.variable_in(function_scope, name).is_some_and(|variable| {
            scopes.variables[variable].defs.iter().any(|definition| {
                block.contains_inclusive(ctx.nodes().get_node(definition.node).span())
            })
        })
    })
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoElseReturn>();
}
