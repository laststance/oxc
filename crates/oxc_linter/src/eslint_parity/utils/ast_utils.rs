//! Port of the helpers in `eslint/lib/rules/utils/ast-utils.js` that parity rules need.
//!
//! `crate::ast_util` has functions with similar names. They follow an older ESLint, for example with
//! other words for a function in a message.

use cow_utils::CowUtils;

use oxc_ast::{AstKind, ast::*};
use oxc_semantic::AstNode;
use oxc_span::{GetSpan, Span};
use oxc_syntax::number::ToJsString;

use crate::{
    context::LintContext,
    eslint_parity::{
        source_code::is_whitespace,
        utils::estree_nodes::{is_argument, is_expression, is_function, parent},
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
        PropertyKey::StaticStringLiteral(literal) => Some(literal.value.display().to_string()),
        PropertyKey::StaticNumericLiteral(literal) => Some(literal.value.to_js_string()),
        PropertyKey::StaticBigIntLiteral(literal) => Some(literal.value.to_string()),
        key => static_string_value(key.as_expression()?),
    }
}

/// Text that a literal turns into when it names a property, `astUtils.getStaticStringValue`.
pub fn static_string_value(expression: &Expression) -> Option<String> {
    match expression.without_parentheses() {
        Expression::StringLiteral(literal) => Some(literal.value.display().to_string()),
        Expression::TemplateLiteral(literal) => {
            literal.single_quasi().map(|value| value.display().to_string())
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
fn is_specific_member_access(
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
    if function.this_param.is_some()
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
            AstKind::ArrowFunctionExpression(arrow) => {
                let is_body = arrow.body.as_expression().is_some_and(is_current);
                let call = call_of(skip_ts_wrappers_up(around, ctx), ctx);
                match call {
                    Some((call, _)) if is_body => current = call,
                    _ => return true,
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
            Expression::Identifier(id) => ctx.is_reference_to_global_variable(id),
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
        let is_function_or_program = match target.kind() {
            AstKind::Function(function) => function.is_declaration(),
            AstKind::Program(_) => true,
            _ => false,
        };
        if !is_function_or_program {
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
