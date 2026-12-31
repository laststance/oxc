use rustc_hash::FxHashSet;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use oxc_ast::{AstKind, ast::*};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};
use oxc_type_aware::{
    ast::{Kind as TsKind, ModifierFlags, Node, Symbol},
    checker::{Checker, ContextFlags, IndexInfo, Type, TypeFlags},
    core::P,
};

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        ts_api_utils::{
            call_signatures, construct_signatures, get_well_known_symbol_property_of_type,
            intersection_constituents, is_rest_parameter, is_thenable_type, union_constituents,
        },
        type_utils::{TypeText, heritage_clauses, is_promise_like},
        typescript::{
            FunctionNode, constrained_type_of, function_head_loc,
            is_array_method_call_with_predicate, parse_promise_call, unparenthesized,
        },
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct NoMisusedPromises(Box<Config>);

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
#[expect(clippy::struct_field_names, reason = "these are the options of the original")]
pub struct Config {
    /// Whether to check conditions, such as `if (promise)`.
    pub checks_conditionals: ChecksConditionals,
    /// Whether to check `{ ...promise }`.
    pub checks_spreads: bool,
    /// Whether to check functions that return a promise where `void` is expected.
    pub checks_void_return: ChecksVoidReturn,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            checks_conditionals: ChecksConditionals::All(true),
            checks_spreads: true,
            checks_void_return: ChecksVoidReturn::All(true),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum ChecksConditionals {
    All(bool),
    Some(ConditionalOptions),
}

#[derive(Debug, Default, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct ConditionalOptions {
    /// Which unions with a promise in them count as a promise.
    pub flag_unions: FlagUnions,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum FlagUnions {
    /// Every union that has a promise in it.
    All,
    /// Only a union where every part is a promise.
    #[default]
    None,
    /// A union of a promise and the type that it resolves to.
    Strict,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum ChecksVoidReturn {
    All(bool),
    Some(VoidReturnOptions),
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
#[expect(clippy::struct_excessive_bools, reason = "these are the options of the original")]
pub struct VoidReturnOptions {
    /// Functions passed as arguments.
    pub arguments: bool,
    /// Functions passed as JSX attributes.
    pub attributes: bool,
    /// Methods that override one of a parent type.
    pub inherited_methods: bool,
    /// Functions used as object properties.
    pub properties: bool,
    /// Functions returned from another function.
    pub returns: bool,
    /// Functions assigned to a variable.
    pub variables: bool,
}

impl Default for VoidReturnOptions {
    fn default() -> Self {
        Self {
            arguments: true,
            attributes: true,
            inherited_methods: true,
            properties: true,
            returns: true,
            variables: true,
        }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows promises in places that do not wait for them: in a condition, in an object spread,
    /// and in a function where the caller expects `void`.
    ///
    /// ### Why is this bad?
    ///
    /// A promise is always truthy, so a condition on it is always met. A caller that expects `void`
    /// drops the promise, so errors get lost and the next steps run too early.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// const promise = Promise.resolve('value');
    /// if (promise) {
    ///   // Always runs
    /// }
    ///
    /// [1, 2, 3].forEach(async value => {
    ///   await fetch(`/${value}`);
    /// });
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// const promise = Promise.resolve('value');
    /// if (await promise) {
    ///   // Runs if the value is truthy
    /// }
    ///
    /// for (const value of [1, 2, 3]) {
    ///   await fetch(`/${value}`);
    /// }
    /// ```
    NoMisusedPromises,
    typescript,
    correctness,
    tokens,
    types,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow Promises in places not designed to handle them.",
);

const ARGUMENT: &str = "Promise returned in function argument where a void return was expected.";
const ATTRIBUTE: &str =
    "Promise-returning function provided to attribute where a void return was expected.";
const PROPERTY: &str =
    "Promise-returning function provided to property where a void return was expected.";
const RETURN_VALUE: &str =
    "Promise-returning function provided to return value where a void return was expected.";
const VARIABLE: &str =
    "Promise-returning function provided to variable where a void return was expected.";

fn report(ctx: &LintContext<'_>, span: Span, message: impl Into<std::borrow::Cow<'static, str>>) {
    ctx.diagnostic(OxcDiagnostic::warn(message).with_label(span));
}

impl Rule for NoMisusedPromises {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::error::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn to_configuration(&self) -> Option<Result<serde_json::Value, serde_json::Error>> {
        Some(serde_json::to_value(&*self.0))
    }

    fn run_once(&self, ctx: &LintContext<'_>) {
        let conditionals = match &self.0.checks_conditionals {
            ChecksConditionals::All(false) => None,
            ChecksConditionals::All(true) => Some(FlagUnions::None),
            ChecksConditionals::Some(options) => Some(options.flag_unions),
        };
        let void_return = match &self.0.checks_void_return {
            ChecksVoidReturn::All(false) => None,
            ChecksVoidReturn::All(true) => Some(VoidReturnOptions::default()),
            ChecksVoidReturn::Some(options) => Some(*options),
        };
        let mut conditionals =
            conditionals.map(|unions| Conditionals { unions, checked: FxHashSet::default(), ctx });
        for node in ctx.nodes() {
            if let Some(conditionals) = &mut conditionals {
                conditionals.check(node.kind());
            }
            if let Some(options) = void_return {
                check_void_return(node.kind(), options, ctx);
            }
            if self.0.checks_spreads
                && let AstKind::SpreadElement(it) = node.kind()
            {
                let types = ctx.types();
                let argument = types.ts_expression(&it.argument);
                if is_sometimes_thenable(&mut types.checker(), argument) {
                    let span = unparenthesized(&it.argument).span();
                    report(ctx, span, "Expected a non-Promise value to be spread in an object.");
                }
            }
        }
    }
}

struct Conditionals<'c, 'a> {
    unions: FlagUnions,
    /// A test is looked at once, although it can be part of a larger one.
    checked: FxHashSet<NodeId>,
    ctx: &'c LintContext<'a>,
}

impl<'a> Conditionals<'_, 'a> {
    fn check(&mut self, node: AstKind<'a>) {
        let test = match node {
            AstKind::ConditionalExpression(it) => Some(&it.test),
            AstKind::DoWhileStatement(it) => Some(&it.test),
            AstKind::ForStatement(it) => it.test.as_ref(),
            AstKind::IfStatement(it) => Some(&it.test),
            AstKind::WhileStatement(it) => Some(&it.test),
            AstKind::UnaryExpression(it) if it.operator == UnaryOperator::LogicalNot => {
                Some(&it.argument)
            }
            AstKind::LogicalExpression(_) => return self.check_condition(node, false),
            AstKind::CallExpression(it) => return self.check_array_predicate(it),
            _ => return,
        };
        if let Some(test) = test {
            self.check_condition(AstKind::from_expression(unparenthesized(test)), true);
        }
    }

    fn check_condition(&mut self, node: AstKind<'a>, is_test: bool) {
        if !self.checked.insert(node.node_id()) {
            return;
        }
        if let AstKind::LogicalExpression(it) = node {
            let part = |expression| AstKind::from_expression(unparenthesized(expression));
            // `promise ?? other` asks for null, not for truth
            if it.operator != LogicalOperator::Coalesce || is_test {
                self.check_condition(part(&it.left), is_test);
            }
            // Outside of a test the right side is a value
            if is_test {
                self.check_condition(part(&it.right), is_test);
            }
            return;
        }
        let types = self.ctx.types();
        let ts_node = types.ts_node(node);
        let mut checker = types.checker();
        if is_always_thenable(&mut checker, ts_node)
            || match self.unions {
                FlagUnions::None => false,
                FlagUnions::All => is_sometimes_thenable(&mut checker, ts_node),
                FlagUnions::Strict => has_matching_promise_type_argument(&mut checker, ts_node),
            }
        {
            let message = "Expected non-Promise value in a boolean conditional.";
            report(self.ctx, node.span(), message);
        }
    }

    fn check_array_predicate(&self, call: &'a CallExpression<'a>) {
        let ctx = self.ctx;
        let is_member =
            |expression: &Expression<'a>| unparenthesized(expression).is_member_expression();
        // The original looks at every member expression right below the call, so an argument such as
        // `x.y` gives one more report
        let members = usize::from(is_member(&call.callee))
            + call
                .arguments
                .iter()
                .filter_map(Argument::as_expression)
                .filter(|it| is_member(it))
                .count();
        if members == 0 || !is_array_method_call_with_predicate(call, ctx) {
            return;
        }
        let Some(callback) = call.arguments.first() else { return };
        let (node, span) = argument_node(callback, ctx);
        if returns_thenable(&mut ctx.types().checker(), node) {
            for _ in 0..members {
                report(ctx, span, "Expected a non-Promise value to be returned.");
            }
        }
    }
}

fn argument_node<'a>(argument: &'a Argument<'a>, ctx: &LintContext<'a>) -> (P<Node>, Span) {
    let types = ctx.types();
    match argument {
        Argument::SpreadElement(it) => (types.ts_node(AstKind::SpreadElement(it)), it.span),
        argument => {
            let argument = unparenthesized(argument.to_expression());
            (types.ts_expression(argument), argument.span())
        }
    }
}

fn check_void_return<'a>(node: AstKind<'a>, options: VoidReturnOptions, ctx: &LintContext<'a>) {
    match node {
        AstKind::CallExpression(it) if options.arguments => {
            let is_finally = parse_promise_call(it, "finally", ctx).is_some_and(|call| {
                let types = ctx.types();
                let ty = constrained_type_of(types, call.object);
                is_promise_like(types.program, &mut types.checker(), ty)
            });
            if !is_finally {
                check_arguments(node, &it.arguments, ctx);
            }
        }
        AstKind::NewExpression(it) if options.arguments => {
            check_arguments(node, &it.arguments, ctx);
        }
        AstKind::JSXAttribute(it) if options.attributes => check_jsx_attribute(it, ctx),
        AstKind::Class(_) | AstKind::TSInterfaceDeclaration(_) if options.inherited_methods => {
            check_class_like_or_interface(node, ctx);
        }
        AstKind::ObjectProperty(it) if options.properties => check_property(it, ctx),
        AstKind::ObjectMethodProperty(it) if options.properties => check_method_property(it, ctx),
        AstKind::ReturnStatement(it) if options.returns => check_return_statement(it, ctx),
        AstKind::AssignmentExpression(it) if options.variables => check_assignment(it, ctx),
        AstKind::VariableDeclarator(it) if options.variables => check_variable(it, ctx),
        _ => {}
    }
}

fn check_arguments<'a>(node: AstKind<'a>, arguments: &'a [Argument<'a>], ctx: &LintContext<'a>) {
    if arguments.is_empty() {
        return;
    }
    let types = ctx.types();
    let ts_node = types.ts_node(node);
    let void = void_function_arguments(&mut types.checker(), ts_node, arguments.len());
    for (index, argument) in arguments.iter().enumerate() {
        if !void.contains(&index) {
            continue;
        }
        let (node, span) = argument_node(argument, ctx);
        if returns_thenable(&mut types.checker(), node) {
            report(ctx, span, ARGUMENT);
        }
    }
}

/// Positions of arguments where every signature expects a function that returns nothing.
fn void_function_arguments(checker: &mut Checker, node: P<Node>, count: usize) -> FxHashSet<usize> {
    let callee = node.expression().expect("a call has a callee");
    let ty = checker.get_type_at_location(callee);
    let mut thenable = FxHashSet::default();
    let mut void = FxHashSet::default();
    // `getResolvedSignature` prefers an early `() => void` over a later `() => Promise<void>`, so
    // this looks at every signature
    for part in union_constituents(&ty) {
        let signatures = if node.kind() == TsKind::CallExpression {
            call_signatures(checker, *part)
        } else {
            construct_signatures(checker, *part)
        };
        for signature in signatures {
            for (index, parameter) in signature.parameters().iter().enumerate() {
                let Some(ty) = checker.get_type_of_symbol_at_location(*parameter, Some(callee))
                else {
                    continue;
                };
                let mut check = |checker: &mut Checker, ty: P<Type>, index: usize| {
                    check_thenable_or_void_argument(
                        checker,
                        node,
                        ty,
                        index,
                        &mut thenable,
                        &mut void,
                    );
                };
                if !is_rest_parameter(*parameter) {
                    check(checker, ty, index);
                } else if checker.is_array_type(ty) {
                    let element = checker.get_type_arguments(ty)[0];
                    for index in index..count {
                        check(checker, element, index);
                    }
                } else if ty.is_tuple_type() {
                    let elements = checker.get_type_arguments(ty);
                    for (index, element) in (index..count).zip(elements) {
                        check(checker, *element, index);
                    }
                }
            }
        }
    }
    void.retain(|index| !thenable.contains(index));
    void
}

fn check_thenable_or_void_argument(
    checker: &mut Checker,
    node: P<Node>,
    mut ty: P<Type>,
    index: usize,
    thenable: &mut FxHashSet<usize>,
    void: &mut FxHashSet<usize>,
) {
    let callee = node.expression().expect("a call has a callee");
    loop {
        if is_thenable_returning_function_type(checker, callee, ty) {
            thenable.insert(index);
        } else if is_void_returning_function_type(checker, callee, ty) && !thenable.contains(&index)
        {
            void.insert(index);
        }
        let contextual = checker.get_contextual_type_for_argument_at_index_exported(node, index);
        if contextual == ty {
            return;
        }
        ty = contextual;
    }
}

fn check_assignment<'a>(assignment: &'a AssignmentExpression<'a>, ctx: &LintContext<'a>) {
    let types = ctx.types();
    let node = types.ts_node(AstKind::AssignmentExpression(assignment)).as_binary_expression();
    let mut checker = types.checker();
    let ty = checker.get_type_at_location(unwrap_ts(node.left));
    if is_void_returning_function_type(&mut checker, node.left, ty)
        && returns_thenable(&mut checker, node.right())
    {
        report(ctx, unparenthesized(&assignment.right).span(), VARIABLE);
    }
}

/// Removes the parentheses that ESTree does not have.
fn unwrap_ts(mut node: P<Node>) -> P<Node> {
    while node.kind() == TsKind::ParenthesizedExpression {
        node = node.expression().expect("parentheses hold an expression");
    }
    node
}

fn check_variable<'a>(declarator: &'a VariableDeclarator<'a>, ctx: &LintContext<'a>) {
    let Some(init) = &declarator.init else { return };
    let types = ctx.types();
    let node = types.ts_node(AstKind::VariableDeclarator(declarator));
    let (Some(initializer), Some(name)) = (node.initializer(), node.name()) else { return };
    let span = unparenthesized(init).span();
    let mut checker = types.checker();
    let checker = &mut *checker;
    let is_using = matches!(ctx.nodes().parent_kind(declarator.node_id.get()),
        AstKind::VariableDeclaration(it) if it.kind == VariableDeclarationKind::Using);
    let ty = checker.get_type_at_location(initializer);
    let disposes_later = |checker: &mut Checker| {
        has_dispose(checker, initializer, ty, is_thenable_returning_function_type)
    };
    if is_using && disposes_later(checker) {
        report(ctx, span, VARIABLE);
    }

    let Some(annotation) = &declarator.type_annotation else { return };
    let variable = checker.get_type_at_location(name);
    if has_dispose(checker, name, variable, is_void_returning_function_type)
        && disposes_later(checker)
    {
        report(ctx, span, VARIABLE);
    }
    if is_possibly_function_type(annotation)
        && is_void_returning_function_type(checker, initializer, variable)
        && returns_thenable(checker, initializer)
    {
        report(ctx, span, VARIABLE);
    }
}

/// Whether `[Symbol.dispose]` of a part of the type is a function that `matches`.
fn has_dispose(
    checker: &mut Checker,
    node: P<Node>,
    ty: P<Type>,
    matches: fn(&mut Checker, P<Node>, P<Type>) -> bool,
) -> bool {
    let ty = checker.get_apparent_type(ty);
    union_constituents(&ty).iter().any(|part| {
        get_well_known_symbol_property_of_type(checker, *part, "dispose")
            .and_then(|symbol| checker.get_type_of_symbol_at_location(symbol, Some(node)))
            .is_some_and(|ty| matches(checker, node, ty))
    })
}

/// Tells from the syntax alone that a type cannot be a function, which saves type lookups.
fn is_possibly_function_type(annotation: &TSTypeAnnotation<'_>) -> bool {
    match annotation.type_annotation.without_parenthesized() {
        TSType::TSConditionalType(_)
        | TSType::TSConstructorType(_)
        | TSType::TSFunctionType(_)
        | TSType::TSImportType(_)
        | TSType::TSIndexedAccessType(_)
        | TSType::TSInferType(_)
        | TSType::TSIntersectionType(_)
        | TSType::TSThisType(_)
        | TSType::TSTypeOperatorType(_)
        | TSType::TSTypeQuery(_)
        | TSType::TSTypeReference(_)
        | TSType::TSUnionType(_) => true,
        TSType::TSTypeLiteral(it) => it.members.iter().any(|member| {
            matches!(
                member,
                TSSignature::TSCallSignatureDeclaration(_)
                    | TSSignature::TSConstructSignatureDeclaration(_)
            )
        }),
        _ => false,
    }
}

fn check_property<'a>(property: &'a ObjectProperty<'a>, ctx: &LintContext<'a>) {
    let types = ctx.types();
    let node = types.ts_node(AstKind::ObjectProperty(property));
    let value =
        if node.kind() == TsKind::PropertyAssignment { node.initializer() } else { node.name() };
    let Some(value) = value else { return };
    {
        let mut checker = types.checker();
        let Some(ty) = checker.get_contextual_type_exported(value, ContextFlags::None) else {
            return;
        };
        if !is_void_returning_function_type(&mut checker, value, ty)
            || !returns_thenable(&mut checker, value)
        {
            return;
        }
    }
    let value = unparenthesized(&property.value);
    match FunctionNode::from_expression(value) {
        Some(function) => report_function(function, ctx),
        None => report(ctx, value.span(), PROPERTY),
    }
}

fn check_method_property<'a>(property: &'a ObjectMethodProperty<'a>, ctx: &LintContext<'a>) {
    // Accessors are not methods
    if property.kind != ObjectMethodKind::Method {
        return;
    }
    let types = ctx.types();
    let node = types.ts_node(AstKind::ObjectMethodProperty(property));
    let (Some(name), Some(object)) = (node.name(), node.parent()) else { return };
    if name.kind() == TsKind::ComputedPropertyName {
        return;
    }
    {
        let mut checker = types.checker();
        let checker = &mut *checker;
        if !returns_thenable(checker, node) {
            return;
        }
        let Some(ty) = checker.get_contextual_type_exported(object, ContextFlags::None) else {
            return;
        };
        let text = property.key.span().source_text(ctx.source_text());
        let Some(ty) = union_constituents(&ty)
            .iter()
            .find_map(|part| checker.get_property_of_type(*part, text))
            .and_then(|symbol| checker.get_type_of_symbol_at_location(symbol, Some(name)))
        else {
            return;
        };
        if !is_void_returning_function_type(checker, name, ty) {
            return;
        }
    }
    report_function(FunctionNode::Function(&property.value), ctx);
}

/// Reports the return type of a function, or its head if it has none.
fn report_function<'a>(function: FunctionNode<'a>, ctx: &LintContext<'a>) {
    let span = match function.return_type() {
        Some(annotation) => annotation.type_annotation.without_parenthesized().span(),
        None => function_head_loc(ctx.nodes().get_node(function.kind().node_id()), ctx),
    };
    report(ctx, span, PROPERTY);
}

fn check_return_statement<'a>(statement: &'a ReturnStatement<'a>, ctx: &LintContext<'a>) {
    let Some(argument) = &statement.argument else { return };
    let function = ctx.nodes().ancestor_kinds(statement.node_id.get()).find_map(FunctionNode::of);
    // `return` can also stand at the top of a CommonJS module
    let Some(function) = function else { return };
    if function.return_type().is_some_and(|annotation| !is_possibly_function_type(annotation)) {
        return;
    }
    let types = ctx.types();
    let Some(node) = types.ts_node(AstKind::ReturnStatement(statement)).expression() else {
        return;
    };
    let mut checker = types.checker();
    let Some(ty) = checker.get_contextual_type_exported(node, ContextFlags::None) else { return };
    if is_void_returning_function_type(&mut checker, node, ty)
        && returns_thenable(&mut checker, node)
    {
        report(ctx, unparenthesized(argument).span(), RETURN_VALUE);
    }
}

fn check_jsx_attribute<'a>(attribute: &'a JSXAttribute<'a>, ctx: &LintContext<'a>) {
    let Some(JSXAttributeValue::ExpressionContainer(container)) = &attribute.value else { return };
    let types = ctx.types();
    let node = types.ts_node(AstKind::JSXExpressionContainer(container));
    let Some(expression) = node.expression() else { return };
    let mut checker = types.checker();
    let Some(ty) = checker.get_contextual_type_exported(node, ContextFlags::None) else { return };
    if is_void_returning_function_type(&mut checker, node, ty)
        && returns_thenable(&mut checker, unwrap_ts(expression))
    {
        report(ctx, container.span, ATTRIBUTE);
    }
}

fn check_class_like_or_interface<'a>(class: AstKind<'a>, ctx: &LintContext<'a>) {
    let types = ctx.types();
    let node = types.ts_node(class);
    let mut checker = types.checker();
    let checker = &mut *checker;
    let heritage: Vec<P<Type>> =
        heritage_types(node).into_iter().map(|ty| checker.get_type_at_location(ty)).collect();
    if heritage.is_empty() {
        return;
    }
    let report = |checker: &mut Checker, member: P<Node>, heritage: P<Type>| {
        let name = checker.type_text(heritage);
        let span = Span::new(types.start_of(member), member.end().expect_source("a parsed node"));
        report(
            ctx,
            span,
            format!(
                "Promise-returning method provided where a void return was expected by extended/implemented type '{name}'."
            ),
        );
    };
    for member in node.members() {
        if member.kind() == TsKind::IndexSignature {
            for heritage in &heritage {
                if overrides_void_index_signature(checker, node, *member, *heritage) {
                    report(checker, *member, *heritage);
                }
            }
            continue;
        }
        // Signatures without a name may differ from the parent
        let Some(name) = member.name() else { continue };
        if member.modifier_flags().intersects(ModifierFlags::Static)
            || !returns_thenable(checker, *member)
        {
            continue;
        }
        let start = types.start_of(name);
        let end = name.end().expect_source("a parsed node");
        let name = Span::new(start, end).source_text(ctx.source_text());
        for heritage in &heritage {
            let inherited = member_of(checker, *heritage, name)
                .and_then(|symbol| checker.get_type_of_symbol_at_location(symbol, Some(*member)));
            if inherited.is_some_and(|ty| is_void_returning_function_type(checker, *member, ty)) {
                report(checker, *member, *heritage);
            }
        }
    }
}

/// Types after `extends` and `implements`.
fn heritage_types(node: P<Node>) -> Vec<P<Node>> {
    heritage_clauses(node)
        .iter()
        .flat_map(|clause| clause.as_heritage_clause().types.get().nodes().iter().copied())
        .collect()
}

fn member_of(checker: &mut Checker, ty: P<Type>, name: &str) -> Option<P<Symbol>> {
    ty.symbol()
        .and_then(|symbol| symbol.members())
        .and_then(|members| members.lookup(name))
        .or_else(|| checker.get_property_of_type(ty, name))
}

/// Whether an index signature gives promises for keys where the parent type expects `void`.
fn overrides_void_index_signature(
    checker: &mut Checker,
    class: P<Node>,
    member: P<Node>,
    heritage: P<Type>,
) -> bool {
    let Some(value) = member.type_node() else { return false };
    if !returns_thenable(checker, value) {
        return false;
    }
    let ty = checker.get_type_at_location(class);
    let Some(symbol) = intersection_constituents(&ty)
        .iter()
        .filter_map(|part| part.symbol())
        .find(|symbol| symbol.declarations().contains(&class))
    else {
        return false;
    };
    let declared = checker.get_declared_type_of_symbol(symbol);
    let own = checker.get_index_infos_of_type_exported(declared);
    let inherited = checker.get_index_infos_of_type_exported(heritage);
    own.iter().chain(inherited).any(|info| {
        let applies = applicable_index_infos(checker, own, info.key_type())
            .iter()
            .any(|info| info.declaration() == Some(member));
        if !applies {
            return false;
        }
        let values: Vec<P<Type>> = applicable_index_infos(checker, inherited, info.key_type())
            .iter()
            .map(|info| info.value_type())
            .collect();
        // TypeScript joins the types of all signatures that apply, so one that returns a promise
        // allows promises
        values.iter().any(|ty| is_void_returning_function_type(checker, member, *ty))
            && !values.iter().any(|ty| is_thenable_returning_function_type(checker, member, *ty))
    })
}

/// Index signatures that apply to a key. A `string` signature only applies if no other does.
fn applicable_index_infos(
    checker: &mut Checker,
    infos: &[P<IndexInfo>],
    key: P<Type>,
) -> Vec<P<IndexInfo>> {
    let is_string = |info: &P<IndexInfo>| info.key_type().flags().intersects(TypeFlags::String);
    let number = checker.get_number_type();
    let applicable: Vec<P<IndexInfo>> = infos
        .iter()
        .copied()
        .filter(|info| {
            checker.is_type_assignable_to_exported(key, info.key_type())
                || is_string(info) && checker.is_type_assignable_to_exported(key, number)
        })
        .collect();
    if applicable.iter().all(is_string) {
        return applicable;
    }
    applicable.into_iter().filter(|info| !is_string(info)).collect()
}

fn is_sometimes_thenable(checker: &mut Checker, node: P<Node>) -> bool {
    let ty = checker.get_type_at_location(node);
    let ty = checker.get_apparent_type(ty);
    union_constituents(&ty).iter().any(|part| is_thenable_type(checker, node, *part))
}

/// Whether every part of the type is a promise. A check for `undefined` is fine otherwise.
fn is_always_thenable(checker: &mut Checker, node: P<Node>) -> bool {
    let ty = checker.get_type_at_location(node);
    let ty = checker.get_apparent_type(ty);
    union_constituents(&ty).iter().all(|part| {
        let Some(then) = checker
            .get_property_of_type(*part, "then")
            .and_then(|then| checker.get_type_of_symbol_at_location(then, Some(node)))
        else {
            return false;
        };
        union_constituents(&then).iter().any(|part| {
            call_signatures(checker, *part).iter().any(|signature| {
                signature
                    .parameters()
                    .first()
                    .is_some_and(|parameter| is_function_param(checker, *parameter, node))
            })
        })
    })
}

fn is_function_param(checker: &mut Checker, parameter: P<Symbol>, node: P<Node>) -> bool {
    let Some(ty) = checker.get_type_of_symbol_at_location(parameter, Some(node)) else {
        return false;
    };
    let ty = checker.get_apparent_type(ty);
    union_constituents(&ty).iter().any(|part| !call_signatures(checker, *part).is_empty())
}

fn any_signature_is_thenable(checker: &mut Checker, node: P<Node>, ty: P<Type>) -> bool {
    call_signatures(checker, ty).iter().any(|signature| {
        let ty = checker.get_return_type_of_signature(*signature);
        is_thenable_type(checker, node, ty)
    })
}

fn is_thenable_returning_function_type(checker: &mut Checker, node: P<Node>, ty: P<Type>) -> bool {
    union_constituents(&ty).iter().any(|part| any_signature_is_thenable(checker, node, *part))
}

fn is_void_returning_function_type(checker: &mut Checker, node: P<Node>, ty: P<Type>) -> bool {
    let mut had_void = false;
    for part in union_constituents(&ty) {
        for signature in call_signatures(checker, *part) {
            let ty = checker.get_return_type_of_signature(*signature);
            // A place that also accepts a promise handles it
            if is_thenable_type(checker, node, ty) {
                return false;
            }
            had_void |= ty.flags().intersects(TypeFlags::Void);
        }
    }
    had_void
}

/// Whether the node is a function that returns a promise.
fn returns_thenable(checker: &mut Checker, node: P<Node>) -> bool {
    let ty = checker.get_type_at_location(node);
    let ty = checker.get_apparent_type(ty);
    is_thenable_returning_function_type(checker, node, ty)
}

/// Whether the promises in a union resolve to exactly the other parts of it.
fn has_matching_promise_type_argument(checker: &mut Checker, node: P<Node>) -> bool {
    let ty = checker.get_type_at_location(node);
    let ty = checker.get_apparent_type(ty);
    let (promises, others): (Vec<P<Type>>, Vec<P<Type>>) =
        union_constituents(&ty).iter().partition(|part| is_thenable_type(checker, node, **part));
    if promises.is_empty() {
        return false;
    }
    let mut awaited = vec![];
    for promise in promises {
        let Some(ty) = checker.get_awaited_type(promise) else { return false };
        awaited.extend_from_slice(union_constituents(&ty));
    }
    let mut is_equivalent = |a: P<Type>, b: P<Type>| {
        checker.is_type_assignable_to_exported(a, b) && checker.is_type_assignable_to_exported(b, a)
    };
    others.iter().all(|other| awaited.iter().any(|awaited| is_equivalent(*other, *awaited)))
        && awaited.iter().all(|awaited| others.iter().any(|other| is_equivalent(*other, *awaited)))
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoMisusedPromises>();
}
