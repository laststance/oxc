use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{AstKind, ast::JSXAttributeItem};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct JsxEqualsSpacing(Mode);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Mode {
    /// Require spaces around `=`.
    Always,
    /// Disallow spaces around `=`.
    #[default]
    Never,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Enforces or disallows spaces around equal signs in JSX attributes.
    ///
    /// ### Why is this bad?
    ///
    /// Mixed spacing around `=` makes a list of attributes harder to scan.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// <!-- oxfmt-ignore-start -->
    /// ```jsx
    /// <Hello name = {firstName} />;
    /// ```
    /// <!-- oxfmt-ignore-end -->
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <Hello name={firstName} />;
    /// ```
    JsxEqualsSpacing,
    react,
    style,
    tokens,
    fix = fix,
    config = Mode,
    version = "1.100.0",
    short_description = "Enforce or disallow spaces around equal signs in JSX attributes.",
);

impl Rule for JsxEqualsSpacing {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Mode>>(value).map(|mode| Self(mode.into_inner()))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXOpeningElement(element) = node.kind() else { return };
        for item in &element.attributes {
            // A spread and a bare name have no `=`
            let JSXAttributeItem::Attribute(attribute) = item else { continue };
            let Some(value) = &attribute.value else { continue };
            let (name, value) = (attribute.name.span(), value.span());
            let source_code = ctx.source_code();
            let Some(equal) = source_code.token_after(name.end) else { continue };
            let equal = equal.span();
            let spaced_before = source_code.is_space_between(name.end, equal.start);
            let spaced_after = source_code.is_space_between(equal.end, value.start);
            let report = |message: &'static str| OxcDiagnostic::warn(message).with_label(equal);

            match self.0 {
                Mode::Never => {
                    if spaced_before {
                        ctx.diagnostic_with_fix(
                            report("There should be no space before '='"),
                            |fixer| fixer.delete_range(Span::new(name.end, equal.start)),
                        );
                    }
                    if spaced_after {
                        ctx.diagnostic_with_fix(
                            report("There should be no space after '='"),
                            |fixer| fixer.delete_range(Span::new(equal.end, value.start)),
                        );
                    }
                }
                Mode::Always => {
                    if !spaced_before {
                        ctx.diagnostic_with_fix(
                            report("A space is required before '='"),
                            |fixer| fixer.insert_text_before_range(equal, " "),
                        );
                    }
                    if !spaced_after {
                        ctx.diagnostic_with_fix(report("A space is required after '='"), |fixer| {
                            fixer.insert_text_after_range(equal, " ")
                        });
                    }
                }
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<JsxEqualsSpacing>();
}
