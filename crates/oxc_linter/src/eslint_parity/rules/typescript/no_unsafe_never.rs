use oxc_ast::{AstKind, ast::*};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;
use oxc_type_aware::{
    checker::{ContextFlags, Signature, Type, TypeFlags},
    core::P,
};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        ts_api_utils::{is_type_flag_set, is_type_reference, union_constituents},
        type_utils::{TypeText, is_type_any_type, is_type_never_type, is_type_unknown_type},
        typescript::{
            FunctionNode, constrained_type_at, estree_parent_node, get_checked_operands,
            get_parent_function_node, is_same_expression, property_key_node, unparenthesized,
        },
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoUnsafeNever;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows using a value of type `never`. It does not report a call that never returns.
    ///
    /// ### Why is this bad?
    ///
    /// TypeScript is sure that no such value exists, so it lets it go everywhere. If one shows up
    /// at runtime, for example a new case from an API, nothing warns about it.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// declare function log(text: string): void;
    /// function print(value: string | number) {
    ///   if (typeof value === 'string' || typeof value === 'number') return;
    ///   log(value);
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// function print(value: string | number) {
    ///   if (typeof value === 'string' || typeof value === 'number') return;
    ///   value satisfies never;
    /// }
    /// ```
    NoUnsafeNever,
    typescript,
    nursery,
    types,
    version = "1.100.0",
    short_description = "Disallow using a value with type `never`.",
);

impl Rule for NoUnsafeNever {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        if let Some(key) = computed_key(node.kind()) {
            check_computed_key(key, ctx);
        }
        if let Some((operator, operands)) = get_checked_operands(node.kind()) {
            for operand in operands {
                if let Some(value) = never_value(operand, ctx) {
                    report_operand(value, operator, ctx);
                }
            }
        }
        match node.kind() {
            AstKind::ArrayExpression(it) => {
                for element in &it.elements {
                    match element {
                        ArrayExpressionElement::SpreadElement(it) => {
                            if let Some(value) = never_value(expression_node(&it.argument), ctx) {
                                report_spread(value, ctx);
                            }
                        }
                        ArrayExpressionElement::Elision(_) => {}
                        element => check_value(expression_node(element.to_expression()), ctx),
                    }
                }
            }
            AstKind::ArrowFunctionExpression(it) => {
                if let Some(body) = it.body.as_expression() {
                    check_returned_value(expression_node(body), ctx);
                }
            }
            AstKind::ReturnStatement(it) => {
                if let Some(argument) = &it.argument {
                    check_returned_value(expression_node(argument), ctx);
                }
            }
            AstKind::AssignmentExpression(it) => {
                if it.operator.is_assign() || it.operator.is_logical() {
                    check_assignment_target(&it.left, expression_node(&it.right), ctx);
                }
            }
            AstKind::AssignmentTargetWithDefault(it) => {
                check_assignment_target(&it.binding, expression_node(&it.init), ctx);
            }
            AstKind::AssignmentTargetPropertyIdentifier(it) => {
                if let Some(init) = &it.init {
                    check_value(expression_node(init), ctx);
                }
            }
            AstKind::AssignmentPattern(it) => {
                check_binding_target(&it.left, false, expression_node(&it.right), ctx);
            }
            AstKind::FormalParameter(it) => {
                if let Some(init) = &it.initializer {
                    let has_type = it.type_annotation.is_some();
                    check_binding_target(&it.pattern, has_type, expression_node(init), ctx);
                }
            }
            AstKind::VariableDeclarator(it) => {
                if let Some(init) = &it.init {
                    let has_type = it.type_annotation.is_some();
                    check_binding_target(&it.id, has_type, expression_node(init), ctx);
                }
            }
            AstKind::CallExpression(it) => {
                check_arguments(node.kind(), it.arguments.iter().filter_map(plain_argument), ctx);
            }
            AstKind::NewExpression(it) => {
                check_arguments(node.kind(), it.arguments.iter().filter_map(plain_argument), ctx);
            }
            AstKind::TaggedTemplateExpression(it) => {
                check_arguments(node.kind(), it.quasi.expressions.iter().map(expression_node), ctx);
            }
            AstKind::ConditionalExpression(it) => {
                check_transparent_operand(expression_node(&it.consequent), ctx);
                check_transparent_operand(expression_node(&it.alternate), ctx);
            }
            AstKind::LogicalExpression(it) => {
                check_transparent_operand(expression_node(&it.right), ctx);
            }
            AstKind::SequenceExpression(it) => {
                if let Some(last) = it.expressions.last() {
                    check_transparent_operand(expression_node(last), ctx);
                }
            }
            AstKind::JSXExpressionContainer(it) => {
                if let Some(expression) = it.expression.as_expression() {
                    check_value(expression_node(expression), ctx);
                }
            }
            AstKind::ComputedMemberExpression(it) => {
                let property = expression_node(&it.expression);
                if let Some(value) = never_value(expression_node(&it.object), ctx) {
                    let property = ctx.source_range(property.span());
                    let message =
                        format!("Unsafe member access [{property}] on a `never`-typed value.");
                    report(value, message, ctx);
                }
                check_computed_key(property, ctx);
            }
            AstKind::ObjectProperty(it) => check_value(expression_node(&it.value), ctx),
            AstKind::PropertyDefinition(PropertyDefinition { value: Some(value), .. })
            | AstKind::AccessorProperty(AccessorProperty { value: Some(value), .. }) => {
                check_value(expression_node(value), ctx);
            }
            AstKind::TSAsExpression(TSAsExpression { expression, .. })
            | AstKind::TSTypeAssertion(TSTypeAssertion { expression, .. }) => {
                if let Some(value) = never_value(expression_node(expression), ctx) {
                    let ty = ctx.types().type_at(node.kind());
                    report_value(value, Some(ty), false, ctx);
                }
            }
            AstKind::YieldExpression(it) if !it.delegate => {
                if let Some(argument) = &it.argument {
                    check_value(expression_node(argument), ctx);
                }
            }
            _ => {}
        }
    }
}

fn expression_node<'a>(expression: &'a Expression<'a>) -> AstKind<'a> {
    AstKind::from_expression(unparenthesized(expression))
}

fn plain_argument<'a>(argument: &'a Argument<'a>) -> Option<AstKind<'a>> {
    argument.as_expression().map(expression_node)
}

/// `b` in `{ [b]: 1 }`, also of patterns and class members.
fn computed_key(node: AstKind<'_>) -> Option<AstKind<'_>> {
    let key = match node {
        AstKind::ObjectProperty(it) => &it.key,
        AstKind::ObjectMethodProperty(it) => &it.key,
        AstKind::BindingProperty(it) => &it.key,
        AstKind::AssignmentTargetPropertyProperty(it) => &it.name,
        AstKind::MethodDefinition(it) if !it.r#type.is_abstract() => &it.key,
        AstKind::PropertyDefinition(it) if !it.r#type.is_abstract() => &it.key,
        AstKind::AccessorProperty(it) if !it.r#type.is_abstract() => &it.key,
        _ => return None,
    };
    // Other names, such as `b` in `{ b: 1 }`, have variants of their own
    key.as_expression().is_some().then(|| property_key_node(key))
}

/// The part of an expression that is a `never` value from somewhere else.
///
/// `None` means that there is none, or that another check or rule reports it.
fn never_value<'a>(node: AstKind<'a>, ctx: &LintContext<'a>) -> Option<AstKind<'a>> {
    match node {
        AstKind::ChainExpression(it) => {
            return never_value(
                match &it.expression {
                    ChainElement::CallExpression(it) => AstKind::CallExpression(it),
                    ChainElement::TSNonNullExpression(it) => AstKind::TSNonNullExpression(it),
                    ChainElement::ComputedMemberExpression(it) => {
                        AstKind::ComputedMemberExpression(it)
                    }
                    ChainElement::StaticMemberExpression(it) => AstKind::StaticMemberExpression(it),
                    ChainElement::PrivateFieldExpression(it) => AstKind::PrivateFieldExpression(it),
                },
                ctx,
            );
        }
        AstKind::TSSatisfiesExpression(it) => {
            return never_value(expression_node(&it.expression), ctx);
        }
        // Their parts are checked on their own, or they are never `never`
        AstKind::AssignmentExpression(_)
        | AstKind::AwaitExpression(_)
        | AstKind::ConditionalExpression(_)
        | AstKind::LogicalExpression(_)
        | AstKind::SequenceExpression(_)
        | AstKind::ArrayExpression(_)
        | AstKind::ArrowFunctionExpression(_)
        | AstKind::Function(_)
        | AstKind::ObjectExpression(_)
        | AstKind::TemplateLiteral(_) => return None,
        _ if node.is_literal() => return None,
        _ => {}
    }
    if !is_type_never_type(constrained_type_at(ctx.types(), node)) {
        return None;
    }
    match node {
        // An assertion that makes a `never` is the topic of other rules
        AstKind::TSAsExpression(it) => never_value(expression_node(&it.expression), ctx),
        AstKind::TSNonNullExpression(it) => never_value(expression_node(&it.expression), ctx),
        AstKind::TSTypeAssertion(it) => never_value(expression_node(&it.expression), ctx),
        AstKind::CallExpression(_)
        | AstKind::NewExpression(_)
        | AstKind::TaggedTemplateExpression(_) => (!is_divergent_call(node, ctx)).then_some(node),
        AstKind::ComputedMemberExpression(it) => {
            let is_reported = never_value(expression_node(&it.object), ctx).is_some()
                || never_value(expression_node(&it.expression), ctx).is_some();
            (!is_reported).then_some(node)
        }
        node => Some(node),
    }
}

fn declared_call_signature<'a>(call: AstKind<'a>, ctx: &LintContext<'a>) -> Option<P<Signature>> {
    let node = ctx.types().ts_node(call);
    let mut checker = ctx.types().checker();
    let declaration = checker.get_resolved_signature_exported(node).declaration()?;
    Some(checker.get_signature_from_declaration_exported(declaration))
}

/// Whether a call never returns. Otherwise it only passes on a `never` that it got, as
/// `identity(value)` does.
fn is_divergent_call<'a>(call: AstKind<'a>, ctx: &LintContext<'a>) -> bool {
    if let Some(signature) = declared_call_signature(call, ctx) {
        let ty = ctx.types().checker().get_return_type_of_signature(signature);
        if is_type_never_type(ty) {
            return true;
        }
    }
    let is_never = |node| never_value(node, ctx).is_some();
    match call {
        AstKind::CallExpression(it) => {
            !it.arguments.iter().filter_map(plain_argument).any(is_never)
        }
        AstKind::NewExpression(it) => !it.arguments.iter().filter_map(plain_argument).any(is_never),
        AstKind::TaggedTemplateExpression(it) => {
            !it.quasi.expressions.iter().map(expression_node).any(is_never)
        }
        _ => true,
    }
}

fn is_generic_call<'a>(call: AstKind<'a>, ctx: &LintContext<'a>) -> bool {
    declared_call_signature(call, ctx).is_some_and(|it| !it.type_parameters().is_empty())
}

/// Whether the place that a value goes to takes everything or drops it.
fn is_safe_receiver(ty: P<Type>, is_inferred: bool, ctx: &LintContext<'_>) -> bool {
    let mut checker = ctx.types().checker();
    let is_void = |ty: P<Type>| is_type_flag_set(ty, TypeFlags::Void);
    let parts = union_constituents(&ty);
    // `void | Promise<void>` drops the value too, but `string | void` can use it
    if checker.get_awaited_type(ty).is_some_and(is_void) && parts.iter().any(|part| is_void(*part))
    {
        return true;
    }
    parts.iter().any(|part| {
        is_type_any_type(*part)
            || is_type_never_type(*part)
            || is_type_unknown_type(*part)
            // `T | PromiseLike<T>` becomes `PromiseLike<never>` if the argument is `never`
            || is_inferred
                && is_type_reference(*part)
                && checker.get_type_arguments(*part).iter().any(|it| is_type_never_type(*it))
    })
}

fn contextual_type<'a>(node: AstKind<'a>, ctx: &LintContext<'a>) -> Option<P<Type>> {
    let node = ctx.types().ts_node(node);
    ctx.types().checker().get_contextual_type_exported(node, ContextFlags::None)
}

fn report<'a>(
    node: AstKind<'a>,
    message: impl Into<std::borrow::Cow<'static, str>>,
    ctx: &LintContext<'a>,
) {
    ctx.diagnostic(OxcDiagnostic::warn(message).with_label(node.span()));
}

fn report_operand<'a>(value: AstKind<'a>, operator: &str, ctx: &LintContext<'a>) {
    report(value, format!("Unsafe `never`-typed operand of the `{operator}` operator."), ctx);
}

fn report_spread<'a>(value: AstKind<'a>, ctx: &LintContext<'a>) {
    report(value, "Unsafe spread of a `never`-typed value in an array.", ctx);
}

fn report_value<'a>(
    value: AstKind<'a>,
    receiver: Option<P<Type>>,
    is_inferred: bool,
    ctx: &LintContext<'a>,
) {
    let Some(receiver) = receiver else { return };
    if is_safe_receiver(receiver, is_inferred, ctx) {
        return;
    }
    let receiver = ctx.types().checker().type_text(receiver);
    report(
        value,
        format!("Unsafe use of a `never`-typed value where type `{receiver}` is expected."),
        ctx,
    );
}

fn check_value<'a>(node: AstKind<'a>, ctx: &LintContext<'a>) {
    if let Some(value) = never_value(node, ctx) {
        report_value(value, contextual_type(node, ctx), false, ctx);
    }
}

fn check_computed_key<'a>(key: AstKind<'a>, ctx: &LintContext<'a>) {
    if let Some(value) = never_value(key, ctx) {
        report(value, "Unsafe `never`-typed computed key.", ctx);
    }
}

fn check_arguments<'a>(
    call: AstKind<'a>,
    arguments: impl Iterator<Item = AstKind<'a>>,
    ctx: &LintContext<'a>,
) {
    for argument in arguments {
        if let Some(value) = never_value(argument, ctx) {
            let receiver = contextual_type(argument, ctx);
            report_value(value, receiver, is_generic_call(call, ctx), ctx);
        }
    }
}

fn check_returned_value<'a>(node: AstKind<'a>, ctx: &LintContext<'a>) {
    if let Some(value) = never_value(node, ctx) {
        report_returned_value(value, node, ctx);
    }
}

/// @param `returned` - The whole expression after `return`, which holds the value.
fn report_returned_value<'a>(value: AstKind<'a>, returned: AstKind<'a>, ctx: &LintContext<'a>) {
    let Some(function) = get_parent_function_node(returned.node_id(), ctx) else { return };
    // The return type of a callback can come from what it returns
    let is_inferred = call_receiving(function, ctx).is_some_and(|call| is_generic_call(call, ctx));
    let mut receiver = contextual_type(returned, ctx);
    if !function.is_generator() {
        let node = ctx.types().ts_node(function.kind());
        let mut checker = ctx.types().checker();
        let ty = receiver.unwrap_or_else(|| {
            let signature = checker.get_signature_from_declaration_exported(node);
            checker.get_return_type_of_signature(signature)
        });
        receiver = if function.is_async() { checker.get_awaited_type(ty) } else { Some(ty) };
    }
    report_value(value, receiver, is_inferred, ctx);
}

/// The call that gets a function as an argument, also inside of an object or array.
fn call_receiving<'a>(function: FunctionNode<'a>, ctx: &LintContext<'a>) -> Option<AstKind<'a>> {
    let mut node = function.kind().node_id();
    loop {
        let parent = estree_parent_node(node, ctx);
        match parent.kind() {
            AstKind::CallExpression(_) | AstKind::NewExpression(_) => return Some(parent.kind()),
            AstKind::ArrayExpression(_)
            | AstKind::ConditionalExpression(_)
            | AstKind::LogicalExpression(_)
            | AstKind::ObjectExpression(_)
            | AstKind::ObjectProperty(_)
            | AstKind::ObjectMethodProperty(_) => node = parent.id(),
            _ => return None,
        }
    }
}

/// Checks a part that gives its value to the expression around it, such as `b` in `a ? b : c`.
fn check_transparent_operand<'a>(node: AstKind<'a>, ctx: &LintContext<'a>) {
    let Some(value) = never_value(node, ctx) else { return };
    let mut root = node;
    let parent = loop {
        let id = root.node_id();
        let parent = estree_parent_node(id, ctx);
        let passes_on = match parent.kind() {
            AstKind::ConditionalExpression(it) => !is_same_expression(&it.test, id),
            AstKind::LogicalExpression(it) => is_same_expression(&it.right, id),
            AstKind::SequenceExpression(it) => {
                it.expressions.last().is_some_and(|last| is_same_expression(last, id))
            }
            AstKind::TSSatisfiesExpression(_) => true,
            _ => false,
        };
        if !passes_on {
            break parent;
        }
        root = parent.kind();
    };
    if matches!(parent.kind(), AstKind::ReturnStatement(_) | AstKind::ArrowFunctionExpression(_)) {
        return report_returned_value(value, root, ctx);
    }
    if let Some(receiver) = contextual_type(root, ctx) {
        return report_value(value, Some(receiver), false, ctx);
    }
    if matches!(parent.kind(), AstKind::SpreadElement(_)) {
        if matches!(ctx.nodes().parent_kind(parent.id()), AstKind::ArrayExpression(_)) {
            report_spread(value, ctx);
        }
        return;
    }
    if !matches!(parent.kind(), AstKind::UpdateExpression(_))
        && let Some((operator, _)) = get_checked_operands(parent.kind())
    {
        report_operand(value, operator, ctx);
    }
}

fn check_binding_target<'a>(
    target: &'a BindingPattern<'a>,
    has_type: bool,
    source: AstKind<'a>,
    ctx: &LintContext<'a>,
) {
    match target {
        BindingPattern::ObjectPattern(it) => {
            check_object_pattern(AstKind::ObjectPattern(it), source, ctx);
        }
        // TypeScript itself reports a `never` in an array pattern
        BindingPattern::ArrayPattern(_) if !has_type => {}
        _ => check_value(source, ctx),
    }
}

fn check_assignment_target<'a>(
    target: &'a AssignmentTarget<'a>,
    source: AstKind<'a>,
    ctx: &LintContext<'a>,
) {
    match target {
        AssignmentTarget::ObjectAssignmentTarget(it) => {
            check_object_pattern(AstKind::ObjectAssignmentTarget(it), source, ctx);
        }
        AssignmentTarget::ArrayAssignmentTarget(_) => {}
        _ => check_value(source, ctx),
    }
}

fn report_destructuring<'a>(node: AstKind<'a>, ctx: &LintContext<'a>) {
    report(node, "Unsafe destructuring of a `never`-typed value.", ctx);
}

fn check_object_pattern<'a>(pattern: AstKind<'a>, source: AstKind<'a>, ctx: &LintContext<'a>) {
    if let Some(value) = never_value(source, ctx) {
        report_destructuring(value, ctx);
    } else if !nested_patterns(pattern).is_empty() {
        check_nested_patterns(pattern, ctx.types().type_at(source), ctx);
    }
}

/// Object patterns directly inside of an object pattern, with the name of their property.
fn nested_patterns(pattern: AstKind<'_>) -> Vec<(Option<&str>, AstKind<'_>)> {
    fn name_of<'a>(key: &'a PropertyKey<'a>) -> Option<&'a str> {
        match key {
            PropertyKey::StaticIdentifier(it) => Some(it.name.as_str()),
            _ => None,
        }
    }
    match pattern {
        AstKind::ObjectPattern(it) => it
            .properties
            .iter()
            .filter_map(|property| {
                let value = match &property.value {
                    BindingPattern::AssignmentPattern(it) => &it.left,
                    value => value,
                };
                let BindingPattern::ObjectPattern(nested) = value else { return None };
                let name = name_of(&property.key);
                Some((name, AstKind::ObjectPattern(nested)))
            })
            .collect(),
        AstKind::ObjectAssignmentTarget(it) => it
            .properties
            .iter()
            .filter_map(|property| {
                let AssignmentTargetProperty::AssignmentTargetPropertyProperty(property) = property
                else {
                    return None;
                };
                let value = match &property.binding {
                    AssignmentTargetMaybeDefault::AssignmentTargetWithDefault(it) => &it.binding,
                    value => value.to_assignment_target(),
                };
                let AssignmentTarget::ObjectAssignmentTarget(nested) = value else { return None };
                let name = name_of(&property.name);
                Some((name, AstKind::ObjectAssignmentTarget(nested)))
            })
            .collect(),
        _ => vec![],
    }
}

fn check_nested_patterns<'a>(pattern: AstKind<'a>, ty: P<Type>, ctx: &LintContext<'a>) {
    for (name, nested) in nested_patterns(pattern) {
        let ty = {
            let mut checker = ctx.types().checker();
            let property = name.and_then(|name| checker.get_property_of_type(ty, name));
            let Some(property) = property else { continue };
            checker.get_type_of_symbol_exported(property)
        };
        if is_type_never_type(ty) {
            report_destructuring(nested, ctx);
        } else {
            check_nested_patterns(nested, ty, ctx);
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUnsafeNever>();
}
