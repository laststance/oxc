//! The part of the core ESLint rules that their `typescript` extension rules build on.
//!
//! An extension rule runs the core rule and adds what TypeScript needs. Both the `eslint` and the
//! `typescript` version of such a rule call the function here.

use rustc_hash::FxHashSet;

use oxc_ast::{
    AstKind,
    ast::{
        AccessorPropertyType, BindingPattern, FormalParameters, FunctionType, MethodDefinitionKind,
        ObjectMethodKind, PropertyDefinitionType, TSAccessibility, TSType, VariableDeclarator,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_parser::{Kind, Token};
use oxc_semantic::{AstNode, NodeId};
use oxc_span::{GetSpan, Span};
use oxc_syntax::number::ToJsString;

use crate::context::LintContext;

use super::{
    ast_utils::{get_function_name_with_kind, is_default_this_binding},
    estree_nodes::{self, is_expression, is_function, is_module},
    scope_manager::{has_strict_mode, language_option},
};

/// Whether the code of a function or of the file runs in strict mode.
fn is_strict<'a>(kind: AstKind<'a>, ctx: &LintContext<'a>) -> bool {
    let scope = match kind {
        AstKind::Function(function) => function.scope_id(),
        AstKind::Program(program) => program.scope_id(),
        _ => return true,
    };
    has_strict_mode(ctx) && (is_module(ctx) || ctx.scoping().scope_flags(scope).is_strict_mode())
}

/// Whether ESLint's `no-invalid-this` accepts the `this` at a node.
///
/// `eslint/no-invalid-this` and `typescript/no-invalid-this` call it for every `this`.
///
/// @param `node` - A `ThisExpression`.
/// @param `cap_is_constructor` - Whether a function with a capital name counts as a constructor.
pub fn is_valid_this<'a>(
    node: &AstNode<'a>,
    ctx: &LintContext<'a>,
    cap_is_constructor: bool,
) -> bool {
    // ESTree calls the `this` of `<this.a />` a `JSXIdentifier`
    if matches!(
        ctx.nodes().parent_kind(node.id()),
        AstKind::JSXOpeningElement(_)
            | AstKind::JSXClosingElement(_)
            | AstKind::JSXMemberExpression(_)
    ) {
        return true;
    }
    // Find the code that `this` belongs to. Arrow functions take it from the code around them.
    let mut child = node.id();
    for around in ctx.nodes().ancestors(node.id()) {
        return match around.kind() {
            AstKind::StaticBlock(_) => true,
            // The value of a field runs like a method, the key like the code around the class
            AstKind::PropertyDefinition(property)
                if property.value.as_ref().is_some_and(|value| value.node_id() == child) =>
            {
                true
            }
            AstKind::AccessorProperty(property)
                if property.value.as_ref().is_some_and(|value| value.node_id() == child) =>
            {
                true
            }
            AstKind::Program(_) => {
                // The top of a CommonJS file is a function too, but the original only knows that
                // from `globalReturn` and not from `sourceType`
                let has_global_return =
                    language_option(ctx, "/parserOptions/ecmaFeatures/globalReturn")
                        .is_some_and(|value| value == true);
                !(is_module(ctx) || (has_global_return && is_strict(around.kind(), ctx)))
            }
            kind if is_function(kind) && !matches!(kind, AstKind::ArrowFunctionExpression(_)) => {
                !is_strict(kind, ctx) || !is_default_this_binding(around, ctx, cap_is_constructor)
            }
            _ => {
                child = around.id();
                continue;
            }
        };
    }
    true
}

/// Whether a node is the whole value of a class field, which `class-methods-use-this` runs as a
/// method if it is an arrow function.
fn is_field_value<'a>(node: &AstNode<'a>, ctx: &LintContext<'a>) -> bool {
    let value = match estree_nodes::parent(node.id(), ctx).kind() {
        AstKind::PropertyDefinition(property)
            if property.r#type == PropertyDefinitionType::PropertyDefinition =>
        {
            property.value.as_ref()
        }
        AstKind::AccessorProperty(property)
            if property.r#type == AccessorPropertyType::AccessorProperty =>
        {
            property.value.as_ref()
        }
        _ => None,
    };
    value.is_some_and(|value| is_expression(value, node.id()))
}

/// The function that a `this` or `super` belongs to, as `class-methods-use-this` counts it.
///
/// A class field and a static block take one too, and then no function gets it.
fn this_owner<'a>(node: &AstNode<'a>, ctx: &LintContext<'a>, fields: bool) -> Option<NodeId> {
    let mut child = node.span();
    for around in ctx.nodes().ancestors(node.id()) {
        match around.kind() {
            AstKind::Function(function) if function.body.is_some() => return Some(around.id()),
            AstKind::ArrowFunctionExpression(_) if fields && is_field_value(around, ctx) => {
                return Some(around.id());
            }
            AstKind::StaticBlock(_) => return None,
            // The key and the decorators belong to the code around the class
            AstKind::PropertyDefinition(property)
                if property.r#type == PropertyDefinitionType::PropertyDefinition
                    && !property.key.span().contains_inclusive(child)
                    && !property.decorators.iter().any(|it| it.span.contains_inclusive(child)) =>
            {
                return None;
            }
            AstKind::AccessorProperty(property)
                if property.r#type == AccessorPropertyType::AccessorProperty
                    && !property.key.span().contains_inclusive(child)
                    && !property.decorators.iter().any(|it| it.span.contains_inclusive(child)) =>
            {
                return None;
            }
            _ => {}
        }
        child = around.span();
    }
    None
}

/// Functions of class members that use neither `this` nor `super`, each with its member.
///
/// Both versions of `class-methods-use-this` call it from `run_once`, then apply their options.
///
/// @param `fields` - The `enforceForClassFields` option, which counts arrow functions of fields.
pub fn member_functions_without_this<'a, 'c>(
    ctx: &'c LintContext<'a>,
    fields: bool,
) -> Vec<(&'c AstNode<'a>, &'c AstNode<'a>)> {
    let mut functions = Vec::new();
    let mut used = FxHashSet::default();
    for node in ctx.nodes().iter() {
        match node.kind() {
            // ESTree calls the `this` of `<this.a />` a `JSXIdentifier`
            AstKind::ThisExpression(_) | AstKind::Super(_)
                if !matches!(
                    ctx.nodes().parent_kind(node.id()),
                    AstKind::JSXOpeningElement(_)
                        | AstKind::JSXClosingElement(_)
                        | AstKind::JSXMemberExpression(_)
                ) =>
            {
                used.extend(this_owner(node, ctx, fields));
            }
            AstKind::Function(function) if function.r#type == FunctionType::FunctionExpression => {
                let parent = estree_nodes::parent(node.id(), ctx);
                if matches!(
                    parent.kind(),
                    AstKind::MethodDefinition(_)
                        | AstKind::PropertyDefinition(_)
                        | AstKind::AccessorProperty(_)
                ) {
                    functions.push((node, parent));
                }
            }
            AstKind::ArrowFunctionExpression(_) if fields && is_field_value(node, ctx) => {
                functions.push((node, estree_nodes::parent(node.id(), ctx)));
            }
            _ => {}
        }
    }
    functions.retain(|(function, _)| !used.contains(&function.id()));
    functions
}

/// Parameters with a default value that a required parameter follows, from last to first.
///
/// Both versions of `default-param-last` call it for each function.
///
/// @param `typescript` - The extension rule, which counts `a?` like a default and looks into
///   parameter properties. The core rule takes a parameter property for a required parameter.
pub fn misplaced_default_params<'c>(
    params: &'c FormalParameters,
    typescript: bool,
) -> impl Iterator<Item = Span> + 'c {
    let mut has_required = false;
    // A rest parameter comes last and decides nothing
    params.items.iter().rev().filter_map(move |param| {
        let is_property = param.accessibility.is_some() || param.readonly || param.r#override;
        let is_optional = typescript && param.optional;
        let is_default = param.initializer.is_some() && (typescript || !is_property);
        if !is_default && !is_optional {
            has_required = true;
            return None;
        }
        has_required.then_some(param.span)
    })
}

/// Where a report about a function points, as ESLint's own `astUtils.getFunctionHeadLoc` decides.
///
/// Core rules call it. typescript-eslint has a copy that differs for some nodes, see
/// `function_head_loc` in `typescript_a`. The rule has to declare `tokens`.
///
/// @param `node` - A function, an arrow function or a function type.
pub fn eslint_function_head_loc<'a>(node: &AstNode<'a>, ctx: &LintContext<'a>) -> Span {
    let source_code = ctx.source_code();
    let is_paren = |token: &Token| token.kind() == Kind::LParen;
    let start_of = |span: Span| source_code.find_token_after(span.start, is_paren);
    // The `(` of the parameters, or the only parameter of an arrow function without one
    let opening_paren = || -> u32 {
        if let AstKind::ArrowFunctionExpression(arrow) = node.kind()
            && arrow.params.parameters_count() == 1
        {
            let param = arrow
                .params
                .items
                .first()
                .map(|param| param.span)
                .or_else(|| arrow.params.rest.as_ref().map(|rest| rest.span));
            if let Some(first) = param.and_then(|param| source_code.first_token(param)) {
                return match source_code.token_before(first.start()) {
                    Some(before) if is_paren(before) => before.start(),
                    _ => first.start(),
                };
            }
        }
        let (id_end, type_parameters_end) = match node.kind() {
            AstKind::Function(function) => (
                function.id.as_ref().map(|id| id.span.end),
                function.type_parameters.as_ref().map(|it| it.span.end),
            ),
            AstKind::ArrowFunctionExpression(arrow) => {
                (None, arrow.type_parameters.as_ref().map(|it| it.span.end))
            }
            AstKind::TSFunctionType(function) => {
                (None, function.type_parameters.as_ref().map(|it| it.span.end))
            }
            _ => (None, None),
        };
        let found = match type_parameters_end.or(id_end) {
            Some(after) => source_code.find_token_after(after, is_paren),
            None => start_of(node.span()),
        };
        found.map_or(node.span().start, Token::start)
    };

    let parent = estree_nodes::parent(node.id(), ctx);
    if matches!(
        parent.kind(),
        AstKind::ObjectProperty(_)
            | AstKind::ObjectMethodProperty(_)
            | AstKind::BindingProperty(_)
            | AstKind::AssignmentTargetPropertyProperty(_)
            | AstKind::MethodDefinition(_)
            | AstKind::PropertyDefinition(_)
            | AstKind::AccessorProperty(_)
            | AstKind::TSPropertySignature(_)
            | AstKind::TSMethodSignature(_)
    ) {
        return Span::new(parent.span().start, opening_paren());
    }
    let arrow_before = match node.kind() {
        AstKind::ArrowFunctionExpression(arrow) => Some(arrow.body.span().start),
        AstKind::TSFunctionType(function) => {
            Some(function.return_type.type_annotation.span().start)
        }
        _ => None,
    };
    match arrow_before {
        Some(offset) => {
            source_code.token_before_of(offset, Kind::Arrow).map_or(node.span(), Token::span)
        }
        None => Span::new(node.span().start, opening_paren()),
    }
}

/// The `countThis` option of `max-params`, which the extension rule reaches by dropping `this: void`.
#[expect(dead_code, reason = "only the core rule max-params has countThis \"never\"")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CountThis {
    Always,
    Never,
    ExceptVoid,
}

/// The core `max-params` check of one function or function type.
///
/// Both versions of the rule call it for every node of the kinds that the original listens to. The
/// rule has to declare `tokens`.
pub fn check_max_params<'a>(
    node: &AstNode<'a>,
    max: Option<f64>,
    count_this: CountThis,
    ctx: &LintContext<'a>,
) {
    let (params, this_param) = match node.kind() {
        AstKind::ArrowFunctionExpression(arrow) => (&arrow.params, None),
        AstKind::Function(function)
            if function.r#type != FunctionType::TSEmptyBodyFunctionExpression =>
        {
            (&function.params, function.this_param.as_deref())
        }
        AstKind::TSFunctionType(function) => (&function.params, function.this_param.as_deref()),
        _ => return,
    };
    let is_this_counted = this_param.is_some_and(|this| match count_this {
        CountThis::Always => true,
        CountThis::Never => false,
        CountThis::ExceptVoid => !this.type_annotation.as_ref().is_some_and(|annotation| {
            matches!(annotation.type_annotation.without_parenthesized(), TSType::TSVoidKeyword(_))
        }),
    });
    let count = params.parameters_count() + usize::from(is_this_counted);
    // A limit that JavaScript reads as `undefined` allows any number
    let Some(max) = max else { return };
    #[expect(clippy::cast_precision_loss, reason = "a function has few parameters")]
    if count as f64 <= max {
        return;
    }
    let name = get_function_name_with_kind(node, ctx);
    let mut chars = name.chars();
    let name =
        chars.next().map_or_else(String::new, |first| first.to_uppercase().chain(chars).collect());
    ctx.diagnostic(
        OxcDiagnostic::warn(format!(
            "{name} has too many parameters ({count}). Maximum allowed is {}.",
            max.to_js_string()
        ))
        .with_label(eslint_function_head_loc(node, ctx)),
    );
}

/// The kind of a function as the `allow` option of `no-empty-function` names it.
fn function_kind<'a>(node: &AstNode<'a>, ctx: &LintContext<'a>) -> &'static str {
    let AstKind::Function(function) = node.kind() else { return "arrowFunctions" };
    let kinds = match estree_nodes::parent(node.id(), ctx).kind() {
        AstKind::ObjectMethodProperty(method) => match method.kind {
            ObjectMethodKind::Get => return "getters",
            ObjectMethodKind::Set => return "setters",
            ObjectMethodKind::Method => ["methods", "generatorMethods", "asyncMethods"],
        },
        AstKind::MethodDefinition(method) => match method.kind {
            MethodDefinitionKind::Get => return "getters",
            MethodDefinitionKind::Set => return "setters",
            MethodDefinitionKind::Constructor => return "constructors",
            MethodDefinitionKind::Method => ["methods", "generatorMethods", "asyncMethods"],
        },
        _ => ["functions", "generatorFunctions", "asyncFunctions"],
    };
    if function.generator {
        kinds[1]
    } else if function.r#async {
        kinds[2]
    } else {
        kinds[0]
    }
}

/// The core `no-empty-function` check of one function.
///
/// Both versions of the rule call it for arrow functions, function declarations and function
/// expressions. The rule has to declare `tokens` and `suggestion`.
///
/// @param `allow` - The `allow` option as configured.
pub fn check_empty_function<'a>(node: &AstNode<'a>, allow: &[String], ctx: &LintContext<'a>) {
    let body = match node.kind() {
        AstKind::ArrowFunctionExpression(arrow) => arrow.body.as_function_body(),
        AstKind::Function(function)
            if matches!(
                function.r#type,
                FunctionType::FunctionDeclaration | FunctionType::FunctionExpression
            ) =>
        {
            function.body.as_deref()
        }
        _ => None,
    };
    let Some(body) = body else { return };
    if !body.statements.is_empty()
        || !body.directives.is_empty()
        || !ctx.source_code().comments_in(body.span).is_empty()
    {
        return;
    }
    let is_allowed = |name: &str| allow.iter().any(|allowed| allowed == name);
    let kind = function_kind(node, ctx);
    if is_allowed(kind) {
        return;
    }
    let parent = estree_nodes::parent(node.id(), ctx).kind();
    if kind == "constructors"
        && let AstKind::MethodDefinition(method) = parent
    {
        let has_parameter_properties = method
            .value
            .params
            .items
            .iter()
            .any(|param| param.accessibility.is_some() || param.readonly || param.r#override);
        if method.accessibility == Some(TSAccessibility::Private)
            && is_allowed("privateConstructors")
            || method.accessibility == Some(TSAccessibility::Protected)
                && is_allowed("protectedConstructors")
            || has_parameter_properties
        {
            return;
        }
    }
    // The original matches `/(?:g|s)etters|methods$/i`
    if (kind.ends_with("etters") || kind.ends_with("ethods"))
        && let AstKind::MethodDefinition(method) = parent
        && (!method.decorators.is_empty() && is_allowed("decoratedFunctions")
            || method.r#override && is_allowed("overrideMethods"))
    {
        return;
    }
    let name = get_function_name_with_kind(node, ctx);
    let diagnostic = OxcDiagnostic::warn(format!("Unexpected empty {name}.")).with_label(body.span);
    ctx.diagnostic_with_suggestion(diagnostic, |fixer| {
        fixer
            .replace(Span::new(body.span.start + 1, body.span.end - 1), " /* empty */ ")
            .with_message(format!("Add comment inside empty {name}."))
    });
}

/// The text between the parentheses of `Array(…)`, which `no-array-constructor` moves into `[…]`.
///
/// Both versions of the rule call it for their fixes. The rule has to declare `tokens`.
///
/// @param `call` - The call or the `new` expression.
/// @param `callee` - The end of its callee.
pub fn array_constructor_arguments<'a>(call: Span, callee: u32, ctx: &LintContext<'a>) -> &'a str {
    let source_code = ctx.source_code();
    let Some(last) = source_code.last_token(call) else { return "" };
    if last.kind() != Kind::RParen {
        return "";
    }
    match source_code.find_token_after(callee, |token| token.kind() == Kind::LParen) {
        Some(open) if open.start() < last.start() => {
            ctx.source_range(Span::new(open.end(), last.start()))
        }
        _ => "",
    }
}

/// Whether a declaration has to have, or must not have, initial values: the core
/// `init-declarations`.
///
/// Both versions of the rule call it for every `VariableDeclaration`.
///
/// @param `is_always` - The mode is `"always"`.
/// @param `ignore_for_loop_init` - The option of the same name.
/// @param `report_span` - Picks where the report about one declarator points.
pub fn check_init_declarations<'a>(
    node: &AstNode<'a>,
    is_always: bool,
    ignore_for_loop_init: bool,
    ctx: &LintContext<'a>,
    report_span: impl Fn(&VariableDeclarator<'a>) -> Span,
) {
    let AstKind::VariableDeclaration(declaration) = node.kind() else { return };
    let parent = ctx.nodes().parent_node(node.id()).kind();
    for declarator in &declaration.declarations {
        // A loop gives the variable its values, but only as its head
        let initialized = match parent {
            AstKind::ForStatement(statement) => {
                statement.init.as_ref().is_some_and(|init| init.span() == declaration.span)
            }
            AstKind::ForInStatement(statement) => statement.left.span() == declaration.span,
            AstKind::ForOfStatement(statement) => statement.left.span() == declaration.span,
            _ => declarator.init.is_some(),
        };
        let is_loop = matches!(
            parent,
            AstKind::ForStatement(_) | AstKind::ForInStatement(_) | AstKind::ForOfStatement(_)
        );
        let problem = if is_always && !initialized {
            "should be initialized on declaration."
        } else if is_always
            || declaration.kind.is_const()
            || declaration.kind.is_using()
            || !initialized
            || ignore_for_loop_init && is_loop
        {
            continue;
        } else {
            "should not be initialized on declaration."
        };
        if let BindingPattern::BindingIdentifier(id) = &declarator.id {
            ctx.diagnostic(
                OxcDiagnostic::warn(format!("Variable '{}' {problem}", id.name))
                    .with_label(report_span(declarator)),
            );
        }
    }
}
