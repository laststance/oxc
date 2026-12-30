use rustc_hash::{FxHashMap, FxHashSet};

use oxc_ast::{
    AstKind,
    ast::{
        Expression, IfStatement, JSXAttributeName, JSXAttributeValue, Statement, UnaryExpression,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};
use oxc_syntax::operator::{AssignmentOperator, BinaryOperator, UnaryOperator};

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        eslint_react::{
            DEFAULT_COMPONENT_DETECTION_HINT, NameMatcher, Settings, ancestors, argument_kind,
            callee_name, climb_type_expressions, enclosing_function, expression_kind,
            function_components, hooks, identifier_name, is_api_call, is_function, is_hook_call,
            jsx_expression_kind, member_object, parent, unwrap, unwrap_expression,
        },
        eslint_react_values::{
            initializer, is_member, is_unconditionally_terminating, member_property, variable_index,
        },
        scope_manager::VariableIndex,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct Refs;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows reading or changing `ref.current` while a component or Hook renders. It also reports
    /// a ref that render passes to a function. Setting a ref once behind `if (ref.current === null)`
    /// is fine.
    ///
    /// ### Why is this bad?
    ///
    /// React does not render again if a ref changes, so the screen can show an old value. During
    /// render, a ref to a DOM node does not point at the new node yet.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// function Counter() {
    ///   const count = useRef(0);
    ///   count.current += 1;
    ///   return <p>{count.current}</p>;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// function Counter() {
    ///   const count = useRef(0);
    ///   return <button onClick={() => { count.current += 1; }}>Count</button>;
    /// }
    /// ```
    Refs,
    eslint_react,
    correctness,
    alias = "x-refs",
    version = "1.100.0",
    short_description = "Disallow reading or changing refs during render.",
);

/// Array methods that call their callback before they return.
const SYNC_ARRAY_CALLBACKS: [&str; 13] = [
    "every",
    "filter",
    "find",
    "findIndex",
    "findLast",
    "findLastIndex",
    "flatMap",
    "forEach",
    "map",
    "reduce",
    "reduceRight",
    "some",
    "sort",
];

fn is_ref_like_name(name: &str) -> bool {
    name == "ref" || name.ends_with("Ref")
}

fn is_function_expression(node: AstKind<'_>) -> bool {
    match node {
        AstKind::Function(function) => function.is_expression() && is_function(node),
        AstKind::ArrowFunctionExpression(_) => true,
        _ => false,
    }
}

/// What a variable holds from some place in the file on.
#[derive(Clone, Copy)]
enum Value {
    Function(NodeId),
    Ref,
    Variable(VariableIndex),
    Unknown,
}

/// A value and the place that sets it. Function declarations have the place -1, because the whole
/// scope can call them.
type Event = (i64, Value);

/// Which branch of an `if` runs when a ref is still empty.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Branch {
    Consequent,
    Alternate,
}

impl Branch {
    fn other(self) -> Self {
        match self {
            Self::Consequent => Self::Alternate,
            Self::Alternate => Self::Consequent,
        }
    }
}

/// The ref that `.current` belongs to.
#[derive(Clone, Copy, PartialEq, Eq)]
enum RefTarget {
    Variable(VariableIndex),
    /// A member like `props.inputRef`. Only its name says that it is a ref.
    Member,
}

/// `createBindingResolver`: follows variables to refs and functions.
struct Resolver<'c, 'a> {
    ctx: &'c LintContext<'a>,
    bindings: FxHashMap<VariableIndex, Vec<Event>>,
    members: FxHashMap<(VariableIndex, &'a str), Vec<Event>>,
    /// Variables that an element has as its `ref`.
    jsx_refs: FxHashSet<VariableIndex>,
}

/// `getLatestValue`: the event that counts at a place.
fn latest(events: Option<&Vec<Event>>, position: i64) -> Option<Event> {
    events?.iter().filter(|(at, _)| *at <= position).max_by_key(|(at, _)| *at).copied()
}

fn start(span: Span) -> i64 {
    i64::from(span.start)
}

impl<'c, 'a> Resolver<'c, 'a> {
    fn new(ctx: &'c LintContext<'a>) -> Self {
        let settings = Settings::from_context(ctx);
        let additional = settings.additional_ref_hooks.matcher();
        let mut resolver = Self {
            ctx,
            bindings: FxHashMap::default(),
            members: FxHashMap::default(),
            jsx_refs: FxHashSet::default(),
        };
        for node in ctx.nodes() {
            resolver.collect(node.kind(), &additional);
        }
        resolver
    }

    fn collect(&mut self, node: AstKind<'a>, additional: &NameMatcher<'_>) {
        match node {
            AstKind::AssignmentExpression(it) if it.operator == AssignmentOperator::Assign => {
                let left = unwrap(self.ctx.nodes().kind(it.left.node_id()));
                let event = (start(it.span), self.value_of(&it.right, additional));
                if let Some(variable) = self.variable_of(left) {
                    self.bindings.entry(variable).or_default().push(event);
                } else if let Some(property) = member_property(left)
                    && let Some(object) = member_object(left).map(unwrap_expression)
                    && let Some(variable) = self.variable_of(object)
                {
                    self.members.entry((variable, property)).or_default().push(event);
                }
            }
            AstKind::VariableDeclarator(it) if it.id.is_binding_identifier() => {
                let Some(value) = initializer(node) else { return };
                let event = (start(it.span), self.value_of(value, additional));
                if let Some(name) = it.id.get_binding_identifier()
                    && let Some(variable) = variable_index(&name.name, node, self.ctx)
                {
                    self.bindings.entry(variable).or_default().push(event);
                }
            }
            AstKind::Function(it) if it.is_function_declaration() && is_function(node) => {
                // The original looks the name up from inside of the function, where a parameter can hide it
                if let Some(name) = &it.id
                    && let Some(variable) = variable_index(&name.name, node, self.ctx)
                {
                    let event = (-1, Value::Function(it.node_id()));
                    self.bindings.entry(variable).or_default().push(event);
                }
            }
            AstKind::JSXAttribute(it) => {
                let is_ref = matches!(&it.name, JSXAttributeName::Identifier(name)
                    if name.name == "ref");
                if is_ref
                    && let Some(JSXAttributeValue::ExpressionContainer(container)) = &it.value
                    && let Some(value) = jsx_expression_kind(&container.expression)
                    && let Some(variable) = self.variable_of(unwrap(value))
                {
                    self.jsx_refs.insert(variable);
                }
            }
            _ => {}
        }
    }

    fn variable_of(&self, node: AstKind<'a>) -> Option<VariableIndex> {
        variable_index(identifier_name(node)?, node, self.ctx)
    }

    /// `getBindingValue`: what an expression gives a variable.
    fn value_of(&self, value: &'a Expression<'a>, additional: &NameMatcher<'_>) -> Value {
        let value = unwrap_expression(value);
        if identifier_name(value).is_some() {
            return self.variable_of(value).map_or(Value::Unknown, Value::Variable);
        }
        if is_function_expression(value) {
            return Value::Function(value.node_id());
        }
        let is_ref = match value {
            AstKind::CallExpression(call) => {
                callee_name(&call.callee)
                    .is_some_and(|name| name == "useRef" || additional.is_match(name))
                    || is_api_call(value, "createRef", self.ctx)
            }
            _ => member_property(value).is_some_and(is_ref_like_name),
        };
        if is_ref { Value::Ref } else { Value::Unknown }
    }

    /// `resolveRef`: the variable that first held the ref in a variable.
    fn resolve_ref(&self, variable: VariableIndex, position: i64) -> Option<VariableIndex> {
        let mut seen = FxHashSet::default();
        let mut current = (position, variable);
        while seen.insert(current.1) {
            let (position, variable) = current;
            let name = self.ctx.scope_manager().variables[variable].name;
            if self.jsx_refs.contains(&variable) || is_ref_like_name(name) {
                return Some(variable);
            }
            match latest(self.bindings.get(&variable), position)? {
                (_, Value::Ref) => return Some(variable),
                (at, Value::Variable(next)) => current = (at, next),
                _ => return None,
            }
        }
        None
    }

    fn resolve_function(&self, variable: VariableIndex, position: i64) -> Option<NodeId> {
        let mut seen = FxHashSet::default();
        let mut current = (position, variable);
        while seen.insert(current.1) {
            match latest(self.bindings.get(&current.1), current.0)? {
                (_, Value::Function(function)) => return Some(function),
                (at, Value::Variable(next)) => current = (at, next),
                _ => return None,
            }
        }
        None
    }

    /// `resolveAliasTarget`: the last variable behind a chain like `const a = b`.
    fn alias_target(&self, variable: VariableIndex, position: i64) -> VariableIndex {
        let mut seen = FxHashSet::default();
        let mut current = (position, variable);
        while seen.insert(current.1) {
            match latest(self.bindings.get(&current.1), current.0) {
                Some((at, Value::Variable(next))) => current = (at, next),
                _ => break,
            }
        }
        current.1
    }

    /// `resolveCallable`: the function of this file that a call runs.
    fn resolve_callable(&self, callee: AstKind<'a>, position: i64) -> Option<NodeId> {
        let callee = unwrap(callee);
        if is_function_expression(callee) {
            return Some(callee.node_id());
        }
        if identifier_name(callee).is_some() {
            return self.resolve_function(self.variable_of(callee)?, position);
        }
        let property = member_property(callee)?;
        let object = self.variable_of(unwrap_expression(member_object(callee)?))?;
        match latest(self.members.get(&(object, property)), position)? {
            (_, Value::Function(function)) => Some(function),
            (at, Value::Variable(variable)) => self.resolve_function(variable, at),
            _ => None,
        }
    }

    /// `getRefTarget`: whether `a.current` belongs to a ref, and to which one if the file tells.
    fn ref_target(&self, access: AstKind<'a>) -> Option<RefTarget> {
        let object = unwrap_expression(member_object(access)?);
        if identifier_name(object).is_some() {
            return self
                .resolve_ref(self.variable_of(object)?, start(access.span()))
                .map(RefTarget::Variable);
        }
        member_property(object).is_some_and(is_ref_like_name).then_some(RefTarget::Member)
    }

    /// `getNullBranch`: the branch that runs if a test finds the ref empty.
    fn null_branch(&self, test: AstKind<'a>, identity: VariableIndex) -> Option<Branch> {
        match unwrap(test) {
            AstKind::UnaryExpression(it) if it.operator == UnaryOperator::LogicalNot => {
                let inner = unwrap_expression(&it.argument);
                matches!(inner, AstKind::BinaryExpression(_))
                    .then(|| self.null_branch(inner, identity))
                    .flatten()
                    .map(Branch::other)
            }
            AstKind::BinaryExpression(it) => {
                let branch = match it.operator {
                    BinaryOperator::Equality | BinaryOperator::StrictEquality => Branch::Consequent,
                    BinaryOperator::Inequality | BinaryOperator::StrictInequality => {
                        Branch::Alternate
                    }
                    _ => return None,
                };
                let matches = |checked: &'a Expression<'a>, empty: &'a Expression<'a>| {
                    let checked = unwrap_expression(checked);
                    member_property(checked) == Some("current")
                        && self.ref_target(checked) == Some(RefTarget::Variable(identity))
                        && self.is_nullish(unwrap_expression(empty))
                };
                (matches(&it.left, &it.right) || matches(&it.right, &it.left)).then_some(branch)
            }
            _ => None,
        }
    }

    fn is_nullish(&self, node: AstKind<'a>) -> bool {
        match node {
            AstKind::NullLiteral(_) => true,
            AstKind::UnaryExpression(it) => it.operator == UnaryOperator::Void,
            _ => {
                identifier_name(node) == Some("undefined")
                    && self.variable_of(node).is_none_or(|variable| {
                        self.ctx.scope_manager().variables[variable].defs.is_empty()
                    })
            }
        }
    }
}

/// Whether a node is what an assignment, `++` or `delete` changes.
fn is_changed_by<'a>(node: AstKind<'a>, above: AstKind<'a>) -> bool {
    match above {
        AstKind::AssignmentExpression(it) => it.left.node_id() == node.node_id(),
        AstKind::UpdateExpression(it) => it.argument.node_id() == node.node_id(),
        AstKind::UnaryExpression(it) => is_deleted(node, it),
        _ => false,
    }
}

fn is_deleted(node: AstKind<'_>, unary: &UnaryExpression<'_>) -> bool {
    unary.operator == UnaryOperator::Delete
        && expression_kind(&unary.argument).node_id() == node.node_id()
}

/// `isNestedRefCurrentWrite`: whether code changes something in the ref, as in
/// `ref.current.count = 1`.
fn is_nested_write<'a>(access: AstKind<'a>, ctx: &LintContext<'a>) -> bool {
    let mut outer = access;
    let mut is_nested = false;
    loop {
        let (child, above) = climb_type_expressions(outer, ctx);
        let is_object = member_object(above)
            .is_some_and(|object| expression_kind(object).node_id() == child.node_id());
        if !is_object {
            return is_nested && is_changed_by(child, above);
        }
        outer = above;
        is_nested = true;
    }
}

/// `isPatternWriteTarget`: whether a pattern changes the ref, as in `[ref.current] = pair`.
fn is_pattern_target<'a>(access: AstKind<'a>, ctx: &LintContext<'a>) -> bool {
    let mut child = access;
    for above in ancestors(access, ctx) {
        let id = child.node_id();
        let continues = match above {
            AstKind::AssignmentTargetPropertyProperty(it) => it.binding.node_id() == id,
            AstKind::AssignmentTargetWithDefault(it) => it.binding.node_id() == id,
            AstKind::ObjectAssignmentTarget(_)
            | AstKind::ArrayAssignmentTarget(_)
            | AstKind::AssignmentTargetRest(_) => true,
            AstKind::AssignmentExpression(it) => {
                return it.operator == AssignmentOperator::Assign && it.left.node_id() == id;
            }
            AstKind::ForInStatement(it) => return it.left.node_id() == id,
            AstKind::ForOfStatement(it) => return it.left.node_id() == id,
            _ => member_object(above).is_some_and(|object| {
                unwrap_expression(object).node_id() == unwrap(child).node_id()
            }),
        };
        if !continues {
            return false;
        }
        child = above;
    }
    false
}

/// A place that reads or changes `ref.current`.
#[derive(Clone, Copy)]
struct Access<'a> {
    node: AstKind<'a>,
    function: NodeId,
    is_write: bool,
    /// Whether it is a plain `ref.current = value`.
    is_plain_write: bool,
}

fn access_of<'a>(node: AstKind<'a>, ctx: &LintContext<'a>) -> Option<Access<'a>> {
    if member_property(node) != Some("current") {
        return None;
    }
    let function = enclosing_function(node, ctx)?.node_id();
    let (child, above) = climb_type_expressions(node, ctx);
    let is_plain_write = matches!(above, AstKind::AssignmentExpression(it)
        if it.operator == AssignmentOperator::Assign && it.left.node_id() == child.node_id());
    let is_write =
        is_changed_by(child, above) || is_nested_write(node, ctx) || is_pattern_target(node, ctx);
    Some(Access { node, function, is_write, is_plain_write })
}

/// The components and Hooks of a file, and which of their functions run during render.
struct Render<'c, 'a> {
    resolver: Resolver<'c, 'a>,
    /// Functions that a component or Hook calls while it renders, itself included.
    reached: FxHashMap<NodeId, FxHashSet<NodeId>>,
}

impl<'c, 'a> Render<'c, 'a> {
    fn new(ctx: &'c LintContext<'a>) -> Self {
        let components = function_components(DEFAULT_COMPONENT_DETECTION_HINT, ctx);
        let hooks = hooks(ctx);
        let nodes = components.iter().map(|it| it.node).chain(hooks.iter().map(|it| it.node));
        let reached =
            nodes.map(|node| (node.node_id(), FxHashSet::from_iter([node.node_id()]))).collect();
        let mut render = Self { resolver: Resolver::new(ctx), reached };
        render.follow_calls();
        render
    }

    /// `inferCallGraph` and `collectReachableFunctions`.
    fn follow_calls(&mut self) {
        let ctx = self.resolver.ctx;
        // Functions that each function calls, with the component or Hook around both
        let mut calls: FxHashMap<(NodeId, NodeId), Vec<NodeId>> = FxHashMap::default();
        for node in ctx.nodes() {
            let AstKind::CallExpression(call) = node.kind() else { continue };
            let Some(caller) = enclosing_function(node.kind(), ctx) else { continue };
            let Some(boundary) = self.boundary_of(caller) else { continue };
            let position = start(call.span);
            let callee = unwrap_expression(&call.callee);
            let callbacks: &[usize] = match callee_name(&call.callee) {
                Some(name) if is_member(callee) && SYNC_ARRAY_CALLBACKS.contains(&name) => &[0],
                Some("useMemo" | "useState") => &[0],
                Some("useReducer") => &[0, 2],
                _ => &[],
            };
            let arguments = callbacks
                .iter()
                .filter_map(|index| call.arguments.get(*index).map(argument_kind))
                .filter(|argument| !matches!(argument, AstKind::SpreadElement(_)));
            let targets = std::iter::once(callee)
                .chain(arguments)
                .filter_map(|node| self.resolver.resolve_callable(node, position))
                .filter(|target| {
                    let around = ancestors(ctx.nodes().kind(*target), ctx)
                        .map(|above| above.node_id())
                        .find(|above| self.reached.contains_key(above));
                    around == Some(boundary)
                });
            calls.entry((boundary, caller.node_id())).or_default().extend(targets);
        }
        for (boundary, reached) in &mut self.reached {
            let mut pending = vec![*boundary];
            while let Some(function) = pending.pop() {
                for target in calls.get(&(*boundary, function)).into_iter().flatten() {
                    if reached.insert(*target) {
                        pending.push(*target);
                    }
                }
            }
        }
    }

    /// `getBoundaryOf`: the component or Hook that a function is or belongs to.
    fn boundary_of(&self, function: AstKind<'a>) -> Option<NodeId> {
        std::iter::once(function)
            .chain(ancestors(function, self.resolver.ctx))
            .map(|node| node.node_id())
            .find(|id| self.reached.contains_key(id))
    }

    /// The component or Hook around a node, if the node runs during its render.
    fn rendering(&self, node: AstKind<'a>, function: AstKind<'a>) -> Option<NodeId> {
        let boundary = self.boundary_of(function)?;
        let reached = &self.reached[&boundary];
        ancestors(node, self.resolver.ctx)
            .take_while(|above| above.node_id() != boundary)
            .all(|above| !is_function(above) || reached.contains(&above.node_id()))
            .then_some(boundary)
    }

    /// `isGuardTestAccess`: whether an access is the test in `if (ref.current === null)`.
    fn is_guard_test(&self, access: AstKind<'a>, identity: VariableIndex) -> bool {
        let ctx = self.resolver.ctx;
        let (mut current, mut above) = climb_type_expressions(access, ctx);
        if matches!(above, AstKind::BinaryExpression(_) | AstKind::PrivateInExpression(_)) {
            (current, above) = (above, parent(above, ctx));
        }
        if matches!(above, AstKind::UnaryExpression(it) if it.operator == UnaryOperator::LogicalNot)
        {
            (current, above) = (above, parent(above, ctx));
        }
        matches!(above, AstKind::IfStatement(it)
            if expression_kind(&it.test).node_id() == current.node_id()
                && self.resolver.null_branch(expression_kind(&it.test), identity).is_some())
    }

    /// `getGuardDisposition`: whether the closest `if` about a ref runs a node when the ref is empty.
    fn is_in_null_branch(&self, access: AstKind<'a>, identity: VariableIndex) -> Option<bool> {
        let mut child = access;
        for above in ancestors(access, self.resolver.ctx) {
            if is_function(above) {
                return None;
            }
            if let AstKind::IfStatement(it) = above
                && let Some(branch) = branch_of(it, child)
                && let Some(null_branch) =
                    self.resolver.null_branch(expression_kind(&it.test), identity)
            {
                return Some(branch == null_branch);
            }
            child = above;
        }
        None
    }

    /// `isAfterTerminatingNonNullGuard`: whether `if (ref.current !== null) return` comes before.
    fn is_behind_guard(&self, access: AstKind<'a>, identity: VariableIndex) -> bool {
        let mut statement = access;
        for above in ancestors(access, self.resolver.ctx) {
            let statements = match above {
                AstKind::BlockStatement(it) => &it.body,
                AstKind::FunctionBody(it) => &it.statements,
                _ if is_function(above) => return false,
                _ => {
                    statement = above;
                    continue;
                }
            };
            let before = statements.iter().take_while(|it| it.node_id() != statement.node_id());
            let guards: Vec<_> = before
                .filter_map(|it| match it {
                    Statement::IfStatement(it) => {
                        let branch =
                            self.resolver.null_branch(expression_kind(&it.test), identity)?;
                        Some((it, branch))
                    }
                    _ => None,
                })
                .collect();
            // Only the last one counts
            return guards.last().is_some_and(|(guard, branch)| match branch {
                Branch::Alternate => is_unconditionally_terminating(&guard.consequent),
                Branch::Consequent => {
                    guard.alternate.as_ref().is_some_and(is_unconditionally_terminating)
                }
            });
        }
        false
    }

    /// `inferRefViolations`: reports what render does with `ref.current`.
    fn check_accesses(&self) {
        let ctx = self.resolver.ctx;
        let nodes = ctx.nodes();
        let mut accesses: Vec<_> =
            nodes.iter().filter_map(|node| access_of(node.kind(), ctx)).collect();
        accesses.sort_by_key(|access| access.node.span().start);
        let mut initialized = FxHashSet::default();
        for access in accesses {
            let Some(target) = self.resolver.ref_target(access.node) else { continue };
            let Some(boundary) = self.rendering(access.node, nodes.kind(access.function)) else {
                continue;
            };
            if let RefTarget::Variable(identity) = target {
                if self.is_guard_test(access.node, identity) {
                    continue;
                }
                let is_first_value = match self.is_in_null_branch(access.node, identity) {
                    Some(false) if !access.is_write => continue,
                    Some(is_null_branch) => is_null_branch && access.is_plain_write,
                    None => access.is_plain_write && self.is_behind_guard(access.node, identity),
                };
                if is_first_value {
                    if !initialized.insert((boundary, identity)) {
                        report(
                            ctx,
                            "Ref is initialized more than once during render. Only a single 'if (ref.current == null)' initialization is allowed; move any additional initialization into an effect or event handler.",
                            access.node.span(),
                        );
                    }
                    continue;
                }
            }
            let message = if access.is_write {
                "Cannot update ref during render"
            } else {
                "Cannot access refs during render"
            };
            report(ctx, message, access.node.span());
        }
    }

    /// `inferRefPassViolations`: reports refs in the arguments of a function that render calls.
    fn check_arguments(&self) {
        let ctx = self.resolver.ctx;
        for node in ctx.nodes() {
            let node = node.kind();
            let (callee, name, arguments): (_, _, Vec<_>) = match node {
                AstKind::CallExpression(it) => {
                    if is_hook_call(it) {
                        continue;
                    }
                    let arguments = it.arguments.iter().map(argument_kind).collect();
                    (unwrap_expression(&it.callee), callee_name(&it.callee), arguments)
                }
                AstKind::NewExpression(it) => {
                    let arguments = it.arguments.iter().map(argument_kind).collect();
                    (unwrap_expression(&it.callee), callee_name(&it.callee), arguments)
                }
                AstKind::TaggedTemplateExpression(it) => {
                    let tag = unwrap_expression(&it.tag);
                    let name = match tag {
                        AstKind::StaticMemberExpression(it) => Some(it.property.name.as_str()),
                        _ => identifier_name(tag),
                    };
                    (tag, name, it.quasi.expressions.iter().map(expression_kind).collect())
                }
                _ => continue,
            };
            let refs: Vec<_> = arguments
                .into_iter()
                .filter(|argument| !matches!(argument, AstKind::SpreadElement(_)))
                .map(unwrap)
                .filter(|value| {
                    self.resolver.variable_of(*value).is_some_and(|variable| {
                        self.resolver.resolve_ref(variable, start(value.span())).is_some()
                    })
                })
                .collect();
            if refs.is_empty() || name == Some("render") && is_member(callee) {
                continue;
            }
            // `mergeRefs(a, b)` only makes a new ref
            let is_merge = name == Some("mergeRefs")
                || self.resolver.variable_of(callee).is_some_and(|variable| {
                    let target = self.resolver.alias_target(variable, start(node.span()));
                    ctx.scope_manager().variables[target].name == "mergeRefs"
                });
            let is_rendering = enclosing_function(node, ctx)
                .is_some_and(|function| self.rendering(node, function).is_some());
            if is_merge || !is_rendering {
                continue;
            }
            for value in refs {
                let message = "Passing a ref to a function may read its value during render";
                report(ctx, message, value.span());
            }
        }
    }
}

fn branch_of(statement: &IfStatement<'_>, child: AstKind<'_>) -> Option<Branch> {
    if statement.consequent.node_id() == child.node_id() {
        return Some(Branch::Consequent);
    }
    let is_alternate =
        statement.alternate.as_ref().is_some_and(|it| it.node_id() == child.node_id());
    is_alternate.then_some(Branch::Alternate)
}

fn report(ctx: &LintContext<'_>, message: &'static str, span: Span) {
    ctx.diagnostic(OxcDiagnostic::warn(message).with_label(span));
}

impl Rule for Refs {
    fn run_once(&self, ctx: &LintContext<'_>) {
        let render = Render::new(ctx);
        if render.reached.is_empty() {
            return;
        }
        render.check_accesses();
        render.check_arguments();
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<Refs>();
}
