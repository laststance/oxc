use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{ArrowFunctionBody, ArrowFunctionExpression, BindingPattern},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Kind;
use oxc_span::Span;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::eslint_blocks::can_tokens_be_adjacent,
    rule::{Rule, TupleRuleConfig},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct ArrowParens(Box<Config>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default)]
struct Config(Mode, Options);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
enum Mode {
    /// Require parentheses around every parameter list.
    #[default]
    Always,
    /// Drop parentheses that a single plain parameter does not need.
    AsNeeded,
}

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
struct Options {
    /// With `as-needed`, still require parentheses before a `{}` body.
    require_for_block_body: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Enforces parentheses around the single parameter of an arrow function.
    ///
    /// ### Why is this bad?
    ///
    /// Mixed styles make arrow functions harder to scan and to change.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// <!-- oxfmt-ignore-start -->
    /// ```js
    /// foo(a => a);
    /// ```
    /// <!-- oxfmt-ignore-end -->
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// foo((a) => a);
    /// ```
    ArrowParens,
    eslint,
    style,
    tokens,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Require parentheses around arrow function arguments.",
);

/// The only parameter of an arrow function.
struct Parameter {
    span: Span,
    /// A plain name without a type, the only kind that may lose its parentheses.
    is_name: bool,
}

/// The parameter of an arrow function that has exactly one, rest parameter included.
fn single_parameter(function: &ArrowFunctionExpression<'_>) -> Option<Parameter> {
    let params = &function.params;
    match (params.items.as_slice(), &params.rest) {
        ([parameter], None) => Some(Parameter {
            span: parameter.span,
            is_name: matches!(parameter.pattern, BindingPattern::BindingIdentifier(_))
                && parameter.initializer.is_none()
                && parameter.type_annotation.is_none(),
        }),
        ([], Some(rest)) => Some(Parameter { span: rest.span, is_name: false }),
        _ => None,
    }
}

impl Rule for ArrowParens {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<TupleRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::ArrowFunctionExpression(function) = node.kind() else { return };
        let Some(parameter) = single_parameter(function) else { return };
        let Config(mode, options) = *self.0;
        let as_needed = mode == Mode::AsNeeded;
        let require_for_block_body = as_needed && options.require_for_block_body;
        let should_have_parens = !as_needed
            || (require_for_block_body
                && matches!(function.body, ArrowFunctionBody::FunctionBody(_)));

        let source_code = ctx.source_code();
        // The `(` of an outer call does not count
        let open = source_code.token_before(parameter.span.start).filter(|token| {
            token.kind() == Kind::LParen && function.span.start <= token.start()
        });

        let Some(open) = open else {
            if should_have_parens {
                let message = if require_for_block_body {
                    "Expected parentheses around arrow function argument having a body with curly braces."
                } else {
                    "Expected parentheses around arrow function argument."
                };
                let text = format!("({})", source_code.text_of(parameter.span));
                ctx.diagnostic_with_fix(
                    OxcDiagnostic::warn(message).with_label(parameter.span),
                    |fixer| fixer.replace(parameter.span, text),
                );
            }
            return;
        };

        if should_have_parens || !parameter.is_name || function.return_type.is_some() {
            return;
        }
        let Some(close) = source_code.token_after_of(parameter.span.end, Kind::RParen) else {
            return;
        };
        // Comments, or type parameters before the `(`, keep the parentheses
        let first = source_code.tokens_in(function.span).get(usize::from(function.r#async));
        if source_code.comments_exist_between(open.end(), close.start())
            || first.is_none_or(|first| first.start() != open.start())
        {
            return;
        }

        let message = if require_for_block_body {
            "Unexpected parentheses around single function argument having a body with no curly braces."
        } else {
            "Unexpected parentheses around single function argument."
        };
        let mut text = String::new();
        // `async(a)` must not become `asynca`
        if let Some(before) = source_code.token_before(open.start())
            && let Some(first) = source_code.first_token(parameter.span)
            && before.end() == open.start()
            && !can_tokens_be_adjacent(
                before.kind(),
                source_code.value(before),
                Some(first.kind()),
                source_code.value(first),
            )
        {
            text.push(' ');
        }
        text.push_str(source_code.text_of(parameter.span));
        ctx.diagnostic_with_fix(
            OxcDiagnostic::warn(message).with_label(parameter.span),
            |fixer| fixer.replace(Span::new(open.start(), close.end()), text),
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<ArrowParens>();
}
