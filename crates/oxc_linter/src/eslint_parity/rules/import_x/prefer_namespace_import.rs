use schemars::JsonSchema;
use serde::{Deserialize, de::Error};
use serde_json::Value;

use oxc_ast::{AstKind, ast::ImportDeclarationSpecifier};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{ecma_regex::EcmaRegex, import::is_space, js_text::js_text_in},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct PreferNamespaceImport(Box<Patterns>);

/// The option `patterns`, ready to match.
#[derive(Debug, Default, Clone)]
struct Patterns(Vec<Pattern>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default)]
pub struct Config {
    /// Names of modules, and regular expressions such as `/^@radix-ui/`.
    patterns: Vec<String>,
}

#[derive(Debug, Clone)]
enum Pattern {
    Text(String),
    Regex(EcmaRegex),
}

impl Pattern {
    fn new(text: String) -> Result<Self, String> {
        let is_line_end = |char: char| matches!(char, '\n' | '\r' | '\u{2028}' | '\u{2029}');
        let parts = text.strip_prefix('/').and_then(|rest| rest.rsplit_once('/')).filter(
            |(pattern, flags)| {
                !pattern.is_empty()
                    && !pattern.contains(is_line_end)
                    && flags.bytes().all(|byte| byte.is_ascii_alphabetic())
            },
        );
        let Some((pattern, flags)) = parts else { return Ok(Self::Text(text)) };
        EcmaRegex::new(pattern, flags).map(Self::Regex)
    }

    fn matches(&self, name: &str) -> bool {
        match self {
            Self::Text(text) => text == name,
            Self::Regex(regex) => regex.is_match(name),
        }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports a default import of the modules in the options, and asks for `import * as` there.
    ///
    /// ### Why is this bad?
    ///
    /// Modules such as `react` have no default export of their own. A default import only works
    /// while a build tool adds one.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule with `{ "patterns": ["react"] }`:
    /// ```js
    /// import React from "react";
    /// ```
    ///
    /// Examples of **correct** code for this rule with `{ "patterns": ["react"] }`:
    /// ```js
    /// import * as React from "react";
    /// ```
    PreferNamespaceImport,
    import_x,
    style,
    tokens,
    fix,
    config = Config,
    version = "1.100.0",
    short_description = "Require namespace imports of certain modules.",
);

impl Rule for PreferNamespaceImport {
    fn from_configuration(value: Value) -> Result<Self, serde_json::Error> {
        let config = serde_json::from_value::<DefaultRuleConfig<Config>>(value)?.into_inner();
        let patterns = config.patterns.into_iter().map(Pattern::new).collect::<Result<_, _>>();
        patterns
            .map(|patterns| Self(Box::new(Patterns(patterns))))
            .map_err(serde_json::Error::custom)
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::ImportDeclaration(import) = node.kind() else { return };
        let Some(specifiers) = &import.specifiers else { return };
        let Some(ImportDeclarationSpecifier::ImportDefaultSpecifier(default)) = specifiers.first()
        else {
            return;
        };
        let source = js_text_in(import.source.value, ctx);
        if !self.0.0.iter().any(|pattern| pattern.matches(source)) {
            return;
        }
        let name = default.local.name.as_str();
        let is_alone = specifiers.len() == 1;
        let diagnostic = OxcDiagnostic::warn(format!(
            "Prefer importing {name} as 'import * as {name} from \"{source}\"';"
        ))
        .with_label(if is_alone { import.span } else { default.span });
        ctx.diagnostic_with_fix(diagnostic, |fixer| {
            if is_alone {
                return fixer.replace(default.span, format!("* as {name}"));
            }
            let source_code = ctx.source_code();
            let comma = source_code.token_after(default.span.end);
            let from = source_code.token_before(import.source.span.start);
            let (Some(comma), Some(from)) = (comma, from) else { return fixer.noop() };
            let text = |start: u32, end: u32| source_code.text_of(Span::new(start, end));
            let prefix = if import.import_kind.is_type() { "import type" } else { "import" };
            let others = text(comma.end(), from.start()).trim_start_matches(is_space);
            let after_default = text(default.span.end, comma.start()).trim_end_matches(is_space);
            // A line comment would swallow what follows
            let has_line_comment = source_code
                .comments_before(comma.start())
                .last()
                .is_some_and(oxc_ast::Comment::is_line);
            let gap = if has_line_comment { "\n" } else { " " };
            let rest = text(from.start(), import.span().end);
            fixer.replace(
                import.span,
                format!("{prefix} * as {name}{after_default}{gap}{rest}\n{prefix} {others}{rest}"),
            )
        });
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<PreferNamespaceImport>();
}
