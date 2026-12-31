//! Which part of an effect some code runs in, and what the `web-api-` parity rules of
//! `@eslint-react/eslint-plugin` that work alike share.

use rustc_hash::FxHashSet;

use oxc_ast::{
    AstKind,
    ast::{Expression, PropertyKey},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};

use super::{
    eslint_react::{
        Definition, ancestors, argument, argument_kind, assignment_target_kind,
        binding_pattern_kind, callee_name, climb_type_expressions, enclosing_function,
        expression_kind, first_definition, is_function, is_same_assignment_target, is_same_node,
        is_type_expression, is_type_or_chain_expression, last_definition, property_key_kind,
        strip_parentheses, unwrap, unwrap_expression,
    },
    js_text::js_text,
};
use crate::context::LintContext;

/// Whether a name reads like an effect hook, `use*Effect`.
fn is_effect_hook_name(name: &str) -> bool {
    name.strip_prefix("use").and_then(|rest| rest.strip_suffix("Effect")).is_some_and(|middle| {
        middle.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
    })
}

/// The nearest ancestor that is not a type assertion or an optional chain.
fn outer_parent<'a>(node: AstKind<'a>, ctx: &LintContext<'a>) -> Option<AstKind<'a>> {
    ancestors(node, ctx).find(|above| !is_type_or_chain_expression(*above))
}

/// Whether the node is the first argument of an effect hook.
pub fn is_effect_setup<'a>(node: AstKind<'a>, ctx: &LintContext<'a>) -> bool {
    let node = unwrap(node);
    let Some(AstKind::CallExpression(call)) = outer_parent(node, ctx) else { return false };
    argument(call, 0).is_some_and(|first| is_same_node(unwrap_expression(first), node))
        && callee_name(&call.callee).is_some_and(is_effect_hook_name)
}

/// Whether the node is what an effect returns to clean up.
pub fn is_effect_cleanup<'a>(node: AstKind<'a>, ctx: &LintContext<'a>) -> bool {
    let node = unwrap(node);
    let Some(function) = enclosing_function(node, ctx) else { return false };
    if !is_effect_setup(function, ctx) {
        return false;
    }
    let is_node =
        |expression: &'a Expression<'a>| is_same_node(unwrap_expression(expression), node);
    // The nearest `return` of the same function
    let statement = ancestors(node, ctx).take_while(|above| !is_function(*above)).find_map(
        |above| match above {
            AstKind::ReturnStatement(statement) => Some(statement),
            _ => None,
        },
    );
    if let Some(statement) = statement {
        return statement.argument.as_ref().is_some_and(is_node);
    }
    // `useEffect(() => () => {})` returns its body
    is_function(node)
        && matches!(function, AstKind::ArrowFunctionExpression(arrow)
            if arrow.body.as_expression().is_some_and(is_node))
}

/// Whether the node is an effect callback or its cleanup.
pub fn is_effect_callback<'a>(node: AstKind<'a>, ctx: &LintContext<'a>) -> bool {
    is_effect_setup(node, ctx) || is_effect_cleanup(node, ctx)
}

/// The effect callback or cleanup that some code is in.
pub fn enclosing_effect_callback<'a>(
    node: AstKind<'a>,
    ctx: &LintContext<'a>,
) -> Option<AstKind<'a>> {
    ancestors(node, ctx).find(|above| is_effect_callback(*above, ctx))
}

/// The parts of a member expression in the shape ESTree gives it.
pub struct Member<'a> {
    pub object: AstKind<'a>,
    pub optional: bool,
    pub property: Property<'a>,
}

#[derive(Clone, Copy)]
pub enum Property<'a> {
    Name(&'a str),
    Private,
    Computed(AstKind<'a>),
}

/// Gives `a.b`, `a[b]` and `a.#b` one shape. The equality checks and the rules call it.
pub fn as_member(node: AstKind) -> Option<Member> {
    Some(match node {
        AstKind::StaticMemberExpression(it) => Member {
            object: AstKind::from_expression(&it.object),
            optional: it.optional,
            property: Property::Name(it.property.name.as_str()),
        },
        AstKind::ComputedMemberExpression(it) => Member {
            object: AstKind::from_expression(&it.object),
            optional: it.optional,
            property: Property::Computed(AstKind::from_expression(&it.expression)),
        },
        AstKind::PrivateFieldExpression(it) => Member {
            object: AstKind::from_expression(&it.object),
            optional: it.optional,
            property: Property::Private,
        },
        _ => return None,
    })
}

/// The text of a string, or of a template without values. `written_key` and the rules call it.
pub fn written_text(node: AstKind) -> Option<String> {
    match node {
        AstKind::StringLiteral(literal) => Some(js_text(literal.value).into_owned()),
        AstKind::TemplateLiteral(template) => {
            template.single_quasi().map(|text| js_text(text).into_owned())
        }
        _ => None,
    }
}

/// The key of a property for `name`, `"name"`, `["name"]` and `[`name`]`.
///
/// The rules call it to find the `capture` and `signal` options.
pub fn written_key(key: &PropertyKey) -> Option<String> {
    match key {
        PropertyKey::StaticIdentifier(name) => Some(name.name.to_string()),
        PropertyKey::StaticStringLiteral(literal) => Some(js_text(literal.value).into_owned()),
        _ => written_text(unwrap_expression(key.as_expression()?)),
    }
}

/// The node that an assignment, a declaration or a class field gives a value.
///
/// @returns `None` for a value that nothing keeps, which the rules report.
pub fn enclosing_assignment_target<'a>(
    node: AstKind<'a>,
    ctx: &LintContext<'a>,
) -> Option<AstKind<'a>> {
    std::iter::once(node).chain(ancestors(node, ctx)).find_map(|above| match above {
        AstKind::VariableDeclarator(it) => Some(Some(binding_pattern_kind(&it.id))),
        AstKind::AssignmentExpression(it) => Some(Some(assignment_target_kind(&it.left, ctx))),
        AstKind::PropertyDefinition(it) => Some(Some(property_key_kind(&it.key, ctx))),
        AstKind::ExportDefaultDeclaration(it) => {
            Some(Some(strip_parentheses(ctx.nodes().kind(it.declaration.node_id()))))
        }
        // ESTree calls a function body a block
        AstKind::FunctionBody(_) | AstKind::BlockStatement(_) | AstKind::Program(_) => Some(None),
        _ => None,
    })?
}

/// Whether the node is `new <name>(…)`.
fn is_new_observer(node: AstKind, name: &str) -> bool {
    let AstKind::NewExpression(new) = node else { return false };
    matches!(unwrap_expression(&new.callee),
        AstKind::IdentifierReference(callee) if callee.name == name)
}

/// The first argument of `useRef(value)` if `call` is such a call.
fn ref_initial_value(node: AstKind<'_>) -> Option<AstKind<'_>> {
    let AstKind::CallExpression(call) = node else { return None };
    if callee_name(&call.callee) != Some("useRef") {
        return None;
    }
    argument(call, 0).map(expression_kind)
}

/// Whether a value leads back to `new <name>(…)`, through variables, refs and members.
fn is_from_observer<'a>(node: AstKind<'a>, name: &str, ctx: &LintContext<'a>) -> bool {
    let mut node = node;
    let mut seen = FxHashSet::default();
    loop {
        node = strip_parentheses(node);
        if let Some(member) = as_member(node) {
            node = member.object;
            continue;
        }
        // `const a = a.b` never ends, and the original crashes on it
        if !seen.insert(node.node_id()) {
            return false;
        }
        let Some(value) = value_of(node, ctx).map(unwrap) else { return false };
        if is_new_observer(value, name) {
            return true;
        }
        if let Some(initial) = ref_initial_value(value) {
            return is_new_observer(unwrap(initial), name);
        }
        if as_member(value).is_none() {
            return false;
        }
        node = value;
    }
}

/// Whether the node is `ref.current`, or a variable that holds it, for the ref `target`.
fn is_current_of<'a>(node: AstKind<'a>, target: AstKind<'a>, ctx: &LintContext<'a>) -> bool {
    let node = strip_parentheses(node);
    let node = if is_type_expression(node) { unwrap(node) } else { node };
    let node = value_of(node, ctx).map_or(node, unwrap);
    as_member(node).is_some_and(|member| {
        matches!(member.property, Property::Name("current"))
            && is_same_assignment_target(member.object, target, ctx)
    })
}

/// What the name of a variable holds, by its first definition.
fn value_of<'a>(node: AstKind<'a>, ctx: &LintContext<'a>) -> Option<AstKind<'a>> {
    first_definition(node, ctx)?.value()
}

/// The function that a local name declares, if it declares one.
fn local_function<'a>(name: AstKind<'a>, ctx: &LintContext<'a>) -> Option<NodeId> {
    let function = unwrap(match last_definition(name, ctx)? {
        // The name of a function expression is no declaration
        Definition::Declaration(node @ AstKind::Function(it)) if it.is_declaration() => node,
        Definition::Variable(it) => AstKind::from_expression(it.init.as_ref()?),
        _ => return None,
    });
    is_function(function).then(|| function.node_id())
}

/// Whether `node` is what `useRef` starts with.
fn is_ref_initial_value<'a>(node: AstKind<'a>, ctx: &LintContext<'a>) -> bool {
    let (child, call) = climb_type_expressions(node, ctx);
    ref_initial_value(call).is_some_and(|initial| is_same_node(initial, child))
}

/// Whether an ancestor makes the node run only sometimes, or more than once.
fn is_call_or_branch(node: AstKind) -> bool {
    matches!(
        node,
        AstKind::CallExpression(_)
            | AstKind::IfStatement(_)
            | AstKind::LogicalExpression(_)
            | AstKind::ConditionalExpression(_)
            | AstKind::ForOfStatement(_)
            | AstKind::SwitchStatement(_)
            | AstKind::WhileStatement(_)
            | AstKind::ForStatement(_)
            | AstKind::ForInStatement(_)
            | AstKind::DoWhileStatement(_)
    )
}

/// The names and messages that tell the observer rules apart.
pub struct ObserverRule {
    /// Name of the class, like `ResizeObserver`.
    pub class: &'static str,
    pub floating: &'static str,
    pub control_flow: &'static str,
    pub cleanup: &'static str,
}

struct Observation<'a> {
    node: AstKind<'a>,
    observer: AstKind<'a>,
    element: Option<AstKind<'a>>,
}

/// Checks that every observer that an effect creates gets disconnected.
///
/// `web-api-no-leaked-intersection-observer` and `web-api-no-leaked-resize-observer` call it once
/// per file.
pub fn check_observers<'a>(rule: &ObserverRule, ctx: &LintContext<'a>) {
    if !ctx.source_text().contains(rule.class) {
        return;
    }
    let report = |message: &'static str, node: AstKind| {
        ctx.diagnostic(OxcDiagnostic::warn(message).with_label(node.span()));
    };
    let mut observers = Vec::new();
    let (mut observes, mut unobserves, mut disconnects) = (Vec::new(), Vec::new(), Vec::new());
    let mut cleanup_functions = FxHashSet::default();

    for node in ctx.nodes() {
        let node = node.kind();
        match node {
            AstKind::CallExpression(call) => {
                let Some(effect) = enclosing_effect_callback(node, ctx) else { continue };
                let callee = unwrap_expression(&call.callee);
                if matches!(callee, AstKind::IdentifierReference(_)) {
                    // A function that the cleanup calls is part of the cleanup
                    if is_effect_cleanup(effect, ctx) {
                        cleanup_functions.extend(local_function(callee, ctx));
                    }
                    continue;
                }
                let (Some(member), Some(method)) = (as_member(callee), callee_name(&call.callee))
                else {
                    continue;
                };
                if !matches!(method, "observe" | "unobserve" | "disconnect")
                    || !is_from_observer(callee, rule.class, ctx)
                {
                    continue;
                }
                let observation = Observation {
                    node,
                    observer: member.object,
                    element: call.arguments.first().map(argument_kind),
                };
                match method {
                    "disconnect" => disconnects.push(observation),
                    "observe" if observation.element.is_some() => observes.push(observation),
                    "unobserve" => unobserves.push(observation),
                    _ => {}
                }
            }
            AstKind::NewExpression(_) if is_new_observer(node, rule.class) => {
                let phase = ancestors(node, ctx)
                    .find(|above| is_function(*above) && is_effect_callback(*above, ctx))
                    .map(|phase| phase.node_id());
                if phase.is_none() && !is_ref_initial_value(node, ctx) {
                    continue;
                }
                match enclosing_assignment_target(node, ctx) {
                    Some(target) => observers.push((target, node, phase)),
                    None => report(rule.floating, node),
                }
            }
            AstKind::ReturnStatement(statement) => {
                if let Some(returned) = &statement.argument
                    && enclosing_function(node, ctx)
                        .is_some_and(|function| is_effect_setup(function, ctx))
                {
                    cleanup_functions.extend(local_function(unwrap_expression(returned), ctx));
                }
            }
            _ => {}
        }
    }

    for (target, observer, phase) in observers {
        let is_same = |used: AstKind<'a>| {
            if phase.is_none() {
                is_current_of(used, target, ctx)
            } else {
                is_same_assignment_target(used, target, ctx)
            }
        };
        // Code in the observer's own callback does not run in the cleanup
        let counts = |node: AstKind<'a>| {
            ancestors(node, ctx).all(|above| !is_same_node(above, observer))
                && ancestors(node, ctx).any(|above| {
                    cleanup_functions.contains(&above.node_id()) || is_effect_cleanup(above, ctx)
                })
        };
        if disconnects.iter().any(|it| counts(it.node) && is_same(it.observer)) {
            continue;
        }
        let matched: Vec<&Observation> =
            observes.iter().filter(|it| is_same(it.observer)).collect();
        let removed: Vec<&Observation> =
            unobserves.iter().filter(|it| is_same(it.observer)).collect();
        let is_dynamic = matched.iter().any(|observation| {
            let phase = phase.or_else(|| {
                enclosing_effect_callback(observation.node, ctx).map(|phase| phase.node_id())
            });
            let found = ancestors(observation.node, ctx)
                .find(|above| is_call_or_branch(*above) || Some(above.node_id()) == phase);
            found.map(|found| found.node_id()) != phase
        });
        if is_dynamic {
            report(rule.control_flow, observer);
            continue;
        }
        for observation in matched {
            let is_removed = removed.iter().any(|it| {
                counts(it.node)
                    && matches!((it.element, observation.element), (Some(a), Some(b))
                        if is_same_assignment_target(a, b, ctx))
            });
            if !is_removed {
                report(rule.cleanup, observation.node);
            }
        }
    }
}

/// The names and messages that tell the timer rules apart.
pub struct TimerRule {
    pub set: &'static str,
    pub clear: &'static str,
    pub expected_id: &'static str,
}

/// Name of the hook that an effect callback belongs to.
fn effect_kind<'a>(callback: AstKind<'a>, ctx: &LintContext<'a>) -> &'a str {
    match outer_parent(unwrap(callback), ctx) {
        Some(AstKind::CallExpression(call)) => callee_name(&call.callee).unwrap_or("useEffect"),
        _ => "useEffect",
    }
}

/// Checks that every timer that an effect starts gets cleared.
///
/// `web-api-no-leaked-interval` and `web-api-no-leaked-timeout` call it once per file.
pub fn check_timers(rule: &TimerRule, ctx: &LintContext<'_>) {
    if !ctx.source_text().contains(rule.set) {
        return;
    }
    let mut started = Vec::new();
    let mut cleared = Vec::new();
    for node in ctx.nodes() {
        let AstKind::CallExpression(call) = node.kind() else { continue };
        let Some(name) = callee_name(&call.callee) else { continue };
        if name != rule.set && name != rule.clear {
            continue;
        }
        let Some(callback) = enclosing_effect_callback(node.kind(), ctx) else { continue };
        if name == rule.clear {
            cleared.extend(call.arguments.first().map(argument_kind));
            continue;
        }
        match enclosing_assignment_target(node.kind(), ctx) {
            Some(target) => started.push((target, call.span, effect_kind(callback, ctx))),
            None => ctx.diagnostic(OxcDiagnostic::warn(rule.expected_id).with_label(call.span)),
        }
    }
    for (target, span, kind) in started {
        if !cleared.iter().any(|&id| is_same_assignment_target(target, id, ctx)) {
            report_uncleared(rule, span, kind, ctx);
        }
    }
}

/// Reports a timer that no cleanup clears. `check_timers` calls it.
fn report_uncleared(rule: &TimerRule, span: Span, kind: &str, ctx: &LintContext) {
    let TimerRule { set, clear, .. } = rule;
    ctx.diagnostic(
        OxcDiagnostic::warn(format!(
            "A '{set}' created in '{kind}' must be cleared with '{clear}' in the cleanup function."
        ))
        .with_label(span),
    );
}
