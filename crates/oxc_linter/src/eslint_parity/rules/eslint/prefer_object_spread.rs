use oxc_ast::{
    AstKind, Comment,
    ast::{Argument, CallExpression, Expression, ObjectExpression, ObjectPropertyKind},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::{Kind, Token};
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::{
        source_code::{is_line_break, is_whitespace},
        utils::{
            ast_utils::get_static_property_name,
            automatic_semicolons::{is_start_of_expression_statement, needs_preceding_semicolon},
            eslint_tokens::is_parenthesised,
            estree_nodes::parent,
            reference_tracker::{TraceMap, global_references},
        },
    },
    fixer::{RuleFix, RuleFixer},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct PreferObjectSpread;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires object spread instead of `Object.assign` with a literal as its first argument.
    ///
    /// ### Why is this bad?
    ///
    /// `{ ...a, b }` says the same as `Object.assign({}, a, { b })` and is easier to read.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// Object.assign({}, foo);
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// ({ ...foo });
    /// ```
    PreferObjectSpread,
    eslint,
    style,
    tokens,
    fix = fix,
    version = "1.100.0",
    short_description = "Disallow `Object.assign` with an object literal as the first argument.",
);

const CALL: TraceMap = TraceMap { is_called: true, ..TraceMap::NONE };
const OBJECT: TraceMap = TraceMap { properties: &[("assign", CALL)], ..TraceMap::NONE };
const GLOBALS: [(&str, TraceMap); 1] = [("Object", OBJECT)];

fn object_of<'c, 'a>(argument: &'c Argument<'a>) -> Option<&'c ObjectExpression<'a>> {
    match argument.as_expression()?.without_parentheses() {
        Expression::ObjectExpression(object) => Some(object),
        _ => None,
    }
}

fn has_accessor(object: &ObjectExpression) -> bool {
    object.properties.iter().any(|property| {
        matches!(property, ObjectPropertyKind::MethodProperty(method) if method.kind.is_accessor())
    })
}

fn has_proto(object: &ObjectExpression) -> bool {
    object.properties.iter().any(|property| {
        let key = match property {
            ObjectPropertyKind::ObjectProperty(property) => &property.key,
            ObjectPropertyKind::MethodProperty(method) => &method.key,
            ObjectPropertyKind::SpreadProperty(_) => return false,
        };
        get_static_property_name(key).is_some_and(|name| name == "__proto__")
    })
}

/// Whether an object literal in place of the call needs parentheses around it.
fn needs_parentheses(node: &AstNode, call: &CallExpression, ctx: &LintContext) -> bool {
    match parent(node.id(), ctx).kind() {
        AstKind::VariableDeclarator(_)
        | AstKind::ArrayExpression(_)
        | AstKind::ReturnStatement(_)
        | AstKind::CallExpression(_)
        | AstKind::ObjectProperty(_)
        | AstKind::BindingProperty(_)
        | AstKind::AssignmentTargetPropertyProperty(_)
        | AstKind::AssignmentExpression(_) => false,
        _ => !is_parenthesised(&ctx.source_code(), call.span),
    }
}

/// Whether a spread argument needs parentheses that it does not have yet.
fn argument_needs_parentheses(argument: &Expression, ctx: &LintContext) -> bool {
    matches!(
        argument,
        Expression::AssignmentExpression(_)
            | Expression::ArrowFunctionExpression(_)
            | Expression::ConditionalExpression(_)
    ) && !is_parenthesised(&ctx.source_code(), argument.span())
}

/// The first and last token of an argument, which can be one and the same, and every parenthesis
/// around it, in source order.
///
/// @param `opening` - Where the `(` of the argument list is, which does not count.
fn parentheses_of<'c>(span: Span, opening: u32, ctx: &'c LintContext) -> Vec<&'c Token> {
    let source_code = ctx.source_code();
    let mut tokens = Vec::<&Token>::new();
    tokens.extend(source_code.first_token(span));
    tokens.extend(source_code.last_token(span));
    let mut before = source_code.token_before(span.start);
    let mut after = source_code.token_after(span.end);
    while let (Some(left), Some(right)) = (before, after)
        && left.start() > opening
        && left.kind() == Kind::LParen
        && right.kind() == Kind::RParen
    {
        tokens.extend([left, right]);
        before = source_code.token_before(left.start());
        after = source_code.token_after(right.end());
    }
    tokens.sort_unstable_by_key(|token| token.start());
    tokens
}

fn is_space(char: char) -> bool {
    is_whitespace(char) || is_line_break(char)
}

/// Where the blanks before a token start, unless a line comment comes first.
fn start_with_spaces(token: Span, ctx: &LintContext) -> u32 {
    let source_code = ctx.source_code();
    // `-->` is a line comment too
    let follows_line_comment =
        source_code.comments_before(token.start).last().is_some_and(Comment::is_line);
    if follows_line_comment {
        return token.start;
    }
    let before = ctx.source_range(Span::new(0, token.start));
    u32::try_from(before.trim_end_matches(is_space).len()).unwrap_or(token.start)
}

/// Where the blanks after a token end.
fn end_with_spaces(token: Span, ctx: &LintContext) -> u32 {
    let rest = &ctx.source_text()[token.end as usize..];
    token.end + u32::try_from(rest.len() - rest.trim_start_matches(is_space).len()).unwrap_or(0)
}

/// Rewrites the call as an object literal that spreads the other arguments.
fn spread_fix(
    node: &AstNode,
    call: &CallExpression,
    fixer: &RuleFixer,
    ctx: &LintContext,
) -> Option<RuleFix> {
    let source_code = ctx.source_code();
    let callee_end = call.callee.without_parentheses().span().end;
    let opening = source_code.token_after_of(callee_end, Kind::LParen)?;
    let closing = source_code.last_token(call.span)?;
    let mut fix = fixer.new_fix_with_capacity(3 + call.arguments.len() * 4);
    // The callee and its type arguments go
    fix.push(fixer.delete_range(Span::new(call.span.start, opening.start())));
    if needs_parentheses(node, call, ctx) {
        let needs_semicolon = is_start_of_expression_statement(node, ctx)
            && needs_preceding_semicolon(call.span, ctx);
        let start = if needs_semicolon { ";({" } else { "({" };
        fix.push(fixer.replace(opening.span(), start));
        fix.push(fixer.replace(closing.span(), "})"));
    } else {
        fix.push(fixer.replace(opening.span(), "{"));
        fix.push(fixer.replace(closing.span(), "}"));
    }

    for argument in &call.arguments {
        let expression = argument.as_expression()?.without_parentheses();
        let mut parentheses = parentheses_of(expression.span(), opening.start(), ctx);
        let left = parentheses.remove(0).span();
        let right = parentheses.pop()?.span();
        let Expression::ObjectExpression(object) = expression else {
            if argument_needs_parentheses(expression, ctx) {
                fix.push(fixer.insert_text_before_range(left, "...("));
                fix.push(fixer.insert_text_after_range(right, ")"));
            } else {
                fix.push(fixer.insert_text_before_range(left, "..."));
            }
            continue;
        };
        // The braces and the inner parentheses go, with the blanks inside of the braces
        for token in parentheses {
            fix.push(fixer.delete_range(token.span()));
        }
        let left_end = end_with_spaces(left, ctx);
        fix.push(fixer.delete_range(Span::new(left.start, left_end)));
        let right_start = start_with_spaces(right, ctx).max(left_end);
        fix.push(fixer.delete_range(Span::new(right_start, right.end)));

        // Do not leave two commas behind
        let is_comma = |token: &&Token| token.kind() == Kind::Comma;
        let has_trailing_comma = source_code
            .last_token(object.span)
            .and_then(|brace| source_code.token_before(brace.start()))
            .is_some_and(|token| token.kind() == Kind::Comma);
        if (object.properties.is_empty() || has_trailing_comma)
            && let Some(comma) = source_code.token_after(right.end).filter(is_comma)
        {
            fix.push(fixer.delete_range(comma.span()));
        }
    }
    Some(fix.with_message("Use object spread."))
}

impl Rule for PreferObjectSpread {
    fn run_once(&self, ctx: &LintContext) {
        for reference in global_references(ctx, &GLOBALS) {
            let node = ctx.nodes().get_node(reference.node);
            let AstKind::CallExpression(call) = node.kind() else { continue };
            let Some(first) = call.arguments.first().and_then(object_of) else { continue };
            if call.arguments.iter().any(Argument::is_spread) {
                continue;
            }
            // With sources to copy from, accessors and `__proto__` would change their meaning
            if call.arguments.len() > 1
                && (has_accessor(first)
                    || call
                        .arguments
                        .iter()
                        .skip(1)
                        .filter_map(object_of)
                        .any(|object| has_accessor(object) || has_proto(object)))
            {
                continue;
            }
            let message = if call.arguments.len() == 1 {
                "Use an object literal instead of `Object.assign`. eg: `{ foo: bar }`."
            } else {
                "Use an object spread instead of `Object.assign` eg: `{ ...foo }`."
            };
            let diagnostic = OxcDiagnostic::warn(message).with_label(call.span);
            ctx.diagnostic_with_fix(diagnostic, |fixer| {
                spread_fix(node, call, &fixer, ctx).unwrap_or_else(|| fixer.noop())
            });
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<PreferObjectSpread>();
}
