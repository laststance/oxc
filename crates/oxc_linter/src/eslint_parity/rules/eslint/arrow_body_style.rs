use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{ArrowFunctionExpression, Expression, FunctionBody, ReturnStatement, Statement},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::{Kind, Token};
use oxc_span::{GetSpan, Span};
use oxc_syntax::operator::BinaryOperator;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::{
        SourceCode,
        utils::{eslint_tokens::is_parenthesised, estree_nodes::nodes_at},
    },
    fixer::{RuleFix, RuleFixer},
    rule::{Rule, TupleRuleConfig},
};

#[derive(Debug, Default, Clone)]
pub struct ArrowBodyStyle(Box<Config>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default)]
struct Config(Option<Mode>, Option<Options>);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
enum Mode {
    /// Every body is a block.
    Always,
    /// No body is a block that only returns.
    #[default]
    AsNeeded,
    /// No body is a block.
    Never,
}

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct Options {
    /// Wants a block around a returned object literal.
    require_return_for_object_literal: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires or disallows braces around the body of an arrow function.
    ///
    /// ### Why is this bad?
    ///
    /// A block that only returns one value says the same as the value alone, with more noise.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule with the default `"as-needed"` option:
    /// ```js
    /// const double = (x) => {
    ///   return x * 2;
    /// };
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const double = (x) => x * 2;
    /// ```
    ArrowBodyStyle,
    eslint,
    style,
    tokens,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Require braces around arrow function bodies.",
);

/// Whether the token could go on the expression in front of it.
fn has_asi_problem(token: &Token, source_code: &SourceCode) -> bool {
    let value = source_code.value(token);
    value.starts_with(['(', '[', '/', '`', '+', '-']) || matches!(value, "*" | "in" | "instanceof")
}

/// Whether the arrow function sits in the part of a `for` before the first `;`.
fn is_in_for_init(node: &AstNode, ctx: &LintContext) -> bool {
    let mut child = node.span();
    ctx.nodes().ancestors(node.id()).any(|around| {
        let is_init = matches!(
            around.kind(),
            AstKind::ForStatement(statement)
                if statement.init.as_ref().is_some_and(|init| init.span() == child)
        );
        child = around.span();
        is_init
    })
}

/// Whether an `in` sits inside of the arrow function.
fn has_in_operator(arrow: Span, ctx: &LintContext) -> bool {
    ctx.nodes().iter().any(|node| {
        let is_in = match node.kind() {
            AstKind::BinaryExpression(binary) => binary.operator == BinaryOperator::In,
            AstKind::PrivateInExpression(_) => true,
            _ => false,
        };
        is_in && arrow.contains_inclusive(node.span())
    })
}

impl ArrowBodyStyle {
    /// The first option, `as-needed` by default.
    fn mode(&self) -> Mode {
        self.0.0.unwrap_or_default()
    }

    /// Whether `requireReturnForObjectLiteral` applies, which only `as-needed` reads.
    fn requires_object_return(&self) -> bool {
        self.mode() == Mode::AsNeeded
            && self.0.1.as_ref().is_some_and(|options| options.require_return_for_object_literal)
    }

    /// Checks a body in braces.
    fn check_block<'a>(&self, node: &AstNode<'a>, body: &FunctionBody<'a>, ctx: &LintContext<'a>) {
        let mode = self.mode();
        // ESTree keeps directives in the body
        let length = body.directives.len() + body.statements.len();
        if length != 1 && mode != Mode::Never {
            return;
        }
        let returned = match body.statements.first() {
            Some(Statement::ReturnStatement(statement)) if body.directives.is_empty() => {
                Some(statement)
            }
            _ => None,
        };
        if self.requires_object_return()
            && returned.and_then(|statement| statement.argument.as_ref()).is_some_and(|argument| {
                matches!(argument.without_parentheses(), Expression::ObjectExpression(_))
            })
        {
            return;
        }
        if !(mode == Mode::Never || (mode == Mode::AsNeeded && returned.is_some())) {
            return;
        }
        let source_code = ctx.source_code();
        let reason = match returned {
            _ if length == 0 => "; put a value of `undefined` immediately after the `=>`.",
            Some(statement) if length == 1 => {
                let second = source_code.tokens_in(statement.span).get(1);
                if statement.argument.is_none() {
                    "; move the returned value immediately after the `=>`."
                } else if second.is_some_and(|token| token.kind() == Kind::LCurly) {
                    "; parenthesize the returned value and move it immediately after the `=>`."
                } else {
                    "; move the returned value immediately after the `=>`."
                }
            }
            _ => ".",
        };
        let diagnostic = OxcDiagnostic::warn(format!(
            "Unexpected block statement surrounding arrow body{reason}"
        ))
        .with_label(body.span);
        match returned {
            Some(statement) if length == 1 => ctx.diagnostic_with_fix(diagnostic, |fixer| {
                unwrap_block(node, body.span, statement, fixer, ctx)
            }),
            _ => ctx.diagnostic(diagnostic),
        }
    }

    /// Checks a body that is an expression.
    fn check_expression<'a>(
        &self,
        arrow: &ArrowFunctionExpression<'a>,
        body: &Expression<'a>,
        ctx: &LintContext<'a>,
    ) {
        let body = body.without_parentheses();
        let is_object = matches!(body, Expression::ObjectExpression(_));
        if !(self.mode() == Mode::Always || (self.requires_object_return() && is_object)) {
            return;
        }
        let span = body.span();
        let diagnostic = OxcDiagnostic::warn("Expected block statement surrounding arrow body.")
            .with_label(span);
        ctx.diagnostic_with_fix(diagnostic, |fixer| wrap_in_block(arrow.span, span, fixer, ctx));
    }
}

/// `=> { return value; }` to `=> value`.
fn unwrap_block<'a>(
    node: &AstNode<'a>,
    body: Span,
    statement: &ReturnStatement<'a>,
    fixer: RuleFixer<'_, 'a>,
    ctx: &LintContext<'a>,
) -> RuleFix {
    let source_code = ctx.source_code();
    let Some(argument) = &statement.argument else { return fixer.noop() };
    if source_code.token_after(body.end).is_some_and(|token| has_asi_problem(token, &source_code)) {
        return fixer.noop();
    }
    let block = source_code.tokens_in(body);
    let inner = source_code.tokens_in(statement.span);
    let ([open, .., close], [keyword, first, ..]) = (block, inner) else { return fixer.noop() };
    let Some(last) = inner.last() else { return fixer.noop() };

    let fixer = fixer.for_multifix();
    let mut fix = fixer.new_fix_with_capacity(5);
    let has_comments = source_code.comments_exist_between(open.end(), first.start())
        || source_code.comments_exist_between(last.end(), close.start());
    if has_comments {
        fix.push(fixer.delete_range(open.span()));
        fix.push(fixer.delete_range(close.span()));
        fix.push(fixer.delete_range(keyword.span()));
    } else {
        fix.push(fixer.delete_range(Span::new(open.start(), first.start())));
        fix.push(fixer.delete_range(Span::new(last.end(), close.end())));
    }
    let value = argument.without_parentheses();
    let needs_parentheses = first.kind() == Kind::LCurly
        || matches!(value, Expression::SequenceExpression(_))
        || (is_in_for_init(node, ctx) && has_in_operator(node.span(), ctx));
    if needs_parentheses && !is_parenthesised(&source_code, value.span()) {
        fix.push(fixer.insert_text_before_range(first.span(), "("));
        fix.push(fixer.insert_text_after_range(last.span(), ")"));
    }
    if last.kind() == Kind::Semicolon {
        fix.push(fixer.delete_range(last.span()));
    }
    fix.with_message("Remove the braces around the body.")
}

/// `=> value` to `=> {return value}`.
fn wrap_in_block<'a>(
    arrow: Span,
    body: Span,
    fixer: RuleFixer<'_, 'a>,
    ctx: &LintContext<'a>,
) -> RuleFix {
    let source_code = ctx.source_code();
    let Some(arrow_token) = source_code.token_before_of(body.start, Kind::Arrow) else {
        return fixer.noop();
    };
    let Some(first) = source_code.token_after(arrow_token.end()) else { return fixer.noop() };
    let second = source_code.token_after(first.end());
    let Some(last) = source_code.last_token(arrow) else { return fixer.noop() };

    // The `{` of an object literal in parentheses
    let object = second
        .filter(|second| first.kind() == Kind::LParen && second.kind() == Kind::LCurly)
        .and_then(|second| {
            let node = nodes_at(ctx, &[second.start()])[0]?;
            matches!(node.kind(), AstKind::ObjectExpression(_)).then_some((second, node))
        });
    let fixer = fixer.for_multifix();
    let mut fix = fixer.new_fix_with_capacity(4);
    if let Some((brace, object)) = object {
        if source_code.is_same_line(first.end(), brace.start()) {
            fix.push(fixer.replace(first.span(), "{return "));
        } else {
            fix.push(fixer.replace(first.span(), "{"));
            fix.push(fixer.insert_text_before_range(brace.span(), "return "));
        }
        // The `)` of the closest node around the object that has parentheses
        let closing = std::iter::once(object)
            .chain(ctx.nodes().ancestors(object.id()))
            .filter(|node| !matches!(node.kind(), AstKind::ParenthesizedExpression(_)))
            .find(|node| is_parenthesised(&source_code, node.span()))
            .and_then(|node| source_code.token_after(node.span().end));
        let Some(closing) = closing else { return fixer.noop() };
        fix.push(fixer.delete_range(closing.span()));
    } else {
        fix.push(fixer.insert_text_before_range(first.span(), "{return "));
    }
    fix.push(fixer.insert_text_after_range(last.span(), "}"));
    fix.with_message("Put braces around the body.")
}

impl Rule for ArrowBodyStyle {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<TupleRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::ArrowFunctionExpression(arrow) = node.kind() else { return };
        match arrow.body.as_expression() {
            Some(body) => self.check_expression(arrow, body, ctx),
            None => {
                if let Some(body) = arrow.body.as_function_body() {
                    self.check_block(node, body, ctx);
                }
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<ArrowBodyStyle>();
}
