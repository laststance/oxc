use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{AstKind, ast::FunctionType};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Kind;
use oxc_span::Span;

use crate::{
    AstNode,
    context::LintContext,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct SpaceBeforeFunctionParen(Box<Config>);

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(untagged)]
enum Config {
    /// One setting for every function.
    All(Mode),
    /// One setting per kind of function. A kind that is left out means `always`.
    Each(PerKind),
}

impl Default for Config {
    fn default() -> Self {
        Self::All(Mode::Always)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Mode {
    Always,
    Never,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Setting {
    #[default]
    Always,
    Never,
    Ignore,
}

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
struct PerKind {
    /// Functions without a name.
    anonymous: Setting,
    /// Named functions and methods.
    named: Setting,
    /// `async` arrow functions whose parameters have parentheses.
    async_arrow: Setting,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Enforces spacing before the `(` of a function's parameters.
    ///
    /// ### Why is this bad?
    ///
    /// Mixed spacing makes definitions look uneven and hides them among calls.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// <!-- oxfmt-ignore-start -->
    /// ```js
    /// function foo() {}
    /// ```
    /// <!-- oxfmt-ignore-end -->
    ///
    /// Examples of **correct** code for this rule:
    /// <!-- oxfmt-ignore-start -->
    /// ```js
    /// function foo () {}
    /// ```
    /// <!-- oxfmt-ignore-end -->
    SpaceBeforeFunctionParen,
    eslint,
    style,
    tokens,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Enforce consistent spacing before function parentheses.",
);

impl Rule for SpaceBeforeFunctionParen {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let per_kind = match *self.0 {
            Config::All(mode) => {
                let setting = match mode {
                    Mode::Always => Setting::Always,
                    Mode::Never => Setting::Never,
                };
                PerKind { anonymous: setting, named: setting, async_arrow: setting }
            }
            Config::Each(per_kind) => per_kind,
        };
        let (span, setting) = match node.kind() {
            AstKind::ArrowFunctionExpression(arrow) => {
                // Only `async (a) => b` has parentheses that can follow a space
                let has_paren = arrow.r#async
                    && ctx
                        .source_code()
                        .tokens_in(arrow.span)
                        .get(1)
                        .is_some_and(|token| token.kind() == Kind::LParen);
                if !has_paren {
                    return;
                }
                (arrow.span, per_kind.async_arrow)
            }
            AstKind::Function(function)
                if matches!(
                    function.r#type,
                    FunctionType::FunctionDeclaration | FunctionType::FunctionExpression
                ) =>
            {
                let is_named = function.id.is_some()
                    || matches!(
                        ctx.nodes().parent_kind(node.id()),
                        AstKind::MethodDefinition(_) | AstKind::ObjectMethodProperty(_)
                    );
                if is_named {
                    (function.span, per_kind.named)
                } else if function.generator {
                    // `generator-star-spacing` owns anonymous generators
                    return;
                } else {
                    (function.span, per_kind.anonymous)
                }
            }
            _ => return,
        };
        if setting == Setting::Ignore {
            return;
        }
        let source_code = ctx.source_code();
        // The first `(` of the node, which can sit inside type parameters
        let Some(right) =
            source_code.tokens_in(span).iter().find(|token| token.kind() == Kind::LParen)
        else {
            return;
        };
        let Some(left) = source_code.token_before(right.start()) else { return };
        let gap = Span::new(left.end(), right.start());
        let has_space = source_code.is_space_between(gap.start, gap.end);

        if has_space && setting == Setting::Never {
            let diagnostic = OxcDiagnostic::warn("Unexpected space before function parentheses.")
                .with_label(gap);
            let comments = source_code.comments_in(gap);
            // Joining the lines would comment out the parentheses
            if comments.iter().any(|comment| comment.is_line()) {
                ctx.diagnostic(diagnostic);
            } else {
                let kept: String =
                    comments.iter().map(|comment| source_code.text_of(comment.span)).collect();
                ctx.diagnostic_with_fix(diagnostic, |fixer| fixer.replace(gap, kept));
            }
        } else if !has_space && setting == Setting::Always {
            ctx.diagnostic_with_fix(
                OxcDiagnostic::warn("Missing space before function parentheses.")
                    .with_label(right.span()),
                |fixer| fixer.insert_text_after_range(left.span(), " "),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<SpaceBeforeFunctionParen>();
}
