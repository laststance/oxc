//! Describes the scopes that `utils/scope_manager.rs` finds in a program.

use std::fmt::Write as _;

use serde_json::Value;

use oxc_ast::AstKind;
use oxc_span::{GetSpan, Span};

use super::with_context;
use crate::{
    config::GlobalValue,
    context::LintContext,
    eslint_parity::utils::{
        js_text::without_halves,
        scope_manager::{ScopeManager, VariableIndex},
    },
};

/// Offsets as ESLint counts them.
fn range(span: Span, ctx: &LintContext) -> String {
    let text = ctx.source_text();
    // ESLint counts from behind a byte order mark
    let mark = usize::from(text.starts_with('\u{feff}'));
    let units = |offset: u32| text[..offset as usize].encode_utf16().count().saturating_sub(mark);
    format!("{}-{}", units(span.start), units(span.end))
}

fn list<T>(items: &[T], text: impl Fn(&T) -> String) -> String {
    items.iter().map(text).collect::<Vec<_>>().join(",")
}

/// `script`, `module`, `commonjs`, `jsx`, `ts` and `tsx` of the input pick the parser and the file name.
///
/// @param `input` - `{"code", "type", "config"}`, where `config` can hold `settings`, `globals` and
/// `env` of a config file.
pub(super) fn describe(input: &Value) -> String {
    let code = input["code"].as_str().expect("the input has code");
    // The harness reads a program with `globalReturn` as a `.cjs` file
    let is_global_return = input["config"]["settings"]["languageOptions"]["parserOptions"]["ecmaFeatures"]
        ["globalReturn"]
        == true;
    let kind =
        if is_global_return { "commonjs" } else { input["type"].as_str().unwrap_or("module") };
    let found = with_context(code, kind, &input["config"], describe_scopes);
    found.unwrap_or_else(|| "parse error".to_string())
}

fn describe_scopes(ctx: &LintContext) -> String {
    let scopes = ctx.scope_manager();
    let mut log = String::new();
    for (index, scope) in scopes.scopes.iter_enumerated() {
        let block = ctx.nodes().get_node(scope.block);
        let block = if matches!(block.kind(), AstKind::Program(_)) {
            "program".to_string()
        } else {
            range(block.span(), ctx)
        };
        let _ = writeln!(
            log,
            "{} {:?} {block} upper {} variables of {} strict {} children {}",
            index.index(),
            scope.kind,
            scope.upper.map_or_else(|| "-".to_string(), |upper| upper.index().to_string()),
            scope.variable_scope.index(),
            scope.is_strict,
            list(&scope.child_scopes, |child| child.index().to_string()),
        );
        let mut variables: Vec<VariableIndex> = scope.variables.clone();
        // ESLint declares every global there, in an order of its own
        if index == ScopeManager::GLOBAL {
            variables.retain(|variable| {
                let variable = &scopes.variables[*variable];
                !variable.defs.is_empty() || !variable.references.is_empty()
            });
            variables.sort_by_key(|variable| scopes.variables[*variable].name);
        }
        for variable in variables {
            describe_variable(&mut log, variable, scopes, ctx);
        }
        for &reference in &scope.references {
            let reference = &scopes.references[reference];
            let written = reference.write_expr.map_or_else(
                || "-".to_string(),
                |node| range(ctx.nodes().get_node(node).span(), ctx),
            );
            let resolved = reference.resolved.map_or_else(
                || "-".to_string(),
                |variable| {
                    let variable = &scopes.variables[variable];
                    format!("{}:{}", variable.scope.index(), variable.name)
                },
            );
            let _ = writeln!(
                log,
                " ref {}@{} from {} read {} write {} init {} type {} value {} of {written} to {resolved}",
                reference.identifier.name,
                range(reference.identifier.span, ctx),
                reference.from.index(),
                reference.is_read,
                reference.is_write,
                reference.is_init,
                reference.is_type_reference(),
                reference.is_value_reference(),
            );
        }
        let through = list(&scope.through, |reference| {
            let identifier = &scopes.references[*reference].identifier;
            let variable = scopes.variable_in(index, identifier.name);
            // A type of `lib.d.ts` is a variable that no value can refer to
            let state = match variable.map(|variable| scopes.variables[variable].defs.is_empty()) {
                Some(false) => " declared",
                _ if index == ScopeManager::GLOBAL
                    && scopes.has_undeclared_global(identifier.name, ctx) =>
                {
                    " known"
                }
                _ => "",
            };
            format!("{}{state}", range(identifier.span, ctx))
        });
        let _ = writeln!(log, " through {through}");
    }
    log
}

fn describe_variable(
    log: &mut String,
    variable: VariableIndex,
    scopes: &ScopeManager,
    ctx: &LintContext,
) {
    let variable = &scopes.variables[variable];
    let definitions = list(&variable.defs, |definition| {
        let node = ctx.nodes().get_node(definition.node);
        format!(
            "{:?}@{}({})",
            definition.kind,
            range(definition.name, ctx),
            range(node.span(), ctx)
        )
    });
    let identifiers = list(&variable.identifiers, |identifier| range(identifier.span, ctx));
    let references = list(&variable.references, |reference| {
        range(scopes.references[*reference].identifier.span, ctx)
    });
    let setting = match variable.global {
        Some(GlobalValue::Writable) => "writable",
        Some(_) => "readonly",
        None => "-",
    };
    let _ = writeln!(
        log,
        " var {} global {setting} defs {definitions} ids {identifiers} refs {references}",
        without_halves(variable.name)
    );
}
