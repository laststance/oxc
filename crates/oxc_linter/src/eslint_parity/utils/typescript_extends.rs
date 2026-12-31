//! The part of the core ESLint rules that their `typescript` extension rules build on.
//!
//! An extension rule runs the core rule and adds what TypeScript needs. Both the `eslint` and the
//! `typescript` version of such a rule call the function here.

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        ast_utils::{
            function_head_span, get_function_name_with_kind, get_static_property_name,
            is_default_this_binding, upper_case_function_name,
        },
        automatic_semicolons::needs_preceding_semicolon,
        estree_nodes::{self, is_expression, is_function, is_module, is_static_block_directive},
        scope_manager::{has_strict_mode, language_option},
    },
    fixer::{FixKind, RuleFixer},
};
use oxc_ast::{
    AstKind,
    ast::{
        AccessorPropertyType, Argument, BindingPattern, Class, ClassBody, ClassElement, Expression,
        ExpressionStatement, FormalParameters, FunctionType, MethodDefinition,
        MethodDefinitionKind, MethodDefinitionType, ObjectMethodKind, PropertyDefinitionType,
        Statement, TSAccessibility, TSThisParameter, TSType, VariableDeclarator,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_parser::Kind;
use oxc_semantic::{AstNode, NodeId};
use oxc_span::{GetSpan, Span};
use oxc_syntax::operator::UnaryOperator;
use rustc_hash::{FxHashMap, FxHashSet};
use schemars::JsonSchema;
use serde::Deserialize;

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
        // An abstract field has no value
        AstKind::PropertyDefinition(property) => property.value.as_ref(),
        AstKind::AccessorProperty(property) => property.value.as_ref(),
        _ => None,
    };
    value.is_some_and(|value| is_expression(value, node.id()))
}

/// The function that a `this` or `super` belongs to, as `class-methods-use-this` counts it.
///
/// A class field and a static block take one too, and then no function gets it.
fn this_owner<'a>(node: &AstNode<'a>, ctx: &LintContext<'a>) -> Option<NodeId> {
    let mut child = node.span();
    for around in ctx.nodes().ancestors(node.id()) {
        match around.kind() {
            AstKind::Function(function) if function.body.is_some() => return Some(around.id()),
            AstKind::ArrowFunctionExpression(_) if is_field_value(around, ctx) => {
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
/// Both versions of `class-methods-use-this` call it from `run_once`, then apply their options. Arrow
/// functions count if they are the value of a field.
pub fn member_functions_without_this<'a, 'c>(
    ctx: &'c LintContext<'a>,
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
                used.extend(this_owner(node, ctx));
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
            AstKind::ArrowFunctionExpression(_) if is_field_value(node, ctx) => {
                functions.push((node, estree_nodes::parent(node.id(), ctx)));
            }
            _ => {}
        }
    }
    functions.retain(|(function, _)| !used.contains(&function.id()));
    functions
}

/// The core `default-param-last`: reports each parameter that a caller may leave out in front of one
/// that has to be passed.
///
/// Both versions of the rule call it for every node.
pub fn check_default_param_last(node: &AstNode, ctx: &LintContext) {
    let parameters = match node.kind() {
        AstKind::Function(function) if is_function(node.kind()) => &function.params,
        AstKind::ArrowFunctionExpression(arrow) => &arrow.params,
        _ => return,
    };
    // A rest parameter is last, so nothing required can come after it
    let mut has_seen_required = false;
    for parameter in parameters.items.iter().rev() {
        if parameter.initializer.is_none() && !parameter.optional {
            has_seen_required = true;
        } else if has_seen_required {
            // Only a parameter property starts at its decorators in ESTree
            let is_property =
                parameter.accessibility.is_some() || parameter.readonly || parameter.r#override;
            let start = if is_property { parameter.span } else { parameter.pattern.span() }.start;
            ctx.diagnostic(
                OxcDiagnostic::warn("Default parameters should be last.")
                    .with_label(Span::new(start, parameter.span.end)),
            );
        }
    }
}

/// The `countThis` option of `max-params`, which the extension rule reaches by dropping `this: void`.
#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum CountThis {
    Never,
    #[default]
    ExceptVoid,
    Always,
}

/// The core `max-params` check of one function or function type.
///
/// Both versions of the rule call it for every node of the kinds that the original listens to. The
/// rule has to declare `tokens`.
pub fn check_max_params<'a>(
    node: &AstNode<'a>,
    max: Option<u64>,
    count_this: CountThis,
    ctx: &LintContext<'a>,
) {
    // TypeScript refuses `this` in an arrow function, where it is a parameter like the others
    let named_this = |params: &'a FormalParameters<'a>| {
        let first = params.items.first()?;
        let name = first.pattern.get_binding_identifier()?;
        (name.name == "this").then_some(first.type_annotation.as_deref())
    };
    let this_type = |this: &'a TSThisParameter<'a>| this.type_annotation.as_deref();
    let (params, this_param) = match node.kind() {
        AstKind::ArrowFunctionExpression(arrow) => (&arrow.params, named_this(&arrow.params)),
        AstKind::Function(function)
            if function.r#type != FunctionType::TSEmptyBodyFunctionExpression =>
        {
            (&function.params, function.this_param.as_deref().map(this_type))
        }
        AstKind::TSFunctionType(function) => {
            (&function.params, function.this_param.as_deref().map(this_type))
        }
        _ => return,
    };
    let is_this_left_out = this_param.is_some_and(|this_type| match count_this {
        CountThis::Always => false,
        CountThis::Never => true,
        CountThis::ExceptVoid => this_type.is_some_and(|annotation| {
            matches!(annotation.type_annotation.without_parenthesized(), TSType::TSVoidKeyword(_))
        }),
    });
    let is_in_arrow = matches!(node.kind(), AstKind::ArrowFunctionExpression(_));
    let count = params.parameters_count() + usize::from(this_param.is_some() && !is_in_arrow)
        - usize::from(is_this_left_out);
    let count = count as u64;
    // A limit that JavaScript reads as `undefined` allows any number
    let Some(max) = max.filter(|max| count > *max) else { return };
    let name = upper_case_function_name(node, ctx);
    ctx.diagnostic(
        OxcDiagnostic::warn(format!(
            "{name} has too many parameters ({count}). Maximum allowed is {max}."
        ))
        .with_label(function_head_span(node, ctx)),
    );
}

/// What the `allow` option of `no-empty-function` can name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum Allow {
    Functions,
    ArrowFunctions,
    GeneratorFunctions,
    Methods,
    GeneratorMethods,
    Getters,
    Setters,
    Constructors,
    AsyncFunctions,
    AsyncMethods,
    PrivateConstructors,
    ProtectedConstructors,
    DecoratedFunctions,
    OverrideMethods,
}

/// Whether the `allow` option of `no-empty-function` covers a function.
fn is_allowed_empty<'a>(
    node: &AstNode<'a>,
    allows: impl Fn(Allow) -> bool,
    ctx: &LintContext<'a>,
) -> bool {
    let AstKind::Function(function) = node.kind() else {
        return allows(Allow::ArrowFunctions);
    };
    let around = estree_nodes::parent(node.id(), ctx).kind();
    // A kind of method that comes with its parent's decorators and `override`
    let method = |decorated: bool, overrides: bool| {
        (decorated && allows(Allow::DecoratedFunctions))
            || (overrides && allows(Allow::OverrideMethods))
    };
    let is_method = match around {
        AstKind::ObjectMethodProperty(property) => match property.kind {
            ObjectMethodKind::Get => return allows(Allow::Getters),
            ObjectMethodKind::Set => return allows(Allow::Setters),
            ObjectMethodKind::Method => true,
        },
        AstKind::MethodDefinition(definition) => {
            let decorated = !definition.decorators.is_empty();
            match definition.kind {
                MethodDefinitionKind::Get => {
                    return allows(Allow::Getters) || method(decorated, definition.r#override);
                }
                MethodDefinitionKind::Set => {
                    return allows(Allow::Setters) || method(decorated, definition.r#override);
                }
                MethodDefinitionKind::Constructor => {
                    let accessibility = definition.accessibility;
                    return allows(Allow::Constructors)
                        || (accessibility == Some(TSAccessibility::Private)
                            && allows(Allow::PrivateConstructors))
                        || (accessibility == Some(TSAccessibility::Protected)
                            && allows(Allow::ProtectedConstructors))
                        // Parameter properties assign fields, so the body can be empty
                        || function.params.items.iter().any(|parameter| {
                            parameter.accessibility.is_some()
                                || parameter.readonly
                                || parameter.r#override
                        });
                }
                MethodDefinitionKind::Method => true,
            }
        }
        _ => false,
    };
    let kind = match (is_method, function.generator, function.r#async) {
        (false, false, false) => Allow::Functions,
        (false, true, _) => Allow::GeneratorFunctions,
        (false, false, true) => Allow::AsyncFunctions,
        (true, false, false) => Allow::Methods,
        (true, true, _) => Allow::GeneratorMethods,
        (true, false, true) => Allow::AsyncMethods,
    };
    allows(kind)
        || matches!(
            around,
            AstKind::MethodDefinition(definition)
                if method(!definition.decorators.is_empty(), definition.r#override)
        )
}

/// The core `no-empty-function` check of one function.
///
/// Both versions of the rule call it for every node. The rule has to declare `tokens` and `suggestion`.
///
/// @param `allows` - Whether the `allow` option has a kind of function.
pub fn check_empty_function<'a>(
    node: &AstNode<'a>,
    allows: impl Fn(Allow) -> bool,
    ctx: &LintContext<'a>,
) {
    let body = match node.kind() {
        AstKind::ArrowFunctionExpression(arrow) => arrow.body.as_function_body(),
        AstKind::Function(function) => function.body.as_deref(),
        _ => None,
    };
    let Some(body) = body else { return };
    if !body.statements.is_empty()
        || !body.directives.is_empty()
        || !ctx.source_code().comments_in(body.span).is_empty()
    {
        return;
    }
    if is_allowed_empty(node, allows, ctx) {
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

/// What stands between the parentheses of `Array(…)`, which `no-array-constructor` moves into `[…]`.
///
/// Both versions of the rule call it for their fixes. The rule has to declare `tokens`.
///
/// @param `call` - The call or the `new` expression.
/// @param `callee` - The end of its callee.
///
/// @returns `None` for `new Array` without parentheses.
pub fn array_constructor_arguments(call: Span, callee: u32, ctx: &LintContext) -> Option<Span> {
    let source_code = ctx.source_code();
    let last = source_code.last_token(call).filter(|token| token.kind() == Kind::RParen)?;
    let open = source_code.token_after_of(callee, Kind::LParen)?;
    // Without parentheses for arguments, the next `(` belongs to other code
    call.contains_inclusive(open.span()).then(|| Span::new(open.end(), last.start()))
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

/// `no-dupe-class-members`: reports a name that the class body already has.
///
/// @param `skip` - Members that the rule never looks at.
pub fn check_duplicate_members(
    body: &ClassBody,
    ctx: &LintContext,
    skip: impl Fn(&ClassElement) -> bool,
) {
    // Per name and `static`: whether a field or method, a getter, and a setter have it
    let mut names: FxHashMap<(String, bool), [bool; 3]> = FxHashMap::default();
    for element in &body.body {
        let (key, is_static, kind) = match element {
            ClassElement::MethodDefinition(method)
                if method.r#type == MethodDefinitionType::MethodDefinition
                    && method.value.body.is_some() =>
            {
                let kind = match method.kind {
                    MethodDefinitionKind::Constructor => continue,
                    MethodDefinitionKind::Method => 0,
                    MethodDefinitionKind::Get => 1,
                    MethodDefinitionKind::Set => 2,
                };
                (&method.key, method.r#static, kind)
            }
            ClassElement::PropertyDefinition(property)
                if property.r#type == PropertyDefinitionType::PropertyDefinition =>
            {
                (&property.key, property.r#static, 0)
            }
            _ => continue,
        };
        if skip(element) {
            continue;
        }
        let Some(name) = get_static_property_name(key) else { continue };
        let state = names.entry((name.clone(), is_static)).or_default();
        // A getter and a setter of one name belong together
        let is_duplicate = match kind {
            1 => state[0] || state[1],
            2 => state[0] || state[2],
            _ => state.contains(&true),
        };
        state[kind] = true;
        if is_duplicate {
            ctx.diagnostic(
                OxcDiagnostic::warn(format!("Duplicate name '{name}'.")).with_label(key.span()),
            );
        }
    }
}

/// `no-useless-constructor`: reports a constructor that does what the class does without it.
///
/// @param `class` - The class that holds the method.
pub fn check_useless_constructor<'a>(
    method: &MethodDefinition<'a>,
    class: &Class<'a>,
    ctx: &LintContext<'a>,
) {
    let has_super_class = class.heritage.is_some();
    if method.kind != MethodDefinitionKind::Constructor
        || method.r#type != MethodDefinitionType::MethodDefinition
        || match method.accessibility {
            Some(TSAccessibility::Protected | TSAccessibility::Private) => true,
            Some(TSAccessibility::Public) => has_super_class,
            None => false,
        }
    {
        return;
    }
    let params = &method.value.params;
    if params.items.iter().any(|param| !param.decorators.is_empty() || param.has_modifier())
        || params.rest.as_ref().is_some_and(|rest| !rest.decorators.is_empty())
    {
        return;
    }
    let Some(body) = &method.value.body else { return };
    let is_useless = if has_super_class {
        body.directives.is_empty() && is_redundant_super_call(method, &body.statements)
    } else {
        body.directives.is_empty() && body.statements.is_empty()
    };
    if !is_useless {
        return;
    }
    let source_code = ctx.source_code();
    let span = method.span;
    let paren = source_code.tokens_in(span).iter().find(|token| token.kind() == Kind::LParen);
    let Some(end) = paren.and_then(|paren| source_code.token_before(paren.start())) else { return };
    let needs_semicolon = source_code.token_after(span.end).is_some_and(|next| {
        matches!(next.kind(), Kind::LBrack | Kind::Star)
            || matches!(source_code.value(next), "in" | "instanceof")
    }) && needs_preceding_semicolon(span, ctx);
    let fixer = RuleFixer::new(FixKind::Suggestion, ctx);
    ctx.diagnostic_with_suggestions(
        OxcDiagnostic::warn("Useless constructor.").with_label(Span::new(span.start, end.end())),
        [fixer
            .replace(span, if needs_semicolon { ";" } else { "" })
            .with_message("Remove the constructor.")],
    );
}

/// ESTree parameters of the constructor, `this` first.
fn is_redundant_super_call(method: &MethodDefinition, body: &[Statement]) -> bool {
    let [Statement::ExpressionStatement(statement)] = body else { return false };
    let Expression::CallExpression(call) = statement.expression.without_parentheses() else {
        return false;
    };
    if !matches!(call.callee.without_parentheses(), Expression::Super(_)) {
        return false;
    }
    let params = &method.value.params;
    // Each parameter is a plain name, or `...` in front of anything
    let mut names: Vec<(Option<&str>, bool)> =
        method.value.this_param.iter().map(|_| (Some("this"), false)).collect();
    for param in &params.items {
        match &param.pattern {
            BindingPattern::BindingIdentifier(id) if param.initializer.is_none() => {
                names.push((Some(id.name.as_str()), false));
            }
            _ => return false,
        }
    }
    if let Some(rest) = &params.rest {
        let name = match &rest.rest.argument {
            BindingPattern::BindingIdentifier(id) => Some(id.name.as_str()),
            _ => None,
        };
        names.push((name, true));
    }
    let identifier = |expression: &Expression| match expression.without_parentheses() {
        Expression::Identifier(id) => Some(id.name.to_string()),
        _ => None,
    };
    // `super(...arguments)` passes everything on
    if let [Argument::SpreadElement(spread)] = call.arguments.as_slice()
        && identifier(&spread.argument).as_deref() == Some("arguments")
    {
        return true;
    }
    names.len() == call.arguments.len()
        && names.iter().zip(&call.arguments).all(|((name, is_rest), argument)| {
            let argument = match argument {
                Argument::SpreadElement(spread) if *is_rest => Some(&spread.argument),
                Argument::SpreadElement(_) => None,
                _ if *is_rest => None,
                argument => argument.as_expression(),
            };
            name.is_some() && argument.and_then(identifier).as_deref() == *name
        })
}

/// Options of the core `no-unused-expressions`.
#[derive(Debug, Default, Clone, Copy)]
pub struct UnusedExpressionOptions {
    pub allow_short_circuit: bool,
    pub allow_ternary: bool,
    pub allow_tagged_templates: bool,
    pub enforce_for_jsx: bool,
    pub ignore_directives: bool,
}

impl UnusedExpressionOptions {
    /// Whether the value of the expression has no use as a statement. The core rule's `Checker`.
    pub fn is_disallowed(self, expression: &Expression) -> bool {
        match expression.without_parentheses() {
            Expression::ArrayExpression(_)
            | Expression::ArrowFunctionExpression(_)
            | Expression::BinaryExpression(_)
            | Expression::PrivateInExpression(_)
            | Expression::ClassExpression(_)
            | Expression::FunctionExpression(_)
            | Expression::Identifier(_)
            | Expression::BooleanLiteral(_)
            | Expression::NullLiteral(_)
            | Expression::NumericLiteral(_)
            | Expression::BigIntLiteral(_)
            | Expression::RegExpLiteral(_)
            | Expression::StringLiteral(_)
            | Expression::ComputedMemberExpression(_)
            | Expression::StaticMemberExpression(_)
            | Expression::PrivateFieldExpression(_)
            | Expression::ImportMeta(_)
            | Expression::NewTarget(_)
            | Expression::ObjectExpression(_)
            | Expression::SequenceExpression(_)
            | Expression::TemplateLiteral(_)
            | Expression::ThisExpression(_) => true,
            Expression::ChainExpression(chain) => {
                chain.expression.as_member_expression().is_some()
                    || matches!(&chain.expression, oxc_ast::ast::ChainElement::TSNonNullExpression(it)
                        if self.is_disallowed(&it.expression))
            }
            Expression::ConditionalExpression(conditional) => {
                !self.allow_ternary
                    || self.is_disallowed(&conditional.consequent)
                    || self.is_disallowed(&conditional.alternate)
            }
            Expression::LogicalExpression(logical) => {
                !self.allow_short_circuit || self.is_disallowed(&logical.right)
            }
            Expression::JSXElement(_) | Expression::JSXFragment(_) => self.enforce_for_jsx,
            Expression::TaggedTemplateExpression(_) => !self.allow_tagged_templates,
            Expression::UnaryExpression(unary) => {
                !matches!(unary.operator, UnaryOperator::Void | UnaryOperator::Delete)
            }
            Expression::TSAsExpression(it) => self.is_disallowed(&it.expression),
            Expression::TSTypeAssertion(it) => self.is_disallowed(&it.expression),
            Expression::TSNonNullExpression(it) => self.is_disallowed(&it.expression),
            Expression::TSInstantiationExpression(it) => self.is_disallowed(&it.expression),
            _ => false,
        }
    }

    /// Reports the statement if `expression` is of no use there.
    ///
    /// @param `expression` - What stands for the statement's expression, which the TypeScript rule
    /// unwraps first.
    pub fn check(
        self,
        node: &AstNode,
        statement: &ExpressionStatement,
        expression: &Expression,
        ctx: &LintContext,
    ) {
        if !self.is_disallowed(expression)
            || (self.ignore_directives && is_in_directive_prologue(node, ctx))
            || is_static_block_directive(node.id(), ctx)
        {
            return;
        }
        report_unused_expression(statement.span, ctx);
    }
}

/// The report of both versions of `no-unused-expressions`.
pub fn report_unused_expression(statement: Span, ctx: &LintContext) {
    ctx.diagnostic(
        OxcDiagnostic::warn(
            "Expected an assignment or function call and instead saw an expression.",
        )
        .with_label(statement),
    );
}

/// Whether only string statements stand in front of this one in a file, a function body or a
/// namespace, and it is one itself.
fn is_in_directive_prologue(node: &AstNode, ctx: &LintContext) -> bool {
    let statements = match estree_nodes::parent(node.id(), ctx).kind() {
        AstKind::Program(program) => &program.body,
        AstKind::FunctionBody(body) => &body.statements,
        AstKind::TSModuleBlock(block) => &block.body,
        _ => return false,
    };
    statements
        .iter()
        .take_while(|statement| {
            matches!(statement, Statement::ExpressionStatement(it)
                if matches!(it.expression.without_parentheses(), Expression::StringLiteral(_)))
        })
        .any(|statement| statement.span() == node.span())
}
