use schemars::JsonSchema;
use serde::Deserialize;
use unicode_segmentation::UnicodeSegmentation;

use oxc_ast::{
    AstKind,
    ast::{ObjectExpression, ObjectProperty, ObjectPropertyKind, PropertyKey},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::{Kind, Token};
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::{SourceCode, source_code::is_whitespace},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct KeySpacing(Box<Options>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct Config {
    /// Aligns the colons or the values of neighboring lines.
    align: Option<Align>,
    /// Whether extra spaces are allowed.
    mode: Option<Mode>,
    /// Whether a space stands before the colon. Defaults to `false`.
    before_colon: Option<bool>,
    /// Whether a space stands after the colon. Defaults to `true`.
    after_colon: Option<bool>,
    /// Options for objects on one line.
    single_line: Option<LineConfig>,
    /// Options for objects on several lines.
    multi_line: Option<LineConfig>,
}

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct LineConfig {
    align: Option<Align>,
    mode: Option<Mode>,
    before_colon: Option<bool>,
    after_colon: Option<bool>,
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(untagged)]
enum Align {
    On(AlignOn),
    Options(AlignOptions),
}

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct AlignOptions {
    on: Option<AlignOn>,
    mode: Option<Mode>,
    before_colon: Option<bool>,
    after_colon: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum AlignOn {
    Colon,
    Value,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Mode {
    /// Exactly the expected number of spaces.
    #[default]
    Strict,
    /// At least the expected number of spaces.
    Minimum,
}

/// Expected spaces around a colon.
///
/// `None` stands for an option that the original leaves undefined. Its comparisons then see `NaN`,
/// so they never report.
#[derive(Debug, Default, Clone, Copy)]
struct Spacing {
    mode: Mode,
    before_colon: Option<i64>,
    after_colon: Option<i64>,
}

#[derive(Debug, Default, Clone)]
struct Options {
    single_line: Spacing,
    multi_line: Spacing,
    align: Option<(Option<AlignOn>, Spacing)>,
}

impl Spacing {
    fn new(mode: Option<Mode>, before_colon: Option<bool>, after_colon: Option<bool>) -> Self {
        Self {
            mode: mode.unwrap_or_default(),
            before_colon: Some(i64::from(before_colon.unwrap_or(false))),
            after_colon: Some(i64::from(after_colon.unwrap_or(true))),
        }
    }
}

impl From<Config> for Options {
    fn from(config: Config) -> Self {
        let whole = LineConfig {
            align: config.align,
            mode: config.mode,
            before_colon: config.before_colon,
            after_colon: config.after_colon,
        };
        let spacing =
            |line: &LineConfig| Spacing::new(line.mode, line.before_colon, line.after_colon);
        let multi = config.multi_line.as_ref().unwrap_or(&whole);
        let multi_line = spacing(multi);
        let align = if let Some(Align::Options(align)) = config.align {
            let spacing = Spacing::new(align.mode, align.before_colon, align.after_colon);
            Some((Some(align.on.unwrap_or(AlignOn::Colon)), spacing))
        } else {
            match multi.align {
                Some(Align::On(on)) => Some((Some(on), multi_line)),
                // The original forgets the defaults for this shape
                Some(Align::Options(align)) => Some((
                    align.on,
                    Spacing {
                        mode: align.mode.unwrap_or(multi_line.mode),
                        before_colon: align.before_colon.map(i64::from),
                        after_colon: align.after_colon.map(i64::from),
                    },
                )),
                None => None,
            }
        };
        let single_line = spacing(config.single_line.as_ref().unwrap_or(&whole));
        Self { single_line, multi_line, align }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Enforces the spacing between keys and values in object literals.
    ///
    /// ### Why is this bad?
    ///
    /// Object literals are easier to scan when every colon has the same spaces around it.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// <!-- oxfmt-ignore-start -->
    /// ```js
    /// var obj = { foo:42 };
    /// var bar = { baz : 52 };
    /// ```
    /// <!-- oxfmt-ignore-end -->
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// var obj = { foo: 42 };
    /// ```
    KeySpacing,
    eslint,
    style,
    tokens,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Enforce consistent spacing between keys and values in object literal properties.",
);

impl Rule for KeySpacing {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner().into())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let source_code = ctx.source_code();
        let checker = Checker { options: &self.0, source_code: &source_code, ctx };
        if let Some((on, spacing)) = self.0.align {
            // With alignment the original skips patterns
            if let AstKind::ObjectExpression(object) = node.kind() {
                checker.check_object(object, on, spacing);
            }
            return;
        }
        let property = match node.kind() {
            AstKind::ObjectProperty(property) => Property::from_object_property(property),
            // The original looks for a colon in methods too, and finds one in a comment
            AstKind::ObjectMethodProperty(property) => Property {
                span: property.span,
                key: &property.key,
                value_start: property.value.span.start,
            },
            AstKind::BindingProperty(property) => Property {
                span: property.span,
                key: &property.key,
                value_start: property.value.span().start,
            },
            AstKind::AssignmentTargetPropertyProperty(property) => Property {
                span: property.span,
                key: &property.name,
                value_start: property.binding.span().start,
            },
            _ => return,
        };
        let parent = ctx.nodes().parent_node(node.id());
        let mut parent_span = parent.span();
        if matches!(parent.kind(), AstKind::ObjectPattern(_)) {
            // ESTree counts the type annotation as a part of the pattern
            let annotation = match ctx.nodes().parent_kind(parent.id()) {
                AstKind::VariableDeclarator(declarator) => &declarator.type_annotation,
                AstKind::FormalParameter(parameter) => &parameter.type_annotation,
                AstKind::CatchParameter(parameter) => &parameter.type_annotation,
                _ => &None,
            };
            if let Some(annotation) = annotation {
                parent_span = parent_span.merge(annotation.span);
            }
        }
        checker.check_property(&property, checker.spacing_for(parent_span));
    }
}

/// The parts that all kinds of properties share.
struct Property<'a, 'b> {
    pub span: Span,
    pub key: &'b PropertyKey<'a>,
    pub value_start: u32,
}

impl<'a, 'b> Property<'a, 'b> {
    fn from_object_property(property: &'b ObjectProperty<'a>) -> Self {
        Self {
            span: property.span,
            key: &property.key,
            value_start: property.value.without_parentheses().span().start,
        }
    }

    /// The key without `[]`. ESTree has no node for parentheses, so they do not count either.
    fn key_span(&self) -> Span {
        self.key.as_expression().map_or(self.key.span(), |key| key.without_parentheses().span())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Key,
    Value,
}

struct Checker<'a, 'c> {
    pub options: &'c Options,
    pub source_code: &'c SourceCode<'c>,
    pub ctx: &'c LintContext<'a>,
}

impl Checker<'_, '_> {
    fn is_single_line(&self, span: Span) -> bool {
        self.source_code.is_same_line(span.start, span.end)
    }

    fn spacing_for(&self, object: Span) -> Spacing {
        if self.is_single_line(object) { self.options.single_line } else { self.options.multi_line }
    }

    fn colon(&self, property: &Property) -> Option<&Token> {
        self.source_code.token_after_of(property.key_span().end, Kind::Colon)
    }

    fn check_object(&self, object: &ObjectExpression, on: Option<AlignOn>, spacing: Spacing) {
        if self.is_single_line(object.span) {
            for property in object.properties.iter().filter_map(key_value_property) {
                self.check_property(&property, self.options.single_line);
            }
            return;
        }
        for group in self.groups(&object.properties) {
            let properties: Vec<_> = group.iter().filter_map(key_value_property).collect();
            let (Some(first), Some(last)) = (properties.first(), properties.last()) else {
                continue;
            };
            if self.source_code.is_same_line(first.span.start, last.span.end) {
                for property in &properties {
                    self.check_property(property, self.options.multi_line);
                }
            } else {
                self.check_alignment(&properties, on, spacing);
            }
        }
    }

    /// Splits properties where a blank line or a detached comment stands between them.
    fn groups<'p, 'a>(
        &self,
        properties: &'p [ObjectPropertyKind<'a>],
    ) -> impl Iterator<Item = &'p [ObjectPropertyKind<'a>]> {
        properties.chunk_by(|previous, next| self.continues_group(previous, next))
    }

    fn continues_group(&self, last: &ObjectPropertyKind, candidate: &ObjectPropertyKind) -> bool {
        let line_of = |offset| self.source_code.line_of(offset);
        let group_line = line_of(last.span().start);
        let value_line = key_value_property(candidate)
            .and_then(|property| self.source_code.token_after(self.colon(&property)?.end()))
            .map_or_else(|| line_of(candidate.span().start), |token| line_of(token.start()));
        if value_line <= group_line + 1 {
            return true;
        }
        let comments = self.source_code.comments_before(candidate.span().start);
        // Comments join two properties if no blank line stands anywhere between them
        let (Some(first), Some(last)) = (comments.first(), comments.last()) else { return false };
        line_of(first.span.start) <= group_line + 1
            && value_line <= line_of(last.span.end) + 1
            && comments
                .windows(2)
                .all(|pair| line_of(pair[1].span.start) <= line_of(pair[0].span.end) + 1)
    }

    fn check_alignment(&self, properties: &[Property], on: Option<AlignOn>, aligned: Spacing) {
        let widths: Vec<_> = properties.iter().map(|property| self.key_width(property)).collect();
        let max_width = widths.iter().copied().max().unwrap_or(0);
        let spacing = if properties.len() > 1 {
            aligned
        } else {
            Spacing { mode: aligned.mode, ..self.options.multi_line }
        };
        let extra =
            if on == Some(AlignOn::Colon) { spacing.before_colon } else { spacing.after_colon };
        for (property, width) in properties.iter().zip(widths) {
            let gap = extra.map(|extra| max_width + extra - width);
            let expected = if on == Some(AlignOn::Value) {
                Spacing { after_colon: gap, ..spacing }
            } else {
                Spacing { before_colon: gap, ..spacing }
            };
            self.check_property(property, expected);
        }
    }

    /// Width of a key with its quotes or brackets.
    fn key_width(&self, property: &Property) -> i64 {
        let end = self
            .colon(property)
            .and_then(|colon| self.source_code.token_before(colon.start()))
            .map_or(property.span.start, Token::end);
        let text = self.source_code.text_of(Span::new(property.span.start, end));
        i64::try_from(text.graphemes(true).count()).unwrap_or(i64::MAX)
    }

    fn check_property(&self, property: &Property, expected: Spacing) {
        let gap = Span::new(property.key_span().end, property.value_start.max(property.key_span().end));
        let text = self.source_code.text_of(gap);
        // The original takes the first `:` it finds, even one inside a comment
        let Some((before, after)) = text.split_once(':') else { return };
        let before = &before[before.trim_end_matches(is_whitespace).len()..];
        let after = &after[..after.len() - after.trim_start_matches(is_whitespace).len()];
        self.check_side(property, Side::Key, before, expected.before_colon, expected.mode);
        self.check_side(property, Side::Value, after, expected.after_colon, expected.mode);
    }

    fn check_side(
        &self,
        property: &Property,
        side: Side,
        whitespace: &str,
        expected: Option<i64>,
        mode: Mode,
    ) {
        let Some(expected) = expected else { return };
        // Every whitespace character is one UTF-16 unit
        let difference = i64::try_from(whitespace.chars().count()).unwrap_or(i64::MAX) - expected;
        let is_wrong = match mode {
            Mode::Strict => difference != 0,
            Mode::Minimum => difference < 0 || (difference > 0 && expected == 0),
        };
        if !is_wrong
            || (expected != 0 && whitespace.contains(['\n', '\r', '\u{2028}', '\u{2029}']))
        {
            return;
        }
        let Some(colon) = self.colon(property) else { return };
        let (Some(before), Some(after)) = (
            self.source_code.token_or_comment_before(colon.start()),
            self.source_code.token_or_comment_after(colon.end()),
        ) else {
            return;
        };

        let count = usize::try_from(difference.unsigned_abs()).unwrap_or(0);
        let computed = if property.key.is_computed() { "computed " } else { "" };
        let key = if computed.is_empty() {
            property.key.static_name().map_or_else(|| "null".into(), |name| name.display().to_string())
        } else {
            self.source_code.text_of(property.key_span()).to_string()
        };
        if difference > 0 {
            let (message, label, removed) = if side == Side::Key {
                let end = self.source_code.offset_after(before.end, count);
                (
                    format!("Extra space after {computed}key '{key}'."),
                    Span::new(before.end, colon.start()),
                    Span::new(before.end, end),
                )
            } else {
                let start = self.source_code.offset_before(after.start, count);
                (
                    format!("Extra space before value for {computed}key '{key}'."),
                    Span::new(colon.start(), after.start),
                    Span::new(start, after.start),
                )
            };
            self.ctx.diagnostic_with_fix(
                OxcDiagnostic::warn(message).with_label(label),
                |fixer| fixer.delete_range(removed),
            );
        } else {
            let (message, label, at) = if side == Side::Key {
                (format!("Missing space after {computed}key '{key}'."), before, before.end)
            } else {
                (format!("Missing space before value for {computed}key '{key}'."), after, after.start)
            };
            self.ctx.diagnostic_with_fix(
                OxcDiagnostic::warn(message).with_label(label),
                |fixer| fixer.insert_text_before_range(Span::empty(at), " ".repeat(count)),
            );
        }
    }
}

/// Leaves out spreads, methods, accessors and shorthands.
fn key_value_property<'a, 'b>(property: &'b ObjectPropertyKind<'a>) -> Option<Property<'a, 'b>> {
    match property {
        ObjectPropertyKind::ObjectProperty(property)
            if !property.shorthand =>
        {
            Some(Property::from_object_property(property))
        }
        _ => None,
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<KeySpacing>();
}
