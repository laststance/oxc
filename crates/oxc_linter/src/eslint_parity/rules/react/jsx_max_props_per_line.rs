use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{AstKind, ast::JSXAttributeItem};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::react_jsx::{attribute_name_data, is_same_line},
    rule::{DefaultRuleConfig, Rule},
};

/// The most props on a line, for a tag on one line and for a tag over several.
#[derive(Debug, Clone)]
pub struct JsxMaxPropsPerLine(Box<Limits>);

#[derive(Debug, Clone, Copy)]
struct Limits {
    single: f64,
    multi: f64,
}

impl Default for JsxMaxPropsPerLine {
    fn default() -> Self {
        Self(Box::new(Limits::from(Config::default())))
    }
}

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default)]
struct Config {
    /// One limit for all tags, or one for each kind of tag. Without it the limit is one.
    maximum: Option<Maximum>,
    /// Whether a number as `maximum` also counts for a tag on one line.
    when: Option<When>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum When {
    Always,
    Multiline,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(untagged)]
enum Maximum {
    All(f64),
    PerKind(PerKind),
}

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default)]
struct PerKind {
    /// Limit for a tag on one line.
    single: Option<f64>,
    /// Limit for a tag over several lines.
    multi: Option<f64>,
}

impl From<Config> for Limits {
    fn from(config: Config) -> Self {
        // As in JavaScript, zero counts as not set
        let limit = |value: Option<f64>| value.filter(|value| *value != 0.0);
        match config.maximum {
            Some(Maximum::PerKind(kinds)) => Self {
                single: limit(kinds.single).unwrap_or(f64::INFINITY),
                multi: limit(kinds.multi).unwrap_or(f64::INFINITY),
            },
            maximum => {
                let all = match maximum {
                    Some(Maximum::All(all)) if all != 0.0 => all,
                    _ => 1.0,
                };
                let single = if config.when == Some(When::Multiline) { f64::INFINITY } else { all };
                Self { single, multi: all }
            }
        }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Limits how many props a JSX tag has on one line.
    ///
    /// ### Why is this bad?
    ///
    /// A long line of props is hard to read and to compare in a diff.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <Hello first="John" last="Smith" />;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <Hello
    ///   first="John"
    ///   last="Smith"
    /// />;
    /// ```
    JsxMaxPropsPerLine,
    react,
    style,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Enforce a maximum number of props per line in JSX.",
);

/// The name of a prop as the message gives it. The rule calls it for the first prop over the limit.
fn prop_name<'a>(item: &JSXAttributeItem<'a>, ctx: &LintContext<'a>) -> &'a str {
    match item {
        JSXAttributeItem::Attribute(attribute) => attribute_name_data(&attribute.name),
        JSXAttributeItem::SpreadAttribute(spread) => {
            ctx.source_range(spread.argument.without_parentheses().span())
        }
    }
}

impl Rule for JsxMaxPropsPerLine {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner().into())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXOpeningElement(element) = node.kind() else { return };
        let attributes = &element.attributes;
        if attributes.is_empty() {
            return;
        }
        let limit = if is_same_line(ctx, element.span.start, element.span.end) {
            self.0.single
        } else {
            self.0.multi
        };
        #[expect(clippy::cast_precision_loss, reason = "a tag has far fewer than 2^52 props")]
        let is_over = |count: usize| count as f64 > limit;
        if !is_over(attributes.len()) {
            return;
        }
        // Only a whole number indexes a prop. The original crashes on a fraction.
        if limit.fract() != 0.0 {
            return;
        }
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a whole number below the count of props"
        )]
        let limit = limit as usize;

        // Props share a line if one starts where the one before ends
        let lines =
            attributes.chunk_by(|last, next| is_same_line(ctx, last.span().end, next.span().start));
        for line in lines {
            let Some(extra) = line.get(limit) else { continue };
            let message = format!("Prop `{}` must be placed on a new line", prop_name(extra, ctx));
            ctx.diagnostic_with_fix(
                OxcDiagnostic::warn(message).with_label(extra.span()),
                |fixer| {
                    let text = line
                        .chunks(limit)
                        .map(|props| {
                            let texts: Vec<&str> =
                                props.iter().map(|prop| ctx.source_range(prop.span())).collect();
                            texts.join(" ")
                        })
                        .collect::<Vec<_>>()
                        .join("\n");
                    let span = Span::new(line[0].span().start, line[line.len() - 1].span().end);
                    fixer.replace(span, text)
                },
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<JsxMaxPropsPerLine>();
}
