use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{ArrayAssignmentTargetElement, ArrayExpressionElement, ArrayPatternElement},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::{Kind, Token};
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::SourceCode,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct ArrayElementNewline(Box<Config>);

/// One setting for arrays and patterns, or one for each.
#[derive(Debug, Clone, Deserialize)]
#[serde(from = "Option<OptionValue>")]
pub struct Config {
    /// `None` means that this kind of node is not checked.
    array_expression: Option<Breaks>,
    array_pattern: Option<Breaks>,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum OptionValue {
    Keyword(Keyword),
    Object(Box<Object>),
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Keyword {
    /// Require a line break between elements.
    Always,
    /// Disallow line breaks between elements.
    Never,
    /// Require line breaks between all elements, or between none.
    Consistent,
}

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default)]
pub struct Object {
    /// Require line breaks if an element spans several lines.
    multiline: Option<bool>,
    /// Require line breaks from this number of elements on.
    #[serde(rename = "minItems")]
    min_items: Option<u64>,
    #[serde(rename = "ArrayExpression")]
    array_expression: Option<OptionValue>,
    #[serde(rename = "ArrayPattern")]
    array_pattern: Option<OptionValue>,
}

#[derive(Debug, Clone, Copy)]
pub struct Breaks {
    multiline: bool,
    min_items: u64,
    consistent: bool,
}

impl From<&OptionValue> for Breaks {
    fn from(value: &OptionValue) -> Self {
        let off = Self { multiline: false, min_items: u64::MAX, consistent: false };
        match value {
            OptionValue::Keyword(Keyword::Always) => Self { min_items: 0, ..off },
            OptionValue::Keyword(Keyword::Never) => off,
            OptionValue::Keyword(Keyword::Consistent) => Self { consistent: true, ..off },
            OptionValue::Object(object) if object.min_items == Some(0) => {
                Self { min_items: 0, ..off }
            }
            OptionValue::Object(object) => Self {
                multiline: object.multiline.unwrap_or(false),
                min_items: object.min_items.unwrap_or(u64::MAX),
                consistent: false,
            },
        }
    }
}

impl From<Option<OptionValue>> for Config {
    fn from(value: Option<OptionValue>) -> Self {
        if let Some(OptionValue::Object(object)) = &value
            && (object.array_expression.is_some() || object.array_pattern.is_some())
        {
            return Self {
                array_expression: object.array_expression.as_ref().map(Breaks::from),
                array_pattern: object.array_pattern.as_ref().map(Breaks::from),
            };
        }
        // The default is `always`
        let breaks = value
            .as_ref()
            .map_or_else(|| Breaks::from(&OptionValue::Keyword(Keyword::Always)), Breaks::from);
        Self { array_expression: Some(breaks), array_pattern: Some(breaks) }
    }
}

impl Default for Config {
    fn default() -> Self {
        Self::from(None)
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Enforces line breaks between the elements of an array.
    ///
    /// ### Why is this bad?
    ///
    /// Arrays laid out in different ways are harder to read and give noisy diffs.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// const list = [1, 2];
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// <!-- oxfmt-ignore-start -->
    /// ```js
    /// const list = [1,
    ///   2];
    /// ```
    /// <!-- oxfmt-ignore-end -->
    ArrayElementNewline,
    eslint,
    style,
    tokens,
    fix = fix,
    config = OptionValue,
    version = "1.100.0",
    short_description = "Enforce line breaks after each array element.",
);

impl Rule for ArrayElementNewline {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let (breaks, elements) = match node.kind() {
            AstKind::ArrayExpression(array) => (
                self.0.array_expression,
                array
                    .elements
                    .iter()
                    .map(|element| match element {
                        ArrayExpressionElement::Elision(_) => None,
                        // ESTree has no parentheses, so an element ends inside them
                        _ => Some(element.as_expression().map_or_else(
                            || element.span(),
                            |expression| expression.without_parentheses().span(),
                        )),
                    })
                    .collect::<Vec<_>>(),
            ),
            AstKind::ArrayPattern(pattern) => (
                self.0.array_pattern,
                pattern
                    .elements
                    .iter()
                    .map(|element| match element {
                        ArrayPatternElement::Elision(_) => None,
                        _ => Some(element.span()),
                    })
                    .chain(pattern.rest.iter().map(|rest| Some(rest.span)))
                    .collect(),
            ),
            AstKind::ArrayAssignmentTarget(target) => (
                self.0.array_pattern,
                target
                    .elements
                    .iter()
                    .map(|element| match element {
                        ArrayAssignmentTargetElement::Elision(_) => None,
                        _ => Some(element.span()),
                    })
                    .chain(target.rest.iter().map(|rest| Some(rest.span)))
                    .collect(),
            ),
            _ => return,
        };
        let Some(breaks) = breaks else { return };
        check(breaks, &elements, ctx);
    }
}

/// The tokens around the comma between two elements.
fn around_comma<'c>(
    source_code: &SourceCode<'c>,
    previous: Span,
    element: Span,
) -> Option<(&'c Token, &'c Token)> {
    let comma = source_code.token_after_of(previous.end, Kind::Comma)?;
    if comma.end() > element.start {
        return None;
    }
    source_code.token_before(comma.start()).zip(source_code.token_after(comma.end()))
}

fn check(breaks: Breaks, elements: &[Option<Span>], ctx: &LintContext) {
    let source_code = ctx.source_code();
    // Each pair of neighbors that are no holes
    let pairs: Vec<_> = elements
        .windows(2)
        .filter_map(|pair| around_comma(&source_code, pair[0]?, pair[1]?))
        .collect();
    let is_broken =
        |last: &Token, first: &Token| !source_code.is_same_line(last.end(), first.start());

    let has_multiline_element = breaks.multiline
        && elements
            .iter()
            .flatten()
            .any(|element| !source_code.is_same_line(element.start, element.end));
    let line_breaks = pairs.iter().filter(|(last, first)| is_broken(last, first)).count();
    let needs_breaks = elements.len() as u64 >= breaks.min_items
        || has_multiline_element
        || (breaks.consistent && line_breaks > 0 && line_breaks < elements.len());

    for (last, first) in pairs {
        if needs_breaks && !is_broken(last, first) {
            report_missing(&source_code, first, ctx);
        } else if !needs_breaks && is_broken(last, first) {
            report_unexpected(&source_code, first, ctx);
        }
    }
}

fn report_missing(source_code: &SourceCode, token: &Token, ctx: &LintContext) {
    let Some(before) = source_code.token_or_comment_before(token.start()) else { return };
    let gap = Span::new(before.end, token.start());
    ctx.diagnostic_with_fix(
        OxcDiagnostic::warn("There should be a linebreak after this element.").with_label(gap),
        |fixer| fixer.replace(gap, "\n"),
    );
}

fn report_unexpected(source_code: &SourceCode, token: &Token, ctx: &LintContext) {
    let Some(before) = source_code.token_or_comment_before(token.start()) else { return };
    let gap = Span::new(before.end, token.start());
    let diagnostic = OxcDiagnostic::warn("There should be no linebreak here.").with_label(gap);
    let is_comment = |span: Span| {
        let text = source_code.text_of(span);
        text.starts_with("//") || text.starts_with("/*")
    };
    let fix = if is_comment(before) {
        None
    } else if !source_code.is_same_line(before.end, token.start()) {
        Some((gap, " "))
    } else {
        // The comma leads its line, so the break before the comma goes
        source_code
            .token_or_comment_before(before.start)
            .filter(|two_before| !is_comment(*two_before))
            .map(|two_before| (Span::new(two_before.end, before.start), ""))
    };
    match fix {
        Some((range, text)) => {
            ctx.diagnostic_with_fix(diagnostic, |fixer| fixer.replace(range, text));
        }
        None => ctx.diagnostic(diagnostic),
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<ArrayElementNewline>();
}
