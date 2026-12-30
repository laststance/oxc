use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{Argument, CallExpression, Expression, MemberExpression},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::{Kind, Token};
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::{SourceCode, utils::eslint_blocks::is_parenthesised},
    rule::{Rule, TupleRuleConfig},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct WrapIife(Config);

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(default)]
struct Config(Style, Options);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Style {
    /// Wrap the call: `(function () {}())`.
    #[default]
    Outside,
    /// Wrap the function: `(function () {})()`.
    Inside,
    /// Either is fine.
    Any,
}

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
struct Options {
    /// Also check functions invoked with `.call` and `.apply`.
    function_prototype_methods: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires parentheses around immediately invoked function expressions.
    ///
    /// ### Why is this bad?
    ///
    /// Without them a reader takes the `function` for a declaration.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// <!-- oxfmt-ignore-start -->
    /// ```js
    /// var x = function () { return { y: 1 }; }();
    /// ```
    /// <!-- oxfmt-ignore-end -->
    ///
    /// Examples of **correct** code for this rule:
    /// <!-- oxfmt-ignore-start -->
    /// ```js
    /// var x = (function () { return { y: 1 }; }());
    /// ```
    /// <!-- oxfmt-ignore-end -->
    WrapIife,
    eslint,
    style,
    tokens,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Require parentheses around immediate `function` invocations.",
);

impl Rule for WrapIife {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<TupleRuleConfig<Config>>(value)
            .map(|config| Self(config.into_inner()))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::CallExpression(call) = node.kind() else { return };
        let Config(style, options) = self.0;
        let Some(function) = invoked_function(call, options.function_prototype_methods) else {
            return;
        };
        let source_code = ctx.source_code();
        let call_wrapped = is_parenthesised(&source_code, call.span);
        let function_wrapped = is_parenthesised(&source_code, function);
        let wrap = |span: Span| format!("({})", source_code.text_of(span));

        if !call_wrapped && !function_wrapped {
            let surround = if style == Style::Inside { function } else { call.span };
            ctx.diagnostic_with_fix(
                OxcDiagnostic::warn("Wrap an immediate function invocation in parentheses.")
                    .with_label(call.span),
                |fixer| fixer.replace(surround, wrap(surround)),
            );
        } else if style == Style::Inside && !function_wrapped {
            let diagnostic = OxcDiagnostic::warn("Wrap only the function expression in parens.")
                .with_label(call.span);
            match moved_paren(node, call, function, &source_code, ctx) {
                Some((range, text)) => {
                    ctx.diagnostic_with_fix(diagnostic, |fixer| fixer.replace(range, text));
                }
                // These parentheses cannot go, so the function gets its own
                None => ctx.diagnostic_with_fix(diagnostic, |fixer| {
                    fixer.replace(function, wrap(function))
                }),
            }
        } else if style == Style::Outside && !call_wrapped {
            let diagnostic = OxcDiagnostic::warn(
                "Move the invocation into the parens that contain the function.",
            )
            .with_label(call.span);
            let Some(paren) = source_code.token_after(function.end) else { return };
            let text =
                format!("{})", source_code.text_of(Span::new(paren.end(), call.span.end)));
            ctx.diagnostic_with_fix(diagnostic, |fixer| {
                fixer.replace(Span::new(paren.start(), call.span.end), text)
            });
        }
    }
}

/// The span of the function that the call invokes, `getFunctionNodeFromIIFE` in the original.
fn invoked_function(call: &CallExpression<'_>, prototype_methods: bool) -> Option<Span> {
    let callee = match call.callee.without_parentheses() {
        Expression::ChainExpression(chain) => {
            if let Some(member) = chain.expression.as_member_expression()
                && prototype_methods
            {
                return method_of_function(member);
            }
            return None;
        }
        callee => callee,
    };
    if let Expression::FunctionExpression(function) = callee {
        return Some(function.span);
    }
    callee.as_member_expression().filter(|_| prototype_methods).and_then(method_of_function)
}

/// The function in `function () {}.call`.
fn method_of_function(member: &MemberExpression<'_>) -> Option<Span> {
    let Expression::FunctionExpression(function) = member.object().without_parentheses() else {
        return None;
    };
    let name = match member {
        MemberExpression::StaticMemberExpression(member) => member.property.name.as_str(),
        // ESTree has no node for the parentheses in `[("call")]`, so the name is still static
        MemberExpression::ComputedMemberExpression(member) => {
            match member.expression.without_parentheses() {
                Expression::StringLiteral(literal) => literal.value.as_str()?,
                Expression::TemplateLiteral(literal) => literal.single_quasi()?.as_str()?,
                _ => return None,
            }
        }
        MemberExpression::PrivateFieldExpression(_) => return None,
    };
    matches!(name, "call" | "apply").then_some(function.span)
}

/// The fix that moves the `)` of a needless pair around the call to the end of the function.
fn moved_paren<'a>(
    node: &AstNode<'a>,
    call: &CallExpression<'a>,
    function: Span,
    source_code: &SourceCode<'_>,
    ctx: &LintContext<'a>,
) -> Option<(Span, String)> {
    // ESTree has no node for the parentheses themselves
    let mut ancestors = ctx
        .nodes()
        .ancestor_kinds(node.id())
        .filter(|kind| !matches!(kind, AstKind::ParenthesizedExpression(_)));
    let mut parent = ancestors.next()?;
    let paren = source_code.token_after(call.span.end)?;
    let open = source_code.token_before(call.span.start)?;
    // Parentheses that the surrounding syntax needs are not grouping ones
    if open.kind() != Kind::LParen
        || paren.kind() != Kind::RParen
        || syntax_paren(parent, call.span, source_code)
            .is_some_and(|syntax| syntax.start() == open.start())
    {
        return None;
    }
    // A callee of `new` needs its parentheses
    let mut callee = call.span;
    if let AstKind::ChainExpression(chain) = parent {
        callee = chain.span;
        parent = ancestors.next()?;
    }
    if matches!(parent, AstKind::NewExpression(new) if new.callee.without_parentheses().span() == callee)
    {
        return None;
    }
    let text = format!("){}", source_code.text_of(Span::new(function.end, paren.start())));
    Some((Span::new(function.end, paren.end()), text))
}

/// The `(` that belongs to the parent's own syntax around a child, as in `if (child)`.
///
/// `getParentSyntaxParen` of `@eslint-community/eslint-utils`. A call inside an optional chain has
/// the chain as its parent, so the original finds no such `(` for it.
fn syntax_paren<'c>(
    parent: AstKind<'_>,
    child: Span,
    source_code: &SourceCode<'c>,
) -> Option<&'c Token> {
    let is_child = |expression: &Expression<'_>| expression.without_parentheses().span() == child;
    let only_argument = |arguments: &[Argument<'_>]| {
        matches!(arguments, [argument] if argument.as_expression().is_some_and(is_child))
    };
    let second_token = |span: Span| source_code.tokens_in(span).get(1);
    match parent {
        AstKind::CallExpression(call) if only_argument(&call.arguments) => {
            let after = call
                .type_arguments
                .as_ref()
                .map_or_else(|| call.callee.without_parentheses().span(), |types| types.span);
            source_code.token_after_of(after.end, Kind::LParen)
        }
        AstKind::NewExpression(new) if only_argument(&new.arguments) => {
            let after = new
                .type_arguments
                .as_ref()
                .map_or_else(|| new.callee.without_parentheses().span(), |types| types.span);
            source_code.token_after_of(after.end, Kind::LParen)
        }
        AstKind::DoWhileStatement(statement) if is_child(&statement.test) => {
            source_code.token_after_of(statement.body.span().end, Kind::LParen)
        }
        AstKind::IfStatement(statement) if is_child(&statement.test) => {
            second_token(statement.span)
        }
        AstKind::WhileStatement(statement) if is_child(&statement.test) => {
            second_token(statement.span)
        }
        AstKind::ImportExpression(import) if is_child(&import.source) => second_token(import.span),
        AstKind::SwitchStatement(statement) if is_child(&statement.discriminant) => {
            second_token(statement.span)
        }
        AstKind::WithStatement(statement) if is_child(&statement.object) => {
            second_token(statement.span)
        }
        _ => None,
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<WrapIife>();
}
