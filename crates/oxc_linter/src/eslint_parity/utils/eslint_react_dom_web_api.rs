//! Helpers of the `web-api-` parity rules: which part of an effect some code runs in, and whether
//! two expressions name the same thing.
//!
//! They port `isUseEffectSetupCallback`, `Compare.isEqual` and `isAssignmentTargetEqual` of
//! `@eslint-react`.

use rustc_hash::FxHashSet;

use oxc_ast::{
    AstKind,
    ast::{
        Argument, AssignmentTarget, BindingPattern, ExportDefaultDeclarationKind, PropertyKey,
        TemplateLiteral,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_semantic::{AstNode, NodeId};
use oxc_span::{GetSpan, Span};

use super::{
    eslint_react_dom::{
        Definition, Projection, Variable, callee_name, definition, es_parent, find_parent,
        find_variable, is_function, is_type_expression, resolve_definition, resolve_value, unwrap,
    },
    eslint_react_dom_static_value::static_node_value,
};
use crate::context::LintContext;

/// The node behind type assertions, parentheses and optional chains.
pub fn unwrap_id(ctx: &LintContext, id: NodeId) -> NodeId {
    unwrap(ctx.nodes().kind(id)).node_id()
}

/// Whether a name reads like an effect hook, `use*Effect`.
fn is_effect_hook_name(name: &str) -> bool {
    name.strip_prefix("use").and_then(|rest| rest.strip_suffix("Effect")).is_some_and(|middle| {
        middle.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
    })
}

/// The nearest ancestor that is not a type assertion or an optional chain.
fn outer_parent<'c, 'a>(ctx: &'c LintContext<'a>, id: NodeId) -> Option<AstKind<'a>> {
    find_parent(ctx, id, |parent| {
        !is_type_expression(parent.kind()) && !matches!(parent.kind(), AstKind::ChainExpression(_))
    })
    .map(|parent| parent.kind())
}

/// Whether the node is the first argument of an effect hook.
pub fn is_effect_setup(ctx: &LintContext, id: NodeId) -> bool {
    let id = unwrap_id(ctx, id);
    let Some(AstKind::CallExpression(call)) = outer_parent(ctx, id) else { return false };
    call.arguments.first().is_some_and(|first| {
        first
            .as_expression()
            .is_some_and(|first| unwrap(AstKind::from_expression(first)).node_id() == id)
    }) && callee_name(call).is_some_and(is_effect_hook_name)
}

/// Whether the node is what an effect returns to clean up.
pub fn is_effect_cleanup(ctx: &LintContext, id: NodeId) -> bool {
    let id = unwrap_id(ctx, id);
    let Some(function) = find_parent(ctx, id, |parent| is_function(parent.kind())) else {
        return false;
    };
    if !is_effect_setup(ctx, function.id()) {
        return false;
    }
    // The nearest `return` of the same function
    let mut current = id;
    while let Some(parent) = es_parent(ctx, current) {
        if is_function(parent.kind()) {
            break;
        }
        if let AstKind::ReturnStatement(statement) = parent.kind() {
            return statement.argument.as_ref().is_some_and(|argument| {
                unwrap(AstKind::from_expression(argument)).node_id() == id
            });
        }
        current = parent.id();
    }
    // `useEffect(() => () => {})` returns its body
    is_function(ctx.nodes().kind(id))
        && matches!(function.kind(), AstKind::ArrowFunctionExpression(arrow)
        if arrow.body.as_expression().is_some_and(|body| {
            unwrap(AstKind::from_expression(body)).node_id() == id
        }))
}

/// Whether the node is an effect callback or its cleanup.
pub fn is_effect_callback(ctx: &LintContext, id: NodeId) -> bool {
    is_effect_setup(ctx, id) || is_effect_cleanup(ctx, id)
}

/// The names that ESTree writes as `Identifier`.
fn identifier_name<'a>(node: AstKind<'a>) -> Option<&'a str> {
    match node {
        AstKind::IdentifierReference(it) => Some(it.name.as_str()),
        AstKind::BindingIdentifier(it) => Some(it.name.as_str()),
        AstKind::IdentifierName(it) => Some(it.name.as_str()),
        _ => None,
    }
}

/// The parts of a member expression in the shape ESTree gives it.
pub struct Member<'a> {
    pub object: AstKind<'a>,
    pub computed: bool,
    pub optional: bool,
    pub property: Property<'a>,
}

#[derive(Clone, Copy)]
pub enum Property<'a> {
    Name(&'a str),
    Private(&'a str),
    Computed(AstKind<'a>),
}

/// Gives `a.b`, `a[b]` and `a.#b` one shape. The equality checks and the rules call it.
pub fn as_member(node: AstKind) -> Option<Member> {
    Some(match node {
        AstKind::StaticMemberExpression(it) => Member {
            object: AstKind::from_expression(&it.object),
            computed: false,
            optional: it.optional,
            property: Property::Name(it.property.name.as_str()),
        },
        AstKind::ComputedMemberExpression(it) => Member {
            object: AstKind::from_expression(&it.object),
            computed: true,
            optional: it.optional,
            property: Property::Computed(AstKind::from_expression(&it.expression)),
        },
        AstKind::PrivateFieldExpression(it) => Member {
            object: AstKind::from_expression(&it.object),
            computed: false,
            optional: it.optional,
            property: Property::Private(it.field.name.as_str()),
        },
        _ => return None,
    })
}

/// Drops the parentheses that ESTree does not have.
pub fn skip_parentheses(mut node: AstKind) -> AstKind {
    while let AstKind::ParenthesizedExpression(it) = node {
        node = AstKind::from_expression(&it.expression);
    }
    node
}

/// Drops parentheses and type assertions before two nodes are compared.
fn without_types(node: AstKind) -> AstKind {
    let node = skip_parentheses(node);
    if is_type_expression(node) { unwrap(node) } else { node }
}

/// The text parts of a template literal. `is_equal` compares them.
fn template_raw<'a>(template: &TemplateLiteral<'a>) -> impl Iterator<Item = &'a str> {
    template.quasis.iter().map(|quasi| quasi.value.raw.as_str())
}

/// Whether two literals hold the same value, or `None` if one is not a literal.
fn same_literal(a: AstKind, b: AstKind) -> Option<bool> {
    let is_literal = |node: AstKind| {
        matches!(
            node,
            AstKind::StringLiteral(_)
                | AstKind::NumericLiteral(_)
                | AstKind::BooleanLiteral(_)
                | AstKind::NullLiteral(_)
                | AstKind::BigIntLiteral(_)
                | AstKind::RegExpLiteral(_)
        )
    };
    if !is_literal(a) || !is_literal(b) {
        return None;
    }
    Some(match (a, b) {
        (AstKind::StringLiteral(a), AstKind::StringLiteral(b)) => a.value == b.value,
        #[expect(clippy::float_cmp, reason = "this is JavaScript `===`")]
        (AstKind::NumericLiteral(a), AstKind::NumericLiteral(b)) => a.value == b.value,
        (AstKind::BooleanLiteral(a), AstKind::BooleanLiteral(b)) => a.value == b.value,
        (AstKind::NullLiteral(_), AstKind::NullLiteral(_)) => true,
        (AstKind::BigIntLiteral(a), AstKind::BigIntLiteral(b)) => a.value == b.value,
        (AstKind::RegExpLiteral(a), AstKind::RegExpLiteral(b)) => {
            a.regex.pattern.text == b.regex.pattern.text && a.regex.flags == b.regex.flags
        }
        _ => false,
    })
}

/// `Compare.isEqual`: whether two expressions are written the same way, type assertions aside.
pub fn is_equal(a: AstKind, b: AstKind) -> bool {
    let (a, b) = (without_types(a), without_types(b));
    if a.node_id() == b.node_id() {
        return true;
    }
    if let Some(same) = same_literal(a, b) {
        return same;
    }
    if let (Some(a), Some(b)) = (identifier_name(a), identifier_name(b)) {
        return a == b;
    }
    if let (Some(a), Some(b)) = (as_member(a), as_member(b)) {
        return a.computed == b.computed
            && a.optional == b.optional
            && match (a.property, b.property) {
                (Property::Name(a), Property::Name(b))
                | (Property::Private(a), Property::Private(b)) => a == b,
                (Property::Computed(a), Property::Computed(b)) => is_equal(a, b),
                _ => false,
            }
            && is_equal(a.object, b.object);
    }
    let all_equal = |a: &[Argument], b: &[Argument]| {
        a.len() == b.len()
            && a.iter().zip(b).all(|(a, b)| match (a.as_expression(), b.as_expression()) {
                (Some(a), Some(b)) => {
                    is_equal(AstKind::from_expression(a), AstKind::from_expression(b))
                }
                _ => false,
            })
    };
    match (a, b) {
        (AstKind::TemplateLiteral(a), AstKind::TemplateLiteral(b)) => {
            template_raw(a).eq(template_raw(b))
                && a.expressions.len() == b.expressions.len()
                && a.expressions.iter().zip(&b.expressions).all(|(a, b)| {
                    is_equal(AstKind::from_expression(a), AstKind::from_expression(b))
                })
        }
        (AstKind::PrivateIdentifier(a), AstKind::PrivateIdentifier(b)) => a.name == b.name,
        (AstKind::ChainExpression(_), AstKind::ChainExpression(_)) => {
            is_equal(unwrap(a), unwrap(b))
        }
        (AstKind::CallExpression(a), AstKind::CallExpression(b)) => {
            a.optional == b.optional
                && all_equal(&a.arguments, &b.arguments)
                && is_equal(
                    AstKind::from_expression(&a.callee),
                    AstKind::from_expression(&b.callee),
                )
        }
        (AstKind::ThisExpression(_), AstKind::ThisExpression(_)) => true,
        _ => false,
    }
}

/// The variable of a name that is used at `node`.
fn binding<'a>(ctx: &LintContext<'a>, node: AstKind<'a>) -> Option<Variable<'a>> {
    find_variable(ctx, identifier_name(node)?, node.node_id())
}

/// The `for (const a of list)` that declares a variable.
fn for_of_loop<'a>(
    ctx: &LintContext<'a>,
    variable: Variable,
) -> Option<&'a oxc_ast::ast::ForOfStatement<'a>> {
    let Variable::Declared(symbol) = variable else { return None };
    let declarator = ctx.scoping().symbol_declarations(symbol).next()?;
    let declaration = ctx.nodes().parent_id(declarator);
    if !matches!(ctx.nodes().kind(declaration), AstKind::VariableDeclaration(_)) {
        return None;
    }
    match ctx.nodes().parent_kind(declaration) {
        AstKind::ForOfStatement(statement) => Some(statement),
        _ => None,
    }
}

/// Two parameters in the same place of two callbacks of the same function are the same value.
fn same_callback_parameter<'a>(
    ctx: &LintContext<'a>,
    (a, variable_a): (&str, Variable),
    (b, variable_b): (&str, Variable),
) -> Option<bool> {
    let origin = |variable: Variable| match variable {
        Variable::Declared(symbol) => {
            resolve_definition(ctx, symbol, Definition::First, Projection::Origin)
        }
        Variable::Global(_) => None,
    };
    let (a_function, b_function) = (origin(variable_a)?, origin(variable_b)?);
    if !is_function(a_function) || !is_function(b_function) {
        return None;
    }
    let callee = |function: AstKind<'a>| match es_parent(ctx, function.node_id())?.kind() {
        AstKind::CallExpression(call) => Some(AstKind::from_expression(&call.callee)),
        _ => None,
    };
    let (a_callee, b_callee) = (callee(a_function)?, callee(b_function)?);
    if !is_equal(a_callee, b_callee) {
        return Some(false);
    }
    let position = |function: AstKind, name: &str| {
        let params = match function {
            AstKind::Function(function) => &function.params,
            AstKind::ArrowFunctionExpression(arrow) => &arrow.params,
            _ => return None,
        };
        params.items.iter().position(|param| {
            param.initializer.is_none()
                && param.pattern.get_identifier_name().is_some_and(|it| it == name)
        })
    };
    let (a, b) = (position(a_function, a), position(b_function, b));
    Some(a.is_some() && a == b)
}

/// The function or class body that decides what `this` means.
fn this_owner(ctx: &LintContext, id: NodeId) -> Option<NodeId> {
    find_parent(ctx, id, |parent| {
        matches!(parent.kind(), AstKind::ClassBody(_) | AstKind::Program(_))
            || matches!(parent.kind(), AstKind::Function(_)) && is_function(parent.kind())
    })
    .map(|parent| parent.id())
}

/// `isProvenanceEqual`: whether two expressions stand for the same value.
pub fn is_provenance_equal<'a>(ctx: &LintContext<'a>, a: AstKind<'a>, b: AstKind<'a>) -> bool {
    let chain_free = |node: AstKind<'a>| {
        let node = without_types(node);
        if matches!(node, AstKind::ChainExpression(_)) { unwrap(node) } else { node }
    };
    let (a, b) = (chain_free(a), chain_free(b));
    if a.node_id() == b.node_id() {
        return true;
    }
    if let Some(same) = same_literal(a, b) {
        return same;
    }
    if let (Some(a_name), Some(b_name)) = (identifier_name(a), identifier_name(b)) {
        let (Some(a), Some(b)) = (binding(ctx, a), binding(ctx, b)) else { return false };
        if let Some(same) = same_callback_parameter(ctx, (a_name, a), (b_name, b)) {
            return same;
        }
        if let (Some(a_loop), Some(b_loop)) = (for_of_loop(ctx, a), for_of_loop(ctx, b)) {
            if std::mem::discriminant(&a_loop.left) != std::mem::discriminant(&b_loop.left)
                || !is_equal(
                    AstKind::from_expression(&a_loop.right),
                    AstKind::from_expression(&b_loop.right),
                )
            {
                return false;
            }
            return a_loop.span != b_loop.span || a == b;
        }
        return a == b;
    }
    if let (Some(a), Some(b)) = (as_member(a), as_member(b)) {
        return a.computed == b.computed
            && a.optional == b.optional
            && match (a.property, b.property) {
                (Property::Name(a), Property::Name(b))
                | (Property::Private(a), Property::Private(b)) => a == b,
                (Property::Computed(a), Property::Computed(b)) => is_provenance_equal(ctx, a, b),
                _ => false,
            }
            && is_provenance_equal(ctx, a.object, b.object);
    }
    if matches!((a, b), (AstKind::ThisExpression(_), AstKind::ThisExpression(_))) {
        return this_owner(ctx, a.node_id()) == this_owner(ctx, b.node_id());
    }
    match (static_node_value(a, ctx), static_node_value(b, ctx)) {
        (Some(a), Some(b)) => a.is_strictly_equal(&b),
        _ => false,
    }
}

/// Whether two targets of an assignment, or a target and a use of it, name the same place.
pub fn is_assignment_target_equal<'a>(
    ctx: &LintContext<'a>,
    a: AstKind<'a>,
    b: AstKind<'a>,
) -> bool {
    let (a, b) = (without_types(a), without_types(b));
    if identifier_name(a).is_some() && identifier_name(b).is_some() {
        return is_provenance_equal(ctx, a, b);
    }
    is_equal(a, b) || is_provenance_equal(ctx, a, b)
}

/// The left side of an assignment as a node.
fn target_node<'a>(left: &'a AssignmentTarget<'a>) -> AstKind<'a> {
    match left {
        AssignmentTarget::AssignmentTargetIdentifier(it) => AstKind::IdentifierReference(it),
        AssignmentTarget::TSAsExpression(it) => AstKind::TSAsExpression(it),
        AssignmentTarget::TSSatisfiesExpression(it) => AstKind::TSSatisfiesExpression(it),
        AssignmentTarget::TSNonNullExpression(it) => AstKind::TSNonNullExpression(it),
        AssignmentTarget::TSTypeAssertion(it) => AstKind::TSTypeAssertion(it),
        AssignmentTarget::ComputedMemberExpression(it) => AstKind::ComputedMemberExpression(it),
        AssignmentTarget::StaticMemberExpression(it) => AstKind::StaticMemberExpression(it),
        AssignmentTarget::PrivateFieldExpression(it) => AstKind::PrivateFieldExpression(it),
        AssignmentTarget::ArrayAssignmentTarget(it) => AstKind::ArrayAssignmentTarget(it),
        AssignmentTarget::ObjectAssignmentTarget(it) => AstKind::ObjectAssignmentTarget(it),
    }
}

/// The node that an assignment, a declaration or a class field gives a value.
///
/// @returns `None` for a value that nothing keeps, which the rules report.
pub fn enclosing_assignment_target<'a>(ctx: &LintContext<'a>, id: NodeId) -> Option<AstKind<'a>> {
    let mut current = id;
    loop {
        match ctx.nodes().kind(current) {
            AstKind::VariableDeclarator(declarator) => {
                return Some(match &declarator.id {
                    BindingPattern::BindingIdentifier(it) => AstKind::BindingIdentifier(it),
                    BindingPattern::ObjectPattern(it) => AstKind::ObjectPattern(it),
                    BindingPattern::ArrayPattern(it) => AstKind::ArrayPattern(it),
                    BindingPattern::AssignmentPattern(it) => AstKind::AssignmentPattern(it),
                });
            }
            AstKind::AssignmentExpression(assignment) => {
                return Some(target_node(&assignment.left));
            }
            AstKind::PropertyDefinition(property) => {
                return Some(match &property.key {
                    PropertyKey::StaticIdentifier(it) => AstKind::IdentifierName(it),
                    PropertyKey::PrivateIdentifier(it) => AstKind::PrivateIdentifier(it),
                    PropertyKey::StaticStringLiteral(it) => AstKind::StringLiteral(it),
                    PropertyKey::StaticNumericLiteral(it) => AstKind::NumericLiteral(it),
                    PropertyKey::StaticBigIntLiteral(it) => AstKind::BigIntLiteral(it),
                    key => AstKind::from_expression(key.as_expression()?),
                });
            }
            AstKind::ExportDefaultDeclaration(export) => {
                return match &export.declaration {
                    ExportDefaultDeclarationKind::FunctionDeclaration(it) => {
                        Some(AstKind::Function(it))
                    }
                    ExportDefaultDeclarationKind::ClassDeclaration(it) => Some(AstKind::Class(it)),
                    declaration => declaration.as_expression().map(AstKind::from_expression),
                };
            }
            // ESTree calls a function body a block
            AstKind::FunctionBody(_) | AstKind::BlockStatement(_) | AstKind::Program(_) => {
                return None;
            }
            _ => current = es_parent(ctx, current)?.id(),
        }
    }
}

/// Whether the node is `new <name>(…)`.
fn is_new_observer(node: AstKind, name: &str) -> bool {
    let AstKind::NewExpression(new) = node else { return false };
    matches!(unwrap(AstKind::from_expression(&new.callee)),
        AstKind::IdentifierReference(callee) if callee.name == name)
}

/// The first argument of `useRef(value)` if `call` is such a call.
fn ref_initial_value<'a>(node: AstKind<'a>) -> Option<AstKind<'a>> {
    let AstKind::CallExpression(call) = node else { return None };
    if callee_name(call) != Some("useRef") {
        return None;
    }
    call.arguments.first()?.as_expression().map(AstKind::from_expression)
}

/// Whether a value leads back to `new <name>(…)`, through variables, refs and members.
fn is_from_observer<'a>(ctx: &LintContext<'a>, node: AstKind<'a>, name: &str, depth: u8) -> bool {
    // `const a = a.b` recurses without end, and the original crashes on it
    if depth > 32 {
        return false;
    }
    let node = skip_parentheses(node);
    if let Some(member) = as_member(node) {
        return is_from_observer(ctx, member.object, name, depth + 1);
    }
    let AstKind::IdentifierReference(identifier) = node else { return false };
    let Some(value) = resolve_value(ctx, &identifier.name, identifier.node_id.get()) else {
        return false;
    };
    let value = unwrap(value);
    if is_new_observer(value, name) {
        return true;
    }
    if let Some(initial) = ref_initial_value(value) {
        return is_new_observer(unwrap(initial), name);
    }
    as_member(value).is_some() && is_from_observer(ctx, value, name, depth + 1)
}

/// Whether the node is `ref.current`, or a variable that holds it, for the ref `target`.
fn is_current_of<'a>(ctx: &LintContext<'a>, node: AstKind<'a>, target: AstKind<'a>) -> bool {
    let mut node = without_types(node);
    if let AstKind::IdentifierReference(identifier) = node
        && let Some(value) = resolve_value(ctx, &identifier.name, identifier.node_id.get())
    {
        node = unwrap(value);
    }
    as_member(node).is_some_and(|member| {
        !member.computed
            && matches!(member.property, Property::Name("current"))
            && is_assignment_target_equal(ctx, member.object, target)
    })
}

/// The function that a local name declares, if it declares one.
fn local_function<'a>(ctx: &LintContext<'a>, name: &str, at: NodeId) -> Option<NodeId> {
    let Variable::Declared(symbol) = find_variable(ctx, name, at)? else { return None };
    let function = match ctx.nodes().kind(definition(ctx, symbol, Definition::Last)?) {
        node @ AstKind::Function(function) if function.is_function_declaration() => node,
        AstKind::VariableDeclarator(declarator) => {
            unwrap(AstKind::from_expression(declarator.init.as_ref()?))
        }
        _ => return None,
    };
    is_function(function).then(|| function.node_id())
}

/// Whether `node` is what `useRef` starts with.
fn is_ref_initial_value(ctx: &LintContext, id: NodeId) -> bool {
    let mut child = id;
    let Some(mut parent) = es_parent(ctx, id) else { return false };
    while is_type_expression(parent.kind()) {
        child = parent.id();
        let Some(next) = es_parent(ctx, child) else { return false };
        parent = next;
    }
    ref_initial_value(parent.kind())
        .is_some_and(|initial| skip_parentheses(initial).node_id() == child)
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
    node: NodeId,
    observer: AstKind<'a>,
    element: Option<AstKind<'a>>,
}

/// Checks that every observer that an effect creates gets disconnected.
///
/// `web-api-no-leaked-intersection-observer` and `web-api-no-leaked-resize-observer` call it once
/// per file.
pub fn check_observers<'a>(ctx: &LintContext<'a>, rule: &ObserverRule) {
    if !ctx.source_text().contains(rule.class) {
        return;
    }
    let report = |message: &'static str, node: NodeId| {
        let span = ctx.nodes().kind(node).span();
        ctx.diagnostic(OxcDiagnostic::warn(message).with_label(span));
    };
    let mut observers = Vec::new();
    let (mut observes, mut unobserves, mut disconnects) = (Vec::new(), Vec::new(), Vec::new());
    let mut cleanup_functions = FxHashSet::default();

    for node in ctx.nodes() {
        match node.kind() {
            AstKind::CallExpression(call) => {
                let Some(effect) =
                    find_parent(ctx, node.id(), |parent| is_effect_callback(ctx, parent.id()))
                else {
                    continue;
                };
                let callee = unwrap(AstKind::from_expression(&call.callee));
                if let AstKind::IdentifierReference(name) = callee {
                    // A function that the cleanup calls is part of the cleanup
                    if is_effect_cleanup(ctx, effect.id())
                        && let Some(function) = local_function(ctx, &name.name, node.id())
                    {
                        cleanup_functions.insert(function);
                    }
                    continue;
                }
                let (Some(member), Some(method)) = (as_member(callee), callee_name(call)) else {
                    continue;
                };
                if !matches!(method, "observe" | "unobserve" | "disconnect")
                    || !is_from_observer(ctx, callee, rule.class, 0)
                {
                    continue;
                }
                let observation = Observation {
                    node: node.id(),
                    observer: member.object,
                    element: call.arguments.first().map(spread_node),
                };
                match method {
                    "disconnect" => disconnects.push(observation),
                    "observe" if observation.element.is_some() => observes.push(observation),
                    "unobserve" if observation.element.is_some() => unobserves.push(observation),
                    _ => {}
                }
            }
            AstKind::NewExpression(_) if is_new_observer(node.kind(), rule.class) => {
                let phase = find_parent(ctx, node.id(), |parent| {
                    is_function(parent.kind()) && is_effect_callback(ctx, parent.id())
                })
                .map(AstNode::id);
                if phase.is_none() && !is_ref_initial_value(ctx, node.id()) {
                    continue;
                }
                match enclosing_assignment_target(ctx, node.id()) {
                    Some(target) => observers.push((target, node.id(), phase)),
                    None => report(rule.floating, node.id()),
                }
            }
            AstKind::ReturnStatement(statement) => {
                let Some(AstKind::IdentifierReference(name)) =
                    statement.argument.as_ref().map(|it| unwrap(AstKind::from_expression(it)))
                else {
                    continue;
                };
                if find_parent(ctx, node.id(), |parent| is_function(parent.kind()))
                    .is_some_and(|function| is_effect_setup(ctx, function.id()))
                    && let Some(function) = local_function(ctx, &name.name, node.id())
                {
                    cleanup_functions.insert(function);
                }
            }
            _ => {}
        }
    }

    let is_in_cleanup = |id: NodeId| {
        find_parent(ctx, id, |parent| {
            cleanup_functions.contains(&parent.id()) || is_effect_cleanup(ctx, parent.id())
        })
        .is_some()
    };
    for (target, observer, phase) in observers {
        let is_same = |used: AstKind<'a>| {
            if phase.is_none() {
                is_current_of(ctx, used, target)
            } else {
                is_assignment_target_equal(ctx, used, target)
            }
        };
        // Code in the observer's own callback does not run in the cleanup
        let counts = |id: NodeId| {
            find_parent(ctx, id, |parent| parent.id() == observer).is_none() && is_in_cleanup(id)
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
                find_parent(ctx, observation.node, |parent| is_effect_callback(ctx, parent.id()))
                    .map(AstNode::id)
            });
            let found = find_parent(ctx, observation.node, |parent| {
                is_call_or_branch(parent.kind()) || Some(parent.id()) == phase
            });
            found.map(AstNode::id) != phase
        });
        if is_dynamic {
            report(rule.control_flow, observer);
            continue;
        }
        for observation in matched {
            let is_removed = removed.iter().any(|it| {
                counts(it.node)
                    && matches!((it.element, observation.element), (Some(a), Some(b))
                        if is_assignment_target_equal(ctx, a, b))
            });
            if !is_removed {
                report(rule.cleanup, observation.node);
            }
        }
    }
}

/// `...value` as a node, which equals nothing but itself.
pub fn spread_node<'a>(argument: &'a Argument<'a>) -> AstKind<'a> {
    match argument {
        Argument::SpreadElement(spread) => AstKind::SpreadElement(spread),
        argument => AstKind::from_expression(argument.to_expression()),
    }
}

/// The names and messages that tell the timer rules apart.
pub struct TimerRule {
    pub set: &'static str,
    pub clear: &'static str,
    pub expected_id: &'static str,
}

/// Name of the hook that an effect callback belongs to.
pub fn effect_kind<'a>(ctx: &LintContext<'a>, callback: NodeId) -> &'a str {
    match outer_parent(ctx, unwrap_id(ctx, callback)) {
        Some(AstKind::CallExpression(call)) => callee_name(call).unwrap_or("useEffect"),
        _ => "useEffect",
    }
}

/// Checks that every timer that an effect starts gets cleared.
///
/// `web-api-no-leaked-interval` and `web-api-no-leaked-timeout` call it once per file.
pub fn check_timers<'a>(ctx: &LintContext<'a>, rule: &TimerRule) {
    if !ctx.source_text().contains(rule.set) {
        return;
    }
    let mut started = Vec::new();
    let mut cleared = Vec::new();
    for node in ctx.nodes() {
        let AstKind::CallExpression(call) = node.kind() else { continue };
        let Some(name) = callee_name(call) else { continue };
        if name != rule.set && name != rule.clear {
            continue;
        }
        let Some(callback) =
            find_parent(ctx, node.id(), |parent| is_effect_callback(ctx, parent.id()))
        else {
            continue;
        };
        if name == rule.clear {
            if let Some(id) = call.arguments.first() {
                cleared.push(spread_node(id));
            }
            continue;
        }
        match enclosing_assignment_target(ctx, node.id()) {
            Some(target) => started.push((target, call.span, effect_kind(ctx, callback.id()))),
            None => ctx.diagnostic(OxcDiagnostic::warn(rule.expected_id).with_label(call.span)),
        }
    }
    for (target, span, kind) in started {
        if !cleared.iter().any(|&id| is_assignment_target_equal(ctx, target, id)) {
            report_uncleared(ctx, rule, span, kind);
        }
    }
}

/// Reports a timer that no cleanup clears. `check_timers` calls it.
fn report_uncleared(ctx: &LintContext, rule: &TimerRule, span: Span, kind: &str) {
    let TimerRule { set, clear, .. } = rule;
    ctx.diagnostic(
        OxcDiagnostic::warn(format!(
            "A '{set}' created in '{kind}' must be cleared with '{clear}' in the cleanup function."
        ))
        .with_label(span),
    );
}
