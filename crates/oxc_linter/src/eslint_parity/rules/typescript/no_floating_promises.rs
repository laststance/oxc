use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use oxc_ast::{AstKind, ast::*};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};
use oxc_type_aware::{
    ast::{Node, Symbol},
    checker::{Checker, Type},
    core::P,
};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        ts_api_utils::{call_signatures, union_constituents},
        type_utils::{
            TypeOrValueSpecifier, is_builtin_symbol_like, type_matches_some_specifier,
            value_matches_some_specifier,
        },
        typescript::{
            OperatorPrecedence, get_operator_precedence_for_node, get_static_name,
            is_parenthesized, parse_promise_call, skip_chain_expression, unparenthesized,
        },
    },
    fixer::{RuleFix, RuleFixer},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct NoFloatingPromises(Box<Config>);

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Config {
    /// Functions whose calls may float.
    pub allow_for_known_safe_calls: Vec<TypeOrValueSpecifier>,
    /// Types that may float.
    pub allow_for_known_safe_promises: Vec<TypeOrValueSpecifier>,
    /// Whether to check every value with a `then` method, not only the built-in `Promise`.
    pub check_thenables: bool,
    /// Whether to skip async functions that are called where they are written.
    #[serde(rename = "ignoreIIFE")]
    pub ignore_iife: bool,
    /// Whether the `void` operator marks a promise as handled.
    pub ignore_void: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            allow_for_known_safe_calls: vec![],
            allow_for_known_safe_promises: vec![],
            check_thenables: false,
            ignore_iife: false,
            ignore_void: true,
        }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires that code handles every promise it creates. A promise counts as handled if the code
    /// awaits it, returns it, assigns it, marks it with `void`, or calls `.catch()` or a `.then()`
    /// with two arguments. Arrays of promises have to go through `Promise.all()` or a similar
    /// method.
    ///
    /// ### Why is this bad?
    ///
    /// Nothing waits for such a promise, so later code can run too early. If it is rejected, the
    /// error is lost or stops the process.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// async function save() {}
    /// save();
    ///
    /// Promise.reject('value').finally();
    ///
    /// [1, 2, 3].map(async x => x + 1);
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// async function save() {}
    /// await save();
    /// void save();
    ///
    /// Promise.reject('value').catch(() => {});
    ///
    /// await Promise.all([1, 2, 3].map(async x => x + 1));
    /// ```
    NoFloatingPromises,
    typescript,
    correctness,
    suggestion,
    types,
    config = Config,
    version = "1.100.0",
    short_description = "Require Promise-like statements to be handled appropriately.",
);

/// How a promise is left without a handler.
enum Unhandled {
    Promise,
    PromiseArray,
    /// `.then()` or `.catch()` got something else than a function.
    NonFunctionHandler,
}

impl Rule for NoFloatingPromises {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::error::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn to_configuration(&self) -> Option<Result<serde_json::Value, serde_json::Error>> {
        Some(serde_json::to_value(&*self.0))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            AstKind::ArrowFunctionExpression(it) => {
                if let Some(body) = it.body.as_expression()
                    && let body @ Expression::UnaryExpression(_) = unparenthesized(body)
                {
                    self.check(body.span(), AstKind::from_expression(body), ctx);
                }
            }
            AstKind::ExpressionStatement(it) if !self.0.ignore_iife || !is_iife(&it.expression) => {
                self.check(it.span, skip_chain_expression(&it.expression), ctx);
            }
            _ => {}
        }
    }
}

/// The original does not look whether the function is async.
fn is_iife(expression: &Expression<'_>) -> bool {
    matches!(unparenthesized(expression), Expression::CallExpression(call) if matches!(
        unparenthesized(&call.callee),
        Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_)
    ))
}

impl NoFloatingPromises {
    fn check<'a>(&self, span: Span, expression: AstKind<'a>, ctx: &LintContext<'a>) {
        if self.is_known_safe_call(expression, ctx) {
            return;
        }
        let Some(unhandled) = self.find_unhandled(expression, ctx) else { return };
        let base = if self.0.ignore_void {
            "Promises must be awaited, end with a call to .catch, end with a call to .then with a rejection handler or be explicitly marked as ignored with the `void` operator."
        } else {
            "Promises must be awaited, end with a call to .catch, or end with a call to .then with a rejection handler."
        };
        let message = match unhandled {
            Unhandled::Promise => base.to_string(),
            Unhandled::NonFunctionHandler => {
                format!("{base} A rejection handler that is not a function will be ignored.")
            }
            Unhandled::PromiseArray => {
                let message = "An array of Promises may be unintentional. Consider handling the promises' fulfillment or rejection with Promise.all or similar";
                let end = if self.0.ignore_void {
                    ", or explicitly marking the expression as ignored with the `void` operator."
                } else {
                    "."
                };
                // There is no simple change for an array
                return ctx
                    .diagnostic(OxcDiagnostic::warn(format!("{message}{end}")).with_label(span));
            }
        };
        let fixer = RuleFixer::new(crate::fixer::FixKind::Suggestion, ctx);
        let mut suggestions = vec![];
        if self.0.ignore_void {
            suggestions.push(
                add_operator("void ", span, expression, fixer, ctx)
                    .with_message("Add void operator to ignore."),
            );
        }
        let add_await = match expression {
            // `void promise` becomes `await promise`
            AstKind::UnaryExpression(it) if it.operator == UnaryOperator::Void => {
                fixer.replace(Span::sized(it.span.start, 4), "await")
            }
            _ => add_operator("await ", span, expression, fixer, ctx),
        };
        suggestions.push(add_await.with_message("Add await operator."));
        ctx.diagnostic_with_suggestions(OxcDiagnostic::warn(message).with_label(span), suggestions);
    }

    fn is_known_safe_call<'a>(&self, node: AstKind<'a>, ctx: &LintContext<'a>) -> bool {
        let specifiers = &self.0.allow_for_known_safe_calls;
        let AstKind::CallExpression(call) = node else { return false };
        if specifiers.is_empty() {
            return false;
        }
        let types = ctx.types();
        let ty = types.type_of(&call.callee);
        value_matches_some_specifier(types, get_static_name(&call.callee), specifiers, ty)
            || type_matches_some_specifier(types, ty, specifiers)
    }

    fn find_unhandled<'a>(&self, node: AstKind<'a>, ctx: &LintContext<'a>) -> Option<Unhandled> {
        let next = |expression: &'a Expression<'a>| {
            let expression = unparenthesized(expression);
            self.find_unhandled(AstKind::from_expression(expression), ctx)
        };
        match node {
            AstKind::AssignmentExpression(_) => return None,
            // Every part of a sequence runs, so each one can float
            AstKind::SequenceExpression(it) => return it.expressions.iter().find_map(next),
            // `void` has no type of its own, look at what it hides
            AstKind::UnaryExpression(it)
                if !self.0.ignore_void && it.operator == UnaryOperator::Void =>
            {
                return next(&it.argument);
            }
            _ => {}
        }
        let types = ctx.types();
        let ts_node = types.ts_node(node);
        let ty = types.type_at(node);
        if self.is_promise_array(ts_node, ty, ctx) {
            return Some(Unhandled::PromiseArray);
        }
        // TypeScript keeps the promise in the type of `await (promise as Promise<T> & T)`
        if matches!(node, AstKind::AwaitExpression(_)) || !self.is_promise_like(ts_node, ty, ctx) {
            return None;
        }
        match node {
            AstKind::CallExpression(call) => {
                let handler = parse_promise_call(call, "catch", ctx)
                    .map(|it| it.arguments.first().copied())
                    .or_else(|| {
                        parse_promise_call(call, "then", ctx).map(|it| it.arguments.get(1).copied())
                    });
                match handler {
                    Some(Some(handler)) => {
                        let ty = types.type_of(handler);
                        if call_signatures(&mut types.checker(), ty).is_empty() {
                            Some(Unhandled::NonFunctionHandler)
                        } else {
                            None
                        }
                    }
                    Some(None) => Some(Unhandled::Promise),
                    None => match parse_promise_call(call, "finally", ctx) {
                        Some(it) => next(it.object),
                        None => Some(Unhandled::Promise),
                    },
                }
            }
            AstKind::ConditionalExpression(it) => {
                next(&it.alternate).or_else(|| next(&it.consequent))
            }
            AstKind::LogicalExpression(it) => next(&it.left).or_else(|| next(&it.right)),
            _ => Some(Unhandled::Promise),
        }
    }

    fn is_promise_array(&self, node: P<Node>, ty: P<Type>, ctx: &LintContext<'_>) -> bool {
        let types = ctx.types();
        union_constituents(&ty).iter().any(|part| {
            let elements = {
                let mut checker = types.checker();
                let part = checker.get_apparent_type(*part);
                if checker.is_array_type(part) {
                    &checker.get_type_arguments(part)[..1]
                } else if part.is_tuple_type() {
                    checker.get_type_arguments(part)
                } else {
                    &[]
                }
            };
            elements.iter().any(|element| self.is_promise_like(node, *element, ctx))
        })
    }

    fn is_promise_like(&self, node: P<Node>, ty: P<Type>, ctx: &LintContext<'_>) -> bool {
        let types = ctx.types();
        if type_matches_some_specifier(types, ty, &self.0.allow_for_known_safe_promises) {
            return false;
        }
        let mut checker = types.checker();
        let ty = checker.get_apparent_type(ty);
        let parts = union_constituents(&ty);
        parts
            .iter()
            .any(|part| is_builtin_symbol_like(types.program, &mut checker, *part, &["Promise"]))
            || self.0.check_thenables
                && parts.iter().any(|part| is_rejectable(&mut checker, *part, node))
    }
}

/// Whether the type has a `then` method that takes two callbacks.
fn is_rejectable(checker: &mut Checker, ty: P<Type>, node: P<Node>) -> bool {
    let Some(then) = checker.get_property_of_type(ty, "then") else { return false };
    let Some(ty) = checker.get_type_of_symbol_at_location(then, Some(node)) else { return false };
    union_constituents(&ty).iter().any(|part| {
        call_signatures(checker, *part).iter().any(|signature| {
            matches!(signature.parameters(), [resolve, reject, ..]
                if is_function_param(checker, *resolve, node)
                    && is_function_param(checker, *reject, node))
        })
    })
}

fn is_function_param(checker: &mut Checker, param: P<Symbol>, node: P<Node>) -> bool {
    let Some(ty) = checker.get_type_of_symbol_at_location(param, Some(node)) else { return false };
    let ty = checker.get_apparent_type(ty);
    union_constituents(&ty).iter().any(|part| !call_signatures(checker, *part).is_empty())
}

/// Puts `await` or `void` in front, with parentheses if the operator would bind too tightly.
fn add_operator<'a>(
    operator: &'static str,
    span: Span,
    expression: AstKind<'a>,
    fixer: RuleFixer<'_, 'a>,
    ctx: &LintContext<'a>,
) -> RuleFix {
    if is_parenthesized(expression.node_id(), ctx)
        || get_operator_precedence_for_node(expression) > OperatorPrecedence::Unary
    {
        return fixer.insert_text_before_range(span, operator);
    }
    let mut fixes = fixer.for_multifix().new_fix_with_capacity(2);
    fixes.push(fixer.insert_text_before_range(span, format!("{operator}(")));
    fixes.push(fixer.insert_text_after_range(Span::empty(expression.span().end), ")"));
    fixes
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoFloatingPromises>();
}
