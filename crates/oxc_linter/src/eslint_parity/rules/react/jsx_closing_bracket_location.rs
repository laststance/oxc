use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode, context::LintContext, eslint_parity::utils::react_jsx::leading_whitespace, rule::Rule,
};

#[derive(Debug, Clone)]
pub struct JsxClosingBracketLocation(Box<Places>);

/// Where the bracket goes, for both kinds of tag. `None` turns that kind off.
#[derive(Debug, Clone, Copy)]
struct Places {
    non_empty: Option<Location>,
    self_closing: Option<Location>,
}

impl Default for JsxClosingBracketLocation {
    fn default() -> Self {
        let location = Some(Location::TagAligned);
        Self(Box::new(Places { non_empty: location, self_closing: location }))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
enum Location {
    AfterProps,
    PropsAligned,
    TagAligned,
    LineAligned,
}

/// A location, or `false` for any place.
#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(untagged)]
enum Setting {
    Location(Location),
    Off(#[expect(dead_code, reason = "read only to accept `false`")] bool),
}

impl Setting {
    /// The location to check for, if any.
    fn location(self) -> Option<Location> {
        match self {
            Self::Location(location) => Some(location),
            Self::Off(_) => None,
        }
    }
}

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
struct Options {
    /// Sets both kinds of tag.
    location: Option<Location>,
    /// For a tag with a closing tag.
    non_empty: Option<Setting>,
    /// For a tag that ends in `/>`.
    self_closing: Option<Setting>,
}

/// The option is a location for both kinds of tag, or an object.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(untagged)]
enum Config {
    Location(Location),
    Options(Options),
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Enforces where the `>` or `/>` of a multiline tag goes.
    ///
    /// ### Why is this bad?
    ///
    /// A bracket in a changing place hides where a tag ends.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <Hello
    ///   foo="bar"
    ///   />;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <Hello
    ///   foo="bar"
    /// />;
    /// ```
    JsxClosingBracketLocation,
    react,
    style,
    tokens,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Enforce the location of the closing bracket in JSX.",
);

impl Rule for JsxClosingBracketLocation {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        let Self(mut places) = Self::default();
        if let Some(option) = value.get(0) {
            match serde_json::from_value(option.clone())? {
                Config::Location(location) => {
                    places.non_empty = Some(location);
                    places.self_closing = Some(location);
                }
                Config::Options(options) => {
                    if let Some(location) = options.location {
                        places.non_empty = Some(location);
                        places.self_closing = Some(location);
                    }
                    if let Some(setting) = options.non_empty {
                        places.non_empty = setting.location();
                    }
                    if let Some(setting) = options.self_closing {
                        places.self_closing = setting.location();
                    }
                }
            }
        }
        Ok(Self(places))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXOpeningElement(element) = node.kind() else { return };
        let AstKind::JSXElement(parent) = ctx.nodes().parent_kind(node.id()) else { return };
        let self_closing = parent.closing_element.is_none();
        let source_code = ctx.source_code();
        let tokens = source_code.tokens_in(element.span);
        let Some(bracket) = tokens.iter().rev().nth(usize::from(self_closing)) else { return };
        let closing = bracket.start();
        let line = |offset| source_code.line_of(offset);
        let opening = element.span.start;
        let name = element.name.span();
        let last_prop = element.attributes.last().map(GetSpan::span);

        // `None` stands for the two places that no option names: after the tag name, or turned off
        let expected = match last_prop {
            None => None,
            Some(prop) if line(opening) == line(prop.end) => Some(Location::AfterProps),
            Some(_) if self_closing => self.0.self_closing,
            Some(_) => self.0.non_empty,
        };
        let column = match (expected, last_prop) {
            (Some(Location::PropsAligned), Some(prop)) => Some(source_code.column_of(prop.start)),
            (Some(Location::TagAligned), _) => Some(source_code.column_of(opening)),
            (Some(Location::LineAligned), _) => {
                Some(leading_whitespace(&source_code, opening).chars().count())
            }
            _ => None,
        };
        let correct = match (expected, last_prop) {
            (_, None) => line(name.start) == line(closing),
            (Some(Location::AfterProps), Some(prop)) => line(prop.end) == line(closing),
            (None, _) => true,
            _ => column == Some(source_code.column_of(closing)),
        };
        let starts_with_tab = |offset| leading_whitespace(&source_code, offset).starts_with('\t');
        let same_indentation = expected != Some(Location::TagAligned)
            || starts_with_tab(opening) == starts_with_tab(closing);
        if correct && same_indentation {
            return;
        }

        let location = match (expected, last_prop) {
            (_, None) => "placed after the opening tag",
            (Some(Location::AfterProps), _) => "placed after the last prop",
            (Some(Location::PropsAligned), _) => "aligned with the last prop",
            (Some(Location::TagAligned), _) => "aligned with the opening tag",
            (Some(Location::LineAligned), _) => "aligned with the line containing the opening tag",
            (None, _) => return,
        };
        let details = column.map_or_else(String::new, |column| {
            let next_line = last_prop.is_some_and(|prop| line(prop.end) == line(closing));
            let suffix = if next_line { " on the next line)" } else { ")" };
            format!(" (expected column {}{suffix}", column + 1)
        });
        let message = format!("The closing bracket must be {location}{details}");

        ctx.diagnostic_with_fix(OxcDiagnostic::warn(message).with_label(bracket.span()), |fixer| {
            let tag_end = if self_closing { "/>" } else { ">" };
            // The first of these counts from the name, so it also removes type arguments
            let Some(prop) = last_prop else {
                return fixer.replace(Span::new(name.end, element.span.end), format!(" {tag_end}"));
            };
            let span = Span::new(prop.end, element.span.end);
            let Some(column) = column else { return fixer.replace(span, tag_end) };
            let aligned_with =
                if expected == Some(Location::PropsAligned) { prop.start } else { opening };
            let mut indent = leading_whitespace(&source_code, aligned_with).to_string();
            let length = indent.chars().count();
            // Off by one in the original: one missing column is not filled
            if length + 1 < column {
                indent.push_str(&" ".repeat(column - length));
            }
            fixer.replace(span, format!("\n{indent}{tag_end}"))
        });
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<JsxClosingBracketLocation>();
}
