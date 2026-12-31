//! The core `no-redeclare`, which both versions of the rule call, and its reading of `/* global */`.

use crate::{
    config::GlobalValue,
    context::LintContext,
    eslint_parity::{
        source_code::is_whitespace,
        utils::scope_manager::{Identifier, ScopeKind, ScopeManager, global_directive},
    },
};
use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_span::{GetSpan, Span};
use rustc_hash::FxHashMap;

/// One declaration of a name, as `no-redeclare` counts them.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Declared {
    Builtin,
    Comment,
    Syntax,
}

/// What sets one version of `no-redeclare` apart from the other.
#[derive(Debug, Clone, Copy)]
pub struct RedeclareOptions {
    pub builtin_globals: bool,
    /// The core rule looks into `static` blocks, and counts comments after the code.
    pub is_core_rule: bool,
}

/// `no-redeclare`: reports every declaration of a name after the first one in a scope.
///
/// Both versions of the rule call it once per file.
///
/// @param `syntax` - Which of the declarations in the code count. The TypeScript rule drops the
/// ones that TypeScript merges.
pub fn check_redeclarations<'a>(
    options: RedeclareOptions,
    ctx: &LintContext<'a>,
    syntax: impl Fn(&[Identifier<'a>]) -> Vec<Identifier<'a>>,
) {
    let manager = ctx.scope_manager();
    let comments = global_comments(ctx);
    for (index, scope) in manager.scopes.iter_enumerated() {
        let is_checked = match ctx.nodes().kind(scope.block) {
            AstKind::Program(_)
            | AstKind::ArrowFunctionExpression(_)
            | AstKind::BlockStatement(_)
            | AstKind::ForInStatement(_)
            | AstKind::ForOfStatement(_)
            | AstKind::ForStatement(_)
            | AstKind::SwitchStatement(_) => true,
            AstKind::StaticBlock(_) => options.is_core_rule,
            AstKind::Function(function) => function.body.is_some(),
            _ => false,
        };
        if !is_checked || scope.kind == ScopeKind::FunctionExpressionName {
            continue;
        }
        let is_global = index == ScopeManager::GLOBAL;
        let mut names: Vec<&str> =
            scope.variables.iter().map(|variable| manager.variables[*variable].name).collect();
        if is_global {
            // A name that only comments declare has no variable
            names.extend(comments.keys().filter(|name| manager.variable_in(index, name).is_none()));
        }
        for name in names {
            let identifiers = manager
                .variable_in(index, name)
                .map_or(&[][..], |variable| &manager.variables[variable].identifiers);
            let mut declarations: Vec<(Declared, Span)> = vec![];
            if is_global {
                let comment = comments.get(name);
                if options.builtin_globals
                    && is_builtin(name, comment.map(|(value, _)| *value), ctx)
                {
                    declarations.push((Declared::Builtin, Span::default()));
                }
                if let Some((value, spans)) = comment
                    && *value != GlobalValue::Off
                {
                    declarations.extend(
                        spans
                            .iter()
                            .map(|span| (Declared::Comment, name_in_comment(*span, name, ctx))),
                    );
                }
            }
            declarations.extend(
                syntax(identifiers)
                    .into_iter()
                    .map(|identifier| (Declared::Syntax, identifier.span)),
            );
            if options.is_core_rule {
                declarations.sort_by_key(|(kind, _)| *kind == Declared::Comment);
            }
            let Some(((first, _), extra)) = declarations.split_first() else { continue };
            for (kind, span) in extra {
                let what = if kind == first {
                    ""
                } else if *first == Declared::Builtin {
                    " as a built-in global variable"
                } else {
                    " by a variable declaration"
                };
                ctx.diagnostic(
                    OxcDiagnostic::warn(format!("'{name}' is already defined{what}."))
                        .with_label(*span),
                );
            }
        }
    }
}

/// Per name of a `/* global */` comment: its last value and the comments that list it.
fn global_comments<'a>(ctx: &LintContext<'a>) -> FxHashMap<&'a str, (GlobalValue, Vec<Span>)> {
    let mut globals: FxHashMap<&str, (GlobalValue, Vec<Span>)> = FxHashMap::default();
    for comment in ctx.comments().iter().filter(|comment| comment.is_block()) {
        for (name, value) in global_directive(ctx.source_range(comment.content_span())) {
            let entry = globals.entry(name).or_insert((value, vec![]));
            entry.0 = value;
            if entry.1.last() != Some(&comment.span) {
                entry.1.push(comment.span);
            }
        }
    }
    globals
}

/// Whether ESLint knows the global without any code, so it sets `eslintImplicitGlobalSetting`.
fn is_builtin(name: &str, comment: Option<GlobalValue>, ctx: &LintContext) -> bool {
    let is_configured = ScopeManager::config_global(name, ctx).is_some();
    let is_listed = comment.map_or(is_configured, |value| value != GlobalValue::Off);
    if is_listed {
        is_configured
    } else {
        // A variable from `lib.d.ts` keeps its own setting
        ctx.source_type().is_typescript() && ScopeManager::lib_global(name).is_some()
    }
}

/// Where a `/* global */` comment has the name.
pub fn name_in_comment(comment: Span, name: &str, ctx: &LintContext) -> Span {
    let text = &ctx.source_range(comment)[2..];
    let text = text.strip_suffix("*/").unwrap_or(text);
    let from = text.find("global").map_or(0, |at| at + "global".len());
    let is_before = |char: char| is_whitespace(char) || char == ',';
    let found = text[from..].match_indices(name).map(|(at, _)| from + at).find(|&at| {
        text[..at].chars().next_back().is_some_and(is_before)
            && text[at + name.len()..]
                .chars()
                .next()
                .is_none_or(|char| is_before(char) || char == ':')
    });
    #[expect(clippy::cast_possible_truncation, reason = "a comment is under 4 GiB")]
    match found {
        Some(at) => Span::sized(comment.start + 2 + at as u32, name.len() as u32),
        None => Span::sized(comment.start + 2, 1),
    }
}
