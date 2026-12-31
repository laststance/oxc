use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{Argument, Expression, ReturnStatement, Statement},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Kind;
use oxc_span::GetSpan;
use oxc_syntax::operator::UnaryOperator;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        ast_utils::{
            function_head_span, get_function_name_with_kind, precedence_of, skip_chain_to_member,
            static_member_name,
        },
        code_path::{CodePathRule, CurrentPath},
        eslint_tokens::is_parenthesised,
        estree_nodes::{is_argument, is_expression, is_function, parent},
    },
    fixer::{RuleFix, RuleFixer},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct ArrayCallbackReturn(Box<Config>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct Config {
    /// Allows `return;` without a value.
    allow_implicit: bool,
    /// Reports a value that a callback of `forEach` returns.
    check_for_each: bool,
    /// Allows `void` in front of that value.
    allow_void: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires callbacks of array methods such as `map` and `filter` to return a value.
    ///
    /// ### Why is this bad?
    ///
    /// These methods use what the callback returns. Without it the result is full of `undefined`.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// const doubled = list.map((item) => {
    ///   item * 2;
    /// });
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const doubled = list.map((item) => {
    ///   return item * 2;
    /// });
    /// ```
    ArrayCallbackReturn,
    eslint,
    suspicious,
    tokens,
    suggestion,
    config = Config,
    version = "1.100.0",
    short_description = "Enforce `return` statements in callbacks of array methods.",
);

/// Whether the method passes what its callback returns on.
fn is_target_method(name: &str) -> bool {
    matches!(
        name,
        "every"
            | "filter"
            | "find"
            | "findIndex"
            | "findLast"
            | "findLastIndex"
            | "flatMap"
            | "forEach"
            | "map"
            | "reduce"
            | "reduceRight"
            | "some"
            | "sort"
            | "toSorted"
    )
}

/// The array method that receives the function as its callback, if one does.
fn array_method_name(node: &AstNode, ctx: &LintContext) -> Option<String> {
    let is_async = match node.kind() {
        AstKind::Function(function) if function.is_expression() && !function.generator => {
            function.r#async
        }
        AstKind::ArrowFunctionExpression(arrow) => arrow.r#async,
        _ => return None,
    };
    let mut current = node;
    loop {
        let around = parent(current.id(), ctx);
        let is_current =
            |argument: Option<&Argument>| argument.is_some_and(|it| is_argument(it, current.id()));
        match around.kind() {
            AstKind::LogicalExpression(_)
            | AstKind::ConditionalExpression(_)
            | AstKind::ChainExpression(_) => current = around,
            // The value of an immediately invoked function goes on
            AstKind::ReturnStatement(_) => {
                let function =
                    ctx.nodes().ancestors(around.id()).find(|node| is_function(node.kind()))?;
                let call = parent(function.id(), ctx);
                let AstKind::CallExpression(expression) = call.kind() else { return None };
                if !is_expression(&expression.callee, function.id()) {
                    return None;
                }
                current = call;
            }
            AstKind::CallExpression(call) => {
                let member = skip_chain_to_member(&call.callee)?;
                let name = static_member_name(member)?;
                let object = match member.object().without_parentheses() {
                    Expression::Identifier(id) => id.name.as_str(),
                    _ => "",
                };
                if !is_async {
                    if name == "from"
                        && object.ends_with("Array")
                        && is_current(call.arguments.get(1))
                    {
                        return Some(name);
                    }
                    if is_target_method(&name) && is_current(call.arguments.first()) {
                        return Some(name);
                    }
                }
                let is_from_async = name == "fromAsync" && object == "Array";
                return (is_from_async && is_current(call.arguments.get(1))).then_some(name);
            }
            _ => return None,
        }
    }
}

/// The method as the messages write it, such as `Array.prototype.map`.
fn full_method_name(name: &str) -> String {
    if matches!(name, "from" | "fromAsync" | "of" | "isArray") {
        format!("Array.{name}")
    } else {
        format!("Array.prototype.{name}")
    }
}

/// Whether the value is `void x`, which `allowVoid` accepts from `forEach` callbacks.
fn is_void(expression: &Expression) -> bool {
    matches!(
        expression.without_parentheses(),
        Expression::UnaryExpression(unary) if unary.operator == UnaryOperator::Void
    )
}

/// Puts braces around the body of an arrow function.
fn wrap_in_braces<'a>(
    node: &AstNode<'a>,
    body: u32,
    fixer: RuleFixer<'_, 'a>,
    ctx: &LintContext<'a>,
) -> Option<RuleFix> {
    let source_code = ctx.source_code();
    let arrow = source_code.token_before_of(body, Kind::Arrow)?;
    let first = source_code.token_after(arrow.end())?;
    let fixer = fixer.for_multifix();
    let mut fix = fixer.new_fix_with_capacity(2);
    fix.push(fixer.insert_text_before_range(first.span(), "{"));
    fix.push(fixer.insert_text_after_range(node.span(), "}"));
    Some(fix.with_message("Wrap the expression in `{}`."))
}

/// Puts `void` in front of the body of an arrow function, or of a returned value.
///
/// @param `keyword` - The `=>` or `return` that the value follows.
fn prepend_void<'a>(
    expression: &Expression<'a>,
    keyword: Kind,
    fixer: RuleFixer<'_, 'a>,
    ctx: &LintContext<'a>,
) -> Option<RuleFix> {
    let source_code = ctx.source_code();
    let span = expression.without_parentheses().span();
    // `void` binds as tightly as 16. TypeScript nodes count as looser than all others
    let needs_parentheses =
        precedence_of(AstKind::from_expression(expression.without_parentheses())) < 16
            && !is_parenthesised(&source_code, span);
    let keyword = source_code.token_before_of(span.start, keyword)?;
    let first = source_code.token_after(keyword.end())?;
    // `return(a)` would turn into `returnvoid (a)`
    let space =
        if keyword.kind() == Kind::Return && keyword.end() == first.start() { " " } else { "" };
    let (open, close) = if needs_parentheses { ("(", ")") } else { ("", "") };
    let fixer = fixer.for_multifix();
    let mut fix = fixer.new_fix_with_capacity(2);
    fix.push(fixer.insert_text_before_range(first.span(), format!("{space}void {open}")));
    fix.push(fixer.insert_text_after_range(span, close));
    Some(fix.with_message("Prepend `void` to the expression."))
}

/// What the checker knows about the code path it is in.
struct FunctionInfo<'a> {
    node: AstKind<'a>,
    /// Set if the function is the callback of an array method.
    method: Option<String>,
    has_return: bool,
}

struct Checker<'c, 'a> {
    config: &'c Config,
    functions: Vec<FunctionInfo<'a>>,
    ctx: &'c LintContext<'a>,
}

impl<'a> Checker<'_, 'a> {
    /// The node behind a kind that the code path walk hands out.
    fn node(&self, kind: AstKind<'a>) -> &AstNode<'a> {
        self.ctx.nodes().get_node(kind.node_id())
    }

    /// Checks one `return` of a callback, when the walk enters it.
    fn check_return(&mut self, statement: &'a ReturnStatement<'a>) {
        let Some(function) = self.functions.last_mut() else { return };
        let Some(method) = &function.method else { return };
        function.has_return = true;
        let is_for_each = method == "forEach";
        let message = if is_for_each {
            let Some(argument) = &statement.argument else { return };
            if !self.config.check_for_each || (self.config.allow_void && is_void(argument)) {
                return;
            }
            "expects no useless return value from"
        } else {
            if self.config.allow_implicit || statement.argument.is_some() {
                return;
            }
            "expects a return value from"
        };
        let method = full_method_name(method);
        let node = function.node;
        let name = get_function_name_with_kind(self.node(node), self.ctx);
        let diagnostic =
            OxcDiagnostic::warn(format!("{method}() {message} {name}.")).with_label(statement.span);
        let suggestion = match &statement.argument {
            Some(argument) if is_for_each && self.config.allow_void => {
                let fixer = RuleFixer::new(FixKind::Suggestion, self.ctx);
                prepend_void(argument, Kind::Return, fixer, self.ctx)
            }
            _ => None,
        };
        self.ctx.diagnostic_with_suggestions(diagnostic, suggestion);
    }

    /// Reports the callback as a whole, at the end of its code path.
    fn check_end(&self, node: AstKind<'a>, path: &CurrentPath<'_>) {
        let Some(function) = self.functions.last() else { return };
        let Some(method) = &function.method else { return };
        let is_for_each = method == "forEach";
        let body = match node {
            AstKind::ArrowFunctionExpression(arrow) => arrow.body.as_expression(),
            _ => None,
        };
        let message = if is_for_each {
            let Some(body) = body else { return };
            if !self.config.check_for_each || (self.config.allow_void && is_void(body)) {
                return;
            }
            "expects no useless return value from"
        } else if body.is_some() || !path.is_reachable() {
            return;
        } else if function.has_return {
            "expects a value to be returned at the end of"
        } else {
            "expects a return value from"
        };
        let node = self.node(node);
        let method = full_method_name(method);
        let name = get_function_name_with_kind(node, self.ctx);
        let diagnostic = OxcDiagnostic::warn(format!("{method}() {message} {name}."))
            .with_label(function_head_span(node, self.ctx));
        let mut suggestions = vec![];
        if let Some(body) = body {
            let fixer = RuleFixer::new(FixKind::Suggestion, self.ctx);
            suggestions.extend(wrap_in_braces(node, body.span().start, fixer, self.ctx));
            if self.config.allow_void {
                let fixer = RuleFixer::new(FixKind::Suggestion, self.ctx);
                suggestions.extend(prepend_void(body, Kind::Arrow, fixer, self.ctx));
            }
        }
        self.ctx.diagnostic_with_suggestions(diagnostic, suggestions);
    }
}

impl<'a> CodePathRule<'a> for Checker<'_, 'a> {
    fn on_code_path_start(&mut self, node: AstKind<'a>) {
        let method =
            if is_function(node) { array_method_name(self.node(node), self.ctx) } else { None };
        self.functions.push(FunctionInfo { node, method, has_return: false });
    }

    fn on_code_path_end(&mut self) {
        self.functions.pop();
    }

    fn enter_node(&mut self, node: AstKind<'a>, _path: &CurrentPath<'_>) {
        if let AstKind::ReturnStatement(statement) = node {
            self.check_return(statement);
        }
    }

    fn leave_node(&mut self, node: AstKind<'a>, path: &CurrentPath<'_>) {
        if !is_function(node) || matches!(node, AstKind::Function(it) if !it.is_expression()) {
            return;
        }
        self.check_end(node, path);
    }
}

impl Rule for ArrayCallbackReturn {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run_once(&self, ctx: &LintContext) {
        // The code paths are only worth building for a file with a callback that they can tell apart
        let has_empty_return = || {
            ctx.nodes().iter().any(
                |node| matches!(node.kind(), AstKind::ReturnStatement(it) if it.argument.is_none()),
            )
        };
        let mut returns_value = None;
        let has_callback = ctx.nodes().iter().any(|node| {
            let last = match node.kind() {
                AstKind::Function(function) => {
                    function.body.as_ref().and_then(|body| body.statements.last())
                }
                AstKind::ArrowFunctionExpression(arrow) => {
                    arrow.body.as_function_body().and_then(|body| body.statements.last())
                }
                _ => return false,
            };
            let is_value = matches!(node.kind(), AstKind::ArrowFunctionExpression(arrow)
                if arrow.body.as_expression().is_some());
            // Such a function gives a value on each way out, unless another `return` has none
            let is_settled = is_value
                || (matches!(
                    last,
                    Some(Statement::ReturnStatement(_) | Statement::ThrowStatement(_))
                ) && *returns_value.get_or_insert_with(|| !has_empty_return()));
            if is_settled && !self.0.check_for_each {
                return false;
            }
            array_method_name(node, ctx).is_some_and(|method| {
                if method == "forEach" { self.0.check_for_each } else { !is_settled }
            })
        });
        if !has_callback {
            return;
        }
        let mut checker = Checker { config: &self.0, functions: vec![], ctx };
        ctx.code_paths().tell(&mut checker);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<ArrayCallbackReturn>();
}
