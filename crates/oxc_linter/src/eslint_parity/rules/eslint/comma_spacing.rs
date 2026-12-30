use rustc_hash::FxHashSet;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{ArrayAssignmentTargetElement, ArrayExpressionElement, ArrayPatternElement},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Kind;
use oxc_span::{GetSpan, Span};

use crate::{
    context::LintContext,
    eslint_parity::{SourceCode, utils::eslint_blocks::is_token_on_same_line},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct CommaSpacing(Config);

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
struct Config {
    /// Require a space before a comma.
    before: bool,
    /// Require a space after a comma.
    after: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self { before: false, after: true }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Enforces spacing before and after commas.
    ///
    /// ### Why is this bad?
    ///
    /// Lists are harder to scan when the spacing around their commas changes.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// <!-- oxfmt-ignore-start -->
    /// ```js
    /// var foo = 1 ,bar = 2;
    /// ```
    /// <!-- oxfmt-ignore-end -->
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// var foo = 1, bar = 2;
    /// ```
    CommaSpacing,
    eslint,
    style,
    tokens,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Enforce consistent spacing before and after commas.",
);

impl Rule for CommaSpacing {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(config.into_inner()))
    }

    fn run_once(&self, ctx: &LintContext<'_>) {
        let source_code = ctx.source_code();
        let ignored = commas_of_holes(ctx, &source_code);
        let mut previous = None;
        let mut items = source_code.tokens_and_comments().peekable();

        while let Some(current) = items.next() {
            let before = previous.replace(current);
            if current.kind() != Some(Kind::Comma) {
                continue;
            }
            let comma = current.span();
            // Spacing between two commas is left alone
            if let Some(before) = before
                && before.kind() != Some(Kind::Comma)
                && !ignored.contains(&comma.start)
                && is_token_on_same_line(&source_code, before.span(), comma)
                && self.0.before != source_code.is_space_between(before.span().end, comma.start)
            {
                let gap = Span::new(before.span().end, comma.start);
                report(ctx, comma, self.0.before, "before", gap);
            }
            // Brackets belong to other rules, and so does the space before a line comment
            if let Some(&after) = items.peek()
                && !matches!(
                    after.kind(),
                    Some(Kind::Comma | Kind::RParen | Kind::RBrack | Kind::RCurly)
                )
                && (self.0.after || !after.is_line_comment())
                && is_token_on_same_line(&source_code, comma, after.span())
                && self.0.after != source_code.is_space_between(comma.end, after.span().start)
            {
                let gap = Span::new(comma.end, after.span().start);
                report(ctx, comma, self.0.after, "after", gap);
            }
        }
    }
}

/// Reports one side of a comma.
///
/// @param required - Whether the option asks for a space on that side.
/// @param gap - Text between the comma and its neighbor, which the fix removes.
fn report(ctx: &LintContext<'_>, comma: Span, required: bool, side: &str, gap: Span) {
    let message = if required {
        format!("A space is required {side} ','.")
    } else {
        format!("There should be no space {side} ','.")
    };
    ctx.diagnostic_with_fix(OxcDiagnostic::warn(message).with_label(comma), |fixer| {
        if !required {
            return fixer.delete_range(gap);
        }
        if side == "before" {
            fixer.insert_text_before_range(comma, " ")
        } else {
            fixer.insert_text_after_range(comma, " ")
        }
    });
}

/// Start offsets of the commas that close an array hole, as the original collects them.
fn commas_of_holes(ctx: &LintContext<'_>, source_code: &SourceCode<'_>) -> FxHashSet<u32> {
    let mut ignored = FxHashSet::default();
    for node in ctx.nodes() {
        // ESTree has no parentheses nodes, and `None` marks a hole
        let (array, elements): (Span, Vec<Option<Span>>) = match node.kind() {
            AstKind::ArrayExpression(array) => (
                array.span,
                array
                    .elements
                    .iter()
                    .map(|element| match element {
                        ArrayExpressionElement::Elision(_) => None,
                        ArrayExpressionElement::SpreadElement(spread) => Some(spread.span),
                        _ => element
                            .as_expression()
                            .map(|expression| expression.without_parentheses().span()),
                    })
                    .collect(),
            ),
            AstKind::ArrayPattern(pattern) => (
                pattern.span,
                pattern
                    .elements
                    .iter()
                    .map(|element| {
                        (!matches!(element, ArrayPatternElement::Elision(_)))
                            .then(|| element.span())
                    })
                    .collect(),
            ),
            AstKind::ArrayAssignmentTarget(target) => (
                target.span,
                target
                    .elements
                    .iter()
                    .map(|element| {
                        (!matches!(element, ArrayAssignmentTargetElement::Elision(_)))
                            .then(|| element.span())
                    })
                    .collect(),
            ),
            _ => continue,
        };
        let mut previous = source_code.first_token(array);
        for element in elements {
            let after =
                element.map_or_else(|| previous.map(|token| token.end()), |span| Some(span.end));
            let token = after.and_then(|offset| source_code.token_after(offset));
            // After a parenthesized element this can be the separator, not the hole's comma
            if element.is_none()
                && let Some(token) = token
                && token.kind() == Kind::Comma
            {
                ignored.insert(token.start());
            }
            previous = token;
        }
    }
    ignored
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<CommaSpacing>();
}
