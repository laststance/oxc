use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::react_jsx::is_same_line,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct JsxFirstPropNewLine(Mode);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
enum Mode {
    /// The first prop always goes on a new line.
    Always,
    /// The first prop stays on the line of the tag name.
    Never,
    /// A new line if the tag spans more than one line.
    Multiline,
    /// A new line if the tag spans more than one line and has more than one prop.
    #[default]
    MultilineMultiprop,
    /// A new line if the tag has more than one prop.
    Multiprop,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Enforces where the first prop of a JSX tag starts.
    ///
    /// ### Why is this bad?
    ///
    /// A first prop beside the tag name hides it among props that each have their own line.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// <!-- oxfmt-ignore-start -->
    /// ```jsx
    /// <Hello personal={true}
    ///     foo="bar"
    /// />;
    /// ```
    /// <!-- oxfmt-ignore-end -->
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <Hello
    ///   personal={true}
    ///   foo="bar"
    /// />;
    /// ```
    JsxFirstPropNewLine,
    react,
    style,
    fix = fix,
    config = Mode,
    version = "1.100.0",
    short_description = "Enforce the position of the first prop in JSX.",
);

impl Rule for JsxFirstPropNewLine {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Mode>>(value).map(|mode| Self(mode.into_inner()))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXOpeningElement(element) = node.kind() else { return };
        let mode = self.0;
        // Only the first prop matters, and no mode reports a tag without one. The original crashes
        // on a multiline tag without props under `multiprop`.
        let Some(first) = element.attributes.first() else { return };
        let first = first.span();
        let count = element.attributes.len();
        let multiline = !is_same_line(ctx, element.span.start, element.span.end);
        let first_on_tag_line = is_same_line(ctx, element.span.start, first.start);

        let wants_new_line = match mode {
            Mode::Always => true,
            Mode::Never => false,
            Mode::Multiline => multiline,
            Mode::MultilineMultiprop => multiline && count > 1,
            Mode::Multiprop => count > 1,
        };

        if wants_new_line {
            if first_on_tag_line {
                let name_end = element
                    .type_arguments
                    .as_ref()
                    .map_or_else(|| element.name.span().end, |arguments| arguments.span.end);
                ctx.diagnostic_with_fix(
                    OxcDiagnostic::warn("Property should be placed on a new line")
                        .with_label(first),
                    |fixer| fixer.replace(Span::new(name_end, first.start), "\n"),
                );
            }
        } else if (mode == Mode::Never || (mode == Mode::Multiprop && multiline))
            && !first_on_tag_line
        {
            // This fix counts from the tag name, so it also removes type arguments
            let name_end = element.name.span().end;
            ctx.diagnostic_with_fix(
                OxcDiagnostic::warn(
                    "Property should be placed on the same line as the component declaration",
                )
                .with_label(first),
                |fixer| fixer.replace(Span::new(name_end, first.start), " "),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<JsxFirstPropNewLine>();
}
