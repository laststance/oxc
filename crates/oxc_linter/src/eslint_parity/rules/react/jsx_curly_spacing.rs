use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Token;
use oxc_span::Span;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::{
        SourceCode,
        source_code::{is_line_break, is_whitespace},
        utils::eslint_spacing::token_or_comment_value,
    },
    rule::Rule,
};

#[derive(Debug, Clone)]
pub struct JsxCurlySpacing(Box<Settings>);

/// What to check in attributes and in children. `None` checks nothing.
#[derive(Debug, Clone, Copy)]
struct Settings {
    attributes: Option<Braces>,
    children: Option<Braces>,
}

#[derive(Debug, Clone, Copy)]
struct Braces {
    when: When,
    allow_multiline: bool,
    object_literals: When,
}

impl Default for JsxCurlySpacing {
    fn default() -> Self {
        Self::from(Basic::default(), None, None)
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum When {
    Always,
    #[default]
    Never,
}

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(default, rename_all = "camelCase")]
struct Spacing {
    /// For braces around an object literal. Defaults to `when`.
    object_literals: Option<When>,
}

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(default, rename_all = "camelCase")]
struct Basic {
    /// Whether braces have spaces inside.
    when: Option<When>,
    /// Whether a line break may follow `{` or precede `}`.
    allow_multiline: Option<bool>,
    spacing: Option<Spacing>,
}

/// Settings for one kind of place, or whether to check it at all.
#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(untagged)]
enum Place {
    Enabled(bool),
    Basic(Basic),
}

/// The first option as an object.
#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default)]
struct Options {
    #[serde(flatten)]
    basic: Basic,
    attributes: Option<Place>,
    children: Option<Place>,
}

/// The first option, `"always"`, `"never"` or an object.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(untagged)]
enum Config {
    When(When),
    Options(Options),
}

impl JsxCurlySpacing {
    /// Fills in what one kind of place does not set from the settings for both.
    fn from(basic: Basic, attributes: Option<Place>, children: Option<Place>) -> Self {
        let when = basic.when.unwrap_or_default();
        let allow_multiline = basic.allow_multiline.unwrap_or(true);
        let object_literals = basic.spacing.and_then(|spacing| spacing.object_literals);
        let braces = |place: Place| {
            let own = match place {
                Place::Enabled(false) => return None,
                Place::Enabled(true) => Basic::default(),
                Place::Basic(own) => own,
            };
            let when = own.when.unwrap_or(when);
            Some(Braces {
                when,
                allow_multiline: own.allow_multiline.unwrap_or(allow_multiline),
                object_literals: own
                    .spacing
                    .and_then(|spacing| spacing.object_literals)
                    .or(object_literals)
                    .unwrap_or(when),
            })
        };
        Self(Box::new(Settings {
            attributes: braces(attributes.unwrap_or(Place::Enabled(true))),
            children: braces(children.unwrap_or(Place::Enabled(false))),
        }))
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Enforces or disallows spaces inside the curly braces of JSX.
    ///
    /// ### Why is this bad?
    ///
    /// Mixed spacing inside braces is inconsistent.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// <!-- oxfmt-ignore-start -->
    /// ```jsx
    /// <Hello name={ firstname } />;
    /// ```
    /// <!-- oxfmt-ignore-end -->
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <Hello name={firstname} />;
    /// ```
    JsxCurlySpacing,
    react,
    style,
    tokens,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Enforce spacing inside curly braces in JSX.",
);

/// `text.replace(/^\s+/gm, '')`: removes the whitespace at the start of the text and of each line.
fn trim_line_starts(text: &str) -> String {
    let mut result = String::new();
    let mut at_line_start = true;
    let mut removing = false;
    for char in text.chars() {
        removing = is_whitespace(char) && (removing || at_line_start);
        if !removing {
            result.push(char);
        }
        at_line_start = is_line_break(char);
    }
    result
}

/// `text.replace(/\s+$/gm, '')`: removes whitespace that ends a line or the text. Within a run of
/// whitespace, the last line break and what follows it stay.
fn trim_line_ends(text: &str) -> String {
    let mut result = String::new();
    let mut rest = text;
    while let Some(start) = rest.find(is_whitespace) {
        result.push_str(&rest[..start]);
        let tail = &rest[start..];
        let length = tail.find(|char| !is_whitespace(char)).unwrap_or(tail.len());
        // How far a match can reach from a position: to the end, or to a line break
        let reach = |from: usize| {
            if length == tail.len() {
                return Some(length);
            }
            tail[..length].rfind(is_line_break).filter(|at| *at > from)
        };
        let mut from = 0;
        while from < length {
            if let Some(end) = reach(from) {
                from = end;
                if end == length {
                    break;
                }
            } else {
                let char = tail[from..].chars().next().unwrap_or_default();
                result.push(char);
                from += char.len_utf8();
            }
        }
        rest = &tail[length..];
    }
    result.push_str(rest);
    result
}

/// One brace and what stands next to it on the inner side.
struct Side<'c, 'a, 'd> {
    brace: &'c Token,
    source_code: &'d SourceCode<'c>,
    ctx: &'d LintContext<'a>,
}

impl Side<'_, '_, '_> {
    fn diagnostic(&self, text: &str) -> OxcDiagnostic {
        let brace = self.source_code.value(self.brace);
        OxcDiagnostic::warn(format!("{text} '{brace}'")).with_label(self.brace.span())
    }

    /// Reports `{` or `}` for a line break on its inner side.
    fn line_break(&self, opening: bool, when: When) {
        let source_code = self.source_code;
        let brace = self.brace.span();
        if opening {
            let diagnostic = self.diagnostic("There should be no newline after");
            let Some(next) = source_code.token_after(brace.end) else { return };
            let gap = Span::new(brace.end, next.start());
            self.ctx.diagnostic_with_fix(diagnostic, |fixer| {
                let mut text = trim_line_starts(source_code.text_of(gap));
                if when == When::Always {
                    text.push(' ');
                }
                fixer.replace(gap, text)
            });
        } else {
            let diagnostic = self.diagnostic("There should be no newline before");
            let Some(previous) = source_code.token_before(brace.start) else { return };
            let gap = Span::new(previous.end(), brace.start);
            self.ctx.diagnostic_with_fix(diagnostic, |fixer| {
                let mut text = trim_line_ends(source_code.text_of(gap));
                if when == When::Always {
                    text.insert(0, ' ');
                }
                fixer.replace(gap, text)
            });
        }
    }

    /// Reports `{` or `}` for a space on its inner side. Comments stay.
    fn space(&self, opening: bool) {
        let source_code = self.source_code;
        let brace = self.brace.span();
        if opening {
            let diagnostic = self.diagnostic("There should be no space after");
            let Some(next) = source_code.token_after(brace.end) else { return };
            let to = source_code
                .comments_after(brace.end)
                .first()
                .map_or_else(|| next.start(), |comment| comment.span.start.min(next.start()));
            let gap = Span::new(brace.end, to);
            self.ctx.diagnostic_with_fix(diagnostic, |fixer| {
                fixer.replace(gap, trim_line_starts(source_code.text_of(gap)))
            });
        } else {
            let diagnostic = self.diagnostic("There should be no space before");
            let Some(previous) = source_code.token_before(brace.start) else { return };
            // The original takes the first comment before the brace, not the last
            let from = source_code
                .comments_before(brace.start)
                .first()
                .map_or_else(|| previous.end(), |comment| comment.span.end.max(previous.end()));
            let gap = Span::new(from, brace.start);
            self.ctx.diagnostic_with_fix(diagnostic, |fixer| {
                fixer.replace(gap, trim_line_ends(source_code.text_of(gap)))
            });
        }
    }

    /// Reports `{` or `}` for a missing space.
    fn required(&self, opening: bool) {
        let brace = self.brace.span();
        if opening {
            self.ctx.diagnostic_with_fix(self.diagnostic("A space is required after"), |fixer| {
                fixer.insert_text_after_range(brace, " ")
            });
        } else {
            self.ctx.diagnostic_with_fix(self.diagnostic("A space is required before"), |fixer| {
                fixer.insert_text_before_range(brace, " ")
            });
        }
    }
}

impl Rule for JsxCurlySpacing {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        let Some(first) = value.get(0) else { return Ok(Self::default()) };
        Ok(match serde_json::from_value(first.clone())? {
            Config::When(when) => {
                // The second option only counts after `"always"` or `"never"`
                let mut basic: Basic = match value.get(1) {
                    Some(second) => serde_json::from_value(second.clone())?,
                    None => Basic::default(),
                };
                basic.when = basic.when.or(Some(when));
                Self::from(basic, None, None)
            }
            Config::Options(options) => {
                Self::from(options.basic, options.attributes, options.children)
            }
        })
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let (span, braces) = match node.kind() {
            AstKind::JSXExpressionContainer(container) => {
                let in_children = matches!(
                    ctx.nodes().parent_kind(node.id()),
                    AstKind::JSXElement(_) | AstKind::JSXFragment(_)
                );
                let braces = if in_children { self.0.children } else { self.0.attributes };
                (container.span, braces)
            }
            AstKind::JSXSpreadAttribute(spread) => (spread.span, self.0.attributes),
            _ => return,
        };
        let Some(braces) = braces else { return };
        let source_code = ctx.source_code();
        let tokens = source_code.tokens_in(span);
        let (Some(first), Some(last)) = (tokens.first(), tokens.last()) else { return };
        let (Some(second), Some(penultimate)) = (
            source_code.token_or_comment_after(first.end()),
            source_code.token_or_comment_before(last.start()),
        ) else {
            return;
        };
        // A comment that holds only `{` also counts as an object literal
        let is_object = token_or_comment_value(&source_code, second) == "{";
        let when = if is_object { braces.object_literals } else { braces.when };
        let side = |brace| Side { brace, source_code: &source_code, ctx };
        let has_space = |start, end| source_code.is_space_between(start, end);
        let is_multiline = |start, end| !source_code.is_same_line(start, end);

        let (opening, closing) = (side(first), side(last));
        let after = (first.end(), second.start);
        let before = (penultimate.end, last.start());
        for (side, is_opening, (start, end)) in [(opening, true, after), (closing, false, before)] {
            match when {
                When::Always => {
                    if !has_space(start, end) {
                        side.required(is_opening);
                    } else if !braces.allow_multiline && is_multiline(start, end) {
                        side.line_break(is_opening, when);
                    }
                }
                When::Never => {
                    if is_multiline(start, end) {
                        if !braces.allow_multiline {
                            side.line_break(is_opening, when);
                        }
                    } else if has_space(start, end) {
                        side.space(is_opening);
                    }
                }
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<JsxCurlySpacing>();
}
