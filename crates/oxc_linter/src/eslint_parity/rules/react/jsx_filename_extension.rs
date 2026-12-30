use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{AstKind, ast::Program};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{
    context::LintContext,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct JsxFilenameExtension(Box<Config>);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
enum Allow {
    /// Any file may have an extension of the list.
    #[default]
    Always,
    /// Only a file with JSX may have one.
    AsNeeded,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
struct Config {
    allow: Allow,
    /// Extensions of files that may hold JSX.
    extensions: Vec<String>,
    /// With `"as-needed"`, leave alone a file that has no code at all.
    ignore_files_without_code: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            allow: Allow::Always,
            extensions: vec![".jsx".to_string()],
            ignore_files_without_code: false,
        }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Restricts the file extensions that may hold JSX.
    ///
    /// ### Why is this bad?
    ///
    /// Tools pick how to read a file by its extension.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule, in a file `Hello.js`:
    /// ```jsx
    /// <div />;
    /// ```
    ///
    /// Examples of **correct** code for this rule, in a file `Hello.jsx`:
    /// ```jsx
    /// <div />;
    /// ```
    JsxFilenameExtension,
    react,
    style,
    config = Config,
    version = "1.100.0",
    short_description = "Restrict the file extensions that may contain JSX.",
);

/// The range that ESLint gives the program. Its JavaScript parser starts at the first token and
/// ends at the last, the TypeScript parser takes the whole file.
fn program_span(program: &Program, ctx: &LintContext) -> Span {
    let whole = Span::new(0, program.span.end);
    if ctx.source_type().is_typescript() {
        return whole;
    }
    let directives = &program.directives;
    let start =
        directives.first().map(GetSpan::span).or_else(|| program.body.first().map(GetSpan::span));
    let end =
        program.body.last().map(GetSpan::span).or_else(|| directives.last().map(GetSpan::span));
    start.zip(end).map_or(whole, |(start, end)| Span::new(start.start, end.end))
}

impl Rule for JsxFilenameExtension {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn run_once(&self, ctx: &LintContext) {
        let path = ctx.file_path();
        let filename = path.to_string_lossy();
        // The name that ESLint gives code without a file
        if filename.ends_with("<text>") {
            return;
        }
        let Config { allow, extensions, ignore_files_without_code } = &*self.0;
        let is_allowed = extensions
            .iter()
            .any(|extension| !extension.is_empty() && filename.ends_with(extension.as_str()));
        // The outermost JSX that comes first
        let jsx = ctx
            .nodes()
            .iter()
            .find(|node| matches!(node.kind(), AstKind::JSXElement(_) | AstKind::JSXFragment(_)));
        let extension = || {
            path.extension()
                .map_or_else(String::new, |extension| format!(".{}", extension.to_string_lossy()))
        };

        if let Some(jsx) = jsx {
            if !is_allowed {
                let message = format!("JSX not allowed in files with extension '{}'", extension());
                ctx.diagnostic(OxcDiagnostic::warn(message).with_label(jsx.kind().span()));
            }
        } else if is_allowed && *allow == Allow::AsNeeded {
            let program = ctx.nodes().program();
            if *ignore_files_without_code
                && program.body.is_empty()
                && program.directives.is_empty()
            {
                return;
            }
            let message =
                format!("Only files containing JSX may use the extension '{}'", extension());
            ctx.diagnostic(OxcDiagnostic::warn(message).with_label(program_span(program, ctx)));
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<JsxFilenameExtension>();
}
