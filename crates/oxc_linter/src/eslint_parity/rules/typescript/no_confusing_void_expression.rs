use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use oxc_ast::{
    AstKind,
    ast::{ArrowFunctionExpression, Expression, ReturnStatement, UnaryOperator},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Kind;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};
use oxc_type_aware::{
    checker::{Checker, Type, TypeFlags},
    core::P,
};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        ts_api_utils::{get_call_signatures_of_type, is_type_flag_set, union_constituents},
        typescript::{
            FunctionNode, constrained_type_at, constrained_type_of, contextual_type_at,
            estree_parent_node, get_parent_function_node, is_same_expression, unparenthesized,
        },
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct NoConfusingVoidExpression(Config);

#[derive(Debug, Default, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Config {
    /// Whether arrow functions without braces may give back a void expression.
    ignore_arrow_shorthand: bool,
    /// Whether the `void` operator in front of the expression makes it fine.
    ignore_void_operator: bool,
    /// Whether a function whose return type has `void` may give back a void expression.
    ignore_void_returning_functions: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows the result of a call that gives nothing back as a value.
    ///
    /// ### Why is this bad?
    ///
    /// A reader expects that the code uses the value for something. Often the author took the
    /// function for one that returns a value.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// const result = alert('Hello');
    ///
    /// promise.then(value => window.postMessage(value));
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// alert('Hello');
    ///
    /// promise.then(value => {
    ///   window.postMessage(value);
    /// });
    /// ```
    NoConfusingVoidExpression,
    typescript,
    pedantic,
    fix_suggestion,
    tokens,
    types,
    config = Config,
    version = "1.100.0",
    short_description = "Require expressions of type void to appear in statement position.",
);

/// The code around a void expression that uses its value.
enum User<'a> {
    Arrow(&'a ArrowFunctionExpression<'a>),
    Return(&'a ReturnStatement<'a>, &'a Expression<'a>),
    Other,
}

impl Rule for NoConfusingVoidExpression {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::error::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn to_configuration(&self) -> Option<Result<serde_json::Value, serde_json::Error>> {
        Some(serde_json::to_value(&self.0))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        if !matches!(
            node.kind(),
            AstKind::AwaitExpression(_)
                | AstKind::CallExpression(_)
                | AstKind::TaggedTemplateExpression(_)
        ) {
            return;
        }
        let Some(user) = self.find_user(node.id(), ctx) else { return };
        if !is_void_like(constrained_type_at(ctx.types(), node.kind())) {
            return;
        }
        let span = node.kind().span();
        let options = &self.0;
        let report = |message: &'static str| OxcDiagnostic::warn(message).with_label(span);
        let with_void = || format!("void {}", ctx.source_range(span));
        match user {
            User::Arrow(arrow) => {
                if options.ignore_void_returning_functions
                    && returns_void(FunctionNode::Arrow(arrow), ctx)
                {
                    return;
                }
                if options.ignore_void_operator {
                    let diagnostic = report("Void expressions returned from an arrow function shorthand must be marked explicitly with the `void` operator.");
                    ctx.diagnostic_with_fix(diagnostic, |fixer| fixer.replace(span, with_void()));
                    return;
                }
                let diagnostic = report("Returning a void expression from an arrow function shorthand is forbidden. Please add braces to the arrow function.");
                let Some(body) = arrow.body.as_expression().map(unparenthesized) else { return };
                let token = ctx.source_code().token_before_of(body.span().start, Kind::Arrow);
                match token.filter(|_| can_fix(body, Some(FunctionNode::Arrow(arrow)), ctx)) {
                    Some(token) => ctx.diagnostic_with_fix(diagnostic, |fixer| {
                        let fixer = fixer.for_multifix();
                        let mut fix = fixer.new_fix_with_capacity(2);
                        let body = body.span();
                        fix.push(fixer.replace(Span::new(token.end(), body.start), " { "));
                        fix.push(fixer.replace(Span::new(body.end, arrow.span.end), "; }"));
                        fix.with_message("Add braces to the arrow function.")
                    }),
                    None => ctx.diagnostic(diagnostic),
                }
            }
            User::Return(statement, value) => {
                let function = get_parent_function_node(statement.node_id.get(), ctx);
                if options.ignore_void_returning_functions
                    && function.is_some_and(|function| returns_void(function, ctx))
                {
                    return;
                }
                if options.ignore_void_operator {
                    let diagnostic = report("Void expressions returned from a function must be marked explicitly with the `void` operator.");
                    ctx.diagnostic_with_fix(diagnostic, |fixer| fixer.replace(span, with_void()));
                    return;
                }
                report_return(statement, value, function, &report, ctx);
            }
            User::Other if options.ignore_void_operator => {
                let diagnostic = report("Void expressions used inside another expression must be moved to its own statement or marked explicitly with the `void` operator.");
                ctx.diagnostic_with_suggestion(diagnostic, |fixer| {
                    fixer
                        .replace(span, with_void())
                        .with_message("Mark with an explicit `void` operator.")
                });
            }
            User::Other => ctx.diagnostic(report("Placing a void expression inside another expression is forbidden. Move it to its own statement instead.")),
        }
    }
}

fn report_return<'a>(
    statement: &'a ReturnStatement<'a>,
    value: &'a Expression<'a>,
    function: Option<FunctionNode<'a>>,
    report: &dyn Fn(&'static str) -> OxcDiagnostic,
    ctx: &LintContext<'a>,
) {
    let text = ctx.source_range(value.span());
    // The line above has no `;`, and would go on with these characters
    let semicolon = if text.starts_with(['(', '[']) { ";" } else { "" };
    if is_final_return(statement, ctx) {
        let diagnostic = report(
            "Returning a void expression from a function is forbidden. Please remove the `return` statement.",
        );
        if can_fix(value, function, ctx) {
            ctx.diagnostic_with_fix(diagnostic, |fixer| {
                fixer.replace(statement.span, format!("{semicolon}{text};"))
            });
        } else {
            ctx.diagnostic(diagnostic);
        }
        return;
    }
    let diagnostic = report(
        "Returning a void expression from a function is forbidden. Please move it before the `return` statement.",
    );
    let mut code = format!("{semicolon}{text}; return;");
    // `if (a) return b();` needs a block for two statements
    if !matches!(
        ctx.nodes().parent_kind(statement.node_id.get()),
        AstKind::BlockStatement(_) | AstKind::FunctionBody(_)
    ) {
        code = format!("{{ {code} }}");
    }
    ctx.diagnostic_with_fix(diagnostic, |fixer| fixer.replace(statement.span, code));
}

impl NoConfusingVoidExpression {
    /// Finds the code that uses the value of the node, or `None` if nothing does.
    fn find_user<'a>(&self, mut node: NodeId, ctx: &LintContext<'a>) -> Option<User<'a>> {
        loop {
            let parent = estree_parent_node(node, ctx);
            match parent.kind() {
                AstKind::ExpressionStatement(_) => return None,
                AstKind::SequenceExpression(it)
                    if !it
                        .expressions
                        .last()
                        .is_some_and(|last| is_same_expression(last, node)) =>
                {
                    return None;
                }
                // `a && b()` and `a ? b() : c()` can be statements
                AstKind::LogicalExpression(it) if is_same_expression(&it.right, node) => {}
                AstKind::ConditionalExpression(it) if !is_same_expression(&it.test, node) => {}
                AstKind::ChainExpression(_) => {}
                AstKind::ArrowFunctionExpression(it) => {
                    return (!self.0.ignore_arrow_shorthand).then_some(User::Arrow(it));
                }
                AstKind::UnaryExpression(it)
                    if it.operator == UnaryOperator::Void && self.0.ignore_void_operator =>
                {
                    return None;
                }
                AstKind::ReturnStatement(it) => {
                    return Some(User::Return(it, unparenthesized(it.argument.as_ref()?)));
                }
                _ => return Some(User::Other),
            }
            node = parent.id();
        }
    }
}

fn is_void_like(ty: P<Type>) -> bool {
    is_type_flag_set(ty, TypeFlags::VoidLike)
}

/// Whether the statement is the last one of a function.
fn is_final_return(statement: &ReturnStatement<'_>, ctx: &LintContext<'_>) -> bool {
    let AstKind::FunctionBody(body) = ctx.nodes().parent_kind(statement.node_id.get()) else {
        return false;
    };
    body.statements.last().is_some_and(|last| last.span() == statement.span)
}

/// Whether the function can end without a value. Nobody else then needs the value either.
fn can_fix<'a>(
    value: &'a Expression<'a>,
    function: Option<FunctionNode<'a>>,
    ctx: &LintContext<'a>,
) -> bool {
    let types = ctx.types();
    if !is_void_like(constrained_type_of(types, value)) {
        return false;
    }
    let Some(function) = function else { return false };
    if function.return_type().is_none() {
        return true;
    }
    let Some(node) = types.ts_node(function.kind()).type_node() else { return true };
    let mut checker = types.checker();
    let mut ty = checker.get_type_from_type_node(node);
    if function.is_async() {
        ty = checker.get_awaited_type(ty).unwrap_or(ty);
    }
    union_constituents(&ty)
        .iter()
        .any(|part| is_type_flag_set(*part, TypeFlags::Any | TypeFlags::VoidLike))
}

/// Whether the written or expected return type of the function has `void`.
fn returns_void<'a>(function: FunctionNode<'a>, ctx: &LintContext<'a>) -> bool {
    let types = ctx.types();
    let node = types.ts_node(function.kind());
    let has_void = |ty: P<Type>| {
        union_constituents(&ty).iter().any(|part| is_type_flag_set(*part, TypeFlags::Void))
    };
    if function.return_type().is_some() {
        return node
            .type_node()
            .is_some_and(|node| has_void(types.checker().get_type_from_type_node(node)));
    }
    if matches!(function.kind(), AstKind::Function(it) if it.is_function_declaration()) {
        return false;
    }
    let Some(expected) = contextual_type_at(types, node) else { return false };
    let mut checker = types.checker();
    let checker: &mut Checker = &mut checker;
    union_constituents(&expected).iter().any(|part| {
        get_call_signatures_of_type(checker, *part)
            .into_iter()
            .any(|signature| has_void(checker.get_return_type_of_signature(signature)))
    })
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoConfusingVoidExpression>();
}
