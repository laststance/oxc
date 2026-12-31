use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use oxc_ast::{
    AstKind,
    ast::{
        Argument, ArrayExpressionElement, Expression, JSXAttributeValue, JSXExpression,
        ObjectExpression, ObjectMethodKind, ObjectPropertyKind, PropertyKey, TSType,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Kind;
use oxc_span::{GetSpan, Span};
use oxc_type_aware::{
    ast::Kind as TsKind,
    checker::{Checker, Type, TypeFlags},
    core::P,
};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        estree_nodes,
        ts_api_utils::{
            call_signatures, construct_signatures, get_call_signatures_of_type, is_type_flag_set,
            is_type_parameter, union_constituents,
        },
        type_utils::heritage_clauses,
        typescript::{
            FunctionNode, contextual_type_at, function_head_loc, get_parent_function_node,
            has_side_effect, returned_expressions, unparenthesized,
        },
        typescript_wrapping_fixer::wrap_node,
    },
    fixer::{RuleFix, RuleFixer},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct StrictVoidReturn(Config);

#[derive(Debug, Default, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Config {
    /// Whether a function that returns `any` may stand where code expects one without a result.
    allow_return_any: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows a function with a result where code expects one that returns `void`.
    ///
    /// ### Why is this bad?
    ///
    /// The caller throws the result away. If that is a promise, nobody handles its errors.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// ['a', 'b'].forEach(async name => {
    ///   await fetch(name);
    /// });
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// for (const name of ['a', 'b']) {
    ///   await fetch(name);
    /// }
    /// ```
    StrictVoidReturn,
    typescript,
    pedantic,
    suggestion,
    tokens,
    types,
    config = Config,
    version = "1.100.0",
    short_description =
        "Disallow passing a value-returning function in a position accepting a void function.",
);

impl Rule for StrictVoidReturn {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::error::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn to_configuration(&self) -> Option<Result<serde_json::Value, serde_json::Error>> {
        Some(serde_json::to_value(&self.0))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let check = Check { allow_any: self.0.allow_return_any, ctx };
        match node.kind() {
            AstKind::ArrayExpression(it) => {
                for element in it.elements.iter().filter_map(ArrayExpressionElement::as_expression)
                {
                    check.check_expression(element);
                }
            }
            AstKind::ArrowFunctionExpression(it) => {
                if let Some(body) = it.body.as_expression() {
                    check.check_expression(body);
                }
            }
            AstKind::AssignmentExpression(it) => {
                check.check_expression(&it.right);
            }
            AstKind::CallExpression(it) => check.check_arguments(node.kind(), &it.arguments),
            AstKind::NewExpression(it) => check.check_arguments(node.kind(), &it.arguments),
            AstKind::JSXAttribute(it) => {
                if let Some(JSXAttributeValue::ExpressionContainer(it)) = &it.value
                    && !matches!(it.expression, JSXExpression::EmptyExpression(_))
                {
                    check.check_expression(it.expression.to_expression());
                }
            }
            AstKind::MethodDefinition(it)
                if !it.r#type.is_abstract() && it.value.body.is_some() =>
            {
                if check.expects_void_member(node.kind()) {
                    check.report_function(AstKind::Function(&it.value));
                }
            }
            AstKind::PropertyDefinition(it) if !it.r#type.is_abstract() => {
                let Some(value) = &it.value else { return };
                if check.expects_void_member(node.kind()) {
                    check.report_function(AstKind::from_expression(unparenthesized(value)));
                } else {
                    check.check_expression(value);
                }
            }
            AstKind::ObjectExpression(it) => check.check_object(node.kind(), it),
            AstKind::ReturnStatement(it) => {
                if let Some(argument) = &it.argument {
                    check.check_expression(argument);
                }
            }
            AstKind::VariableDeclarator(it) => {
                if let Some(init) = &it.init {
                    check.check_expression(init);
                }
            }
            _ => {}
        }
    }
}

/// Whether every call of the function gives nothing back.
fn is_void_function(checker: &mut Checker, ty: P<Type>) -> bool {
    let returned: Vec<P<Type>> = get_call_signatures_of_type(checker, ty)
        .into_iter()
        .map(|signature| checker.get_return_type_of_signature(signature))
        .collect();
    !returned.is_empty() && returned.iter().flat_map(union_constituents).all(|ty| is_void(*ty))
}

fn is_void(ty: P<Type>) -> bool {
    is_type_flag_set(ty, TypeFlags::Void)
}

fn is_nullish_or_any(ty: P<Type>) -> bool {
    is_type_flag_set(
        ty,
        TypeFlags::VoidLike
            | TypeFlags::Undefined
            | TypeFlags::Null
            | TypeFlags::Any
            | TypeFlags::Never,
    )
}

struct Check<'c, 'a> {
    allow_any: bool,
    ctx: &'c LintContext<'a>,
}

impl<'a> Check<'_, 'a> {
    /// Checks a value against the type that the code around it expects.
    ///
    /// @returns Whether that is a function without a result.
    fn check_expression(&self, expression: &'a Expression<'a>) -> bool {
        let types = self.ctx.types();
        let expected = contextual_type_at(types, types.ts_expression(expression));
        let expects_void =
            expected.is_some_and(|expected| is_void_function(&mut types.checker(), expected));
        if expects_void {
            self.report_function(AstKind::from_expression(unparenthesized(expression)));
        }
        expects_void
    }

    /// Checks arguments against the parameters of all signatures.
    ///
    /// TypeScript only gives the type of the first signature that fits. A function such as
    /// `addEventListener` has others.
    fn check_arguments(&self, call: AstKind<'a>, arguments: &'a [Argument<'a>]) {
        if arguments.is_empty() {
            return;
        }
        let types = self.ctx.types();
        let node = types.ts_node(call);
        let Some(callee) = node.expression() else { return };
        let signatures: Vec<_> = {
            let mut checker = types.checker();
            let ty = checker.get_type_at_location(callee);
            union_constituents(&ty)
                .iter()
                .flat_map(|part| {
                    if node.kind() == TsKind::CallExpression {
                        call_signatures(&mut checker, *part)
                    } else {
                        construct_signatures(&mut checker, *part)
                    }
                })
                .copied()
                .collect()
        };
        for (index, argument) in arguments.iter().enumerate() {
            let Some(argument) = argument.as_expression() else { continue };
            let expected = {
                let mut checker = types.checker();
                let mut expected: Vec<P<Type>> = vec![];
                for parameter in signatures.iter().filter_map(|it| it.parameters().get(index)) {
                    let ty = checker.get_type_of_symbol_at_location(*parameter, Some(callee));
                    for part in ty.iter().flat_map(union_constituents) {
                        for signature in call_signatures(&mut checker, *part) {
                            expected.push(checker.get_return_type_of_signature(*signature));
                        }
                    }
                }
                expected
            };
            // A type parameter can be anything, so it counts as nothing here
            let can_trust_context = signatures.len() == 1
                || expected
                    .iter()
                    .all(|ty| is_void(*ty) || is_nullish_or_any(*ty) || is_type_parameter(*ty));
            if can_trust_context && self.check_expression(argument) {
                continue;
            }
            if expected.iter().any(|ty| is_void(*ty))
                && expected.iter().all(|ty| is_nullish_or_any(*ty))
            {
                self.report_function(AstKind::from_expression(unparenthesized(argument)));
            }
        }
    }

    fn check_object(&self, node: AstKind<'a>, object: &'a ObjectExpression<'a>) {
        for property in &object.properties {
            let method = match property {
                ObjectPropertyKind::ObjectProperty(it) => {
                    self.check_expression(&it.value);
                    continue;
                }
                ObjectPropertyKind::MethodProperty(it) => it,
                ObjectPropertyKind::SpreadProperty(_) => continue,
            };
            // Getters and setters are no functions of the object
            if method.kind != ObjectMethodKind::Method || method.key.as_expression().is_some() {
                continue;
            }
            let types = self.ctx.types();
            let Some(expected) = contextual_type_at(types, types.ts_node(node)) else { continue };
            let expects_void = {
                let method = types.ts_node(AstKind::ObjectMethodProperty(method));
                let mut checker = types.checker();
                method
                    .name()
                    .and_then(|name| checker.get_property_of_type(expected, name.text()))
                    .and_then(|it| checker.get_type_of_symbol_at_location(it, Some(method)))
                    .is_some_and(|ty| is_void_function(&mut checker, ty))
            };
            if expects_void {
                self.report_function(AstKind::Function(&method.value));
            }
        }
    }

    /// Whether a type that the class extends or implements has the member without a result.
    fn expects_void_member(&self, member: AstKind<'a>) -> bool {
        let types = self.ctx.types();
        let node = types.ts_node(member);
        let (Some(name), Some(class)) = (node.name(), node.parent()) else { return false };
        let mut checker = types.checker();
        let Some(symbol) = checker.get_symbol_at_location_exported(name) else { return false };
        let mut bases = heritage_clauses(class)
            .iter()
            .flat_map(|clause| clause.as_heritage_clause().types.get().nodes());
        bases.any(|base| {
            let ty = checker.get_type_at_location(*base);
            checker
                .get_property_of_type(ty, symbol.name())
                .and_then(|member| checker.get_type_of_symbol_at_location(member, Some(node)))
                .is_some_and(|ty| is_void_function(&mut checker, ty))
        })
    }

    fn allowed(&self) -> TypeFlags {
        let allowed = TypeFlags::Void | TypeFlags::Never | TypeFlags::Undefined;
        if self.allow_any { allowed | TypeFlags::Any } else { allowed }
    }

    /// Reports the value if it is a function with a result.
    fn report_function(&self, value: AstKind<'a>) {
        let ctx = self.ctx;
        let types = ctx.types();
        let allowed = self.allowed();
        let has_result = {
            let ty = types.type_at(value);
            let mut checker = types.checker();
            let ty = checker.get_apparent_type(ty);
            get_call_signatures_of_type(&mut checker, ty).into_iter().any(|signature| {
                let ty = checker.get_return_type_of_signature(signature);
                !union_constituents(&ty).iter().all(|part| is_type_flag_set(*part, allowed))
            })
        };
        if !has_result {
            return;
        }
        let report =
            |message: &'static str, span: Span| OxcDiagnostic::warn(message).with_label(span);
        let has_value =
            "Value-returning function used in a context where a void function is expected.";
        let Some(function) = FunctionNode::of(value) else {
            ctx.diagnostic(report(has_value, value.span()));
            return;
        };
        if function.is_generator() {
            ctx.diagnostic(report(
                has_value,
                function_head_loc(ctx.nodes().get_node(function.kind().node_id()), ctx),
            ));
            return;
        }
        let short_body = match function {
            FunctionNode::Arrow(it) => it.body.as_expression().map(unparenthesized),
            FunctionNode::Function(_) => None,
        };
        let add_void = |fixer: RuleFixer<'_, 'a>, body: &'a Expression<'a>| {
            let body = AstKind::from_expression(body);
            let mut fix = make_sync(function, fixer, ctx);
            let code = wrap_node(body, body, ctx, |code| format!("void {code}"));
            fix.push(fixer.replace(body.span(), code));
            fix.with_message("Add a void operator to discard the return value.")
        };
        if function.is_async() {
            let diagnostic = report(
                "Async function used in a context where a void function is expected.",
                function_head_loc(ctx.nodes().get_node(function.kind().node_id()), ctx),
            );
            match short_body.filter(|_| !has_await(function, ctx)) {
                Some(body) if has_side_effect(body) => {
                    ctx.diagnostic_with_suggestion(diagnostic, |fixer| {
                        add_void(fixer.for_multifix(), body)
                    });
                }
                Some(_) => ctx.diagnostic(diagnostic),
                None => ctx.diagnostic_with_suggestion(diagnostic, |fixer| {
                    wrap_in_async(function, fixer.for_multifix(), ctx)
                }),
            }
            return;
        }
        let returned = "Value returned in a context where a void return is expected.";
        if let Some(body) = short_body {
            let diagnostic = report(returned, body.span());
            if has_side_effect(body) {
                ctx.diagnostic_with_suggestion(diagnostic, |fixer| {
                    add_void(fixer.for_multifix(), body)
                });
            } else {
                ctx.diagnostic(diagnostic);
            }
            return;
        }
        if let Some(annotation) = function.return_type() {
            let ty = annotation.type_annotation.without_parenthesized();
            if !matches!(ty, TSType::TSVoidKeyword(_)) {
                ctx.diagnostic(report(has_value, ty.span()));
                return;
            }
        }
        let function = ctx.nodes().get_node(function.kind().node_id());
        for value in returned_expressions(function, ctx).0 {
            if is_type_flag_set(types.type_of(value), allowed) {
                continue;
            }
            // The report is on the `return` in front of the value and its parentheses
            let keyword = ctx
                .source_code()
                .find_token_before(value.span().start, |token| token.kind() == Kind::Return);
            if let Some(keyword) = keyword {
                ctx.diagnostic(report(returned, Span::new(keyword.start(), keyword.end())));
            }
        }
    }
}

/// Whether the function itself waits for something, not one inside of it.
fn has_await<'a>(function: FunctionNode<'a>, ctx: &LintContext<'a>) -> bool {
    let function = function.kind();
    let end = function.span().end;
    ctx.nodes()
        .iter()
        .skip(function.node_id().index() + 1)
        .take_while(|node| node.kind().span().start < end)
        .any(|node| {
            matches!(node.kind(), AstKind::AwaitExpression(_))
                && get_parent_function_node(node.id(), ctx)
                    .is_some_and(|owner| owner.kind().node_id() == function.node_id())
        })
}

/// Removes `async`, and writes `void` as the return type.
fn make_sync<'a>(
    function: FunctionNode<'a>,
    fixer: RuleFixer<'_, 'a>,
    ctx: &LintContext<'a>,
) -> RuleFix {
    let mut fix = fixer.new_fix_with_capacity(4);
    let source = ctx.source_code();
    if function.is_async() {
        let node = function.kind();
        let method_key = |key: &PropertyKey<'a>| match key.as_expression() {
            Some(key) => unparenthesized(key).span().start,
            None => key.span().start,
        };
        let keyword = match estree_nodes::parent(node.node_id(), ctx).kind() {
            AstKind::MethodDefinition(it) => source
                .find_token_before(method_key(&it.key), |token| source.value(token) == "async"),
            AstKind::ObjectMethodProperty(it) => source
                .find_token_before(method_key(&it.key), |token| source.value(token) == "async"),
            _ => source.find_token_after(node.span().start, |token| source.value(token) == "async"),
        };
        if let Some(keyword) = keyword {
            fix.push(fixer.delete_range(Span::new(keyword.start(), keyword.end())));
        }
    }
    if let Some(annotation) = function.return_type() {
        let ty = annotation.type_annotation.without_parenthesized();
        fix.push(fixer.replace(ty.span(), "void"));
    }
    fix
}

/// Puts the body into an async function that runs right away.
fn wrap_in_async<'a>(
    function: FunctionNode<'a>,
    fixer: RuleFixer<'_, 'a>,
    ctx: &LintContext<'a>,
) -> RuleFix {
    let mut fix = make_sync(function, fixer, ctx);
    match function {
        FunctionNode::Arrow(it) => {
            let body = match it.body.as_expression() {
                Some(body) => unparenthesized(body).span(),
                None => it.body.span(),
            };
            let arrow = ctx.source_code().token_before_of(body.start, Kind::Arrow);
            if let Some(arrow) = arrow {
                let arrow = Span::new(arrow.start(), arrow.end());
                fix.push(fixer.insert_text_after_range(arrow, " void (async () =>"));
            }
            fix.push(fixer.insert_text_after_range(it.span, ")()"));
        }
        FunctionNode::Function(it) => {
            if let Some(body) = &it.body {
                fix.push(fixer.insert_text_before_range(body.span, "{ (async () => "));
                fix.push(fixer.insert_text_after_range(body.span, ")(); }"));
            }
        }
    }
    fix.with_message("Wrap the function body in an async IIFE.")
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<StrictVoidReturn>();
}
