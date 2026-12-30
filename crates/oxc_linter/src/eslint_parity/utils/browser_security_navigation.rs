//! Where a URL comes from and whether it was checked: `url-taint`, `navigation-targets` and
//! `regexp-anchoring` of the plugin.
//!
//! The navigation rules of `browser_security` share it. A `ChainExpression` matches nothing here,
//! as in the originals.

use std::borrow::Cow;

use rustc_hash::FxHashSet;

use oxc_ast::{AstKind, ast::*};
use oxc_semantic::NodeId;
use oxc_span::GetSpan;

use super::{
    browser_security::{Member, MemberKey, estree_ancestors},
    browser_security_scope::{
        FunctionNode, is_module_binding, resolve_function_node, resolve_initializer,
        single_function,
    },
    browser_security_urls::is_anchored_regexp_test,
    estree_nodes::identifier_name,
    js_text::js_text,
    variables::{initializer_of, is_unshadowed_global, scope_of, variable_of},
};

use crate::context::LintContext;

/// Names already followed, so a cycle of variables ends.
pub type Seen<'a> = FxHashSet<&'a str>;

const STEERABLE_LOCATION_PROPERTIES: [&str; 4] = ["href", "search", "hash", "pathname"];
const LOCATION_HOLDERS: [&str; 6] = ["window", "document", "self", "top", "parent", "globalThis"];

/// The `staticKey` of both utility files: a name, or a written string but no template.
pub fn static_key<'a>(member: &Member<'a>) -> Option<Cow<'a, str>> {
    member.member_name(None)
}

/// A member written `something.location` on a global object.
pub fn is_location_member(member: &Member<'_>) -> bool {
    static_key(member).is_some_and(|key| key == "location")
        && identifier_name(member.object).is_some_and(|name| LOCATION_HOLDERS.contains(&name))
}

/// `location`, or `window.location` and its other spellings.
pub fn is_location_target(expression: &Expression<'_>) -> bool {
    if let Some(name) = identifier_name(expression) {
        return name == "location";
    }
    Member::of(expression).is_some_and(|member| {
        static_key(&member).is_some_and(|key| key == "location")
            && identifier_name(member.object).is_some_and(|name| LOCATION_HOLDERS.contains(&name))
    })
}

/// `isLocationObject` of `url-taint`, which refuses `window["location"]`.
fn is_location_object(expression: &Expression<'_>) -> bool {
    if let Some(name) = identifier_name(expression) {
        return name == "location";
    }
    Member::of(expression).is_some_and(|member| {
        matches!(member.key, MemberKey::Identifier("location"))
            && identifier_name(member.object).is_some_and(|name| LOCATION_HOLDERS.contains(&name))
    })
}

/// `req.query.next` and its relatives.
fn is_request_input(member: &Member<'_>) -> bool {
    let mut current = *member;
    let mut saw_input = false;
    loop {
        saw_input |= static_key(&current)
            .is_some_and(|key| matches!(key.as_ref(), "query" | "body" | "params"));
        match Member::of(current.object) {
            Some(object) => current = object,
            None => {
                return saw_input
                    && matches!(identifier_name(current.object), Some("req" | "request"));
            }
        }
    }
}

/// A member that the person who made the link controls.
fn is_steerable_member(member: &Member<'_>) -> bool {
    if let Some(property) = static_key(member) {
        if STEERABLE_LOCATION_PROPERTIES.contains(&property.as_ref())
            && is_location_object(member.object)
        {
            return true;
        }
        if matches!(property.as_ref(), "URL" | "referrer")
            && identifier_name(member.object) == Some("document")
        {
            return true;
        }
    }
    is_request_input(member)
}

/// What a `URL` or `URLSearchParams` object was built from.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Container {
    Url,
    Params,
}

/// `urlContainerKind` of `url-taint`.
fn tainted_container<'a>(
    expression: &'a Expression<'a>,
    ctx: &LintContext<'a>,
    seen: &mut Seen<'a>,
) -> Option<Container> {
    let expression = expression.without_parentheses();
    if let Expression::NewExpression(new) = expression {
        let argument = new.arguments.first()?.as_expression()?;
        if !is_attacker_steerable_url(argument, ctx, seen) {
            return None;
        }
        return if is_unshadowed_global(&new.callee, "URLSearchParams", ctx) {
            Some(Container::Params)
        } else if is_unshadowed_global(&new.callee, "URL", ctx) {
            Some(Container::Url)
        } else {
            None
        };
    }
    if let Some(member) = Member::of(expression) {
        let is_search_params = static_key(&member).is_some_and(|key| key == "searchParams");
        return (is_search_params
            && tainted_container(member.object, ctx, seen) == Some(Container::Url))
        .then_some(Container::Params);
    }
    let Expression::Identifier(identifier) = expression else { return None };
    if !seen.insert(identifier.name.as_str()) {
        return None;
    }
    tainted_container(resolve_bound_initializer(identifier, ctx)?, ctx, seen)
}

/// `resolveBoundInitializer`: like `resolveInitializer`, but not for a destructured name.
pub fn resolve_bound_initializer<'a>(
    identifier: &IdentifierReference<'a>,
    ctx: &LintContext<'a>,
) -> Option<&'a Expression<'a>> {
    let (declarator, init) = initializer_of(variable_of(identifier, ctx)?, ctx)?;
    matches!(declarator.id, BindingPattern::BindingIdentifier(_)).then_some(init)
}

/// Reading a value out of a `URL` or `URLSearchParams` that holds steerable text, by a call.
fn is_tainted_container_call<'a>(
    call: &'a CallExpression<'a>,
    ctx: &LintContext<'a>,
    seen: &Seen<'a>,
) -> bool {
    let Some(callee) = Member::of(&call.callee) else { return false };
    let Some(reader) = static_key(&callee) else { return false };
    match tainted_container(callee.object, ctx, &mut seen.clone()) {
        Some(Container::Params) => matches!(reader.as_ref(), "get" | "getAll"),
        Some(Container::Url) => matches!(reader.as_ref(), "toString" | "toJSON" | "valueOf"),
        None => false,
    }
}

/// `isAttackerSteerableUrl` for a member access.
pub fn is_steerable_access<'a>(
    member: &Member<'a>,
    ctx: &LintContext<'a>,
    seen: &Seen<'a>,
) -> bool {
    is_steerable_member(member)
        || (static_key(member)
            .is_some_and(|property| STEERABLE_LOCATION_PROPERTIES.contains(&property.as_ref()))
            && tainted_container(member.object, ctx, &mut seen.clone()) == Some(Container::Url))
}

/// `isAttackerSteerableUrl` for a call.
pub fn is_steerable_call<'a>(
    call: &'a CallExpression<'a>,
    ctx: &LintContext<'a>,
    seen: &mut Seen<'a>,
) -> bool {
    if is_tainted_container_call(call, ctx, seen) {
        return true;
    }
    if let Some(callee) = Member::of(&call.callee) {
        // Methods that keep the text in the same hands
        let keeps = static_key(&callee).is_some_and(|name| {
            matches!(
                name.as_ref(),
                "slice"
                    | "substring"
                    | "substr"
                    | "trim"
                    | "trimStart"
                    | "trimEnd"
                    | "toString"
                    | "toLowerCase"
                    | "toUpperCase"
                    | "normalize"
                    | "valueOf"
            )
        });
        return keeps && is_attacker_steerable_url(callee.object, ctx, seen);
    }
    matches!(
        identifier_name(&call.callee),
        Some("decodeURI" | "decodeURIComponent" | "unescape" | "String")
    ) && call
        .arguments
        .first()
        .and_then(Argument::as_expression)
        .is_some_and(|argument| is_attacker_steerable_url(argument, ctx, seen))
}

/// `isAttackerSteerableUrl` of `url-taint`.
pub fn is_attacker_steerable_url<'a>(
    expression: &'a Expression<'a>,
    ctx: &LintContext<'a>,
    seen: &mut Seen<'a>,
) -> bool {
    let expression = expression.without_parentheses();
    if let Some(member) = Member::of(expression) {
        return is_steerable_access(&member, ctx, seen);
    }
    match expression {
        Expression::Identifier(identifier) => {
            seen.insert(identifier.name.as_str())
                && resolve_bound_initializer(identifier, ctx)
                    .is_some_and(|init| is_attacker_steerable_url(init, ctx, seen))
        }
        Expression::BinaryExpression(binary) => {
            binary.operator == BinaryOperator::Addition
                && is_attacker_steerable_url(&binary.left, ctx, seen)
        }
        Expression::TemplateLiteral(template) => {
            template.quasis.first().is_some_and(|quasi| quasi.value.raw.is_empty())
                && template
                    .expressions
                    .first()
                    .is_some_and(|first| is_attacker_steerable_url(first, ctx, seen))
        }
        Expression::CallExpression(call) => is_steerable_call(call, ctx, seen),
        Expression::ConditionalExpression(conditional) => {
            is_attacker_steerable_url(&conditional.consequent, ctx, seen)
                || is_attacker_steerable_url(&conditional.alternate, ctx, seen)
        }
        Expression::LogicalExpression(logical) => {
            is_attacker_steerable_url(&logical.left, ctx, seen)
                || is_attacker_steerable_url(&logical.right, ctx, seen)
        }
        _ => false,
    }
}

/// Whether the expression calls `hook`, imported under its own name from one of `modules`.
fn is_hook_call<'a>(
    expression: &'a Expression<'a>,
    ctx: &LintContext<'a>,
    hook: &str,
    modules: &[&str],
) -> bool {
    let Expression::CallExpression(call) = expression.without_parentheses() else { return false };
    let callee = call.callee.without_parentheses();
    identifier_name(callee) == Some(hook)
        && modules.iter().any(|module| {
            is_module_binding(callee, scope_of(callee.node_id(), ctx), ctx, module, &[hook])
        })
}

/// `urlContainerKind` of `navigation-targets`, which also knows the router hooks.
fn steerable_container<'a>(
    expression: &'a Expression<'a>,
    ctx: &LintContext<'a>,
    seen: &mut Seen<'a>,
) -> Option<Container> {
    let expression = expression.without_parentheses();
    if let Some(member) = Member::of(expression) {
        let is_search_params = static_key(&member).is_some_and(|key| key == "searchParams");
        return (is_search_params
            && steerable_container(member.object, ctx, seen) == Some(Container::Url))
        .then_some(Container::Params);
    }
    match expression {
        Expression::NewExpression(new) => {
            let name = identifier_name(&new.callee)?;
            let first = new.arguments.first()?.as_expression()?;
            let container = match name {
                "URLSearchParams" => Container::Params,
                "URL" => Container::Url,
                _ => return None,
            };
            is_steerable_url_value(first, ctx, seen).then_some(container)
        }
        Expression::CallExpression(_) => is_hook_call(
            expression,
            ctx,
            "useSearchParams",
            &["next/navigation", "react-router", "react-router-dom"],
        )
        .then_some(Container::Params),
        Expression::Identifier(identifier) => {
            if !seen.insert(identifier.name.as_str()) {
                return None;
            }
            steerable_container(resolve_initializer(identifier, ctx)?, ctx, seen)
        }
        _ => None,
    }
}

/// `identityArgumentIndex`: which argument a local function hands back unchanged.
pub fn identity_argument_index<'a>(
    call: &'a CallExpression<'a>,
    ctx: &LintContext<'a>,
) -> Option<usize> {
    let Expression::Identifier(callee) = call.callee.without_parentheses() else { return None };
    let function = resolve_function_node(callee, ctx)?;
    let returned = match function {
        FunctionNode::Function(function) => {
            let body = function.body.as_ref()?;
            returned_only(body)?
        }
        FunctionNode::Arrow(arrow) => match &arrow.body {
            ArrowFunctionBody::FunctionBody(body) => returned_only(body)?,
            body => body.as_expression()?,
        },
    };
    let returned = identifier_name(returned)?;
    let (parameters, this) = match function {
        FunctionNode::Function(function) => (&function.params, function.this_param.is_some()),
        FunctionNode::Arrow(arrow) => (&arrow.params, false),
    };
    let index = parameters.items.iter().position(|parameter| {
        parameter.initializer.is_none()
            && !parameter.has_modifier()
            && matches!(&parameter.pattern, BindingPattern::BindingIdentifier(identifier) if identifier.name == returned)
    })?;
    // ESTree lists a `this` parameter with the others
    Some(index + usize::from(this))
}

/// The value of a body whose only statement is `return value`.
fn returned_only<'a>(body: &'a FunctionBody<'a>) -> Option<&'a Expression<'a>> {
    if !body.directives.is_empty() || body.statements.len() != 1 {
        return None;
    }
    match body.statements.first()? {
        Statement::ReturnStatement(statement) => statement.argument.as_ref(),
        _ => None,
    }
}

/// `isSteerableUrlValue` for a member access.
pub fn is_steerable_member_value<'a>(
    member: &Member<'a>,
    ctx: &LintContext<'a>,
    seen: &mut Seen<'a>,
) -> bool {
    if is_steerable_access(member, ctx, &Seen::default()) {
        return true;
    }
    static_key(member).is_some_and(|key| STEERABLE_LOCATION_PROPERTIES.contains(&key.as_ref()))
        && (is_location_target(member.object)
            || steerable_container(member.object, ctx, seen) == Some(Container::Url))
}

/// `isSteerableUrlValue` for a call.
pub fn is_steerable_call_value<'a>(
    call: &'a CallExpression<'a>,
    ctx: &LintContext<'a>,
    seen: &mut Seen<'a>,
) -> bool {
    if is_steerable_call(call, ctx, &mut Seen::default()) {
        return true;
    }
    if let Some(callee) = Member::of(&call.callee)
        && static_key(&callee).is_some_and(|key| matches!(key.as_ref(), "get" | "getAll"))
        && steerable_container(callee.object, ctx, seen) == Some(Container::Params)
    {
        return true;
    }
    identity_argument_index(call, ctx)
        .and_then(|index| call.arguments.get(index))
        .and_then(Argument::as_expression)
        .is_some_and(|argument| is_steerable_url_value(argument, ctx, seen))
}

/// `isSteerableUrlValue`: whether someone who made a link can choose where this URL points.
pub fn is_steerable_url_value<'a>(
    expression: &'a Expression<'a>,
    ctx: &LintContext<'a>,
    seen: &mut Seen<'a>,
) -> bool {
    let expression = expression.without_parentheses();
    if let Some(member) = Member::of(expression) {
        return is_steerable_member_value(&member, ctx, seen);
    }
    if let Expression::CallExpression(call) = expression {
        return is_steerable_call_value(call, ctx, seen);
    }
    if is_attacker_steerable_url(expression, ctx, &mut Seen::default()) {
        return true;
    }
    match expression {
        Expression::Identifier(identifier) => {
            seen.insert(identifier.name.as_str())
                && resolve_initializer(identifier, ctx)
                    .is_some_and(|init| is_steerable_url_value(init, ctx, seen))
        }
        Expression::BinaryExpression(binary) => {
            binary.operator == BinaryOperator::Addition
                && is_steerable_url_value(&binary.left, ctx, seen)
        }
        Expression::TemplateLiteral(template) => {
            let mut prefix = String::new();
            template.expressions.iter().zip(&template.quasis).any(|(part, quasi)| {
                prefix.push_str(&quasi.value.raw);
                // Only a part before the path can change the origin
                let decides_origin = prefix.is_empty() || is_authority_prefix(&prefix);
                prefix.push('x');
                decides_origin && is_steerable_url_value(part, ctx, seen)
            })
        }
        Expression::TSNonNullExpression(inner) => {
            is_steerable_url_value(&inner.expression, ctx, seen)
        }
        Expression::TSAsExpression(inner) => is_steerable_url_value(&inner.expression, ctx, seen),
        Expression::LogicalExpression(logical) => {
            is_steerable_url_value(&logical.left, ctx, seen)
                || is_steerable_url_value(&logical.right, ctx, seen)
        }
        Expression::ConditionalExpression(conditional) => {
            is_steerable_url_value(&conditional.consequent, ctx, seen)
                || is_steerable_url_value(&conditional.alternate, ctx, seen)
        }
        _ => false,
    }
}

/// `/^(?:[a-z][a-z0-9+.-]*:)?\/\/[^/?#\\]*$/i`: text that stops inside the host of a URL.
fn is_authority_prefix(text: &str) -> bool {
    let rest = match text.split_once(':') {
        Some((scheme, rest))
            if scheme.starts_with(|c: char| c.is_ascii_alphabetic())
                && scheme.chars().all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c)) =>
        {
            rest
        }
        _ => text,
    };
    rest.strip_prefix("//").is_some_and(|host| !host.contains(['/', '?', '#', '\\']))
}

/// `isAnchoredHostGuard`: an anchored test, written here or returned by a local function.
pub fn is_anchored_host_guard<'a>(expression: &'a Expression<'a>, ctx: &LintContext<'a>) -> bool {
    let Expression::CallExpression(call) = expression.without_parentheses() else { return false };
    if is_anchored_regexp_test(call, ctx) {
        return true;
    }
    let is_test = |expression: &'a Expression<'a>| {
        matches!(expression.without_parentheses(), Expression::CallExpression(call)
            if is_anchored_regexp_test(call, ctx))
    };
    let Expression::Identifier(callee) = call.callee.without_parentheses() else { return false };
    let Some(function) = named_function(callee, ctx) else { return false };
    let body = match function {
        FunctionNode::Function(function) => {
            let Some(body) = function.body.as_ref() else { return false };
            body
        }
        FunctionNode::Arrow(arrow) => match &arrow.body {
            ArrowFunctionBody::FunctionBody(body) => body,
            body => {
                return body.as_expression().is_some_and(is_test);
            }
        },
    };
    body.statements.iter().any(|statement| {
        matches!(statement, Statement::ReturnStatement(statement) if statement
            .argument
            .as_ref()
            .is_some_and(is_test))
    })
}

/// Like `resolve_function_node`, but the name of a function expression counts too.
fn named_function<'a>(
    identifier: &IdentifierReference<'a>,
    ctx: &LintContext<'a>,
) -> Option<FunctionNode<'a>> {
    single_function(identifier, ctx)
        .map(FunctionNode::Function)
        .or_else(|| resolve_function_node(identifier, ctx))
}

/// The text the code has for an expression, which the originals compare.
fn text_of<'a>(expression: &Expression<'_>, ctx: &LintContext<'a>) -> &'a str {
    expression.without_parentheses().span().source_text(ctx.source_text())
}

/// The receiver text and prefix of `receiver.startsWith("prefix")`, negated or not.
fn starts_with<'a>(
    expression: &'a Expression<'a>,
    negated: bool,
    ctx: &LintContext<'a>,
) -> Option<(&'a str, Cow<'a, str>)> {
    let mut current = expression.without_parentheses();
    let mut seen_negation = false;
    while let Expression::UnaryExpression(unary) = current
        && unary.operator == UnaryOperator::LogicalNot
    {
        seen_negation = !seen_negation;
        current = unary.argument.without_parentheses();
    }
    if seen_negation != negated {
        return None;
    }
    let Expression::CallExpression(call) = current else { return None };
    let callee = Member::of(&call.callee)?;
    if static_key(&callee)? != "startsWith" {
        return None;
    }
    match call.arguments.first()?.as_expression()?.without_parentheses() {
        Expression::StringLiteral(prefix) => {
            Some((text_of(callee.object, ctx), js_text(prefix.value)))
        }
        _ => None,
    }
}

/// `isRelativePathGuard`: the value starts with `/` and not with `//`.
pub fn is_relative_path_guard<'a>(test: &'a Expression<'a>, ctx: &LintContext<'a>) -> bool {
    let mut conjuncts = Vec::new();
    let mut pending = vec![test];
    while let Some(expression) = pending.pop() {
        match expression.without_parentheses() {
            Expression::LogicalExpression(logical) if logical.operator == LogicalOperator::And => {
                pending.push(&logical.right);
                pending.push(&logical.left);
            }
            other => conjuncts.push(other),
        }
    }
    // A pattern such as `/^\/(?!\/)/` rejects both by itself
    let rejects_both = conjuncts.iter().any(|conjunct| {
        let Expression::CallExpression(call) = conjunct else { return false };
        let Some(callee) = Member::of(&call.callee) else { return false };
        matches!(callee, Member { object: Expression::RegExpLiteral(regexp), key: MemberKey::Identifier("test"), .. }
            if regexp.regex.pattern.text.starts_with("^\\/[^/")
                || regexp.regex.pattern.text.starts_with("^\\/(?!\\/)"))
    });
    if rejects_both {
        return true;
    }
    let receivers: Vec<&str> = conjuncts
        .iter()
        .filter_map(|conjunct| starts_with(conjunct, false, ctx))
        .filter(|(_, prefix)| prefix == "/")
        .map(|(receiver, _)| receiver)
        .collect();
    conjuncts.iter().any(|conjunct| {
        starts_with(conjunct, true, ctx)
            .is_some_and(|(receiver, prefix)| prefix == "//" && receivers.contains(&receiver))
    })
}

/// `isOriginEqualityGuard`: a parsed URL's origin or host is compared with `===`.
pub fn is_origin_equality_guard<'a>(test: &'a Expression<'a>, ctx: &LintContext<'a>) -> bool {
    let is_origin_read = |expression: &'a Expression<'a>| {
        Member::of(expression).is_some_and(|member| {
            static_key(&member)
                .is_some_and(|key| matches!(key.as_ref(), "origin" | "host" | "hostname"))
                && steerable_container(member.object, ctx, &mut Seen::default())
                    == Some(Container::Url)
        })
    };
    let mut pending = vec![(test, 0)];
    while let Some((expression, depth)) = pending.pop() {
        if depth > 6 {
            continue;
        }
        match expression.without_parentheses() {
            Expression::LogicalExpression(logical) => {
                pending.push((&logical.right, depth + 1));
                pending.push((&logical.left, depth + 1));
            }
            Expression::BinaryExpression(binary)
                if matches!(
                    binary.operator,
                    BinaryOperator::StrictEquality | BinaryOperator::Equality
                ) && (is_origin_read(&binary.left) || is_origin_read(&binary.right)) =>
            {
                return true;
            }
            _ => {}
        }
    }
    false
}

/// Whether the test settles where the value may point: the host, a relative path or the origin.
pub fn proves_safe_destination<'a>(test: &'a Expression<'a>, ctx: &LintContext<'a>) -> bool {
    is_anchored_host_guard(test, ctx)
        || is_relative_path_guard(test, ctx)
        || is_origin_equality_guard(test, ctx)
}

/// Whether the name is a local function that this file can read.
fn is_knowable_function<'a>(expression: &'a Expression<'a>, ctx: &LintContext<'a>) -> bool {
    let Expression::Identifier(identifier) = expression.without_parentheses() else {
        return false;
    };
    named_function(identifier, ctx).is_some()
}

/// A call into unreadable code that receives the destination, so it may well check it.
pub fn is_opaque_predicate_over<'a>(
    test: &'a Expression<'a>,
    target: &'a Expression<'a>,
    ctx: &LintContext<'a>,
) -> bool {
    let target_text = text_of(target, ctx);
    let mut pending = vec![(test, 0)];
    while let Some((expression, depth)) = pending.pop() {
        if depth > 6 {
            continue;
        }
        match expression.without_parentheses() {
            Expression::LogicalExpression(logical) => {
                pending.push((&logical.right, depth + 1));
                pending.push((&logical.left, depth + 1));
            }
            Expression::CallExpression(call) => {
                let receives_target = call
                    .arguments
                    .iter()
                    .filter_map(Argument::as_expression)
                    .any(|argument| text_of(argument, ctx) == target_text);
                if receives_target && !is_knowable_function(&call.callee, ctx) {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

/// `isGuardedDestination`: something around the navigation checks where it goes.
pub fn is_guarded_destination<'a>(
    node_id: NodeId,
    target: &'a Expression<'a>,
    ctx: &LintContext<'a>,
    proves_safe: impl Fn(&'a Expression<'a>) -> bool,
) -> bool {
    let guards =
        |test: &'a Expression<'a>| proves_safe(test) || is_opaque_predicate_over(test, target, ctx);
    if let Expression::ConditionalExpression(conditional) = target.without_parentheses()
        && proves_safe(&conditional.test)
    {
        return true;
    }
    // `if (!check(url)) return;` above the navigation, in the same block
    let guarded_by_early_exit = |statements: &'a [Statement<'a>], child_start: u32| {
        statements.iter().any(|statement| {
            let Statement::IfStatement(statement) = statement else { return false };
            if statement.span.start >= child_start {
                return false;
            }
            let Expression::UnaryExpression(test) = statement.test.without_parentheses() else {
                return false;
            };
            if test.operator != UnaryOperator::LogicalNot || !guards(&test.argument) {
                return false;
            }
            let is_exit = |statement: &Statement<'_>| {
                matches!(statement, Statement::ReturnStatement(_) | Statement::ThrowStatement(_))
            };
            match &statement.consequent {
                Statement::BlockStatement(block) => block.body.iter().any(is_exit),
                consequent => is_exit(consequent),
            }
        })
    };
    let mut child_start = ctx.nodes().kind(node_id).span().start;
    for parent in estree_ancestors(node_id, ctx).take(20) {
        let is_guarded = match parent {
            AstKind::IfStatement(statement) => guards(&statement.test),
            AstKind::BlockStatement(block) => guarded_by_early_exit(&block.body, child_start),
            AstKind::FunctionBody(body) => guarded_by_early_exit(&body.statements, child_start),
            AstKind::Program(program) => guarded_by_early_exit(&program.body, child_start),
            _ => false,
        };
        if is_guarded {
            return true;
        }
        child_start = parent.span().start;
    }
    false
}

/// `isRouterObject`: a variable that holds what `useRouter()` returned.
pub fn is_router_object<'a>(expression: &'a Expression<'a>, ctx: &LintContext<'a>) -> bool {
    let Expression::Identifier(identifier) = expression.without_parentheses() else {
        return false;
    };
    resolve_initializer(identifier, ctx).is_some_and(|init| {
        is_hook_call(
            init,
            ctx,
            "useRouter",
            &[
                "next/navigation",
                "next/router",
                "vue-router",
                "react-router",
                "react-router-dom",
                "@tanstack/react-router",
            ],
        )
    })
}
