use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::react_jsx::{expression_span, is_blank},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct JsxCurlyNewline(Options);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Newlines {
    /// Both braces have a line break, or neither has one.
    #[default]
    Consistent,
    /// Line breaks are required.
    Require,
    /// Line breaks are not allowed.
    Forbid,
}

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
struct Options {
    /// For an expression on one line.
    singleline: Newlines,
    /// For an expression over several lines.
    multiline: Newlines,
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Preset {
    Consistent,
    Never,
}

/// The option is a preset name, or an object with both settings.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(untagged)]
enum Config {
    Preset(Preset),
    Options(Options),
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Enforces line breaks inside the curly braces of JSX expressions.
    ///
    /// ### Why is this bad?
    ///
    /// A line break after `{` without one before `}` is lopsided.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <div>
    ///   { foo
    ///   }
    /// </div>;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <div>
    ///   {
    ///     foo
    ///   }
    /// </div>;
    /// ```
    JsxCurlyNewline,
    react,
    style,
    tokens,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Enforce consistent line breaks in JSX curly braces.",
);

impl Rule for JsxCurlyNewline {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        let Some(option) = value.get(0) else { return Ok(Self::default()) };
        Ok(Self(match serde_json::from_value(option.clone())? {
            Config::Preset(Preset::Consistent) => Options::default(),
            Config::Preset(Preset::Never) => {
                Options { singleline: Newlines::Forbid, multiline: Newlines::Forbid }
            }
            Config::Options(options) => options,
        }))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXExpressionContainer(container) = node.kind() else { return };
        let source_code = ctx.source_code();
        let left = Span::sized(container.span.start, 1);
        let right = Span::new(container.span.end - 1, container.span.end);
        let (Some(first), Some(last)) =
            (source_code.token_after(left.end), source_code.token_before(right.start))
        else {
            return;
        };
        let has_left_newline = !source_code.is_same_line(left.end, first.start());
        let has_right_newline = !source_code.is_same_line(last.end(), right.start);
        let expression = expression_span(&container.expression);
        let setting = if source_code.is_same_line(expression.start, expression.end) {
            self.0.singleline
        } else {
            self.0.multiline
        };
        let wants_newlines = match setting {
            Newlines::Consistent => has_left_newline,
            Newlines::Require => true,
            Newlines::Forbid => false,
        };

        // Removing a break next to a comment would change more than space, so there is no fix
        let remove_break = |message: &'static str, brace: Span, gap: Span| {
            let diagnostic = OxcDiagnostic::warn(message).with_label(brace);
            if is_blank(source_code.text_of(gap)) {
                ctx.diagnostic_with_fix(diagnostic, |fixer| fixer.delete_range(gap));
            } else {
                ctx.diagnostic(diagnostic);
            }
        };

        if has_left_newline && !wants_newlines {
            remove_break(
                "Unexpected newline after '{'.",
                left,
                Span::new(left.end, first.span().start),
            );
        } else if !has_left_newline && wants_newlines {
            ctx.diagnostic_with_fix(
                OxcDiagnostic::warn("Expected newline after '{'.").with_label(left),
                |fixer| fixer.insert_text_after_range(left, "\n"),
            );
        }

        if has_right_newline && !wants_newlines {
            remove_break(
                "Unexpected newline before '}'.",
                right,
                Span::new(last.end(), right.start),
            );
        } else if !has_right_newline && wants_newlines {
            ctx.diagnostic_with_fix(
                OxcDiagnostic::warn("Expected newline before '}'.").with_label(right),
                |fixer| fixer.insert_text_before_range(right, "\n"),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<JsxCurlyNewline>();
}
