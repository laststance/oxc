use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use oxc_ast::{AstKind, ast::*};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Kind;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};
use oxc_type_aware::{
    ast::Node,
    checker::{Checker, Type},
    core::P,
};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        ts_api_utils::{
            get_well_known_symbol_property_of_type, is_type_reference, number_index_type,
            union_constituents,
        },
        type_utils::{get_constrained_type_at_location, is_type_any_type},
        typescript::{
            Awaitable, first_token_of, get_await_token_removal_range, get_for_statement_head_loc,
            is_promise_aggregator_method, is_start_of_arrow_function_body_needing_parentheses,
            is_start_of_expression_statement_needing_parentheses, needs_to_be_awaited,
            unparenthesized,
        },
    },
    fixer::{RuleFix, RuleFixer},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct AwaitThenable(Config);

#[derive(Debug, Default, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Config {
    /// Whether `Promise.all` and similar methods may get values that are not promises, as long as
    /// one value may be a promise.
    pub allow_mixed_promise_arrays: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `await` on a value that is not a promise. It also checks `for await`,
    /// `await using`, and the values passed to `Promise.all`, `Promise.allSettled`, `Promise.any`
    /// and `Promise.race`.
    ///
    /// ### Why is this bad?
    ///
    /// Awaiting a plain value does nothing useful. Most often the author forgot to call a function,
    /// or expected a promise where there is none.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// await 'value';
    ///
    /// const createValue = () => 'value';
    /// await createValue();
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// await Promise.resolve('value');
    ///
    /// const createValue = async () => 'value';
    /// await createValue();
    /// ```
    AwaitThenable,
    typescript,
    correctness,
    suggestion,
    tokens,
    types,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow awaiting a value that is not a Thenable.",
);

impl Rule for AwaitThenable {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::error::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn to_configuration(&self) -> Option<Result<serde_json::Value, serde_json::Error>> {
        Some(serde_json::to_value(&self.0))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            AstKind::AwaitExpression(it) => check_await(node.id(), it, ctx),
            AstKind::CallExpression(it) => self.check_call(it, ctx),
            AstKind::ForOfStatement(it) if it.r#await => check_for_await(it, ctx),
            AstKind::VariableDeclaration(it) if it.kind == VariableDeclarationKind::AwaitUsing => {
                check_await_using(it, ctx);
            }
            _ => {}
        }
    }
}

fn check_await<'a>(node: NodeId, expression: &'a AwaitExpression<'a>, ctx: &LintContext<'a>) {
    let types = ctx.types();
    let argument = types.ts_expression(&expression.argument);
    let ty = types.type_of(&expression.argument);
    if needs_to_be_awaited(&mut types.checker(), argument, ty) != Awaitable::Never {
        return;
    }
    let message = "Unexpected `await` of a non-Promise (non-\"Thenable\") value.";
    let diagnostic = OxcDiagnostic::warn(message).with_label(expression.span);
    ctx.diagnostic_with_suggestion(diagnostic, |fixer| {
        remove_await(node, expression, fixer, ctx).with_message("Remove unnecessary `await`.")
    });
}

fn remove_await<'a>(
    node: NodeId,
    expression: &AwaitExpression<'a>,
    fixer: RuleFixer<'_, 'a>,
    ctx: &LintContext<'a>,
) -> RuleFix {
    let source = ctx.source_code();
    let Some(keyword) = source.first_token(expression.span) else { return fixer.noop() };
    let removal = fixer.delete_range(get_await_token_removal_range(&source, keyword));
    let Some(operand) = source.token_after(keyword.end()) else { return removal };
    if !is_start_of_arrow_function_body_needing_parentheses(node, operand, ctx)
        && !is_start_of_expression_statement_needing_parentheses(node, operand, ctx)
    {
        return removal;
    }
    let argument = unparenthesized(&expression.argument).span();
    let mut fixes = fixer.for_multifix().new_fix_with_capacity(3);
    fixes.push(removal);
    fixes.push(fixer.insert_text_before_range(argument, "("));
    fixes.push(fixer.insert_text_after_range(argument, ")"));
    fixes
}

fn check_for_await<'a>(statement: &'a ForOfStatement<'a>, ctx: &LintContext<'a>) {
    let types = ctx.types();
    let ty = types.type_of(&statement.right);
    if is_type_any_type(ty) || has_symbol(&mut types.checker(), ty, "asyncIterator") {
        return;
    }
    let source = ctx.source_code();
    let head = get_for_statement_head_loc(&source, statement.span, statement.body.span());
    let message = "Unexpected `for await...of` of a value that is not async iterable.";
    ctx.diagnostic_with_suggestion(OxcDiagnostic::warn(message).with_label(head), |fixer| {
        delete_await_keyword(statement.span, fixer, ctx)
            .with_message("Convert to an ordinary `for...of` loop.")
    });
}

fn check_await_using<'a>(declaration: &'a VariableDeclaration<'a>, ctx: &LintContext<'a>) {
    let types = ctx.types();
    for declarator in &declaration.declarations {
        let Some(init) = &declarator.init else { continue };
        let ty = types.type_of(init);
        if is_type_any_type(ty) || has_symbol(&mut types.checker(), ty, "asyncDispose") {
            continue;
        }
        let message = "Unexpected `await using` of a value that is not async disposable.";
        let diagnostic = OxcDiagnostic::warn(message).with_label(unparenthesized(init).span());
        // One keyword covers every variable, so with two of them there is no simple change
        if declaration.declarations.len() == 1 {
            ctx.diagnostic_with_suggestion(diagnostic, |fixer| {
                delete_await_keyword(declaration.span, fixer, ctx)
                    .with_message("Remove unnecessary `await`.")
            });
        } else {
            ctx.diagnostic(diagnostic);
        }
    }
}

fn delete_await_keyword(span: Span, fixer: RuleFixer<'_, '_>, ctx: &LintContext<'_>) -> RuleFix {
    let source = ctx.source_code();
    match first_token_of(&source, span, Kind::Await) {
        Some(keyword) => fixer.delete_range(get_await_token_removal_range(&source, keyword)),
        None => fixer.noop(),
    }
}

impl AwaitThenable {
    fn check_call<'a>(&self, call: &'a CallExpression<'a>, ctx: &LintContext<'a>) {
        if !is_promise_aggregator_method(call, ctx) {
            return;
        }
        let report = |span: Span| {
            let message = "Unexpected iterable of non-Promise (non-\"Thenable\") values passed to promise aggregator.";
            ctx.diagnostic(OxcDiagnostic::warn(message).with_label(span));
        };
        let types = ctx.types();
        let (argument, span) = match call.arguments.first() {
            None => return,
            Some(Argument::SpreadElement(it)) => {
                (types.ts_node(AstKind::SpreadElement(it)), it.span)
            }
            Some(argument) => {
                let argument = unparenthesized(argument.to_expression());
                // Each element of a literal gets its own report
                if let Expression::ArrayExpression(array) = argument
                    && !self.is_mixed(types.ts_expression(argument), &mut types.checker())
                {
                    for element in &array.elements {
                        let (node, span) = match element {
                            ArrayExpressionElement::Elision(_) => continue,
                            ArrayExpressionElement::SpreadElement(it) => {
                                (types.ts_node(AstKind::SpreadElement(it)), it.span)
                            }
                            element => {
                                let element = unparenthesized(element.to_expression());
                                (types.ts_expression(element), element.span())
                            }
                        };
                        let mut checker = types.checker();
                        let ty = get_constrained_type_at_location(&mut checker, node);
                        if is_always_non_awaitable(&mut checker, ty, node) {
                            report(span);
                        }
                    }
                    return;
                }
                (types.ts_expression(argument), argument.span())
            }
        };
        let mut checker = types.checker();
        if self.is_mixed(argument, &mut checker) {
            return;
        }
        let ty = get_constrained_type_at_location(&mut checker, argument);
        if is_invalid_promise_aggregator_input(&mut checker, argument, ty) {
            report(span);
        }
    }

    /// Whether the option allows this argument, because one of its values may be a promise.
    fn is_mixed(&self, node: P<Node>, checker: &mut Checker) -> bool {
        if !self.0.allow_mixed_promise_arrays {
            return false;
        }
        let ty = get_constrained_type_at_location(checker, node);
        union_constituents(&ty).iter().any(|part| {
            value_types_of_array_like(checker, *part)
                .into_iter()
                .any(|value| !is_always_non_awaitable(checker, value, node))
        })
    }
}

fn is_invalid_promise_aggregator_input(checker: &mut Checker, node: P<Node>, ty: P<Type>) -> bool {
    // TypeScript already reports a value that is not iterable
    if !union_constituents(&ty)
        .iter()
        .all(|part| get_well_known_symbol_property_of_type(checker, *part, "iterator").is_some())
    {
        return false;
    }
    union_constituents(&ty).iter().any(|part| {
        value_types_of_array_like(checker, *part).into_iter().any(|value| {
            union_constituents(&value)
                .iter()
                .any(|part| needs_to_be_awaited(checker, node, *part) == Awaitable::Never)
        })
    })
}

fn value_types_of_array_like(checker: &mut Checker, ty: P<Type>) -> Vec<P<Type>> {
    if ty.is_tuple_type() {
        return checker.get_type_arguments(ty).to_vec();
    }
    if checker.is_array_like_type_exported(ty) {
        return number_index_type(checker, ty).into_iter().collect();
    }
    // `Iterable<T>`
    if is_type_reference(ty) {
        return checker.get_type_arguments(ty).iter().take(1).copied().collect();
    }
    vec![]
}

fn is_always_non_awaitable(checker: &mut Checker, ty: P<Type>, node: P<Node>) -> bool {
    union_constituents(&ty)
        .iter()
        .all(|part| needs_to_be_awaited(checker, node, *part) == Awaitable::Never)
}

/// Whether a part of the type has a property such as `[Symbol.asyncIterator]`.
fn has_symbol(checker: &mut Checker, ty: P<Type>, name: &str) -> bool {
    union_constituents(&ty)
        .iter()
        .any(|part| get_well_known_symbol_property_of_type(checker, *part, name).is_some())
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<AwaitThenable>();
}
