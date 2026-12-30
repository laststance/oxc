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
use oxc_semantic::{NodeId, SymbolId};
use oxc_span::{GetSpan, Span};

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        eslint_react_dom::{
            Definition, Projection, Variable, argument, callee_name, definition, es_parent,
            find_parent, find_variable, is_function, resolve_definition, unwrap, unwrap_expression,
        },
        eslint_react_dom_static_value::{Value, static_value},
        eslint_react_dom_web_api::{
            Member, Property, as_member, is_effect_callback, is_effect_setup, is_equal,
            is_provenance_equal, skip_parentheses, spread_node, unwrap_id,
        },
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
    call: &'a CallExpression<'a>,
    node: NodeId,
    callee: AstKind<'a>,
    /// The call of the effect hook.
    effect: Option<NodeId>,
    function: Option<NodeId>,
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

/// The variable that a name means, if it is declared in the file.
fn symbol_of(ctx: &LintContext, name: &str, at: NodeId) -> Option<SymbolId> {
    match find_variable(ctx, name, at)? {
        Variable::Declared(symbol) => Some(symbol),
        Variable::Global(_) => None,
    }
}

/// What the variable behind an identifier stands for. The signal, option and callee lookups call it.
fn resolve<'a>(
    ctx: &LintContext<'a>,
    node: AstKind<'a>,
    which: Definition,
    projection: Projection,
) -> Option<AstKind<'a>> {
    let AstKind::IdentifierReference(name) = node else { return None };
    let symbol = symbol_of(ctx, &name.name, name.node_id.get())?;
    resolve_definition(ctx, symbol, which, projection)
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
fn cleanup_callee<'a>(ctx: &LintContext<'a>, call: &'a CallExpression<'a>) -> Option<Callee> {
    let callee = unwrap_expression(&call.callee);
    if let AstKind::IdentifierReference(name) = callee {
        let function = resolve(ctx, callee, Definition::Last, Projection::Value)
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
    let value = resolve(ctx, object, Definition::Last, Projection::Value)?;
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
fn is_signal_binding<'a>(ctx: &LintContext<'a>, name: &str, at: NodeId) -> bool {
    let Some(declaration) =
        symbol_of(ctx, name, at).and_then(|symbol| definition(ctx, symbol, Definition::Last))
    else {
        return false;
    };
    let AstKind::VariableDeclarator(declarator) = ctx.nodes().kind(declaration) else {
        return false;
    };
    let BindingPattern::ObjectPattern(pattern) = &declarator.id else { return false };
    pattern
        .properties
        .iter()
        .find(|property| {
            matches!(&property.key, PropertyKey::StaticIdentifier(key) if key.name == "signal")
        })
        .is_some_and(|property| {
            matches!(&property.value, BindingPattern::BindingIdentifier(id) if id.name == name)
        })
}

/// `new AbortController()`, which `is_signal` accepts behind `const { signal } = …`.
fn is_new_abort_controller(node: AstKind) -> bool {
    matches!(node, AstKind::NewExpression(new)
        if matches!(unwrap_expression(&new.callee),
            AstKind::IdentifierReference(callee) if callee.name == "AbortController"))
}

/// What an identifier comes from, following names until something else.
fn origin_chain<'a>(ctx: &LintContext<'a>, node: AstKind<'a>) -> Option<AstKind<'a>> {
    let mut current = node;
    let mut seen = FxHashSet::default();
    for _ in 0..32 {
        if !matches!(current, AstKind::IdentifierReference(_)) {
            return Some(current);
        }
        if !seen.insert(current.node_id()) {
            return None;
        }
        current = unwrap(resolve(ctx, current, Definition::First, Projection::Origin)?);
    }
    (!matches!(current, AstKind::IdentifierReference(_))).then_some(current)
}

/// Whether the `signal` option holds a signal that can remove the listener.
fn is_signal<'a>(ctx: &LintContext<'a>, value: AstKind<'a>) -> bool {
    let mut node = skip_parentheses(value);
    let mut seen = FxHashSet::default();
    loop {
        if !seen.insert(node.node_id()) {
            return false;
        }
        if as_member(node).is_some() {
            return true;
        }
        let AstKind::IdentifierReference(name) = node else { return false };
        let Some(value) = resolve(ctx, node, Definition::First, Projection::Origin).map(unwrap)
        else {
            return false;
        };
        // A parameter
        if is_function(value) {
            return true;
        }
        if is_signal_binding(ctx, &name.name, name.node_id.get()) {
            let source = if matches!(value, AstKind::IdentifierReference(_)) {
                origin_chain(ctx, value)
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
fn listener_options<'a>(ctx: &LintContext<'a>, node: AstKind<'a>) -> (bool, bool) {
    let mut node = skip_parentheses(node);
    if matches!(node, AstKind::IdentifierReference(_)) {
        match resolve(ctx, node, Definition::First, Projection::Value).map(skip_parentheses) {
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
                    if is_signal(ctx, AstKind::from_expression(value)));
            (capture, has_signal)
        }
        _ => (false, false),
    }
}

/// `object` in `object.addEventListener` of a module from React Native.
fn is_react_native<'a>(ctx: &LintContext<'a>, callee: AstKind<'a>) -> bool {
    let Some(member) = as_member(callee) else { return false };
    let AstKind::IdentifierReference(object) = skip_parentheses(member.object) else {
        return false;
    };
    let name = object.name.as_str();
    ["react_native", "reactnative", "rn"].contains(&name.to_lowercase().as_str())
        || import_source_of(ctx, name, object.node_id.get())
            .is_some_and(|source| source.starts_with("react-native"))
}

/// The arguments of the `require` behind `require("a").b`.
fn require_argument<'a>(node: AstKind<'a>) -> Option<&'a Expression<'a>> {
    let node = unwrap(node);
    if let AstKind::CallExpression(call) = node {
        return matches!(unwrap_expression(&call.callee),
            AstKind::IdentifierReference(callee) if callee.name == "require")
        .then(|| argument(call, 0))
        .flatten();
    }
    require_argument(as_member(node)?.object)
}

/// The module that a name was imported or required from, following renames.
fn import_source_of<'a>(ctx: &LintContext<'a>, name: &'a str, at: NodeId) -> Option<&'a str> {
    let mut name = name;
    let mut seen = FxHashSet::default();
    while seen.insert(name) {
        let declaration = definition(ctx, symbol_of(ctx, name, at)?, Definition::Last)?;
        match ctx.nodes().kind(declaration) {
            AstKind::VariableDeclarator(declarator) if declarator.init.is_some() => {
                let init = unwrap(AstKind::from_expression(declarator.init.as_ref()?));
                if let Some(member) = as_member(init)
                    && let AstKind::IdentifierReference(object) = skip_parentheses(member.object)
                {
                    name = object.name.as_str();
                } else if let AstKind::IdentifierReference(other) = init {
                    name = other.name.as_str();
                } else {
                    return match require_argument(init)?.without_parentheses() {
                        Expression::StringLiteral(source) => source.value.as_str(),
                        _ => None,
                    };
                }
            }
            _ => {
                return match ctx.nodes().parent_kind(declaration) {
                    AstKind::ImportDeclaration(import) => import.source.value.as_str(),
                    _ => None,
                };
            }
        }
    }
    None
}

/// `window`, `globalThis` or `self`.
fn is_global_object(node: AstKind) -> bool {
    matches!(skip_parentheses(node), AstKind::IdentifierReference(name)
        if matches!(name.name.as_str(), "window" | "globalThis" | "self"))
}

/// `a.b`, `a["b"]` and `a[`b`]` all read `b`.
fn static_property(member: &Member) -> Option<String> {
    match member.property {
        Property::Name(name) => Some(name.to_string()),
        Property::Private(_) => None,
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
    ctx: &LintContext<'a>,
    added: &Entry<'a>,
    removed: &Entry<'a>,
    cleanup_callees: &FxHashMap<NodeId, CleanupCallees>,
) -> bool {
    if !added.call.is_setup
        || !is_same_target(added.call.callee, removed.call.callee)
        || !is_same_expression(added.listener, removed.listener, &is_equal)
        || !is_same_expression(added.event, removed.event, &|a, b| is_provenance_equal(ctx, a, b))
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
    callees.functions.contains(&function)
        || function_name(ctx, function).is_some_and(|name| callees.names.contains(name))
}

/// The name that a function goes by, if it is a plain name.
fn function_name<'a>(ctx: &LintContext<'a>, mut function: NodeId) -> Option<&'a str> {
    loop {
        let kind = ctx.nodes().kind(function);
        if let AstKind::Function(function) = kind
            && let Some(id) = &function.id
        {
            return Some(id.name.as_str());
        }
        let span = kind.span();
        let is_function_node =
            |expression: &Expression| expression.without_parentheses().span() == span;
        let parent = es_parent(ctx, function)?;
        match parent.kind() {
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
            | AstKind::TSTypeAssertion(_) => function = parent.id(),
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
            let callback =
                find_parent(ctx, node.id(), |parent| is_effect_callback(ctx, parent.id()))?.id();
            let is_setup = is_effect_setup(ctx, callback);
            let setup = if is_setup {
                Some(callback)
            } else {
                find_parent(ctx, callback, |parent| is_function(parent.kind()))
                    .map(|parent| parent.id())
            };
            Some(Call {
                call,
                node: node.id(),
                callee: unwrap_expression(&call.callee),
                effect: setup
                    .and_then(|setup| es_parent(ctx, unwrap_id(ctx, setup)))
                    .map(|effect| effect.id()),
                function: find_parent(ctx, node.id(), |parent| is_function(parent.kind()))
                    .map(|parent| parent.id()),
                is_setup,
            })
        })
        .collect()
}

impl Rule for WebApiNoLeakedEventListener {
    fn run_once<'a>(&self, ctx: &LintContext<'a>) {
        let text = ctx.source_text();
        if !text.contains("addEventListener")
            || !lazy_regex::regex!(r"use(?-u:\w)*Effect").is_match(text)
        {
            return;
        }
        let mut entries = Vec::new();
        let mut cleanup_callees: FxHashMap<NodeId, CleanupCallees> = FxHashMap::default();
        for call in effect_calls(ctx) {
            let name = callee_name(call.call);
            let is_add = name == Some("addEventListener");
            if !is_add && name != Some("removeEventListener") {
                if !call.is_setup
                    && let Some(effect) = call.effect
                    && let Some(callee) = cleanup_callee(ctx, call.call)
                {
                    let callees = cleanup_callees.entry(effect).or_default();
                    match callee {
                        Callee::Function(function) => callees.functions.insert(function),
                        Callee::Name(name) => callees.names.insert(name),
                    };
                }
                continue;
            }
            if is_add && is_react_native(ctx, call.callee) {
                continue;
            }
            let [event, listener, rest @ ..] = call.call.arguments.as_slice() else { continue };
            let (capture, has_signal) = match rest.first() {
                // `...options` is not a value the original reads
                Some(Argument::SpreadElement(_)) | None => (false, false),
                Some(options) => {
                    listener_options(ctx, AstKind::from_expression(options.to_expression()))
                }
            };
            let (event, listener) = (spread_node(event), spread_node(listener));
            entries.push((is_add, Entry { call, event, listener, capture, has_signal }));
        }

        let mut violations: Vec<(Span, String)> = Vec::new();
        for (is_add, entry) in &entries {
            if !entry.has_signal && is_function(skip_parentheses(entry.listener)) {
                let method = if *is_add { "addEventListener" } else { "removeEventListener" };
                violations.push((
                    skip_parentheses(entry.listener).span(),
                    format!("A/an '{method}' should not have an inline listener function."),
                ));
            }
        }
        for (_, added) in entries.iter().filter(|(is_add, entry)| *is_add && !entry.has_signal) {
            let is_removed = entries
                .iter()
                .filter(|(is_add, _)| !is_add)
                .any(|(_, removed)| removes(ctx, added, removed, &cleanup_callees));
            if is_removed {
                continue;
            }
            let method = added
                .call
                .effect
                .and_then(|effect| match ctx.nodes().kind(effect) {
                    AstKind::CallExpression(effect) => callee_name(effect),
                    _ => None,
                })
                .unwrap_or("useEffect");
            violations.push((
                ctx.nodes().kind(added.call.node).span(),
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
