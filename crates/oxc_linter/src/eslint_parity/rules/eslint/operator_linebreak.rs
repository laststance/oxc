use rustc_hash::FxHashMap;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{AstKind, ast::PropertyDefinitionType};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::{SourceCode, source_code::is_line_break},
    rule::{Rule, TupleRuleConfig},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct OperatorLinebreak(Box<Config>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default)]
pub struct Config(Option<Style>, Options);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Style {
    /// The operator ends a line.
    After,
    /// The operator starts a line.
    Before,
    /// No line break around the operator.
    None,
    /// Check nothing. Only for single operators.
    Ignore,
}

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default)]
struct Options {
    /// Settings for single operators, such as `?` or `+=`.
    overrides: FxHashMap<String, Style>,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Enforces on which side of a line break an operator goes.
    ///
    /// ### Why is this bad?
    ///
    /// Mixed styles make an expression that spans several lines harder to read.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// <!-- oxfmt-ignore-start -->
    /// ```js
    /// const total = first
    ///   + second;
    /// ```
    /// <!-- oxfmt-ignore-end -->
    ///
    /// Examples of **correct** code for this rule:
    /// <!-- oxfmt-ignore-start -->
    /// ```js
    /// const total = first +
    ///   second;
    /// ```
    /// <!-- oxfmt-ignore-end -->
    OperatorLinebreak,
    eslint,
    style,
    tokens,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Enforce consistent linebreak style for operators.",
);

impl Rule for OperatorLinebreak {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<TupleRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            AstKind::BinaryExpression(binary) => {
                self.check(binary.right.span(), binary.operator.as_str(), ctx);
            }
            // ESTree calls `#a in object` a `BinaryExpression` too
            AstKind::PrivateInExpression(expression) => {
                self.check(expression.right.span(), "in", ctx);
            }
            AstKind::LogicalExpression(logical) => {
                self.check(logical.right.span(), logical.operator.as_str(), ctx);
            }
            AstKind::AssignmentExpression(assignment) => {
                self.check(assignment.right.span(), assignment.operator.as_str(), ctx);
            }
            AstKind::VariableDeclarator(declarator) => {
                if let Some(init) = &declarator.init {
                    self.check(init.span(), "=", ctx);
                }
            }
            AstKind::PropertyDefinition(property)
                if property.r#type == PropertyDefinitionType::PropertyDefinition =>
            {
                if let Some(value) = &property.value {
                    self.check(value.span(), "=", ctx);
                }
            }
            AstKind::ConditionalExpression(conditional) => {
                self.check(conditional.consequent.span(), "?", ctx);
                self.check(conditional.alternate.span(), ":", ctx);
            }
            _ => {}
        }
    }
}

impl OperatorLinebreak {
    /// The style of one operator, and whether it comes from `overrides`.
    fn style_of(&self, operator: &str) -> (Style, Option<Style>) {
        let Config(global, options) = &*self.0;
        let override_style = options.overrides.get(operator).copied().or_else(|| {
            // Only without any first option do `?` and `:` default to `before`
            (global.is_none() && matches!(operator, "?" | ":")).then_some(Style::Before)
        });
        (override_style.or(*global).unwrap_or(Style::After), override_style)
    }

    fn check(&self, right_side: Span, operator: &str, ctx: &LintContext) {
        let source_code = ctx.source_code();
        // Type annotations and `(` may sit between the operator and the right side
        let Some(token) = source_code
            .find_token_before(right_side.start, |token| source_code.value(token) == operator)
        else {
            return;
        };
        let (Some(left), Some(right)) =
            (source_code.token_before(token.start()), source_code.token_after(token.end()))
        else {
            return;
        };
        let (style, override_style) = self.style_of(operator);
        let same_line_left = source_code.is_same_line(left.end(), token.start());
        let same_line_right = source_code.is_same_line(token.end(), right.start());

        let message = if same_line_left && same_line_right {
            return;
        } else if override_style != Some(Style::Ignore) && !same_line_left && !same_line_right {
            format!("Bad line breaking before and after '{operator}'.")
        } else if style == Style::Before && same_line_left {
            format!("'{operator}' should be placed at the beginning of the line.")
        } else if style == Style::After && same_line_right {
            format!("'{operator}' should be placed at the end of the line.")
        } else if style == Style::None {
            format!("There should be no line break before or after '{operator}'.")
        } else {
            return;
        };

        let diagnostic = OxcDiagnostic::warn(message).with_label(token.span());
        let range = Span::new(left.end(), right.start());
        match fixed_text(&source_code, token.span(), range, style) {
            Some(text) => {
                ctx.diagnostic_with_fix(diagnostic, |fixer| fixer.replace(range, text));
            }
            None => ctx.diagnostic(diagnostic),
        }
    }
}

/// What goes between the two neighbors of the operator, if a fix is safe.
fn fixed_text(source_code: &SourceCode, token: Span, range: Span, style: Style) -> Option<String> {
    let before = source_code.text_of(Span::new(range.start, token.start));
    let after = source_code.text_of(Span::new(token.end, range.end));
    let operator = source_code.text_of(token);
    let has_break_before = !source_code.is_same_line(range.start, token.start);
    let has_break_after = !source_code.is_same_line(token.end, range.end);

    let (new_before, mut new_after) = if has_break_before != has_break_after && style != Style::None
    {
        // With a comment on both sides there is no fix
        let comment_before = source_code
            .token_or_comment_before(token.start)
            .is_some_and(|found| found.end != range.start);
        let comment_after = source_code
            .token_or_comment_after(token.end)
            .is_some_and(|found| found.start != range.end);
        if comment_before && comment_after {
            return None;
        }
        // One break on the wrong side: swap both sides
        (after.to_string(), before.to_string())
    } else {
        let keep_before = style == Style::Before || !before.trim().is_empty();
        let keep_after = style == Style::After || !after.trim().is_empty();
        let without_breaks =
            |text: &str| text.chars().filter(|char| !is_line_break(*char)).collect::<String>();
        let new_before = if keep_before { before.to_string() } else { without_breaks(before) };
        let new_after = if keep_after { after.to_string() } else { without_breaks(after) };
        if new_before == before && new_after == after {
            return None;
        }
        (new_before, new_after)
    };

    // Keeps `+ +a` from turning into `++a`
    if new_after.is_empty()
        && matches!(operator, "+" | "-")
        && source_code
            .token_after(token.end)
            .is_some_and(|next| source_code.value(next) == operator)
    {
        new_after.push(' ');
    }
    Some(format!("{new_before}{operator}{new_after}"))
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<OperatorLinebreak>();
}
