use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use oxc_ast::{AstKind, ast::*};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};
use oxc_type_aware::{
    ast::{self, Kind as TsKind, Node, Symbol},
    checker::{Checker, ContextFlags, Signature, Type, TypeFlags},
    core::P,
};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        ts_api_utils::{
            call_signatures, get_property_of_type, intersection_constituents, is_type_flag_set,
            literal_text, union_constituents,
        },
        type_utils::{
            TypeText, heritage_clauses, is_builtin_symbol_like, is_symbol_from_default_library,
        },
        typescript::{
            assignment_target_node, estree_parent_node, is_same_expression, property_key_node,
            unparenthesized,
        },
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct UnboundMethod(Config);

#[derive(Debug, Default, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Config {
    /// Whether to report a function that uses `this` where the type lets callers drop the object.
    pub check_implementations: bool,
    /// Whether to skip `static` methods.
    pub ignore_static: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows taking a method off its object without calling it.
    ///
    /// ### Why is this bad?
    ///
    /// A method that is called without its object gets another `this`, most often `undefined`. The
    /// code then fails far from the place that made the mistake.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// class MyClass {
    ///   log(): void {
    ///     console.log(this);
    ///   }
    /// }
    ///
    /// const instance = new MyClass();
    /// const myLog = instance.log;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// class MyClass {
    ///   log = (): void => {
    ///     console.log(this);
    ///   };
    /// }
    ///
    /// const instance = new MyClass();
    /// const myLog = instance.log;
    /// ```
    UnboundMethod,
    typescript,
    correctness,
    types,
    config = Config,
    version = "1.100.0",
    short_description = "Enforce unbound methods are called with their expected scope.",
);

/// Functions that work without their object. The original asks the running Node.js for them.
const NATIVELY_BOUND_MEMBERS: [(&str, &[&str]); 14] = [
    ("Array", &["from", "fromAsync", "isArray", "of"]),
    (
        "Atomics",
        &[
            "add",
            "and",
            "compareExchange",
            "exchange",
            "isLockFree",
            "load",
            "notify",
            "or",
            "pause",
            "store",
            "sub",
            "wait",
            "waitAsync",
            "xor",
        ],
    ),
    ("Date", &["UTC", "now", "parse"]),
    (
        "Intl",
        &[
            "Collator",
            "DateTimeFormat",
            "DisplayNames",
            "DurationFormat",
            "ListFormat",
            "Locale",
            "NumberFormat",
            "PluralRules",
            "RelativeTimeFormat",
            "Segmenter",
            "getCanonicalLocales",
            "supportedValuesOf",
        ],
    ),
    ("JSON", &["isRawJSON", "parse", "rawJSON", "stringify"]),
    (
        "Math",
        &[
            "abs", "acos", "acosh", "asin", "asinh", "atan", "atan2", "atanh", "cbrt", "ceil",
            "clz32", "cos", "cosh", "exp", "expm1", "f16round", "floor", "fround", "hypot", "imul",
            "log", "log10", "log1p", "log2", "max", "min", "pow", "random", "round", "sign", "sin",
            "sinh", "sqrt", "tan", "tanh", "trunc",
        ],
    ),
    ("Number", &["isFinite", "isInteger", "isNaN", "isSafeInteger", "parseFloat", "parseInt"]),
    (
        "Object",
        &[
            "assign",
            "create",
            "defineProperties",
            "defineProperty",
            "entries",
            "freeze",
            "fromEntries",
            "getOwnPropertyDescriptor",
            "getOwnPropertyDescriptors",
            "getOwnPropertyNames",
            "getOwnPropertySymbols",
            "getPrototypeOf",
            "groupBy",
            "hasOwn",
            "is",
            "isExtensible",
            "isFrozen",
            "isSealed",
            "keys",
            "preventExtensions",
            "seal",
            "setPrototypeOf",
            "values",
        ],
    ),
    ("Proxy", &["revocable"]),
    (
        "Reflect",
        &[
            "apply",
            "construct",
            "defineProperty",
            "deleteProperty",
            "get",
            "getOwnPropertyDescriptor",
            "getPrototypeOf",
            "has",
            "isExtensible",
            "ownKeys",
            "preventExtensions",
            "set",
            "setPrototypeOf",
        ],
    ),
    ("RegExp", &["escape"]),
    ("String", &["fromCharCode", "fromCodePoint", "raw"]),
    ("Symbol", &["for", "keyFor"]),
    (
        "console",
        &[
            "Console",
            "assert",
            "clear",
            "context",
            "count",
            "countReset",
            "createTask",
            "debug",
            "dir",
            "dirxml",
            "error",
            "group",
            "groupCollapsed",
            "groupEnd",
            "info",
            "log",
            "profile",
            "profileEnd",
            "table",
            "time",
            "timeEnd",
            "timeLog",
            "timeStamp",
            "trace",
            "warn",
        ],
    ),
];

const SUPPORTED_GLOBAL_TYPES: [&str; 12] = [
    "NumberConstructor",
    "ObjectConstructor",
    "StringConstructor",
    "SymbolConstructor",
    "ArrayConstructor",
    "Array",
    "ProxyConstructor",
    "Console",
    "DateConstructor",
    "Atomics",
    "Math",
    "JSON",
];

const BASE_MESSAGE: &str = "A method that is not declared with `this: void` may cause unintentional scoping of `this` when separated from its object.\nConsider using an arrow function or explicitly `.bind()`ing the method to avoid calling the method with an unintended `this` value. ";

impl Rule for UnboundMethod {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::error::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn to_configuration(&self) -> Option<Result<serde_json::Value, serde_json::Error>> {
        Some(serde_json::to_value(&self.0))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            AstKind::StaticMemberExpression(it) => {
                let names = [it.property.name.to_string()];
                self.check_member(
                    node,
                    &it.object,
                    AstKind::IdentifierName(&it.property),
                    &names,
                    ctx,
                );
            }
            AstKind::ComputedMemberExpression(it) => {
                let key = AstKind::from_expression(unparenthesized(&it.expression));
                let ty = ctx.types().type_at(key);
                let names: Vec<String> =
                    union_constituents(&ty).iter().filter_map(|part| literal_text(*part)).collect();
                self.check_member(node, &it.object, key, &names, ctx);
            }
            AstKind::ObjectPattern(pattern) => self.check_pattern(node, pattern, ctx),
            AstKind::ObjectAssignmentTarget(target) => {
                self.check_assignment_target(node, target, ctx);
            }
            AstKind::ThisExpression(_) | AstKind::Super(_) if self.0.check_implementations => {
                // Every `this` finds its function, so a function with two of them must wait
                if let Some(function) = function_of_this(node, ctx)
                    && is_first_use_of_this(node, function, ctx)
                {
                    self.check_implementation(function, ctx);
                }
            }
            _ => {}
        }
    }
}

impl UnboundMethod {
    fn check_member<'a>(
        &self,
        node: &AstNode<'a>,
        object: &'a Expression<'a>,
        property: AstKind<'a>,
        names: &[String],
        ctx: &LintContext<'a>,
    ) {
        if names.is_empty()
            || is_safe_use(node, ctx)
            || is_natively_bound(AstKind::from_expression(unparenthesized(object)), property, ctx)
        {
            return;
        }
        let ty = ctx.types().type_of(object);
        for name in names {
            if self.check_parts(node.kind().span(), name, ty, ctx) {
                break;
            }
        }
    }

    fn check_pattern<'a>(
        &self,
        node: &AstNode<'a>,
        pattern: &'a ObjectPattern<'a>,
        ctx: &LintContext<'a>,
    ) {
        if is_inside_type_declaration(node.id(), ctx) {
            return;
        }
        let (init, has_default) = match ctx.nodes().parent_kind(node.id()) {
            AstKind::VariableDeclarator(it) => (it.init.as_ref(), false),
            AstKind::AssignmentPattern(it) => (Some(&it.right), true),
            AstKind::FormalParameter(it) => (it.initializer.as_deref(), true),
            _ => (None, false),
        };
        for property in &pattern.properties {
            self.check_property(node.kind(), &property.key, init, has_default, ctx);
        }
    }

    fn check_assignment_target<'a>(
        &self,
        node: &AstNode<'a>,
        target: &'a ObjectAssignmentTarget<'a>,
        ctx: &LintContext<'a>,
    ) {
        if is_inside_type_declaration(node.id(), ctx) {
            return;
        }
        let (init, has_default) = match ctx.nodes().parent_kind(node.id()) {
            AstKind::AssignmentExpression(it) => (Some(&it.right), false),
            AstKind::AssignmentTargetWithDefault(it) => (Some(&it.init), true),
            _ => (None, false),
        };
        for property in &target.properties {
            match property {
                AssignmentTargetProperty::AssignmentTargetPropertyIdentifier(it) => {
                    let key = AstKind::IdentifierReference(&it.binding);
                    let name = it.binding.name.as_str();
                    self.check_key(node.kind(), key, name, init, has_default, ctx);
                }
                AssignmentTargetProperty::AssignmentTargetPropertyProperty(it) => {
                    self.check_property(node.kind(), &it.name, init, has_default, ctx);
                }
            }
        }
    }

    fn check_property<'a>(
        &self,
        pattern: AstKind<'a>,
        key: &'a PropertyKey<'a>,
        init: Option<&'a Expression<'a>>,
        has_default: bool,
        ctx: &LintContext<'a>,
    ) {
        let node = property_key_node(key);
        // The original also takes the variable of a computed key for a name
        let name = match node {
            AstKind::IdentifierName(it) => it.name.as_str(),
            AstKind::IdentifierReference(it) => it.name.as_str(),
            _ => return,
        };
        self.check_key(pattern, node, name, init, has_default, ctx);
    }

    fn check_key<'a>(
        &self,
        pattern: AstKind<'a>,
        key: AstKind<'a>,
        name: &str,
        init: Option<&'a Expression<'a>>,
        has_default: bool,
        ctx: &LintContext<'a>,
    ) {
        let types = ctx.types();
        if let Some(init) = init {
            if !is_natively_bound(AstKind::from_expression(unparenthesized(init)), key, ctx) {
                let ty = types.type_of(init);
                let symbol = types.checker().get_property_of_type(ty, name);
                if self.check_method(key.span(), symbol, ctx) {
                    return;
                }
            } else if !has_default {
                // With a default, the annotated type can still hold a method
                return;
            }
        }
        self.check_parts(key.span(), name, types.type_at(pattern), ctx);
    }

    /// Reports the first part of a type where the property is a method.
    fn check_parts(&self, span: Span, name: &str, ty: P<Type>, ctx: &LintContext<'_>) -> bool {
        union_constituents(&ty).iter().any(|part| {
            intersection_constituents(part).iter().any(|part| {
                let symbol = ctx.types().checker().get_property_of_type(*part, name);
                self.check_method(span, symbol, ctx)
            })
        })
    }

    fn check_method(&self, span: Span, symbol: Option<P<Symbol>>, ctx: &LintContext<'_>) -> bool {
        let Some(method) =
            symbol.and_then(|symbol| symbol.value_declaration()).and_then(declared_method)
        else {
            return false;
        };
        let this = this_parameter(method);
        let is_void = this
            .and_then(|parameter| parameter.type_node())
            .is_some_and(|ty| ty.kind() == TsKind::VoidKeyword);
        if is_void || self.0.ignore_static && ast::has_static_modifier(method) {
            return false;
        }
        let message = if this.is_some() {
            BASE_MESSAGE.to_string()
        } else {
            format!(
                "{BASE_MESSAGE}\nIf a function does not access `this`, it can be annotated with `this: void`."
            )
        };
        ctx.diagnostic(OxcDiagnostic::warn(message).with_label(span));
        true
    }

    /// Looks whether the place that a function goes to lets callers drop the object.
    fn check_implementation<'a>(&self, function: &AstNode<'a>, ctx: &LintContext<'a>) {
        let types = ctx.types();
        let this = this_parameter(types.ts_node(function.kind()));
        if this.is_some_and(|this| allows_undefined(types.checker().get_type_at_location(this))) {
            return;
        }

        // The outermost expression that can have the function as its value
        let mut expression = function;
        let parent = loop {
            let parent = estree_parent_node(expression.id(), ctx);
            let passes_through = match parent.kind() {
                AstKind::LogicalExpression(_)
                | AstKind::TSAsExpression(_)
                | AstKind::TSNonNullExpression(_)
                | AstKind::TSSatisfiesExpression(_)
                | AstKind::TSTypeAssertion(_) => true,
                AstKind::ConditionalExpression(it) => {
                    !is_same_expression(&it.test, expression.id())
                }
                _ => false,
            };
            if !passes_through {
                break parent;
            }
            expression = parent;
        };
        match parent.kind() {
            AstKind::MethodDefinition(it) if it.kind == MethodDefinitionKind::Method => {
                self.check_class_member(parent, &it.key, it.r#static, ctx);
            }
            AstKind::PropertyDefinition(it) => {
                self.check_class_member(parent, &it.key, it.r#static, ctx);
            }
            AstKind::AccessorProperty(it) => {
                self.check_class_member(parent, &it.key, it.r#static, ctx);
            }
            AstKind::ObjectMethodProperty(it) if it.kind == ObjectMethodKind::Method => {
                check_object_property(parent, &it.key, ctx);
            }
            AstKind::ObjectProperty(it) if is_same_expression(&it.value, expression.id()) => {
                check_object_property(parent, &it.key, ctx);
            }
            AstKind::AssignmentExpression(it)
                if is_same_expression(&it.right, expression.id())
                    && matches!(
                        it.operator,
                        AssignmentOperator::Assign
                            | AssignmentOperator::LogicalAnd
                            | AssignmentOperator::LogicalOr
                            | AssignmentOperator::LogicalNullish
                    ) =>
            {
                self.check_assignment(assignment_target_node(&it.left), ctx);
            }
            _ => {}
        }
    }

    fn check_class_member<'a>(
        &self,
        member: &AstNode<'a>,
        key: &'a PropertyKey<'a>,
        is_static: bool,
        ctx: &LintContext<'a>,
    ) {
        if is_static && self.0.ignore_static || key.is_private_identifier() {
            return;
        }
        let types = ctx.types();
        let node = types.ts_node(member.kind());
        // TypeScript reads `static constructor() {}` as a constructor without a name
        let (Some(class), Some(name)) = (node.parent(), node.name()) else { return };
        let mut checker = types.checker();
        let checker = &mut *checker;
        let Some(symbol) = checker.get_symbol_at_location_exported(name) else { return };
        let mut found = None;
        find_heritage_member(
            checker,
            class,
            symbol.name(),
            is_static,
            &mut vec![],
            &mut |checker, ty, inherited| {
                let is_unbound = can_be_called_unbound(checker, inherited, node);
                if is_unbound {
                    found = Some(ty);
                }
                is_unbound
            },
        );
        if let Some(ty) = found {
            report_implementation(checker, property_key_node(key).span(), symbol, ty, ctx);
        }
    }

    fn check_assignment<'a>(&self, left: AstKind<'a>, ctx: &LintContext<'a>) {
        let key = match left {
            AstKind::StaticMemberExpression(it) => AstKind::IdentifierName(&it.property),
            AstKind::PrivateFieldExpression(it) => AstKind::PrivateIdentifier(&it.field),
            // The key can be a variable, and then its symbol is that of the variable
            AstKind::ComputedMemberExpression(it)
                if unparenthesized(&it.expression).is_literal() =>
            {
                AstKind::from_expression(unparenthesized(&it.expression))
            }
            _ => return,
        };
        let types = ctx.types();
        let Some(symbol) = types.symbol_at(key) else { return };
        // Plugins add functions to an interface this way, so only members of a class count
        let Some(declaration) = symbol.declarations().iter().copied().find(|declaration| {
            declaration.kind() == TsKind::PropertyDeclaration
                || declaration.parent().is_some_and(|parent| {
                    ast::is_parameter_property_declaration(*declaration, parent)
                })
        }) else {
            return;
        };
        let node = types.ts_node(left);
        let mut checker = types.checker();
        if self.0.ignore_static && ast::has_static_modifier(declaration)
            || !can_be_called_unbound(&mut checker, symbol, node)
        {
            return;
        }
        let owner = if declaration.kind() == TsKind::Parameter {
            declaration.parent().and_then(|parent| parent.parent())
        } else {
            declaration.parent()
        };
        let Some(class) = owner else { return };
        let ty = checker.get_type_at_location(class);
        report_implementation(&mut checker, left.span(), symbol, ty, ctx);
    }
}

/// The function that a `this` or `super` belongs to, unless it is an arrow function.
fn function_of_this<'c, 'a>(
    node: &'c AstNode<'a>,
    ctx: &'c LintContext<'a>,
) -> Option<&'c AstNode<'a>> {
    // These stand for a type or a name of a component
    if matches!(
        ctx.nodes().parent_kind(node.id()),
        AstKind::TSQualifiedName(_)
            | AstKind::TSTypeQuery(_)
            | AstKind::JSXMemberExpression(_)
            | AstKind::JSXOpeningElement(_)
            | AstKind::JSXClosingElement(_)
    ) {
        return None;
    }
    let mut current = node.id();
    for parent in ctx.nodes().ancestors(node.id()) {
        match parent.kind() {
            AstKind::Function(it) => return it.is_expression().then_some(parent),
            AstKind::StaticBlock(_) => return None,
            // The value of a field has its own `this`
            AstKind::PropertyDefinition(PropertyDefinition { value: Some(value), .. })
            | AstKind::AccessorProperty(AccessorProperty { value: Some(value), .. })
                if AstKind::from_expression(value).node_id() == current =>
            {
                return None;
            }
            _ => {}
        }
        current = parent.id();
    }
    None
}

/// Whether no earlier `this` belongs to the same function, so that it is checked once.
fn is_first_use_of_this(node: &AstNode<'_>, function: &AstNode<'_>, ctx: &LintContext<'_>) -> bool {
    let (first, last) = (function.id().index() + 1, node.id().index());
    !(first..last).any(|index| {
        let other = ctx.nodes().get_node(NodeId::new(index));
        matches!(other.kind(), AstKind::ThisExpression(_) | AstKind::Super(_))
            && function_of_this(other, ctx).is_some_and(|other| other.id() == function.id())
    })
}

fn is_inside_type_declaration(node: NodeId, ctx: &LintContext<'_>) -> bool {
    ctx.nodes().ancestor_kinds(node).any(|parent| match parent {
        AstKind::Class(it) => it.is_declaration() && it.declare,
        AstKind::MethodDefinition(it) => it.r#type.is_abstract(),
        AstKind::Function(it) => it.r#type == FunctionType::TSDeclareFunction,
        AstKind::TSFunctionType(_)
        | AstKind::TSInterfaceDeclaration(_)
        | AstKind::TSTypeAliasDeclaration(_) => true,
        AstKind::VariableDeclaration(it) => it.declare,
        _ => false,
    })
}

/// Whether the method is called or only looked at, so it does not leave its object.
fn is_safe_use(node: &AstNode<'_>, ctx: &LintContext<'_>) -> bool {
    let parent = estree_parent_node(node.id(), ctx);
    match parent.kind() {
        AstKind::IfStatement(_)
        | AstKind::ForStatement(_)
        | AstKind::StaticMemberExpression(_)
        | AstKind::ComputedMemberExpression(_)
        | AstKind::PrivateFieldExpression(_)
        | AstKind::SwitchStatement(_)
        | AstKind::UpdateExpression(_)
        | AstKind::WhileStatement(_) => true,
        AstKind::CallExpression(it) => is_same_expression(&it.callee, node.id()),
        AstKind::ConditionalExpression(it) => is_same_expression(&it.test, node.id()),
        AstKind::TaggedTemplateExpression(it) => is_same_expression(&it.tag, node.id()),
        AstKind::UnaryExpression(it) => matches!(
            it.operator,
            UnaryOperator::LogicalNot
                | UnaryOperator::Delete
                | UnaryOperator::Typeof
                | UnaryOperator::Void
        ),
        AstKind::BinaryExpression(it) => {
            it.operator.is_equality() || it.operator == BinaryOperator::Instanceof
        }
        AstKind::AssignmentExpression(it) => {
            let left = assignment_target_node(&it.left);
            it.operator == AssignmentOperator::Assign
                && (left.node_id() == node.id()
                    // `this.foo = super.foo`
                    || object_of(node.kind()).is_some_and(|it| matches!(it, Expression::Super(_)))
                        && object_of(left)
                            .is_some_and(|it| matches!(it, Expression::ThisExpression(_))))
        }
        AstKind::ChainExpression(_)
        | AstKind::TSNonNullExpression(_)
        | AstKind::TSAsExpression(_)
        | AstKind::TSTypeAssertion(_) => is_safe_use(parent, ctx),
        AstKind::LogicalExpression(it) => {
            // `a.b && c` only gives `a.b` if it is falsy
            it.operator == LogicalOperator::And && is_same_expression(&it.left, node.id())
                || is_safe_use(parent, ctx)
        }
        _ => false,
    }
}

fn object_of(member: AstKind<'_>) -> Option<&Expression<'_>> {
    Some(unparenthesized(match member {
        AstKind::StaticMemberExpression(it) => &it.object,
        AstKind::ComputedMemberExpression(it) => &it.object,
        AstKind::PrivateFieldExpression(it) => &it.object,
        _ => return None,
    }))
}

/// Whether a function of the standard library needs no `this`, although its type does not say so.
fn is_natively_bound<'a>(
    object: AstKind<'a>,
    property: AstKind<'a>,
    ctx: &LintContext<'a>,
) -> bool {
    let types = ctx.types();
    let name = match property {
        AstKind::IdentifierName(it) => Some(it.name.as_str()),
        AstKind::IdentifierReference(it) => Some(it.name.as_str()),
        _ => None,
    };
    // `@types/node` declares some of these too, so the file of the type does not decide it
    if let AstKind::IdentifierReference(object) = object
        && let Some(name) = name
        && let Some(symbol) = types.symbol_at(AstKind::IdentifierReference(object))
        && let Some(declaration) = symbol.value_declaration()
        && ast::get_source_file_of_node(declaration) != Some(types.file)
        && NATIVELY_BOUND_MEMBERS
            .iter()
            .any(|(global, members)| *global == object.name && members.contains(&name))
    {
        return true;
    }
    let ty = types.type_at(object);
    // The specification binds this method, and its declaration does not say so
    if name == Some("compare")
        && let Some(symbol) = ty.symbol()
        && symbol.name() == "Collator"
        && is_symbol_from_default_library(types.program, Some(symbol))
    {
        return true;
    }
    is_builtin_symbol_like(types.program, &mut types.checker(), ty, &SUPPORTED_GLOBAL_TYPES)
        && is_symbol_from_default_library(types.program, types.type_at(property).symbol())
}

/// The method of a member, which can also be a function that a property holds.
fn declared_method(declaration: P<Node>) -> Option<P<Node>> {
    match declaration.kind() {
        TsKind::PropertyAssignment | TsKind::PropertyDeclaration => {
            declaration.initializer().filter(|it| it.kind() == TsKind::FunctionExpression)
        }
        TsKind::MethodDeclaration | TsKind::MethodSignature => Some(declaration),
        _ => None,
    }
}

/// The parameter named `this` of a function.
fn this_parameter(declaration: P<Node>) -> Option<P<Node>> {
    if !ast::is_function_like(declaration) {
        return None;
    }
    let parameter = declaration.parameters().first().copied()?;
    let name = parameter.name()?;
    (name.kind() == TsKind::Identifier && name.text() == "this").then_some(parameter)
}

/// Whether a function whose `this` has this type can be called without an object.
fn allows_undefined(this: P<Type>) -> bool {
    let flags = TypeFlags::Undefined | TypeFlags::Unknown | TypeFlags::Void;
    union_constituents(&this).iter().any(|part| is_type_flag_set(*part, flags))
}

fn all_call_signatures(checker: &mut Checker, ty: P<Type>) -> Vec<P<Signature>> {
    union_constituents(&ty)
        .iter()
        .flat_map(|part| call_signatures(checker, *part).iter().copied())
        .collect()
}

fn is_method(declaration: P<Node>) -> bool {
    matches!(declaration.kind(), TsKind::MethodDeclaration | TsKind::MethodSignature)
}

fn is_non_method_property(declaration: P<Node>) -> bool {
    matches!(
        declaration.kind(),
        TsKind::Parameter
            | TsKind::PropertyAssignment
            | TsKind::PropertyDeclaration
            | TsKind::PropertySignature
            | TsKind::ShorthandPropertyAssignment
    ) && declared_method(declaration).is_none()
}

/// Whether a member holds a plain function, or a method whose `this` can be `undefined`.
fn can_be_called_unbound(checker: &mut Checker, symbol: P<Symbol>, location: P<Node>) -> bool {
    let declarations = symbol.declarations();
    if declarations
        .iter()
        .filter_map(|declaration| this_parameter(declared_method(*declaration)?))
        .any(|this| allows_undefined(checker.get_type_at_location(this)))
    {
        return true;
    }
    let Some(ty) = checker.get_type_of_symbol_at_location(symbol, Some(location)) else {
        return false;
    };
    // A mapped type can make a function out of a method, and keeps the declaration
    let is_method_type = |checker: &mut Checker| {
        all_call_signatures(checker, ty)
            .iter()
            .any(|signature| signature.declaration().is_some_and(is_method))
    };
    (declarations.is_empty()
        || declarations.iter().any(|declaration| is_non_method_property(*declaration))
        || declarations.iter().all(|declaration| is_method(*declaration))
            && !is_method_type(checker))
        && is_type_callable_unbound(checker, ty)
}

fn is_type_callable_unbound(checker: &mut Checker, ty: P<Type>) -> bool {
    let signatures = all_call_signatures(checker, ty);
    !signatures.is_empty()
        && signatures.iter().all(|signature| {
            signature
                .declaration()
                .and_then(this_parameter)
                .is_none_or(|this| allows_undefined(checker.get_type_at_location(this)))
        })
}

/// Gets the type and the member. `true` ends the search.
type VisitMember<'f> = dyn FnMut(&mut Checker, P<Type>, P<Symbol>) -> bool + 'f;

/// Goes through the members of this name in every type that a class extends or implements.
///
/// It stops once `visit` returns `true`.
fn find_heritage_member(
    checker: &mut Checker,
    declaration: P<Node>,
    name: &str,
    is_static: bool,
    visited: &mut Vec<P<Node>>,
    visit: &mut VisitMember<'_>,
) -> bool {
    for clause in heritage_clauses(declaration).iter().map(|clause| clause.as_heritage_clause()) {
        // Only the class after `extends` has static members
        if is_static && clause.token != TsKind::ExtendsKeyword {
            continue;
        }
        for node in clause.types.get().nodes() {
            let node = if is_static { node.expression().unwrap_or(*node) } else { *node };
            let ty = checker.get_type_at_location(node);
            if let Some(symbol) = get_property_of_type(checker, ty, name)
                && visit(checker, ty, symbol)
            {
                return true;
            }
            // The type of a class lacks what the class only implements
            let bases = intersection_constituents(&ty).iter().filter_map(|part| part.symbol());
            for base in bases.flat_map(|symbol| symbol.declarations().iter().copied()) {
                let has_heritage = ast::is_class_like(base)
                    || !is_static && base.kind() == TsKind::InterfaceDeclaration;
                if !has_heritage || visited.contains(&base) {
                    continue;
                }
                visited.push(base);
                if find_heritage_member(checker, base, name, is_static, visited, visit) {
                    return true;
                }
            }
        }
    }
    false
}

/// Whether `ThisType<T>` sets the `this` of an object, or of one around it.
fn has_this_type_marker(object: &AstNode<'_>, ctx: &LintContext<'_>) -> bool {
    let types = ctx.types();
    let node = types.ts_node(object.kind());
    let contextual = types.checker().get_contextual_type_exported(node, ContextFlags::None);
    if let Some(ty) = contextual
        && union_constituents(&ty).iter().any(|part| {
            is_builtin_symbol_like(types.program, &mut types.checker(), *part, &["ThisType"])
        })
    {
        return true;
    }
    let parent = estree_parent_node(object.id(), ctx);
    matches!(parent.kind(), AstKind::ObjectProperty(it) if is_same_expression(&it.value, object.id()))
        && has_this_type_marker(ctx.nodes().parent_node(parent.id()), ctx)
}

fn check_object_property<'a>(
    property: &AstNode<'a>,
    key: &'a PropertyKey<'a>,
    ctx: &LintContext<'a>,
) {
    let types = ctx.types();
    let object = ctx.nodes().parent_node(property.id());
    let node = types.ts_node(object.kind());
    let contextual = types.checker().get_contextual_type_exported(node, ContextFlags::None);
    let Some(contextual) = contextual else { return };
    if has_this_type_marker(object, ctx) {
        return;
    }
    let node = types.ts_node(property.kind());
    let mut checker = types.checker();
    let checker = &mut *checker;
    let Some(symbol) = node.name().and_then(|name| checker.get_symbol_at_location_exported(name))
    else {
        return;
    };
    // The object can match any part of a union, so all of them have to agree
    let mut first = None;
    for part in union_constituents(&contextual) {
        let is_unbound = if let Some(symbol) = get_property_of_type(checker, *part, symbol.name()) {
            can_be_called_unbound(checker, symbol, node)
        } else if symbol.name().starts_with(ast::INTERNAL_SYMBOL_NAME_PREFIX) {
            continue;
        } else if let Some(ty) = checker.get_string_index_type(*part) {
            is_type_callable_unbound(checker, ty)
        } else {
            continue;
        };
        if !is_unbound {
            return;
        }
        first = first.or(Some(*part));
    }
    if let Some(ty) = first {
        report_implementation(checker, property_key_node(key).span(), symbol, ty, ctx);
    }
}

fn report_implementation(
    checker: &mut Checker,
    span: Span,
    symbol: P<Symbol>,
    ty: P<Type>,
    ctx: &LintContext<'_>,
) {
    // A symbol as key has a name that only the checker knows
    let name = match symbol.name().strip_prefix(ast::INTERNAL_SYMBOL_NAME_PREFIX) {
        Some(rest) if rest.starts_with('@') => format!("[{}]", ctx.source_range(span)),
        Some(rest) => format!("__{rest}"),
        None => symbol.name().to_string(),
    };
    let ty = checker.type_text(ty);
    let message = format!(
        "This function uses `this`, but '{ty}' allows '{name}' to be called unbound. Consider using an arrow function or avoiding `this`."
    );
    ctx.diagnostic(OxcDiagnostic::warn(message).with_label(span));
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<UnboundMethod>();
}
