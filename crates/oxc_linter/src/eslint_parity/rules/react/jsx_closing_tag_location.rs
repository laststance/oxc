use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::{source_code::is_whitespace, utils::react_jsx::is_node_first_in_line},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct JsxClosingTagLocation(Location);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
enum Location {
    /// The closing tag is in the column of the opening tag.
    #[default]
    TagAligned,
    /// The closing tag is in the column where the line of the opening tag starts.
    LineAligned,
}

/// The option is a location, or an object that holds one.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(untagged)]
enum Config {
    Location(Location),
    Object(Options),
}

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
struct Options {
    /// Which column the closing tag belongs in.
    location: Location,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Enforces where the closing tag of a multiline element or fragment goes.
    ///
    /// ### Why is this bad?
    ///
    /// A closing tag in another column hides which element it closes.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <Hello>
    ///   marklar
    ///   </Hello>;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <Hello>
    ///   marklar
    /// </Hello>;
    /// ```
    JsxClosingTagLocation,
    react,
    style,
    tokens,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Enforce the location of closing tags in multiline JSX.",
);

impl Rule for JsxClosingTagLocation {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        let Some(option) = value.get(0) else { return Ok(Self::default()) };
        Ok(Self(match serde_json::from_value(option.clone())? {
            Config::Location(location) => location,
            Config::Object(options) => options.location,
        }))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let closing = match node.kind() {
            AstKind::JSXClosingElement(closing) => closing.span,
            AstKind::JSXClosingFragment(closing) => closing.span,
            _ => return,
        };
        // The element starts where its opening tag does
        let opening = ctx.nodes().parent_kind(node.id()).span().start;
        let source_code = ctx.source_code();
        if source_code.is_same_line(opening, closing.start) {
            return;
        }
        let line = source_code.text_of(source_code.line_span(source_code.line_of(opening)));
        let line = line.strip_prefix('\u{feff}').unwrap_or(line);
        let line_indent = line.chars().take_while(|char| is_whitespace(*char)).count();
        let indent = match self.0 {
            Location::TagAligned => source_code.column_of(opening),
            Location::LineAligned => line_indent,
        };
        let column = source_code.column_of(closing.start);
        if column == indent {
            return;
        }

        let first_in_line = is_node_first_in_line(&source_code, closing.start);
        let message = if !first_in_line {
            "Closing tag of a multiline JSX expression must be on its own line."
        } else if self.0 == Location::TagAligned {
            "Expected closing tag to match indentation of opening."
        } else {
            "Expected closing tag to be aligned with the line containing the opening tag"
        };
        ctx.diagnostic_with_fix(OxcDiagnostic::warn(message).with_label(closing), |fixer| {
            let indent = " ".repeat(indent);
            if first_in_line {
                let line_start = source_code.line_starts()[source_code.line_of(closing.start)];
                fixer.replace(Span::new(line_start, closing.start), indent)
            } else {
                fixer.insert_text_before_range(closing, format!("\n{indent}"))
            }
        });
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<JsxClosingTagLocation>();
}
