//! Port of the helpers in `eslint/lib/rules/utils/ast-utils.js` that parity rules need.
//!
//! `crate::ast_util` has functions with similar names. They follow an older ESLint, for example with
//! other words for a function in a message.

use std::borrow::Cow;

use cow_utils::CowUtils;

use oxc_ast::{AstKind, ast::*};
use oxc_parser::{Kind, Token};
use oxc_semantic::{AstNode, NodeId};
use oxc_span::{GetSpan, Span};
use oxc_syntax::{
    number::ToJsString,
    operator::{AssignmentOperator, BinaryOperator, LogicalOperator},
};

use crate::{
    context::LintContext,
    eslint_parity::{
        SourceCode,
        source_code::is_whitespace,
        utils::{
            estree_nodes::{is_argument, is_expression, is_function, parent},
            js_text::js_text,
            scope_manager::{Reference, ScopeManager, VariableIndex},
        },
    },
};

/// Whether the first character has a lowercase form.
pub fn starts_with_upper_case(name: &str) -> bool {
    name.chars().next().is_some_and(|first| !first.to_lowercase().eq([first]))
}

/// Whether the name marks the function as a constructor.
pub fn is_es5_constructor(function: &Function) -> bool {
    function.id.as_ref().is_some_and(|id| starts_with_upper_case(&id.name))
}

/// Describes a function for a message, for example `async method 'foo'`.
///
/// @param `node` - A function or an arrow function.
pub fn get_function_name_with_kind<'a>(node: &AstNode<'a>, ctx: &LintContext<'a>) -> String {
    let around = parent(node.id(), ctx).kind();
    let (is_async, is_generator, id) = match node.kind() {
        AstKind::Function(function) => (function.r#async, function.generator, function.id.as_ref()),
        AstKind::ArrowFunctionExpression(arrow) => (arrow.r#async, false, None),
        _ => (false, false, None),
    };
    // Static flag for class members, `None` for object members
    let (is_static, key, kind) = match around {
        AstKind::MethodDefinition(method) => {
            // The original stops here and drops the words before it
            if method.kind == MethodDefinitionKind::Constructor {
                return "constructor".to_string();
            }
            let kind = match method.kind {
                MethodDefinitionKind::Get => "getter",
                MethodDefinitionKind::Set => "setter",
                _ => "method",
            };
            (Some(method.r#static), Some(&method.key), kind)
        }
        AstKind::PropertyDefinition(property) => {
            (Some(property.r#static), Some(&property.key), "method")
        }
        AstKind::AccessorProperty(property) => {
            (Some(property.r#static), Some(&property.key), "method")
        }
        AstKind::ObjectMethodProperty(method) => {
            let kind = match method.kind {
                ObjectMethodKind::Get => "getter",
                ObjectMethodKind::Set => "setter",
                ObjectMethodKind::Method => "method",
            };
            (None, Some(&method.key), kind)
        }
        AstKind::ObjectProperty(property) => (None, Some(&property.key), "method"),
        AstKind::BindingProperty(property) => (None, Some(&property.key), "method"),
        AstKind::AssignmentTargetPropertyProperty(property) => {
            (None, Some(&property.name), "method")
        }
        _ if matches!(node.kind(), AstKind::ArrowFunctionExpression(_)) => {
            (None, None, "arrow function")
        }
        _ => (None, None, "function"),
    };
    let is_private = is_static.is_some() && key.is_some_and(PropertyKey::is_private_identifier);
    let name = match key {
        Some(PropertyKey::PrivateIdentifier(id)) => Some(format!("#{}", id.name)),
        Some(key) => get_static_property_name(key).map(|name| format!("'{name}'")),
        None => None,
    };
    let name = name.or_else(|| id.map(|id| format!("'{}'", id.name)));
    let flags = [
        (is_static == Some(true), "static"),
        (is_private, "private"),
        (is_async, "async"),
        (is_generator, "generator"),
    ];
    let mut words: Vec<&str> =
        flags.into_iter().filter_map(|(is_set, word)| is_set.then_some(word)).collect();
    words.push(kind);
    words.extend(name.as_deref());
    words.join(" ")
}

/// Name of a property that is known without running the code.
pub fn get_static_property_name(key: &PropertyKey) -> Option<String> {
    match key {
        PropertyKey::StaticIdentifier(id) => Some(id.name.to_string()),
        PropertyKey::PrivateIdentifier(_) => None,
        PropertyKey::StaticStringLiteral(literal) => Some(js_text(literal.value).into_owned()),
        PropertyKey::StaticNumericLiteral(literal) => Some(literal.value.to_js_string()),
        PropertyKey::StaticBigIntLiteral(literal) => Some(literal.value.to_string()),
        key => static_string_value(key.as_expression()?),
    }
}

/// Text that a literal turns into when it names a property, `astUtils.getStaticStringValue`.
pub fn static_string_value(expression: &Expression) -> Option<String> {
    match expression.without_parentheses() {
        Expression::StringLiteral(literal) => Some(js_text(literal.value).into_owned()),
        Expression::TemplateLiteral(literal) => {
            literal.single_quasi().map(|value| js_text(value).into_owned())
        }
        Expression::NumericLiteral(literal) => Some(literal.value.to_js_string()),
        Expression::BigIntLiteral(literal) => Some(literal.value.to_string()),
        Expression::BooleanLiteral(literal) => Some(literal.value.to_string()),
        Expression::NullLiteral(_) => Some("null".to_string()),
        Expression::RegExpLiteral(literal) => Some(literal.regex.to_string()),
        _ => None,
    }
}

/// Where a function starts for a reader: its name, or the `function` keyword.
pub fn first_token_span(node: &AstNode, ctx: &LintContext) -> Span {
    let span = node.span();
    let text = ctx.source_range(span);
    let length = text.find(|char: char| !char.is_ascii_alphanumeric()).unwrap_or(text.len());
    // A method value starts at its parenthesis
    #[expect(clippy::cast_possible_truncation, reason = "a keyword is short")]
    Span::sized(span.start, length.max(1) as u32)
}

/// Checks a member such as `Reflect.apply`, also as `Reflect["apply"]` and `Reflect?.apply`.
pub fn is_specific_member_access(
    expression: &Expression,
    object: impl Fn(&str) -> bool,
    property: impl Fn(&str) -> bool,
) -> bool {
    let expression = expression.without_parentheses();
    let member = match expression {
        Expression::ChainExpression(chain) => chain.expression.as_member_expression(),
        _ => expression.as_member_expression(),
    };
    let Some(member) = member else { return false };
    let name = match member {
        MemberExpression::ComputedMemberExpression(member) => {
            static_string_value(&member.expression)
        }
        MemberExpression::StaticMemberExpression(member) => Some(member.property.name.to_string()),
        MemberExpression::PrivateFieldExpression(_) => None,
    };
    name.is_some_and(|name| property(&name))
        && match member.object().without_parentheses() {
            Expression::Identifier(id) => object(&id.name),
            // An empty name stands for any object
            _ => object(""),
        }
}

fn skip_ts_assertions<'e, 'a>(expression: &'e Expression<'a>) -> &'e Expression<'a> {
    expression.get_inner_expression()
}

fn is_ts_assertion(kind: AstKind) -> bool {
    matches!(
        kind,
        AstKind::TSAsExpression(_)
            | AstKind::TSSatisfiesExpression(_)
            | AstKind::TSTypeAssertion(_)
            | AstKind::TSNonNullExpression(_)
            | AstKind::TSInstantiationExpression(_)
    )
}

/// Outermost TypeScript assertion around a node, or the node itself.
fn skip_ts_wrappers_up<'c, 'a>(node: &'c AstNode<'a>, ctx: &'c LintContext<'a>) -> &'c AstNode<'a> {
    let mut node = node;
    loop {
        let around = parent(node.id(), ctx);
        if !is_ts_assertion(around.kind()) {
            return node;
        }
        node = around;
    }
}

fn is_null_or_undefined(argument: &Argument) -> bool {
    let Some(expression) = argument.as_expression() else { return false };
    match skip_ts_assertions(expression) {
        Expression::NullLiteral(_) => true,
        Expression::Identifier(id) => id.name == "undefined",
        Expression::UnaryExpression(unary) => unary.operator == UnaryOperator::Void,
        _ => false,
    }
}

/// The call whose callee is this node.
fn call_of<'c, 'a>(
    node: &'c AstNode<'a>,
    ctx: &'c LintContext<'a>,
) -> Option<(&'c AstNode<'a>, &'a CallExpression<'a>)> {
    let around = parent(node.id(), ctx);
    match around.kind() {
        AstKind::CallExpression(call) if is_expression(&call.callee, node.id()) => {
            Some((around, call))
        }
        _ => None,
    }
}

/// Whether `this` in a function is the global object, or `undefined` in strict mode.
///
/// It is not when the function is a method or a constructor, or when a caller binds `this`.
///
/// @param `node` - A function with its own `this`, so never an arrow function.
pub fn is_default_this_binding<'a>(
    node: &AstNode<'a>,
    ctx: &LintContext<'a>,
    cap_is_constructor: bool,
) -> bool {
    let AstKind::Function(function) = node.kind() else { return false };
    // TypeScript refuses a later parameter with this name, and its parser reads it
    let is_this = |param: &FormalParameter| {
        param.pattern.get_binding_identifier().is_some_and(|name| name.name == "this")
    };
    if function.this_param.is_some()
        || function.params.items.iter().any(is_this)
        || (cap_is_constructor && is_es5_constructor(function))
        || has_jsdoc_this_tag(node, ctx)
    {
        return false;
    }
    let is_anonymous = function.id.is_none();
    let is_constructor_name =
        |name: &str| cap_is_constructor && is_anonymous && starts_with_upper_case(name);

    let mut current = node;
    loop {
        let around = parent(current.id(), ctx);
        let is_current = |expression: &Expression| is_expression(expression, current.id());
        match around.kind() {
            AstKind::LogicalExpression(_)
            | AstKind::ConditionalExpression(_)
            | AstKind::ChainExpression(_) => current = around,
            kind if is_ts_assertion(kind) => current = around,

            // e.g. `var foo = (function() { return function() {} })()`
            AstKind::ReturnStatement(_) => {
                let upper =
                    ctx.nodes().ancestors(around.id()).find(|node| is_function(node.kind()));
                let Some((call, _)) =
                    upper.and_then(|upper| call_of(skip_ts_wrappers_up(upper, ctx), ctx))
                else {
                    return true;
                };
                current = call;
            }
            // e.g. `var foo = (() => function() {})()`
            AstKind::ArrowFunctionExpression(_) => {
                // The other place for an expression is a parameter, which has a node of its own
                match call_of(skip_ts_wrappers_up(around, ctx), ctx) {
                    Some((call, _)) => current = call,
                    None => return true,
                }
            }

            AstKind::ObjectProperty(property) => return !is_current(&property.value),
            AstKind::PropertyDefinition(property) => {
                return !property.value.as_ref().is_some_and(is_current);
            }
            AstKind::AccessorProperty(property) => {
                return !property.value.as_ref().is_some_and(is_current);
            }
            AstKind::ObjectMethodProperty(method) => {
                return method.value.node_id() != current.id();
            }
            AstKind::MethodDefinition(method) => return method.value.node_id() != current.id(),

            // e.g. `obj.foo = function() {}`
            AstKind::AssignmentExpression(assignment) => {
                return is_default_in_target(&assignment.left, is_constructor_name);
            }
            AstKind::AssignmentTargetWithDefault(target) => {
                return is_default_in_target(&target.binding, is_constructor_name);
            }
            AstKind::AssignmentTargetPropertyIdentifier(property) => {
                return !is_constructor_name(&property.binding.name);
            }
            AstKind::AssignmentPattern(pattern) => {
                return !matches!(
                    &pattern.left,
                    BindingPattern::BindingIdentifier(id) if is_constructor_name(&id.name)
                );
            }
            AstKind::FormalParameter(parameter) => {
                return !matches!(
                    &parameter.pattern,
                    BindingPattern::BindingIdentifier(id) if is_constructor_name(&id.name)
                );
            }
            AstKind::VariableDeclarator(declarator) => {
                return !matches!(
                    &declarator.id,
                    BindingPattern::BindingIdentifier(id) if is_constructor_name(&id.name)
                );
            }

            // e.g. `(function() {}).call(obj)`
            AstKind::StaticMemberExpression(_) | AstKind::ComputedMemberExpression(_) => {
                return is_default_in_member(current, around, ctx);
            }
            AstKind::CallExpression(call) => return is_default_in_call(current, call, ctx),
            _ => return true,
        }
    }
}

fn is_default_in_target(
    target: &AssignmentTarget,
    is_constructor_name: impl Fn(&str) -> bool,
) -> bool {
    let expression = match target {
        AssignmentTarget::AssignmentTargetIdentifier(id) => return !is_constructor_name(&id.name),
        AssignmentTarget::TSAsExpression(target) => &target.expression,
        AssignmentTarget::TSSatisfiesExpression(target) => &target.expression,
        AssignmentTarget::TSNonNullExpression(target) => &target.expression,
        AssignmentTarget::TSTypeAssertion(target) => &target.expression,
        target => return !target.is_member_expression(),
    };
    match skip_ts_assertions(expression) {
        Expression::Identifier(id) => !is_constructor_name(&id.name),
        expression => !expression.is_member_expression(),
    }
}

fn is_default_in_member<'a>(
    current: &AstNode<'a>,
    member: &AstNode<'a>,
    ctx: &LintContext<'a>,
) -> bool {
    let (object, name) = match member.kind() {
        AstKind::StaticMemberExpression(member) => {
            (&member.object, Some(member.property.name.to_string()))
        }
        AstKind::ComputedMemberExpression(member) => {
            (&member.object, static_string_value(&member.expression))
        }
        _ => return true,
    };
    if !is_expression(object, current.id())
        || !name.is_some_and(|name| matches!(name.as_str(), "bind" | "call" | "apply"))
    {
        return true;
    }
    let around = parent(member.id(), ctx);
    let member = if matches!(around.kind(), AstKind::ChainExpression(_)) { around } else { member };
    let call = call_of(skip_ts_wrappers_up(member, ctx), ctx);
    !call.is_some_and(|(_, call)| {
        call.arguments.first().is_some_and(|this| !is_null_or_undefined(this))
    })
}

fn is_default_in_call<'a>(
    current: &AstNode<'a>,
    call: &CallExpression<'a>,
    ctx: &LintContext<'a>,
) -> bool {
    let callee = skip_ts_assertions(&call.callee);
    let is_callback = |index: usize| {
        call.arguments.get(index).is_some_and(|argument| is_argument(argument, current.id()))
    };
    // Whether the call gives the callback at `index` another `this` in the argument after it
    let is_unbound = |count: usize, index: usize, this: usize| {
        call.arguments.len() != count
            || !is_callback(index)
            || is_null_or_undefined(&call.arguments[this])
    };
    if is_specific_member_access(callee, |object| object == "Reflect", |name| name == "apply") {
        return is_unbound(3, 0, 1);
    }
    if is_specific_member_access(callee, |object| object.ends_with("Array"), |name| name == "from")
        || is_specific_member_access(callee, |object| object == "Array", |name| name == "fromAsync")
    {
        return is_unbound(3, 1, 2);
    }
    let has_this_argument = |name: &str| {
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
                | "some"
        )
    };
    if is_specific_member_access(callee, |_| true, has_this_argument) {
        return is_unbound(2, 0, 1);
    }
    // The object that holds the value is `this` in a reviver or replacer
    if is_specific_member_access(
        callee,
        |object| object == "JSON",
        |name| matches!(name, "parse" | "stringify"),
    ) && callee
        .get_inner_expression()
        .as_member_expression()
        .or_else(|| match callee {
            Expression::ChainExpression(chain) => chain.expression.as_member_expression(),
            _ => None,
        })
        .is_some_and(|member| match member.object().without_parentheses() {
            Expression::Identifier(id) => is_global_reference(id, ctx),
            _ => false,
        })
    {
        return !is_callback(1);
    }
    true
}

/// Whether a comment says what `this` is, for example `/** @this Foo */`.
fn has_jsdoc_this_tag<'a>(node: &AstNode<'a>, ctx: &LintContext<'a>) -> bool {
    let has_tag = |comment: &Comment| {
        ctx.source_range(comment.content_span()).split(['\n', '\r', '\u{2028}', '\u{2029}']).any(
            |line| {
                line.trim_start_matches(|char: char| char.is_whitespace() || char == '*')
                    .starts_with("@this")
            },
        )
    };
    jsdoc_comment(node, ctx).is_some_and(has_tag)
        // A callback has no JSDoc comment of its own, so any comment before it counts
        || comments_before(node.span().start, ctx).any(has_tag)
}

/// Comments right before a position, with only whitespace in between. The closest one is first.
pub fn comments_before<'c>(
    mut position: u32,
    ctx: &'c LintContext<'_>,
) -> impl Iterator<Item = &'c Comment> {
    let comments = ctx.comments();
    let end = comments.partition_point(|comment| comment.span.end <= position);
    comments[..end].iter().rev().take_while(move |comment| {
        let gap = ctx.source_range(Span::new(comment.span.end, position));
        position = comment.span.start;
        gap.chars().all(is_whitespace)
    })
}

fn jsdoc_comment<'c, 'a>(node: &AstNode<'a>, ctx: &'c LintContext<'a>) -> Option<&'c Comment> {
    let AstKind::Function(function) = node.kind() else { return None };
    let around = estree_parent(node, ctx);
    if function.is_declaration() {
        let is_export = matches!(
            around.kind(),
            AstKind::ExportDefaultDeclaration(_) | AstKind::ExportDeclaration(_)
        );
        return find_jsdoc_comment(if is_export { around } else { node }, ctx);
    }
    if !matches!(around.kind(), AstKind::CallExpression(_) | AstKind::NewExpression(_)) {
        // The comment can be further out, for example before the whole statement
        let mut target = around;
        while comments_before(target.span().start, ctx).next().is_none()
            && !matches!(
                target.kind(),
                AstKind::Function(_)
                    | AstKind::ArrowFunctionExpression(_)
                    | AstKind::TSFunctionType(_)
                    | AstKind::MethodDefinition(_)
                    | AstKind::ObjectProperty(_)
                    | AstKind::ObjectMethodProperty(_)
                    | AstKind::BindingProperty(_)
                    | AstKind::AssignmentTargetPropertyProperty(_)
                    | AstKind::AssignmentTargetPropertyIdentifier(_)
                    | AstKind::Program(_)
            )
        {
            target = estree_parent(target, ctx);
        }
        if !matches!(target.kind(), AstKind::Function(function) if function.is_declaration()) {
            return find_jsdoc_comment(target, ctx);
        }
    }
    find_jsdoc_comment(node, ctx)
}

/// Parent without the nodes that only Oxc has around parameters.
fn estree_parent<'c, 'a>(node: &AstNode<'a>, ctx: &'c LintContext<'a>) -> &'c AstNode<'a> {
    let mut around = parent(node.id(), ctx);
    while matches!(around.kind(), AstKind::FormalParameters(_)) {
        around = parent(around.id(), ctx);
    }
    around
}

fn find_jsdoc_comment<'c>(node: &AstNode, ctx: &'c LintContext) -> Option<&'c Comment> {
    let start = node.span().start;
    comments_before(start, ctx).next().filter(|comment| {
        let gap = ctx.source_range(Span::new(comment.span.end, start));
        let line_breaks = gap.cow_replace("\r\n", "\n");
        comment.is_block()
            && ctx.source_range(comment.content_span()).starts_with('*')
            && line_breaks.matches(['\n', '\r', '\u{2028}', '\u{2029}']).count() <= 1
    })
}

/// `upperCaseFirst` of ESLint's string utilities.
pub fn upper_case_first(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().into_iter().flat_map(char::to_uppercase).chain(chars).collect()
}

/// Name of a function at the start of a message, for example `Async method 'foo'`.
pub fn upper_case_function_name<'a>(node: &AstNode<'a>, ctx: &LintContext<'a>) -> String {
    upper_case_first(&get_function_name_with_kind(node, ctx))
}

/// Where a rule points at a function, `astUtils.getFunctionHeadLoc`.
///
/// It is the `=>` of an arrow function, and else the text from the start of the function or of its
/// property up to the `(` of the parameters.
///
/// @param `node` - A function, an arrow function, a `TSFunctionType` or a `TSMethodSignature`.
pub fn function_head_span<'a>(node: &AstNode<'a>, ctx: &LintContext<'a>) -> Span {
    let source_code = ctx.source_code();
    let span = node.span();
    let around = parent(node.id(), ctx);
    let property_start = matches!(
        around.kind(),
        AstKind::MethodDefinition(_)
            | AstKind::PropertyDefinition(_)
            | AstKind::AccessorProperty(_)
            | AstKind::ObjectProperty(_)
            | AstKind::ObjectMethodProperty(_)
            | AstKind::BindingProperty(_)
            | AstKind::AssignmentTargetPropertyProperty(_)
    )
    .then(|| around.span().start);

    let arrow_before =
        |offset: u32| source_code.token_before_of(offset, Kind::Arrow).map_or(span, Token::span);
    let paren_after = |offset: u32| {
        source_code.token_after_of(offset, Kind::LParen).map_or(span.end, Token::start)
    };
    let paren = match node.kind() {
        AstKind::ArrowFunctionExpression(arrow) if arrow.params.parameters_count() == 1 => {
            // The only parameter needs no parentheses
            let first = arrow.params.items.first().map(GetSpan::span);
            let first = first.or_else(|| arrow.params.rest.as_ref().map(|rest| rest.span));
            let start = first.map_or(arrow.params.span.start, |first| first.start);
            source_code
                .token_before(start)
                .filter(|token| token.kind() == Kind::LParen)
                .map_or(start, Token::start)
        }
        AstKind::ArrowFunctionExpression(arrow) => {
            paren_after(arrow.type_parameters.as_ref().map_or(span.start, |types| types.span.end))
        }
        AstKind::Function(function) => paren_after(
            function
                .type_parameters
                .as_ref()
                .map(|types| types.span.end)
                .or_else(|| function.id.as_ref().map(|id| id.span.end))
                .unwrap_or(span.start),
        ),
        // The first `(`, which a computed key can hold
        AstKind::TSMethodSignature(signature) => paren_after(
            signature.type_parameters.as_ref().map_or(span.start, |types| types.span.end),
        ),
        _ => span.start,
    };
    match (property_start, node.kind()) {
        (Some(start), _) => Span::new(start.min(paren), paren),
        (None, AstKind::ArrowFunctionExpression(arrow)) => arrow_before(arrow.body.span().start),
        (None, AstKind::TSFunctionType(function)) => {
            arrow_before(function.return_type.type_annotation.span().start)
        }
        (None, _) => Span::new(span.start, paren),
    }
}

/// Whether an identifier reads a global that the code does not declare and the config knows,
/// `sourceCode.isGlobalReference(node)`.
///
/// @param `node` - The `IdentifierReference`. Rules that look at every identifier may pass others.
pub fn is_global_name(name: &str, node: NodeId, ctx: &LintContext) -> bool {
    let scopes = ctx.scope_manager();
    scopes.variable_in(ScopeManager::GLOBAL, name).is_some_and(|variable| {
        let variable = &scopes.variables[variable];
        variable.defs.is_empty()
            && variable
                .references
                .iter()
                .any(|reference| scopes.references[*reference].identifier.node == node)
    })
}

/// [`is_global_name`] for an identifier that a rule has at hand.
pub fn is_global_reference(identifier: &IdentifierReference, ctx: &LintContext) -> bool {
    is_global_name(&identifier.name, identifier.node_id(), ctx)
}

/// The member expression that a node is, also inside of parentheses or an optional chain.
///
/// Rules call it where the original calls `astUtils.skipChainExpression` before it looks for a
/// `MemberExpression`.
pub fn skip_chain_to_member<'e, 'a>(
    expression: &'e Expression<'a>,
) -> Option<&'e MemberExpression<'a>> {
    match expression.without_parentheses() {
        Expression::ChainExpression(chain) => chain.expression.as_member_expression(),
        expression => expression.as_member_expression(),
    }
}

/// Name of the property that a member expression reads, `astUtils.getStaticPropertyName`.
///
/// `None` if only running the code can tell, and for `a.#b`.
pub fn static_member_name(member: &MemberExpression) -> Option<String> {
    match member {
        MemberExpression::ComputedMemberExpression(member) => {
            static_string_value(&member.expression)
        }
        MemberExpression::StaticMemberExpression(member) => Some(member.property.name.to_string()),
        MemberExpression::PrivateFieldExpression(_) => None,
    }
}

/// [`static_member_name`] for a node.
///
/// Rules with a `MemberExpression` listener call it for every node, so a written name is not copied.
///
/// @param `node` - A member expression. A qualified name counts too, which the caller has to
/// limit to the ones that ESTree reads as members.
///
/// @returns `None` if only running the code can tell, for `a.#b`, and for other nodes.
pub fn member_node_name<'a>(node: &AstNode<'a>) -> Option<Cow<'a, str>> {
    match node.kind() {
        AstKind::StaticMemberExpression(member) => {
            Some(Cow::Borrowed(member.property.name.as_str()))
        }
        AstKind::ComputedMemberExpression(member) => {
            static_string_value(&member.expression).map(Cow::Owned)
        }
        AstKind::TSQualifiedName(name) => Some(Cow::Borrowed(name.right.name.as_str())),
        _ => None,
    }
}

/// Whether the call passes `node` as argument `index` of a method of a built-in object.
fn is_argument_of<'a>(
    node: NodeId,
    call: &CallExpression<'a>,
    object: &str,
    method: &str,
    index: usize,
    ctx: &LintContext<'a>,
) -> bool {
    if !call.arguments.get(index).is_some_and(|argument| is_argument(argument, node)) {
        return false;
    }
    let Some(member) = skip_chain_to_member(&call.callee) else { return false };
    let Expression::Identifier(id) = member.object().without_parentheses() else { return false };
    id.name == object
        && static_member_name(member).is_some_and(|name| name == method)
        && is_global_reference(id, ctx)
}

/// Whether the object describes a property, `astUtils.isPropertyDescriptor`.
///
/// `accessor-pairs` and `getter-return` call it for objects with `get` or `set` keys.
pub fn is_property_descriptor<'a>(node: &AstNode<'a>, ctx: &LintContext<'a>) -> bool {
    let around = parent(node.id(), ctx);
    match around.kind() {
        AstKind::CallExpression(call) => {
            is_argument_of(node.id(), call, "Object", "defineProperty", 2, ctx)
                || is_argument_of(node.id(), call, "Reflect", "defineProperty", 2, ctx)
        }
        // One descriptor of `Object.create` or `Object.defineProperties`
        AstKind::ObjectProperty(property) if is_expression(&property.value, node.id()) => {
            let object = parent(around.id(), ctx);
            let AstKind::CallExpression(call) = parent(object.id(), ctx).kind() else {
                return false;
            };
            is_argument_of(object.id(), call, "Object", "create", 1, ctx)
                || is_argument_of(object.id(), call, "Object", "defineProperties", 1, ctx)
        }
        _ => false,
    }
}

/// `astUtils.getModifyingReferences`: the writes that change a variable after its declaration.
///
/// The `no-*-assign` rules report each of them.
pub fn modifying_references<'m, 'a>(
    scopes: &'m ScopeManager<'a>,
    variable: VariableIndex,
) -> impl Iterator<Item = &'m Reference<'a>> {
    // `[a = 1] = []` writes twice to one identifier
    let mut previous = None;
    scopes.variables[variable].references.iter().filter_map(move |index| {
        let reference = &scopes.references[*index];
        let node = reference.identifier.node;
        let is_new = previous.replace(node) != Some(node);
        (is_new && reference.is_write && !reference.is_init).then_some(reference)
    })
}

/// `astUtils.equalTokens`: whether two ranges hold the same tokens. Spaces and comments can differ.
///
/// @param is_typescript - typescript-estree gives a name as written, espree reads `\\u0061` as `a`.
pub fn equal_tokens(
    source_code: &SourceCode,
    left: Span,
    right: Span,
    is_typescript: bool,
) -> bool {
    let left = source_code.tokens_in(left);
    let right = source_code.tokens_in(right);
    left.len() == right.len()
        && left.iter().zip(right).all(|(left, right)| {
            left.kind() == right.kind() && {
                let (left, right) = (source_code.value(left), source_code.value(right));
                // A string keeps its quotes and escapes, a name in espree does not
                left == right || (!is_typescript && unescape_name(left) == unescape_name(right))
            }
        })
}

/// A name as espree gives it, where `\u0061` is `a`. Other tokens keep their text.
pub fn unescape_name(text: &str) -> Cow<'_, str> {
    let is_name = text
        .starts_with(|c: char| c == '\\' || c == '#' || c.is_alphabetic() || c == '_' || c == '$');
    if !is_name || !text.contains('\\') {
        return Cow::Borrowed(text);
    }
    let mut name = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((before, escape)) = rest.split_once("\\u") {
        name.push_str(before);
        let (digits, after) = match escape.strip_prefix('{').and_then(|e| e.split_once('}')) {
            Some(braced) => braced,
            None => escape.split_at(escape.len().min(4)),
        };
        name.extend(u32::from_str_radix(digits, 16).ok().and_then(char::from_u32));
        rest = after;
    }
    name.push_str(rest);
    Cow::Owned(name)
}

/// Whether a statement stands where a list of statements can, `STATEMENT_LIST_PARENTS`.
///
/// Only there a fix can remove it or add one next to it.
pub fn is_in_statement_list(statement: NodeId, ctx: &LintContext) -> bool {
    match ctx.nodes().parent_kind(statement) {
        AstKind::Program(_)
        | AstKind::BlockStatement(_)
        | AstKind::StaticBlock(_)
        | AstKind::SwitchCase(_)
        | AstKind::FunctionBody(_) => true,
        _ => false,
    }
}

/// [`precedence_of`] for a binary expression that does not exist yet.
pub fn binary_precedence(operator: BinaryOperator) -> i8 {
    match operator {
        BinaryOperator::BitwiseOR => 6,
        BinaryOperator::BitwiseXOR => 7,
        BinaryOperator::BitwiseAnd => 8,
        BinaryOperator::Equality
        | BinaryOperator::Inequality
        | BinaryOperator::StrictEquality
        | BinaryOperator::StrictInequality => 9,
        BinaryOperator::LessThan
        | BinaryOperator::LessEqualThan
        | BinaryOperator::GreaterThan
        | BinaryOperator::GreaterEqualThan
        | BinaryOperator::In
        | BinaryOperator::Instanceof => 10,
        BinaryOperator::ShiftLeft
        | BinaryOperator::ShiftRight
        | BinaryOperator::ShiftRightZeroFill => 11,
        BinaryOperator::Addition | BinaryOperator::Subtraction => 12,
        BinaryOperator::Multiplication | BinaryOperator::Division | BinaryOperator::Remainder => 13,
        BinaryOperator::Exponential => 15,
    }
}

/// How tightly an ESTree node binds, `astUtils.getPrecedence`. `-1` for TypeScript nodes.
///
/// Fixes compare it to decide whether they need parentheses.
pub fn precedence_of(kind: AstKind) -> i8 {
    match kind {
        AstKind::SequenceExpression(_) => 0,
        AstKind::AssignmentExpression(_)
        | AstKind::ArrowFunctionExpression(_)
        | AstKind::YieldExpression(_) => 1,
        AstKind::ConditionalExpression(_) => 3,
        AstKind::LogicalExpression(logical) => match logical.operator {
            LogicalOperator::And => 5,
            LogicalOperator::Or | LogicalOperator::Coalesce => 4,
        },
        AstKind::BinaryExpression(binary) => binary_precedence(binary.operator),
        // `#a in b` is a `BinaryExpression` in ESTree
        AstKind::PrivateInExpression(_) => 10,
        AstKind::UnaryExpression(_) | AstKind::AwaitExpression(_) => 16,
        AstKind::UpdateExpression(_) => 17,
        AstKind::CallExpression(_) | AstKind::ChainExpression(_) | AstKind::ImportExpression(_) => {
            18
        }
        AstKind::NewExpression(_) => 19,
        AstKind::TSAsExpression(_)
        | AstKind::TSSatisfiesExpression(_)
        | AstKind::TSNonNullExpression(_)
        | AstKind::TSTypeAssertion(_)
        | AstKind::TSInstantiationExpression(_)
        | AstKind::TSEnumMember(_)
        | AstKind::TSExportAssignment(_)
        | AstKind::Decorator(_) => -1,
        _ => 20,
    }
}

/// Whether an expression can give an `Error` object, `astUtils.couldBeError`.
///
/// Rules about `throw` and rejected promises call it, to report values that never are one.
pub fn could_be_error(expression: &Expression) -> bool {
    match expression.without_parentheses() {
        Expression::Identifier(_)
        | Expression::CallExpression(_)
        | Expression::NewExpression(_)
        | Expression::StaticMemberExpression(_)
        | Expression::ComputedMemberExpression(_)
        | Expression::PrivateFieldExpression(_)
        | Expression::TaggedTemplateExpression(_)
        | Expression::YieldExpression(_)
        | Expression::AwaitExpression(_)
        | Expression::ChainExpression(_) => true,
        Expression::AssignmentExpression(assignment) => match assignment.operator {
            AssignmentOperator::Assign | AssignmentOperator::LogicalAnd => {
                could_be_error(&assignment.right)
            }
            AssignmentOperator::LogicalOr | AssignmentOperator::LogicalNullish => {
                matches!(assignment.left, AssignmentTarget::AssignmentTargetIdentifier(_))
                    || assignment.left.is_member_expression()
                    || could_be_error(&assignment.right)
            }
            // All others give a number or a string
            _ => false,
        },
        Expression::SequenceExpression(sequence) => {
            sequence.expressions.last().is_some_and(could_be_error)
        }
        // A falsy left side is no error
        Expression::LogicalExpression(logical) => {
            (logical.operator != LogicalOperator::And && could_be_error(&logical.left))
                || could_be_error(&logical.right)
        }
        Expression::ConditionalExpression(conditional) => {
            could_be_error(&conditional.consequent) || could_be_error(&conditional.alternate)
        }
        _ => false,
    }
}
