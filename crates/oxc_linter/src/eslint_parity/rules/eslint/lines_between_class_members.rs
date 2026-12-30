use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{ClassElement, MethodDefinitionType, PropertyDefinitionType},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Kind;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::SourceCode,
    rule::{Rule, TupleRuleConfig},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct LinesBetweenClassMembers(Box<Config>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default)]
pub struct Config(Mode, Options);

/// `"always"`, `"never"`, or a list of settings for pairs of member kinds.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(untagged)]
enum Mode {
    All(BlankLine),
    Pairs { enforce: Vec<Pair> },
}

impl Default for Mode {
    fn default() -> Self {
        Self::All(BlankLine::Always)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum BlankLine {
    /// Require a blank line between members.
    Always,
    /// Disallow blank lines between members.
    Never,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
struct Pair {
    blank_line: BlankLine,
    prev: Member,
    next: Member,
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
enum Member {
    #[serde(rename = "method")]
    Method,
    #[serde(rename = "field")]
    Field,
    #[serde(rename = "*")]
    Any,
}

impl Member {
    fn matches(self, element: &ClassElement) -> bool {
        match self {
            Self::Any => true,
            Self::Method => matches!(
                element,
                ClassElement::MethodDefinition(method)
                    if method.r#type == MethodDefinitionType::MethodDefinition
            ),
            Self::Field => matches!(
                element,
                ClassElement::PropertyDefinition(property)
                    if property.r#type == PropertyDefinitionType::PropertyDefinition
            ),
        }
    }
}

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
struct Options {
    /// Allows no blank line after a member written on one line.
    except_after_single_line: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires or disallows a blank line between class members.
    ///
    /// ### Why is this bad?
    ///
    /// Blank lines set members apart. Uneven ones make a class harder to scan.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// class Foo {
    ///   bar() {}
    ///   baz() {}
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// class Foo {
    ///   bar() {}
    ///
    ///   baz() {}
    /// }
    /// ```
    LinesBetweenClassMembers,
    eslint,
    style,
    tokens,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Require or disallow an empty line between class members.",
);

impl Rule for LinesBetweenClassMembers {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<TupleRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::ClassBody(body) = node.kind() else { return };
        let source_code = ctx.source_code();
        for pair in body.body.windows(2) {
            self.check(&source_code, &pair[0], &pair[1], ctx);
        }
    }
}

impl LinesBetweenClassMembers {
    fn blank_line(&self, previous: &ClassElement, next: &ClassElement) -> Option<BlankLine> {
        match &self.0.0 {
            Mode::All(blank_line) => Some(*blank_line),
            // The last pair that matches wins
            Mode::Pairs { enforce } => enforce
                .iter()
                .rev()
                .find(|pair| pair.prev.matches(previous) && pair.next.matches(next))
                .map(|pair| pair.blank_line),
        }
    }

    fn check(
        &self,
        source_code: &SourceCode,
        current: &ClassElement,
        next: &ClassElement,
        ctx: &LintContext,
    ) {
        let (Some(first), Some(mut last), Some(mut next_first)) = (
            source_code.first_token(current.span()),
            source_code.last_token(current.span()),
            source_code.first_token(next.span()),
        ) else {
            return;
        };
        // A `;` that starts the line of the next member belongs to that member
        if last.kind() == Kind::Semicolon
            && let Some(previous) = source_code.token_before(last.start())
            && !source_code.is_same_line(previous.end(), last.start())
            && source_code.is_same_line(last.end(), next_first.start())
        {
            (last, next_first) = (previous, last);
        }

        let before = last_consecutive_after(source_code, last.span(), next_first.span(), 1);
        let after = first_consecutive_before(source_code, next_first.span(), last.span(), 1);
        let is_padded = source_code.line_of(after.start) > source_code.line_of(before.end) + 1;
        let has_text_between = source_code
            .token_or_comment_after(before.end)
            .is_some_and(|found| found.end <= after.start);

        match self.blank_line(current, next) {
            Some(BlankLine::Never) if is_padded => {
                let diagnostic =
                    OxcDiagnostic::warn("Unexpected blank line between class members.")
                        .with_label(next.span());
                if has_text_between {
                    ctx.diagnostic(diagnostic);
                } else {
                    let range = Span::new(before.end, after.start);
                    ctx.diagnostic_with_fix(diagnostic, |fixer| fixer.replace(range, "\n"));
                }
            }
            Some(BlankLine::Always) if !is_padded => {
                let is_single_line = source_code.is_same_line(first.end(), last.end());
                if is_single_line && self.0.1.except_after_single_line {
                    return;
                }
                let diagnostic = OxcDiagnostic::warn("Expected blank line between class members.")
                    .with_label(next.span());
                if has_text_between {
                    ctx.diagnostic(diagnostic);
                } else {
                    let line_last =
                        last_consecutive_after(source_code, last.span(), next_first.span(), 0);
                    ctx.diagnostic_with_fix(diagnostic, |fixer| {
                        fixer.replace(Span::empty(line_last.end), "\n")
                    });
                }
            }
            _ => {}
        }
    }
}

/// Walks forward from `from` while each next token or comment is at most `max_lines` below.
fn last_consecutive_after(
    source_code: &SourceCode,
    from: Span,
    stop: Span,
    max_lines: usize,
) -> Span {
    let mut current = from;
    while let Some(after) = source_code.token_or_comment_after(current.end)
        && after != stop
        && source_code.line_of(after.start) <= source_code.line_of(current.end) + max_lines
    {
        current = after;
    }
    current
}

/// Walks back from `from` while each previous token or comment is at most `max_lines` above.
fn first_consecutive_before(
    source_code: &SourceCode,
    from: Span,
    stop: Span,
    max_lines: usize,
) -> Span {
    let mut current = from;
    while let Some(before) = source_code.token_or_comment_before(current.start)
        && before != stop
        && source_code.line_of(current.start) <= source_code.line_of(before.end) + max_lines
    {
        current = before;
    }
    current
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<LinesBetweenClassMembers>();
}
