use rustc_hash::{FxHashMap, FxHashSet};

use oxc_ast::{
    AstKind,
    ast::{
        Argument, AssignmentTarget, BindingPattern, CallExpression, Expression, ObjectExpression,
        ObjectPropertyKind, PropertyKey,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        eslint_react::{
            Definition, argument_kind, callee_name, enclosing_function, expression_kind,
            first_definition, has_same_provenance, identifier_name, is_equal, is_from_react_native,
            is_function, last_definition, member_object, parent, strip_parentheses, unwrap,
            unwrap_expression,
        },
        eslint_react_web_api::{
            Member, Property, as_member, enclosing_effect_callback, is_effect_setup,
        },
        estree_nodes::is_expression,
        static_value::{Value, static_value},
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct WebApiNoLeakedEventListener;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires that a listener added in an effect is removed in its cleanup.
    ///
    /// ### Why is this bad?
    ///
    /// Each run of the effect adds one more listener, and none of them goes away.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// useEffect(() => {
    ///   window.addEventListener("resize", update);
    /// }, []);
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// useEffect(() => {
    ///   window.addEventListener("resize", update);
    ///   return () => window.removeEventListener("resize", update);
    /// }, []);
    /// ```
    WebApiNoLeakedEventListener,
    eslint_react,
    suspicious,
    version = "1.100.0",
    short_description = "Require event listeners in effects to be removed.",
);

/// A call inside an effect or its cleanup.
struct Call<'a> {
    expression: &'a CallExpression<'a>,
    callee: AstKind<'a>,
    /// The call of the effect hook.
    effect: Option<NodeId>,
    function: Option<AstKind<'a>>,
    is_setup: bool,
}

/// One `addEventListener` or `removeEventListener`.
struct Entry<'a> {
    call: Call<'a>,
    event: AstKind<'a>,
    listener: AstKind<'a>,
    capture: bool,
    has_signal: bool,
}

/// The functions that a cleanup calls, which clean up too.
#[derive(Default)]
struct CleanupCallees {
    functions: FxHashSet<NodeId>,
    names: FxHashSet<String>,
}

/// The key of a property as written, for `name`, `"name"`, `["name"]` and `[`name`]`.
fn written_key(key: &PropertyKey) -> Option<String> {
    match key {
        PropertyKey::StaticIdentifier(name) => Some(name.name.to_string()),
        PropertyKey::StaticStringLiteral(literal) => Some(literal.value.display().to_string()),
        _ => match unwrap_expression(key.as_expression()?) {
            AstKind::StringLiteral(literal) => Some(literal.value.display().to_string()),
            AstKind::TemplateLiteral(template) if template.expressions.is_empty() => {
                template.quasis.first().map(|quasi| quasi.value.raw.to_string())
            }
            _ => None,
        },
    }
}

enum Callee {
    Function(NodeId),
    Name(String),
}

/// The function that a call in a cleanup runs.
fn cleanup_callee<'a>(call: &'a CallExpression<'a>, ctx: &LintContext<'a>) -> Option<Callee> {
    let callee = unwrap_expression(&call.callee);
    if let AstKind::IdentifierReference(name) = callee {
        let function = last_definition(callee, ctx)
            .and_then(Definition::value)
            .map(unwrap)
            .filter(|&node| is_function(node));
        return Some(match function {
            Some(function) => Callee::Function(function.node_id()),
            None => Callee::Name(name.name.to_string()),
        });
    }
    // `handlers.stop()` for `const handlers = { stop() {} }`
    let AstKind::StaticMemberExpression(member) = callee else { return None };
    let object = unwrap_expression(&member.object);
    let value = last_definition(object, ctx)?.value()?;
    let AstKind::ObjectExpression(object) = unwrap(value) else { return None };
    object.properties.iter().find_map(|property| {
        let (key, value) = match property {
            ObjectPropertyKind::ObjectProperty(property) => {
                (&property.key, unwrap_expression(&property.value))
            }
            ObjectPropertyKind::MethodProperty(property) => {
                (&property.key, AstKind::Function(&property.value))
            }
            ObjectPropertyKind::SpreadProperty(_) => return None,
        };
        let matches_name = match key {
            PropertyKey::StaticIdentifier(name) => name.name == member.property.name,
            PropertyKey::StaticStringLiteral(literal) => {
                literal.value == member.property.name.as_str()
            }
            _ => false,
        };
        (matches_name && is_function(value)).then(|| Callee::Function(value.node_id()))
    })
}

/// Whether `node` is a name from `const { signal } = value`.
fn is_signal_binding<'a>(node: AstKind<'a>, ctx: &LintContext<'a>) -> bool {
    let Some(Definition::Variable(declarator)) = last_definition(node, ctx) else { return false };
    let BindingPattern::ObjectPattern(pattern) = &declarator.id else { return false };
    pattern
        .properties
        .iter()
        .find(|property| {
            matches!(&property.key, PropertyKey::StaticIdentifier(key) if key.name == "signal")
        })
        .is_some_and(|property| {
            matches!(&property.value, BindingPattern::BindingIdentifier(id)
                if Some(id.name.as_str()) == identifier_name(node))
        })
}

/// `new AbortController()`, which `is_signal` accepts behind `const { signal } = …`.
fn is_new_abort_controller(node: AstKind) -> bool {
    matches!(node, AstKind::NewExpression(new)
        if matches!(unwrap_expression(&new.callee),
            AstKind::IdentifierReference(callee) if callee.name == "AbortController"))
}

/// What an identifier comes from, following names until something else.
fn origin_chain<'a>(node: AstKind<'a>, ctx: &LintContext<'a>) -> Option<AstKind<'a>> {
    let mut current = node;
    let mut seen = FxHashSet::default();
    for _ in 0..32 {
        if !matches!(current, AstKind::IdentifierReference(_)) {
            return Some(current);
        }
        if !seen.insert(current.node_id()) {
            return None;
        }
        current = unwrap(first_definition(current, ctx)?.origin()?);
    }
    (!matches!(current, AstKind::IdentifierReference(_))).then_some(current)
}

/// Whether the `signal` option holds a signal that can remove the listener.
fn is_signal<'a>(value: AstKind<'a>, ctx: &LintContext<'a>) -> bool {
    let mut node = strip_parentheses(value);
    let mut seen = FxHashSet::default();
    loop {
        if !seen.insert(node.node_id()) {
            return false;
        }
        if as_member(node).is_some() {
            return true;
        }
        let origin = first_definition(node, ctx).and_then(Definition::origin);
        let Some(value) = origin.map(unwrap) else { return false };
        // A parameter
        if is_function(value) {
            return true;
        }
        if is_signal_binding(node, ctx) {
            let source = if matches!(value, AstKind::IdentifierReference(_)) {
                origin_chain(value, ctx)
            } else {
                Some(value)
            };
            if source.is_some_and(is_new_abort_controller) {
                return true;
            }
        }
        node = value;
    }
}

/// The value of an option, which a spread object written in place may hold.
fn find_option<'a>(object: &'a ObjectExpression<'a>, name: &str) -> Option<FoundOption<'a>> {
    object.properties.iter().find_map(|property| match property {
        ObjectPropertyKind::ObjectProperty(property) => (written_key(&property.key).as_deref()
            == Some(name))
        .then_some(FoundOption::Value(&property.value)),
        ObjectPropertyKind::MethodProperty(property) => {
            (written_key(&property.key).as_deref() == Some(name)).then_some(FoundOption::Method)
        }
        ObjectPropertyKind::SpreadProperty(spread) => match spread.argument.without_parentheses() {
            Expression::ObjectExpression(object) => find_option(object, name),
            _ => None,
        },
    })
}

#[derive(Clone, Copy)]
enum FoundOption<'a> {
    Value(&'a Expression<'a>),
    Method,
}

/// The `capture` and `signal` of the third argument.
fn listener_options<'a>(node: AstKind<'a>, ctx: &LintContext<'a>) -> (bool, bool) {
    let mut node = strip_parentheses(node);
    if matches!(node, AstKind::IdentifierReference(_)) {
        match first_definition(node, ctx).and_then(Definition::value) {
            Some(value @ AstKind::ObjectExpression(_)) => node = value,
            _ => return (false, false),
        }
    }
    let literal = |value: Value| (value.is_truthy(), false);
    match node {
        AstKind::BooleanLiteral(value) => (value.value, false),
        AstKind::NumericLiteral(value) => literal(Value::Number(value.value)),
        AstKind::StringLiteral(value) => (!value.value.is_empty(), false),
        AstKind::BigIntLiteral(value) => (value.value != "0", false),
        AstKind::RegExpLiteral(_) => (true, false),
        AstKind::ObjectExpression(object) => {
            let capture = match find_option(object, "capture") {
                Some(FoundOption::Value(value)) => {
                    static_value(value, ctx).is_some_and(|value| value.is_truthy())
                }
                Some(FoundOption::Method) | None => false,
            };
            let has_signal = matches!(find_option(object, "signal"),
                Some(FoundOption::Value(value))
                    if is_signal(AstKind::from_expression(value), ctx));
            (capture, has_signal)
        }
        _ => (false, false),
    }
}

/// `object` in `object.addEventListener` of a module from React Native.
fn is_react_native<'a>(callee: AstKind<'a>, ctx: &LintContext<'a>) -> bool {
    matches!(member_object(callee).map(expression_kind),
        Some(object @ AstKind::IdentifierReference(name))
            if is_from_react_native(&name.name, object, ctx))
}

/// `window`, `globalThis` or `self`.
fn is_global_object(node: AstKind) -> bool {
    matches!(strip_parentheses(node), AstKind::IdentifierReference(name)
        if matches!(name.name.as_str(), "window" | "globalThis" | "self"))
}

/// `a.b`, `a["b"]` and `a[`b`]` all read `b`.
fn static_property(member: &Member) -> Option<String> {
    match member.property {
        Property::Name(name) => Some(name.to_string()),
        Property::Private => None,
        Property::Computed(property) => match unwrap(property) {
            AstKind::StringLiteral(literal) => Some(literal.value.display().to_string()),
            AstKind::TemplateLiteral(template) if template.expressions.is_empty() => {
                template.quasis.first().map(|quasi| {
                    quasi.value.cooked.map_or_else(
                        || quasi.value.raw.to_string(),
                        |cooked| cooked.display().to_string(),
                    )
                })
            }
            _ => None,
        },
    }
}

/// Whether two expressions name the same event or listener, however members are spelled.
fn is_same_expression<'a>(
    a: AstKind<'a>,
    b: AstKind<'a>,
    is_equal: &impl Fn(AstKind<'a>, AstKind<'a>) -> bool,
) -> bool {
    let (a, b) = (unwrap(a), unwrap(b));
    if let (Some(member_a), Some(member_b)) = (as_member(a), as_member(b))
        && member_a.optional == member_b.optional
        && let Some(property) = static_property(&member_a)
        && static_property(&member_b) == Some(property)
    {
        return is_same_expression(member_a.object, member_b.object, is_equal);
    }
    is_equal(a, b)
}

/// Whether two calls go to the same target.
fn is_same_target<'a>(a: AstKind<'a>, b: AstKind<'a>) -> bool {
    match (as_member(a), as_member(b)) {
        (Some(a), Some(b)) => is_same_expression(a.object, b.object, &is_equal),
        // `addEventListener` and `window.addEventListener` are one
        (Some(member), None) | (None, Some(member)) => is_global_object(member.object),
        (None, None) => true,
    }
}

/// Whether one `removeEventListener` undoes one `addEventListener`. `run_once` asks for each pair.
fn removes<'a>(
    added: &Entry<'a>,
    removed: &Entry<'a>,
    cleanup_callees: &FxHashMap<NodeId, CleanupCallees>,
    ctx: &LintContext<'a>,
) -> bool {
    if !added.call.is_setup
        || !is_same_target(added.call.callee, removed.call.callee)
        || !is_same_expression(added.listener, removed.listener, &is_equal)
        || !is_same_expression(added.event, removed.event, &|a, b| has_same_provenance(a, b, ctx))
        || added.capture != removed.capture
    {
        return false;
    }
    if !removed.call.is_setup {
        return true;
    }
    // A removal in the setup counts if the cleanup calls the function around it
    let (Some(effect), Some(function)) = (added.call.effect, removed.call.function) else {
        return false;
    };
    if removed.call.effect != Some(effect) {
        return false;
    }
    let Some(callees) = cleanup_callees.get(&effect) else { return false };
    callees.functions.contains(&function.node_id())
        || function_name(function, ctx).is_some_and(|name| callees.names.contains(name))
}

/// The name that a function goes by, if it is a plain name.
fn function_name<'a>(mut function: AstKind<'a>, ctx: &LintContext<'a>) -> Option<&'a str> {
    loop {
        if let AstKind::Function(function) = function
            && let Some(id) = &function.id
        {
            return Some(id.name.as_str());
        }
        let node_id = function.node_id();
        let is_function_node = |expression: &Expression| is_expression(expression, node_id);
        let above = parent(function, ctx);
        match above {
            AstKind::VariableDeclarator(declarator)
                if declarator.init.as_ref().is_some_and(is_function_node) =>
            {
                return declarator.id.get_identifier_name().map(|name| name.as_str());
            }
            AstKind::AssignmentExpression(assignment)
                if assignment.operator.is_assign() && is_function_node(&assignment.right) =>
            {
                // `a.b = () => {}` gives no plain name
                return match &assignment.left {
                    AssignmentTarget::AssignmentTargetIdentifier(name) => Some(name.name.as_str()),
                    _ => None,
                };
            }
            AstKind::ObjectProperty(property) if is_function_node(&property.value) => {
                return match &property.key {
                    PropertyKey::StaticIdentifier(name) => Some(name.name.as_str()),
                    _ => None,
                };
            }
            AstKind::ObjectMethodProperty(property) => {
                return match &property.key {
                    PropertyKey::StaticIdentifier(name) => Some(name.name.as_str()),
                    _ => None,
                };
            }
            AstKind::MethodDefinition(method) => {
                return match &method.key {
                    PropertyKey::StaticIdentifier(name) => Some(name.name.as_str()),
                    _ => None,
                };
            }
            AstKind::PropertyDefinition(property) => {
                return match &property.key {
                    PropertyKey::StaticIdentifier(name) => Some(name.name.as_str()),
                    _ => None,
                };
            }
            // A default value goes by the name it fills
            AstKind::FormalParameter(param) => {
                return param.pattern.get_identifier_name().map(|name| name.as_str());
            }
            AstKind::AssignmentPattern(pattern) if is_function_node(&pattern.right) => {
                return pattern.left.get_identifier_name().map(|name| name.as_str());
            }
            AstKind::ConditionalExpression(_)
            | AstKind::TSAsExpression(_)
            | AstKind::TSSatisfiesExpression(_)
            | AstKind::TSNonNullExpression(_)
            | AstKind::TSTypeAssertion(_) => function = above,
            _ => return None,
        }
    }
}

/// Every call inside an effect or its cleanup, in source order.
fn effect_calls<'a>(ctx: &LintContext<'a>) -> Vec<Call<'a>> {
    ctx.nodes()
        .iter()
        .filter_map(|node| {
            let AstKind::CallExpression(call) = node.kind() else { return None };
            let callback = enclosing_effect_callback(node.kind(), ctx)?;
            let is_setup = is_effect_setup(callback, ctx);
            let setup = if is_setup { Some(callback) } else { enclosing_function(callback, ctx) };
            Some(Call {
                expression: call,
                callee: unwrap_expression(&call.callee),
                effect: setup.map(|setup| parent(unwrap(setup), ctx).node_id()),
                function: enclosing_function(node.kind(), ctx),
                is_setup,
            })
        })
        .collect()
}

impl Rule for WebApiNoLeakedEventListener {
    fn run_once(&self, ctx: &LintContext<'_>) {
        let text = ctx.source_text();
        if !text.contains("addEventListener")
            || !lazy_regex::regex!(r"use(?-u:\w)*Effect").is_match(text)
        {
            return;
        }
        let mut entries = Vec::new();
        let mut cleanup_callees: FxHashMap<NodeId, CleanupCallees> = FxHashMap::default();
        for call in effect_calls(ctx) {
            let name = callee_name(&call.expression.callee);
            let is_add = name == Some("addEventListener");
            if !is_add && name != Some("removeEventListener") {
                if !call.is_setup
                    && let Some(effect) = call.effect
                    && let Some(callee) = cleanup_callee(call.expression, ctx)
                {
                    let callees = cleanup_callees.entry(effect).or_default();
                    match callee {
                        Callee::Function(function) => callees.functions.insert(function),
                        Callee::Name(name) => callees.names.insert(name),
                    };
                }
                continue;
            }
            if is_add && is_react_native(call.callee, ctx) {
                continue;
            }
            let [event, listener, rest @ ..] = call.expression.arguments.as_slice() else {
                continue;
            };
            let (capture, has_signal) = match rest.first() {
                // `...options` is not a value the original reads
                Some(Argument::SpreadElement(_)) | None => (false, false),
                Some(options) => {
                    listener_options(AstKind::from_expression(options.to_expression()), ctx)
                }
            };
            let (event, listener) = (argument_kind(event), argument_kind(listener));
            entries.push((is_add, Entry { call, event, listener, capture, has_signal }));
        }

        let mut violations: Vec<(Span, String)> = Vec::new();
        for (is_add, entry) in &entries {
            if !entry.has_signal && is_function(entry.listener) {
                let method = if *is_add { "addEventListener" } else { "removeEventListener" };
                violations.push((
                    entry.listener.span(),
                    format!("A/an '{method}' should not have an inline listener function."),
                ));
            }
        }
        for (_, added) in entries.iter().filter(|(is_add, entry)| *is_add && !entry.has_signal) {
            let is_removed = entries
                .iter()
                .filter(|(is_add, _)| !is_add)
                .any(|(_, removed)| removes(added, removed, &cleanup_callees, ctx));
            if is_removed {
                continue;
            }
            let method = added
                .call
                .effect
                .and_then(|effect| match ctx.nodes().kind(effect) {
                    AstKind::CallExpression(effect) => callee_name(&effect.callee),
                    _ => None,
                })
                .unwrap_or("useEffect");
            violations.push((
                added.call.expression.span,
                format!(
                    "An 'addEventListener' in '{method}' should have a corresponding 'removeEventListener' in its cleanup function."
                ),
            ));
        }
        violations.sort_by_key(|(span, _)| *span);
        for (span, message) in violations {
            ctx.diagnostic(OxcDiagnostic::warn(message).with_label(span));
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<WebApiNoLeakedEventListener>();
}
