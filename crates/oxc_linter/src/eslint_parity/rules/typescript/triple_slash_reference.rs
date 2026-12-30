use std::sync::LazyLock;

use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{AstKind, Comment, ast::TSModuleReference};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;

use crate::{
    context::LintContext,
    eslint_parity::source_code::is_whitespace,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct TripleSlashReference(Config);

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
struct Config {
    /// What to do with `/// <reference lib="..." />`.
    lib: Choice,
    /// What to do with `/// <reference path="..." />`.
    path: Choice,
    /// What to do with `/// <reference types="..." />`.
    types: TypesChoice,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
enum Choice {
    Always,
    Never,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
enum TypesChoice {
    Always,
    Never,
    PreferImport,
}

impl Default for Config {
    fn default() -> Self {
        Self { lib: Choice::Always, path: Choice::Never, types: TypesChoice::PreferImport }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows some `/// <reference ... />` directives.
    ///
    /// ### Why is this bad?
    ///
    /// `import` says the same thing and every tool reads it.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// /// <reference path="foo" />
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// import * as foo from 'foo';
    /// ```
    TripleSlashReference,
    typescript,
    correctness,
    config = Config,
    version = "1.100.0",
    short_description =
        "Disallow certain triple slash directives in favor of ES6-style import declarations.",
);

static REFERENCE: LazyLock<regress::Regex> = LazyLock::new(|| {
    regress::Regex::new(r#"^\/\s*<reference\s*(types|path|lib)\s*=\s*["|'](.*)["|']"#)
        .expect("the pattern of the original is valid")
});

impl Rule for TripleSlashReference {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(config.into_inner()))
    }

    fn run_once(&self, ctx: &LintContext<'_>) {
        let Config { lib, path, types } = self.0;
        if lib == Choice::Always && path == Choice::Always && types == TypesChoice::Always {
            return;
        }
        // References that are only wrong if an import names the same module
        let mut prefer_import: Vec<(&str, Span)> = vec![];
        for comment in header_comments(ctx) {
            if !comment.is_line() {
                continue;
            }
            let value = ctx.source_range(comment.content_span());
            let Some(found) = REFERENCE.find(value) else { continue };
            let (Some(kind), Some(name)) = (found.group(1), found.group(2)) else { continue };
            let (kind, name) = (&value[kind], &value[name]);
            let is_banned = match kind {
                "types" => types == TypesChoice::Never,
                "path" => path == Choice::Never,
                _ => lib == Choice::Never,
            };
            if is_banned {
                report(ctx, name, comment.span);
            } else if kind == "types" && types == TypesChoice::PreferImport {
                prefer_import.push((name, comment.span));
            }
        }
        if prefer_import.is_empty() {
            return;
        }
        for node in ctx.nodes() {
            let source = match node.kind() {
                AstKind::ImportDeclaration(import) => &import.source,
                AstKind::TSImportEqualsDeclaration(import) => match &import.module_reference {
                    TSModuleReference::ExternalModuleReference(reference) => &reference.expression,
                    _ => continue,
                },
                _ => continue,
            };
            let source = source.value.display().to_string();
            for (name, comment) in &prefer_import {
                if *name == source {
                    report(ctx, name, *comment);
                }
            }
        }
    }
}

/// Comments before the first token of the file.
fn header_comments<'c>(ctx: &'c LintContext<'_>) -> impl Iterator<Item = &'c Comment> {
    let text = ctx.source_text();
    // The `#!` line is no comment, and the byte order mark counts as whitespace
    let mut offset = if text.trim_start_matches('\u{feff}').starts_with("#!") {
        text.find(crate::eslint_parity::source_code::is_line_break).unwrap_or(text.len())
    } else {
        0
    };
    ctx.comments().iter().take_while(move |comment| {
        let start = comment.span.start as usize;
        let is_before_code = start >= offset && text[offset..start].chars().all(is_whitespace);
        offset = comment.span.end as usize;
        is_before_code
    })
}

fn report(ctx: &LintContext, name: &str, comment: Span) {
    ctx.diagnostic(
        OxcDiagnostic::warn(format!(
            "Do not use a triple slash reference for {name}, use `import` style instead."
        ))
        .with_label(comment),
    );
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<TripleSlashReference>();
}
