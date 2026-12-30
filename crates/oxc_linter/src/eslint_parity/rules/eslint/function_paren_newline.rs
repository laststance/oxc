use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{Argument, FormalParameters, FunctionType},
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
pub struct FunctionParenNewline(Box<Config>);

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum Config {
    Keyword(Keyword),
    #[serde(rename_all = "camelCase")]
    Minimum {
        /// Require line breaks from this number of arguments or parameters on.
        min_items: Option<u64>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Keyword {
    /// Require line breaks inside the parentheses.
    Always,
    /// Disallow line breaks inside the parentheses.
    Never,
    /// Require line breaks inside both parentheses, or inside neither.
    Consistent,
    /// Require line breaks if there is one between two items.
    Multiline,
    /// Like `multiline`, but lets a single item keep its line breaks, and requires all items to
    /// sit on their own line.
    MultilineArguments,
}

impl Default for Config {
    fn default() -> Self {
        Self::Keyword(Keyword::Multiline)
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Enforces line breaks inside the parentheses of functions and calls.
    ///
    /// ### Why is this bad?
    ///
    /// Parentheses that are laid out in different ways are harder to scan.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// <!-- oxfmt-ignore-start -->
    /// ```js
    /// foo(bar,
    ///   baz);
    /// ```
    /// <!-- oxfmt-ignore-end -->
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// foo(bar, baz);
    /// ```
    FunctionParenNewline,
    eslint,
    style,
    tokens,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Enforce consistent line breaks inside function parentheses.",
);

impl Rule for FunctionParenNewline {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let source_code = ctx.source_code();
        let parts = match node.kind() {
            AstKind::CallExpression(call) => {
                call_parens(&source_code, call.span, call.callee.span())
                    .map(|parens| (parens, arguments(&call.arguments)))
            }
            AstKind::NewExpression(call) => {
                // `new Foo` has no parentheses
                let tokens = source_code.tokens_in(call.span);
                let has_parens = !call.arguments.is_empty()
                    || matches!(tokens, [.., open, close]
                        if open.kind() == Kind::LParen
                            && close.kind() == Kind::RParen
                            && call.callee.without_parentheses().span().end < call.span.end);
                has_parens
                    .then(|| call_parens(&source_code, call.span, call.callee.span()))
                    .flatten()
                    .map(|parens| (parens, arguments(&call.arguments)))
            }
            AstKind::Function(function)
                if matches!(
                    function.r#type,
                    FunctionType::FunctionDeclaration | FunctionType::FunctionExpression
                ) =>
            {
                let this = function.this_param.as_ref().map(|this| this.span);
                let params = parameters(&function.params, this);
                source_code
                    .tokens_in(function.span)
                    .iter()
                    .find(|token| token.kind() == Kind::LParen)
                    .and_then(|left| {
                        parameter_parens(&source_code, left, &params).map(|parens| (parens, params))
                    })
            }
            AstKind::ArrowFunctionExpression(arrow) => {
                let params = parameters(&arrow.params, None);
                source_code
                    .tokens_in(arrow.span)
                    .get(usize::from(arrow.r#async))
                    // A single parameter may have no parentheses
                    .filter(|token| token.kind() == Kind::LParen)
                    .and_then(|left| {
                        parameter_parens(&source_code, left, &params).map(|parens| (parens, params))
                    })
            }
            AstKind::ImportExpression(import) => {
                let tokens = source_code.tokens_in(import.span);
                tokens
                    .get(1)
                    .zip(tokens.last())
                    .map(|parens| (parens, vec![import.source.without_parentheses().span()]))
            }
            _ => return,
        };
        let Some(((left, right), elements)) = parts else { return };
        self.check_parens(&source_code, (left, right), &elements, ctx);
        if matches!(*self.0, Config::Keyword(Keyword::MultilineArguments)) {
            self.check_arguments(&source_code, left, &elements, ctx);
        }
    }
}

fn call_parens<'c>(
    source_code: &SourceCode<'c>,
    span: Span,
    callee: Span,
) -> Option<(&'c Token, &'c Token)> {
    source_code.token_after_of(callee.end, Kind::LParen).zip(source_code.last_token(span))
}

fn parameter_parens<'c>(
    source_code: &SourceCode<'c>,
    left: &'c Token,
    params: &[Span],
) -> Option<(&'c Token, &'c Token)> {
    let right = match params.last() {
        Some(last) => source_code.token_after_of(last.end, Kind::RParen),
        None => source_code.token_after(left.end()),
    };
    right.map(|right| (left, right))
}

/// ESTree has no parentheses, so an argument starts and ends inside them.
fn arguments(arguments: &[Argument]) -> Vec<Span> {
    arguments
        .iter()
        .map(|argument| {
            argument.as_expression().map_or_else(
                || argument.span(),
                |expression| expression.without_parentheses().span(),
            )
        })
        .collect()
}

fn parameters(params: &FormalParameters, this: Option<Span>) -> Vec<Span> {
    this.into_iter()
        .chain(params.items.iter().map(|param| param.span))
        .chain(params.rest.iter().map(|rest| rest.span))
        .collect()
}

impl FunctionParenNewline {
    fn needs_newlines(
        &self,
        source_code: &SourceCode,
        elements: &[Span],
        has_left_newline: bool,
    ) -> bool {
        let is_broken = || {
            elements.windows(2).any(|pair| !source_code.is_same_line(pair[0].end, pair[1].start))
        };
        match &*self.0 {
            Config::Keyword(Keyword::MultilineArguments) if elements.len() == 1 => has_left_newline,
            Config::Keyword(Keyword::Multiline | Keyword::MultilineArguments) => is_broken(),
            Config::Keyword(Keyword::Consistent) => has_left_newline,
            Config::Keyword(Keyword::Always) => true,
            Config::Keyword(Keyword::Never) => false,
            Config::Minimum { min_items } => {
                min_items.is_some_and(|min_items| elements.len() as u64 >= min_items)
            }
        }
    }

    fn check_parens(
        &self,
        source_code: &SourceCode,
        (left, right): (&Token, &Token),
        elements: &[Span],
        ctx: &LintContext,
    ) {
        let (Some(after_left), Some(before_right)) =
            (source_code.token_after(left.end()), source_code.token_before(right.start()))
        else {
            return;
        };
        let has_left_newline = !source_code.is_same_line(left.end(), after_left.start());
        let has_right_newline = !source_code.is_same_line(before_right.end(), right.start());
        let needs_newlines = self.needs_newlines(source_code, elements, has_left_newline);

        // A comment in the gap keeps the line breaks
        let remove = |message: &'static str, paren: &Token, gap: Span| {
            let diagnostic = OxcDiagnostic::warn(message).with_label(paren.span());
            if source_code.text_of(gap).trim().is_empty() {
                ctx.diagnostic_with_fix(diagnostic, |fixer| fixer.delete_range(gap));
            } else {
                ctx.diagnostic(diagnostic);
            }
        };
        let insert = |message: &'static str, paren: &Token, offset: u32| {
            ctx.diagnostic_with_fix(
                OxcDiagnostic::warn(message).with_label(paren.span()),
                |fixer| fixer.replace(Span::empty(offset), "\n"),
            );
        };

        if has_left_newline && !needs_newlines {
            let gap = Span::new(left.end(), after_left.start());
            remove("Unexpected newline after '('.", left, gap);
        } else if !has_left_newline && needs_newlines {
            insert("Expected newline after '('.", left, left.end());
        }
        if has_right_newline && !needs_newlines {
            let gap = Span::new(before_right.end(), right.start());
            remove("Unexpected newline before ')'.", right, gap);
        } else if !has_right_newline && needs_newlines {
            insert("Expected newline before ')'.", right, right.start());
        }
    }

    fn check_arguments(
        &self,
        source_code: &SourceCode,
        left: &Token,
        elements: &[Span],
        ctx: &LintContext,
    ) {
        let Some(after_left) = source_code.token_after(left.end()) else { return };
        let has_left_newline = !source_code.is_same_line(left.end(), after_left.start());
        if !self.needs_newlines(source_code, elements, has_left_newline) {
            return;
        }
        for pair in elements.windows(2) {
            if source_code.is_same_line(pair[0].end, pair[1].start) {
                ctx.diagnostic_with_fix(
                    OxcDiagnostic::warn("Expected newline between arguments/params.")
                        .with_label(pair[0]),
                    |fixer| fixer.replace(Span::empty(pair[1].start), "\n"),
                );
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<FunctionParenNewline>();
}
