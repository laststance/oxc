use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{
    context::LintContext,
    eslint_parity::{
        SourceCode,
        utils::react_jsx::{is_node_first_in_line, line_start},
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct JsxIndentProps(Box<Settings>);

#[derive(Debug, Clone, Copy)]
struct Settings {
    mode: Mode,
    ignore_ternary_operator: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self { mode: Mode::Spaces(4), ignore_ternary_operator: false }
    }
}

#[derive(Debug, Clone, Copy)]
enum Mode {
    /// Props start in the column of the first prop.
    First,
    Tab,
    Spaces(i64),
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Keyword {
    Tab,
    First,
}

/// `"tab"`, `"first"` or a number of spaces.
#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(untagged)]
enum IndentMode {
    Keyword(Keyword),
    Spaces(i64),
}

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default, rename_all = "camelCase")]
struct Options {
    indent_mode: Option<IndentMode>,
    /// Do not indent once more after a line that starts with `?` or `:`.
    ignore_ternary_operator: bool,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(untagged)]
enum Config {
    IndentMode(IndentMode),
    Options(Options),
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Enforces how far the props of a multiline tag are indented.
    ///
    /// ### Why is this bad?
    ///
    /// Uneven indentation hides which tag a prop belongs to.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <Hello
    ///   firstName="John"
    /// />;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <Hello
    ///     firstName="John"
    /// />;
    /// ```
    JsxIndentProps,
    react,
    style,
    tokens,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Enforce the indentation of props in JSX.",
);

/// What the original remembers about the last lines it read, from one tag to the next.
#[derive(Default)]
struct Operators {
    /// A line started with `?` or `:`, and no line with `<` came after it.
    in_use: bool,
    /// The line that was read last starts with one.
    current: bool,
}

impl Operators {
    /// `getNodeIndent`: the indentation of the line where a node starts.
    fn node_indent(&mut self, span: Span, mode: Mode, source_code: &SourceCode) -> i64 {
        let from = line_start(source_code, span.start);
        let text = source_code.text_of(Span::new(from, span.end));
        let line = text.split('\n').next().unwrap_or_default();
        let indent_char = if matches!(mode, Mode::Tab) { '\t' } else { ' ' };
        let indent = line.len() - line.trim_start_matches(indent_char).len();

        self.current = line.trim_start_matches([' ', '\t']).starts_with([':', '?']);
        if self.current {
            self.in_use = true;
        } else if line.contains('<') {
            self.in_use = false;
        }
        i64::try_from(indent).unwrap_or_default()
    }
}

impl Rule for JsxIndentProps {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        let mut settings = Settings::default();
        if let Some(option) = value.get(0) {
            let (mode, ignore) = match serde_json::from_value(option.clone())? {
                Config::IndentMode(mode) => (Some(mode), false),
                Config::Options(options) => (options.indent_mode, options.ignore_ternary_operator),
            };
            match mode {
                Some(IndentMode::Keyword(Keyword::First)) => settings.mode = Mode::First,
                Some(IndentMode::Keyword(Keyword::Tab)) => settings.mode = Mode::Tab,
                Some(IndentMode::Spaces(spaces)) => settings.mode = Mode::Spaces(spaces),
                None => {}
            }
            settings.ignore_ternary_operator = ignore;
        }
        Ok(Self(Box::new(settings)))
    }

    fn run_once(&self, ctx: &LintContext) {
        let Settings { mode, ignore_ternary_operator } = *self.0;
        let source_code = ctx.source_code();
        let mut operators = Operators::default();
        // Tags in source order, because `operators` carries over from one to the next
        for node in ctx.nodes() {
            let AstKind::JSXOpeningElement(element) = node.kind() else { continue };
            let Some(first) = element.attributes.first() else { continue };
            let mut needed = match mode {
                Mode::First => {
                    i64::try_from(source_code.column_of(first.span().start)).unwrap_or_default()
                }
                Mode::Tab => operators.node_indent(element.span, mode, &source_code) + 1,
                Mode::Spaces(size) => {
                    operators.node_indent(element.span, mode, &source_code).saturating_add(size)
                }
            };
            for attribute in &element.attributes {
                let span = attribute.span();
                let found = operators.node_indent(span, mode, &source_code);
                if operators.in_use && !operators.current && !ignore_ternary_operator {
                    let size = match mode {
                        Mode::First => None,
                        Mode::Tab => Some(1),
                        Mode::Spaces(size) => Some(size),
                    };
                    if let Some(size) = size {
                        needed = needed.saturating_add(size);
                        operators.in_use = false;
                    }
                }
                if found == needed || !is_node_first_in_line(&source_code, span.start, ctx) {
                    continue;
                }
                let (kind, unit) =
                    if matches!(mode, Mode::Tab) { ("tab", "\t") } else { ("space", " ") };
                let characters = if needed == 1 { "character" } else { "characters" };
                let message = format!(
                    "Expected indentation of {needed} {kind} {characters} but found {found}."
                );
                ctx.diagnostic_with_fix(OxcDiagnostic::warn(message).with_label(span), |fixer| {
                    // The original crashes on a negative indent
                    let width = usize::try_from(needed).unwrap_or_default().min(1000);
                    let from = line_start(&source_code, span.start);
                    fixer.replace(Span::new(from, span.start), unit.repeat(width))
                });
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<JsxIndentProps>();
}
