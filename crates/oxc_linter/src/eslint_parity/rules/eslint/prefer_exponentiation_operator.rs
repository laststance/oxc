use oxc_ast::{
    AstKind,
    ast::{CallExpression, Expression},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;
use oxc_syntax::operator::BinaryOperator;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        eslint_a::{
            binary_precedence, is_start_of_expression_statement, needs_preceding_semicolon,
            precedence_of,
        },
        eslint_tokens::{can_tokens_be_adjacent, is_parenthesised},
        estree_nodes::{is_argument, is_expression, parent},
        reference_tracker::{TraceMap, global_references},
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct PreferExponentiationOperator;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires the `**` operator instead of `Math.pow()`.
    ///
    /// ### Why is this bad?
    ///
    /// The operator is shorter and easier to read, and nobody can replace what it does.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// const area = Math.pow(side, 2);
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const area = side ** 2;
    /// ```
    PreferExponentiationOperator,
    eslint,
    style,
    tokens,
    fix = fix,
    version = "1.100.0",
    short_description = "Disallow the use of `Math.pow` in favor of the `**` operator.",
);

const CALL: TraceMap = TraceMap { is_called: true, ..TraceMap::NONE };
const MATH: TraceMap = TraceMap { properties: &[("pow", CALL)], ..TraceMap::NONE };
const GLOBALS: [(&str, TraceMap); 1] = [("Math", MATH)];

/// Whether `**` in place of the call needs parentheses because of what is around it.
fn needs_parentheses(node: &AstNode, call: &CallExpression, ctx: &LintContext) -> bool {
    let mut around = parent(node.id(), ctx);
    if matches!(around.kind(), AstKind::ChainExpression(_)) {
        around = parent(around.id(), ctx);
    }
    // As in the original, a call in a chain is not the operand itself
    let id = node.id();
    let precedence = precedence_of(around.kind());
    let binds_tight =
        precedence == -1 || precedence >= binary_precedence(BinaryOperator::Exponential);
    let is_needed = match around.kind() {
        AstKind::Class(class) if class.is_declaration() => true,
        // An array element needs none. The others have an ESTree type whose name does not end with
        // `Expression`.
        AstKind::ArrayExpression(_)
        | AstKind::TSTypeAssertion(_)
        | AstKind::TSEnumMember(_)
        | AstKind::TSExportAssignment(_)
        | AstKind::Decorator(_) => false,
        AstKind::BinaryExpression(binary) => {
            binds_tight
                && !(binary.operator == BinaryOperator::Exponential
                    && is_expression(&binary.right, id))
        }
        AstKind::CallExpression(around) => {
            !around.arguments.iter().any(|argument| is_argument(argument, id))
        }
        AstKind::NewExpression(around) => {
            !around.arguments.iter().any(|argument| is_argument(argument, id))
        }
        AstKind::ComputedMemberExpression(member) => !is_expression(&member.expression, id),
        kind => binds_tight && is_expression_type(kind),
    };
    is_needed && !is_parenthesised(&ctx.source_code(), call.span)
}

/// Whether the ESTree type of a node ends with `Expression`, for the kinds that the caller leaves.
fn is_expression_type(kind: AstKind) -> bool {
    matches!(
        kind,
        AstKind::SequenceExpression(_)
            | AstKind::AssignmentExpression(_)
            | AstKind::ConditionalExpression(_)
            | AstKind::LogicalExpression(_)
            | AstKind::PrivateInExpression(_)
            | AstKind::UnaryExpression(_)
            | AstKind::AwaitExpression(_)
            | AstKind::UpdateExpression(_)
            | AstKind::ImportExpression(_)
            | AstKind::StaticMemberExpression(_)
            | AstKind::PrivateFieldExpression(_)
            | AstKind::TaggedTemplateExpression(_)
            | AstKind::ObjectExpression(_)
            | AstKind::ArrowFunctionExpression(_)
            | AstKind::YieldExpression(_)
            | AstKind::TSAsExpression(_)
            | AstKind::TSSatisfiesExpression(_)
            | AstKind::TSNonNullExpression(_)
            | AstKind::TSInstantiationExpression(_)
    ) || matches!(kind, AstKind::Class(class) if class.is_expression())
        || matches!(kind, AstKind::Function(function) if function.is_expression())
}

/// The `**` expression that says the same as the call.
fn replacement<'a>(
    node: &AstNode<'a>,
    call: &CallExpression<'a>,
    base: &Expression<'a>,
    exponent: &Expression<'a>,
    ctx: &LintContext<'a>,
) -> String {
    let source_code = ctx.source_code();
    let precedence =
        |expression: &Expression| precedence_of(ctx.nodes().get_node(expression.node_id()).kind());
    let power = binary_precedence(BinaryOperator::Exponential);
    let parenthesize_base = precedence(base) <= power
        || matches!(base, Expression::AwaitExpression(_) | Expression::UnaryExpression(_));
    let parenthesize_exponent = precedence(exponent) < power;
    let is_start = is_start_of_expression_statement(node, ctx);
    let mut parenthesize_all = needs_parentheses(node, call, ctx);

    // `{`, `function` and `class` cannot start a statement
    if !parenthesize_all
        && !parenthesize_base
        && is_start
        && let Some(first) = source_code.first_token(base.span())
    {
        let first_text = source_code.value(first);
        parenthesize_all = matches!(first_text, "{" | "function" | "class")
            || (first_text == "async"
                && source_code
                    .token_after(first.end())
                    .is_some_and(|second| source_code.value(second) == "function"));
    }

    let mut prefix = "";
    let mut suffix = "";
    if !parenthesize_all {
        // The new text touches what the call touches, which can turn `+` and `++b` into `+++b`
        if !parenthesize_base
            && let Some(before) = source_code.token_before(call.span.start)
            && before.end() == call.span.start
            && source_code.first_token(base.span()).is_some_and(|first| {
                let text = source_code.value(first);
                !can_tokens_be_adjacent(before.kind(), Some(first.kind()), text)
            })
        {
            prefix = " ";
        }
        if !parenthesize_exponent
            && let Some(next) = source_code.token_after(call.span.end)
            && next.start() == call.span.end
            && source_code.last_token(exponent.span()).is_some_and(|last| {
                let text = source_code.value(next);
                !can_tokens_be_adjacent(last.kind(), Some(next.kind()), text)
            })
        {
            suffix = " ";
        }
    }

    let wrap = |text: &str, is_wrapped: bool| {
        if is_wrapped { format!("({text})") } else { text.to_string() }
    };
    let base = wrap(ctx.source_range(base.span()), parenthesize_base);
    let exponent = wrap(ctx.source_range(exponent.span()), parenthesize_exponent);
    let text = wrap(&format!("{base}**{exponent}"), parenthesize_all);
    if prefix.is_empty()
        && is_start
        && text.starts_with(['(', '[', '/', '`'])
        && needs_preceding_semicolon(call.span, ctx)
    {
        prefix = ";";
    }
    format!("{prefix}{text}{suffix}")
}

/// Reports one call of `Math.pow`.
fn report<'a>(node: &AstNode<'a>, call: &CallExpression<'a>, ctx: &LintContext<'a>) {
    let diagnostic =
        OxcDiagnostic::warn("Use the '**' operator instead of 'Math.pow'.").with_label(call.span);
    let arguments = match call.arguments.as_slice() {
        [base, exponent] => base.as_expression().zip(exponent.as_expression()),
        _ => None,
    };
    let Some((base, exponent)) = arguments else {
        ctx.diagnostic(diagnostic);
        return;
    };
    if ctx.comments_range(call.span.start..call.span.end).next().is_some() {
        ctx.diagnostic(diagnostic);
        return;
    }
    ctx.diagnostic_with_fix(diagnostic, |fixer| {
        let text = replacement(
            node,
            call,
            base.without_parentheses(),
            exponent.without_parentheses(),
            ctx,
        );
        fixer.replace(call.span, text)
    });
}

impl Rule for PreferExponentiationOperator {
    fn run_once(&self, ctx: &LintContext) {
        for reference in global_references(ctx, &GLOBALS) {
            let node = ctx.nodes().get_node(reference.node);
            if let AstKind::CallExpression(call) = node.kind() {
                report(node, call, ctx);
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<PreferExponentiationOperator>();
}
