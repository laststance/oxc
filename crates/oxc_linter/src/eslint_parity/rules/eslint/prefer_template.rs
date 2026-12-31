use cow_utils::CowUtils;
use rustc_hash::FxHashSet;

use oxc_ast::{
    AstKind,
    ast::{BinaryExpression, Expression},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};
use oxc_syntax::operator::BinaryOperator;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        automatic_semicolons::{is_start_of_expression_statement, needs_preceding_semicolon},
        estree_nodes::parent,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct PreferTemplate;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires template literals instead of `+` on strings and other values.
    ///
    /// ### Why is this bad?
    ///
    /// A template literal shows the shape of the result, without quotes and `+` in between.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// const greeting = "Hello, " + name + "!";
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const greeting = `Hello, ${name}!`;
    /// ```
    PreferTemplate,
    eslint,
    style,
    tokens,
    fix = fix,
    version = "1.100.0",
    short_description = "Require template literals instead of string concatenation.",
);

/// The `+` that an expression is, without its parentheses.
fn concatenation<'c, 'a>(expression: &'c Expression<'a>) -> Option<&'c BinaryExpression<'a>> {
    match expression.without_parentheses() {
        Expression::BinaryExpression(binary) if binary.operator == BinaryOperator::Addition => {
            Some(binary)
        }
        _ => None,
    }
}

/// Matches `"a"` and `` `a` ``.
fn is_string(expression: &Expression) -> bool {
    matches!(
        expression.without_parentheses(),
        Expression::StringLiteral(_) | Expression::TemplateLiteral(_)
    )
}

/// The values that the `+` of a chain add up, from left to right.
fn operands<'c, 'a>(binary: &'c BinaryExpression<'a>) -> Vec<&'c Expression<'a>> {
    let mut found = Vec::new();
    let mut pending = vec![&binary.right, &binary.left];
    while let Some(expression) = pending.pop() {
        match concatenation(expression) {
            Some(inner) => pending.extend([&inner.right, &inner.left]),
            None => found.push(expression.without_parentheses()),
        }
    }
    found
}

/// Matches `\1` to `\9`, and `\0` before a digit, which no template literal can hold.
fn has_octal_escape(raw: &str) -> bool {
    let mut chars = raw.chars().peekable();
    while let Some(char) = chars.next() {
        if char != '\\' {
            continue;
        }
        match chars.next() {
            Some('1'..='9') => return true,
            Some('0') if chars.peek().is_some_and(char::is_ascii_digit) => return true,
            _ => {}
        }
    }
    false
}

/// The template literal for the text of a string literal, which still has its quotes.
fn from_string(raw: &str) -> String {
    let quote = &raw[..1];
    let content = &raw[1..raw.len() - 1];
    let mut escaped = String::with_capacity(content.len() + 2);
    escaped.push('`');
    let mut backslashes = 0;
    let mut chars = content.chars().peekable();
    while let Some(char) = chars.next() {
        // `${` and a backtick would mean something in a template, unless they are escaped
        if (char == '`' || (char == '$' && chars.peek() == Some(&'{'))) && backslashes % 2 == 0 {
            escaped.push('\\');
        }
        backslashes = if char == '\\' { backslashes + 1 } else { 0 };
        escaped.push(char);
    }
    let mut escaped = escaped.cow_replace(&format!("\\{quote}"), quote).into_owned();
    escaped.push('`');
    escaped
}

/// Whether the original takes the template to start, or end, with `${`.
///
/// It means to see that for template literals too, but its check for them never holds.
fn is_curly_edge(expression: &Expression) -> bool {
    let mut expression = expression.without_parentheses();
    while let Expression::BinaryExpression(binary) = expression {
        expression = binary.left.without_parentheses();
    }
    !matches!(expression, Expression::StringLiteral(_) | Expression::TemplateLiteral(_))
}

/// The text between two offsets, without the tokens in it.
fn text_between(start: u32, end: u32, ctx: &LintContext) -> String {
    let source_code = ctx.source_code();
    let mut text = String::new();
    let mut at = start;
    for token in source_code.tokens_in(Span::new(start, end)) {
        text.push_str(ctx.source_range(Span::new(at, token.start())));
        at = token.end();
    }
    text.push_str(ctx.source_range(Span::new(at, end)));
    text
}

/// The template literal for an expression, with text to put around it inside of `${}`.
fn template<'a>(
    expression: &Expression<'a>,
    before: &str,
    after: &str,
    ctx: &LintContext<'a>,
) -> String {
    let expression = expression.without_parentheses();
    match expression {
        Expression::StringLiteral(literal) => from_string(ctx.source_range(literal.span)),
        Expression::TemplateLiteral(literal) => ctx.source_range(literal.span).to_string(),
        _ => concatenation(expression)
            .and_then(|binary| joined(binary, before, after, ctx))
            .unwrap_or_else(|| {
                format!("`${{{before}{}{after}}}`", ctx.source_range(expression.span()))
            }),
    }
}

/// One template literal for both sides of a `+`, unless none of the values is a string.
fn joined<'a>(
    binary: &BinaryExpression<'a>,
    before: &str,
    after: &str,
    ctx: &LintContext<'a>,
) -> Option<String> {
    if !operands(binary).into_iter().any(is_string) {
        return None;
    }
    let left = binary.left.without_parentheses();
    let right = binary.right.without_parentheses();
    let source_code = ctx.source_code();
    let plus = source_code
        .tokens_in(Span::new(binary.left.span().end, binary.right.span().start))
        .iter()
        .find(|token| source_code.value(token) == "+")?;
    let before_plus = text_between(left.span().end, plus.start(), ctx);
    let after_plus = text_between(plus.end(), right.span().start, ctx);
    let between = format!("{before_plus}{after_plus}");
    // A value that is not a string gets a `${}`, which can take the text in between
    let ends_curly = match left {
        Expression::BinaryExpression(left) => is_curly_edge(&left.right),
        Expression::PrivateInExpression(left) => is_curly_edge(&left.right),
        left => is_curly_edge(left),
    };
    if ends_curly {
        let mut text = template(left, before, &between, ctx);
        text.pop();
        text.push_str(&template(right, "", after, ctx)[1..]);
        return Some(text);
    }
    if is_curly_edge(right) {
        let mut text = template(left, before, "", ctx);
        text.pop();
        text.push_str(&template(right, &between, after, ctx)[1..]);
        return Some(text);
    }
    // The original passes `after` as the text before the right side
    Some(format!(
        "{}{before_plus}+{after_plus}{}",
        template(left, before, "", ctx),
        template(right, after, "", ctx)
    ))
}

/// The outermost `+` around a node.
fn top_concatenation<'c, 'a>(
    node: &AstNode<'a>,
    ctx: &'c LintContext<'a>,
) -> Option<(&'c AstNode<'a>, &'c BinaryExpression<'a>)> {
    let mut top = None;
    let mut around = parent(node.id(), ctx);
    while let AstKind::BinaryExpression(binary) = around.kind()
        && binary.operator == BinaryOperator::Addition
    {
        top = Some((around, binary));
        around = parent(around.id(), ctx);
    }
    top
}

impl Rule for PreferTemplate {
    fn run_once(&self, ctx: &LintContext) {
        // Where the chains start that were already looked at. A chain inside of another one can
        // start at the same place, and then the original skips the outer one.
        let mut done = FxHashSet::default();
        for node in ctx.nodes() {
            if !matches!(node.kind(), AstKind::StringLiteral(_) | AstKind::TemplateLiteral(_)) {
                continue;
            }
            let Some((top, binary)) = top_concatenation(node, ctx) else { continue };
            if !done.insert(binary.span.start) {
                continue;
            }
            let operands = operands(binary);
            if operands.iter().all(|operand| is_string(operand)) {
                continue;
            }
            let diagnostic =
                OxcDiagnostic::warn("Unexpected string concatenation.").with_label(binary.span);
            let has_octal = operands.iter().any(|operand| {
                matches!(operand, Expression::StringLiteral(literal)
                    if has_octal_escape(ctx.source_range(literal.span)))
            });
            if has_octal {
                ctx.diagnostic(diagnostic);
                continue;
            }
            ctx.diagnostic_with_fix(diagnostic, |fixer| {
                let needs_semicolon = is_start_of_expression_statement(top, ctx)
                    && needs_preceding_semicolon(binary.span, ctx);
                let prefix = if needs_semicolon { ";" } else { "" };
                // The chain has a string, the one that led here
                let text = joined(binary, "", "", ctx).unwrap_or_default();
                fixer.replace(binary.span, format!("{prefix}{text}"))
            });
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<PreferTemplate>();
}
