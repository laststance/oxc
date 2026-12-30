//! What a server does with a request: `cors-middleware` and `express-app` of the plugin.
//!
//! The CORS and CSRF rules share it.

use cow_utils::CowUtils;
use rustc_hash::FxHashSet;

use oxc_ast::ast::*;
use oxc_semantic::{ScopeId, Semantic};
use oxc_span::{GetSpan, Span};

use super::browser_security_b::{
    Member, declarator_of, find_variable, is_module_binding, is_module_binding_from,
    resolve_initializer,
};

/// `isCorsPackageCall`: a call of the `cors` package, or of an undeclared `cors`.
pub fn is_cors_call<'a>(call: &'a CallExpression<'a>, semantic: &Semantic<'a>) -> bool {
    if is_module_binding(&call.callee, semantic, "cors", &[]) {
        return true;
    }
    matches!(call.callee.without_parentheses(), Expression::Identifier(identifier)
        if identifier.name == "cors"
            && find_variable(identifier, semantic).is_none())
}

/// `readsRequestOrigin`: `request.headers.origin` and its spellings.
pub fn reads_request_origin(expression: &Expression<'_>) -> bool {
    Member::of(expression).is_some_and(|member| {
        member.property_name().is_some_and(|name| name.cow_to_lowercase() == "origin")
            && Member::of(member.object)
                .is_some_and(|receiver| receiver.is_named_one_of(&["headers"]))
    })
}

/// `holdsRequestOrigin`: the request's origin, or a variable that was given it.
pub fn holds_request_origin<'a>(expression: &'a Expression<'a>, semantic: &Semantic<'a>) -> bool {
    if reads_request_origin(expression) {
        return true;
    }
    let Expression::Identifier(identifier) = expression.without_parentheses() else {
        return false;
    };
    resolve_initializer(identifier, semantic).is_some_and(reads_request_origin)
}

/// `isExpressAppOrRouter`: an `express()` app, a `Router`, or a variable or chain from one.
///
/// Names are looked up from `scope_id`, where the route is registered.
pub fn is_express_app<'a>(
    expression: &'a Expression<'a>,
    scope_id: ScopeId,
    semantic: &Semantic<'a>,
    seen: &mut FxHashSet<Span>,
) -> bool {
    let expression = expression.without_parentheses();
    if !seen.insert(expression.span()) {
        return false;
    }
    let callee = match expression {
        Expression::CallExpression(call) => &call.callee,
        Expression::NewExpression(new) => &new.callee,
        Expression::Identifier(identifier) => {
            return semantic
                .scoping()
                .find_binding(scope_id, identifier.name)
                .and_then(|symbol_id| declarator_of(symbol_id, semantic))
                .is_some_and(|(_, init)| is_express_app(init, scope_id, semantic, seen));
        }
        _ => return false,
    };
    if is_module_binding_from(callee, scope_id, semantic, "express", &[])
        || is_module_binding_from(callee, scope_id, semantic, "express", &["Router"])
    {
        return true;
    }
    Member::of(callee).is_some_and(|member| {
        member.is_named_one_of(&["route", "use"])
            && is_express_app(member.object, scope_id, semantic, seen)
    })
}

/// The method of a route registration, and its path argument unless `.route(path)` took it.
pub struct Registration<'a> {
    pub method: String,
    pub path: Option<&'a Expression<'a>>,
}

/// Whether the expression is `something.route(…)`.
fn is_route_call(expression: &Expression<'_>) -> bool {
    matches!(expression.without_parentheses(), Expression::CallExpression(call)
        if Member::of(&call.callee).is_some_and(|callee| callee.is_named_one_of(&["route"])))
}

/// Whether the expression can be the path of a route.
fn is_route_path(expression: &Expression<'_>) -> bool {
    match expression.without_parentheses() {
        Expression::StringLiteral(_)
        | Expression::RegExpLiteral(_)
        | Expression::TemplateLiteral(_) => true,
        Expression::ArrayExpression(array) => {
            !array.elements.is_empty()
                && array
                    .elements
                    .iter()
                    .all(|element| element.as_expression().is_some_and(is_route_path))
        }
        _ => false,
    }
}

/// `asExpressRouteRegistration`: `app.post(path, handler)` or `app.route(path).post(handler)`.
pub fn route_registration<'a>(
    call: &'a CallExpression<'a>,
    scope_id: ScopeId,
    semantic: &Semantic<'a>,
    methods: &[String],
) -> Option<Registration<'a>> {
    let callee = Member::of(&call.callee)?;
    let method = callee.property_name()?;
    if !methods.iter().any(|allowed| *allowed == method.cow_to_lowercase())
        || !is_express_app(callee.object, scope_id, semantic, &mut FxHashSet::default())
    {
        return None;
    }
    let method = method.into_owned();
    if is_route_call(callee.object) {
        return (!call.arguments.is_empty()).then_some(Registration { method, path: None });
    }
    if call.arguments.len() < 2 {
        return None;
    }
    let path = call.arguments.first()?.as_expression()?;
    is_route_path(path).then_some(Registration { method, path: Some(path) })
}

/// A later verb of a chain such as `app.route(path).get(read).post(write)`.
pub fn chained_route_registration<'a>(
    call: &'a CallExpression<'a>,
    scope_id: ScopeId,
    semantic: &Semantic<'a>,
    methods: &[String],
) -> Option<Registration<'a>> {
    let callee = Member::of(&call.callee)?;
    let method = callee.property_name()?;
    if !methods.iter().any(|allowed| *allowed == method.cow_to_lowercase()) {
        return None;
    }
    // Walks back over the earlier verbs to the `.route(path)` call
    let mut receiver = callee.object;
    loop {
        let Expression::CallExpression(receiver_call) = receiver.without_parentheses() else {
            return None;
        };
        let member = Member::of(&receiver_call.callee)?;
        if member
            .is_named_one_of(&["all", "get", "post", "put", "delete", "patch", "head", "options"])
        {
            receiver = member.object;
            continue;
        }
        if !member.is_named_one_of(&["route"])
            || !is_express_app(receiver, scope_id, semantic, &mut FxHashSet::default())
        {
            return None;
        }
        return (!call.arguments.is_empty())
            .then(|| Registration { method: method.into_owned(), path: None });
    }
}
