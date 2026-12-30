//! The check behind `rules-of-hooks`.
//!
//! `eslint-plugin-react-hooks` has the original, and `@eslint-react/eslint-plugin` a copy of it with
//! two changes. Both rules call [`check`].

use num_bigint::BigUint;
use rustc_hash::{FxHashMap, FxHashSet};

use oxc_ast::{AstKind, ast::CallExpression};
use oxc_diagnostics::OxcDiagnostic;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};
use oxc_syntax::operator::AssignmentOperator;

use crate::{
    context::LintContext,
    eslint_parity::{
        source_code::count_line_breaks,
        utils::{
            code_path::{
                CodePathRule, CurrentPath, Dialect, FinishedPath, SegmentId, Segments,
                analyze_code_paths_like,
            },
            eslint_react::{
                ancestors, expression_kind, identifier_name, member_object, parent,
                strip_parentheses, text_of, unwrap,
            },
            estree_nodes::{default_value, is_expression, is_function},
        },
    },
};

/// Comment that turns the rule off for the next line.
const FLOW_SUPPRESSION: &str = "$FlowFixMe[react-rule-hook]";

/// Where the two originals differ.
pub struct Variant<'v> {
    /// Whether `useState!()` counts as a call of `useState`.
    pub sees_through_assertions: bool,
    /// Tests a name against the pattern for more hooks that may call an Effect Event.
    pub is_additional_effect_hook: &'v dyn Fn(&str) -> bool,
}

impl Variant<'_> {
    /// The node that the original looks at when it asks whether something is a hook.
    fn unwrap<'a>(&self, node: AstKind<'a>) -> AstKind<'a> {
        if self.sees_through_assertions { unwrap(node) } else { strip_parentheses(node) }
    }

    /// `isHook`: `useState` or `React.useState`.
    fn is_hook(&self, node: AstKind<'_>) -> bool {
        let node = self.unwrap(node);
        match node {
            AstKind::StaticMemberExpression(member) => {
                is_hook_name(&member.property.name)
                    && identifier_name(expression_kind(&member.object))
                        .is_some_and(starts_with_uppercase)
            }
            _ => identifier_name(node).is_some_and(is_hook_name),
        }
    }
}

/// Reports calls of Hooks that React does not allow.
///
/// `react/rules-of-hooks` and `eslint_react/rules-of-hooks` call it once per file.
pub fn check(ctx: &LintContext<'_>, variant: &Variant<'_>) {
    let has_hook = ctx.nodes().iter().any(|node| {
        matches!(node.kind(), AstKind::CallExpression(call)
            if variant.is_hook(expression_kind(&call.callee)))
    });
    // The code paths of a file cost more than everything else here
    if !has_hook {
        return;
    }
    let mut checker = Checker {
        ctx,
        variant,
        last_effect: None,
        hooks_of_paths: Vec::new(),
        segments: Vec::new(),
        effect_events: FxHashSet::default(),
    };
    analyze_code_paths_like(Dialect::ReactHooks, ctx.nodes().program(), &mut checker);
}

/// `isHookName`: `use`, or `use` and then an uppercase letter or a digit.
fn is_hook_name(name: &str) -> bool {
    name.strip_prefix("use").is_some_and(|rest| {
        rest.chars().next().is_none_or(|char| char.is_ascii_uppercase() || char.is_ascii_digit())
    })
}

fn starts_with_uppercase(name: &str) -> bool {
    name.starts_with(|char: char| char.is_ascii_uppercase())
}

/// `isReactFunction`: `memo` or `React.memo`. The original takes `React[memo]` and `React.#memo` too.
fn is_react_function(node: AstKind<'_>, name: &str) -> bool {
    let property = match node {
        AstKind::StaticMemberExpression(member) => Some(member.property.name.as_str()),
        AstKind::PrivateFieldExpression(member) => Some(member.field.name.as_str()),
        AstKind::ComputedMemberExpression(member) => {
            identifier_name(expression_kind(&member.expression))
        }
        _ => return identifier_name(node) == Some(name),
    };
    property == Some(name)
        && member_object(node)
            .is_some_and(|object| identifier_name(expression_kind(object)) == Some("React"))
}

/// The name in `useEffect` and `React.useEffect`.
fn name_without_react(callee: AstKind<'_>) -> Option<&str> {
    match callee {
        AstKind::StaticMemberExpression(member)
            if identifier_name(expression_kind(&member.object)) == Some("React") =>
        {
            Some(member.property.name.as_str())
        }
        _ => identifier_name(callee),
    }
}

/// `getFunctionName`: the node that gives a function its name, and the type written behind it.
fn function_name<'a>(
    node: AstKind<'a>,
    ctx: &LintContext<'a>,
) -> Option<(AstKind<'a>, Option<Span>)> {
    if !is_function(node) {
        return None;
    }
    let kind = |id: NodeId| strip_parentheses(ctx.nodes().kind(id));
    if let AstKind::Function(function) = node {
        if let Some(id) = &function.id {
            return Some((AstKind::BindingIdentifier(id), None));
        }
        // `export default function () {}`
        if function.is_function_declaration() {
            return None;
        }
    }
    let id = node.node_id();
    match parent(node, ctx) {
        AstKind::VariableDeclarator(declarator) => {
            let annotation = declarator.type_annotation.as_ref().map(|annotation| annotation.span);
            Some((kind(declarator.id.node_id()), annotation))
        }
        AstKind::AssignmentExpression(assignment)
            if assignment.operator == AssignmentOperator::Assign
                && is_expression(&assignment.right, id) =>
        {
            Some((kind(assignment.left.node_id()), None))
        }
        AstKind::ObjectProperty(property)
            if !property.key.is_computed() && is_expression(&property.value, id) =>
        {
            Some((kind(property.key.node_id()), None))
        }
        AstKind::ObjectMethodProperty(method) if !method.key.is_computed() => {
            Some((kind(method.key.node_id()), None))
        }
        pattern if default_value(pattern).is_some_and(|value| is_expression(value, id)) => {
            Some(match pattern {
                AstKind::FormalParameter(parameter) => (
                    kind(parameter.pattern.node_id()),
                    parameter.type_annotation.as_ref().map(|annotation| annotation.span),
                ),
                AstKind::AssignmentPattern(pattern) => (kind(pattern.left.node_id()), None),
                AstKind::AssignmentTargetWithDefault(target) => {
                    (kind(target.binding.node_id()), None)
                }
                AstKind::AssignmentTargetPropertyIdentifier(property) => {
                    (AstKind::IdentifierReference(&property.binding), None)
                }
                _ => return None,
            })
        }
        _ => None,
    }
}

/// State of the walk over one file.
struct Checker<'c, 'a> {
    ctx: &'c LintContext<'a>,
    variant: &'c Variant<'c>,
    /// The call of an effect or of `useEffectEvent` that the walk is in.
    last_effect: Option<NodeId>,
    /// Callees of each open code path, by the segment that calls them.
    hooks_of_paths: Vec<Vec<(SegmentId, Vec<AstKind<'a>>)>>,
    /// Segments that started and did not end yet.
    segments: Vec<SegmentId>,
    /// Identifiers that mean an Effect Event.
    effect_events: FxHashSet<NodeId>,
}

impl<'a> CodePathRule<'a> for Checker<'_, 'a> {
    fn on_segment_start(&mut self, segment: SegmentId, _segments: &Segments) {
        self.segments.push(segment);
    }

    fn on_segment_end(&mut self, _segment: SegmentId) {
        self.segments.pop();
    }

    fn on_code_path_start(&mut self, _node: AstKind<'a>) {
        self.hooks_of_paths.push(Vec::new());
    }

    fn on_code_path_finish(&mut self, node: AstKind<'a>, path: &FinishedPath<'_>) {
        let hooks = self.hooks_of_paths.pop().unwrap_or_default();
        if !hooks.is_empty() {
            self.check_path(node, path, &hooks);
        }
    }

    fn enter_node(&mut self, node: AstKind<'a>, _path: &CurrentPath<'_>) {
        match node {
            AstKind::CallExpression(call) => self.enter_call(call),
            AstKind::IdentifierReference(_) if self.last_effect.is_none() => {
                if self.effect_events.contains(&node.node_id()) {
                    self.report_effect_event(node);
                }
            }
            // The original leaves out function expressions
            AstKind::ArrowFunctionExpression(_) => self.record_effect_events(node),
            AstKind::Function(function) if function.is_function_declaration() => {
                self.record_effect_events(node);
            }
            _ => {}
        }
    }

    fn leave_node(&mut self, node: AstKind<'a>, _path: &CurrentPath<'_>) {
        if self.last_effect == Some(node.node_id()) {
            self.last_effect = None;
        }
    }
}

impl<'a> Checker<'_, 'a> {
    fn report(&self, span: Span, message: String) {
        self.ctx.diagnostic(OxcDiagnostic::warn(message).with_label(span));
    }

    fn enter_call(&mut self, call: &'a CallExpression<'a>) {
        let node = AstKind::CallExpression(call);
        let callee = expression_kind(&call.callee);
        if self.variant.is_hook(callee) {
            let hook = self.variant.unwrap(callee);
            // In dead code, this is a segment of the function around. The original has that too.
            if let (Some(segment), Some(hooks)) =
                (self.segments.last(), self.hooks_of_paths.last_mut())
            {
                match hooks.iter_mut().find(|(other, _)| other == segment) {
                    Some((_, hooks)) => hooks.push(hook),
                    None => hooks.push((*segment, vec![hook])),
                }
            }
        }
        let Some(name) = name_without_react(callee) else { return };
        let is_effect_event = name == "useEffectEvent";
        let is_effect = || {
            matches!(name, "useEffect" | "useLayoutEffect" | "useInsertionEffect")
                || (self.variant.is_additional_effect_hook)(name)
        };
        // A pattern with the flag `g` remembers its last match, so it has to see every name
        if (is_effect() || is_effect_event) && !call.arguments.is_empty() {
            self.last_effect = Some(call.node_id());
        }
        if is_effect_event
            && !matches!(
                parent(node, self.ctx),
                AstKind::VariableDeclarator(_) | AstKind::ExpressionStatement(_)
            )
        {
            self.report(
                call.span,
                "React Hook \"useEffectEvent\" can only be called at the top level of your component. It cannot be passed down.".to_string(),
            );
        }
    }

    /// `recordAllUseEffectEventFunctions`: remembers who uses the Effect Events of a component.
    fn record_effect_events(&mut self, function: AstKind<'a>) {
        if !self.is_inside_component_or_hook(function) {
            return;
        }
        let scopes = self.ctx.scope_manager();
        let scope = scopes.scope_of(function.node_id(), self.ctx);
        for index in &scopes.scopes[scope].references {
            let reference = &scopes.references[*index];
            let AstKind::VariableDeclarator(declarator) =
                parent(self.ctx.nodes().kind(reference.identifier.node), self.ctx)
            else {
                continue;
            };
            let is_effect_event = declarator.init.as_ref().is_some_and(|init| {
                matches!(expression_kind(init), AstKind::CallExpression(call)
                    if identifier_name(expression_kind(&call.callee)) == Some("useEffectEvent"))
            });
            let Some(variable) = reference.resolved.filter(|_| is_effect_event) else { continue };
            let others =
                scopes.variables[variable].references.iter().filter(|other| *other != index);
            self.effect_events
                .extend(others.map(|other| scopes.references[*other].identifier.node));
        }
    }

    fn report_effect_event(&self, identifier: AstKind<'a>) {
        let parent = parent(identifier, self.ctx);
        // `<onVisit />` is a `JSXIdentifier` in ESTree, which the original does not visit
        if matches!(
            parent,
            AstKind::JSXOpeningElement(_)
                | AstKind::JSXClosingElement(_)
                | AstKind::JSXMemberExpression(_)
        ) {
            return;
        }
        let advice = if matches!(parent, AstKind::CallExpression(_)) {
            ""
        } else {
            " It cannot be assigned to a variable or passed down."
        };
        self.report(
            identifier.span(),
            format!(
                "`{}` is a function created with React Hook \"useEffectEvent\", and can only be called from Effects and Effect Events in the same component.{advice}",
                text_of(identifier, self.ctx)
            ),
        );
    }

    /// Whether `memo` or `forwardRef` gets the node as an argument.
    fn is_wrapped(&self, node: AstKind<'a>) -> bool {
        let callee = match parent(node, self.ctx) {
            AstKind::CallExpression(call) => &call.callee,
            AstKind::NewExpression(call) => &call.callee,
            _ => return false,
        };
        let callee = expression_kind(callee);
        is_react_function(callee, "forwardRef") || is_react_function(callee, "memo")
    }

    fn is_component_or_hook_name(&self, name: AstKind<'a>) -> bool {
        identifier_name(name).is_some_and(starts_with_uppercase) || self.variant.is_hook(name)
    }

    fn is_inside_component_or_hook(&self, node: AstKind<'a>) -> bool {
        std::iter::once(node).chain(ancestors(node, self.ctx)).any(|node| {
            function_name(node, self.ctx)
                .is_some_and(|(name, _)| self.is_component_or_hook_name(name))
                || self.is_wrapped(node)
        })
    }

    /// `hasFlowSuppression`: whether a Flow comment ends on the line before.
    fn has_flow_suppression(&self, hook: Span) -> bool {
        self.ctx.comments().iter().any(|comment| {
            if comment.span.end > hook.start
                || !self.ctx.source_range(comment.content_span()).contains(FLOW_SUPPRESSION)
            {
                return false;
            }
            let between = Span::new(comment.span.end, hook.start);
            count_line_breaks(self.ctx.source_range(between)) == 1
        })
    }

    /// Reports the hooks of a function, once all of its code paths are known.
    fn check_path(
        &self,
        node: AstKind<'a>,
        path: &FinishedPath<'_>,
        hooks_of_segments: &[(SegmentId, Vec<AstKind<'a>>)],
    ) {
        let mut counter = PathCounter::new(path);
        let all_paths = counter.paths_to_end(path.initial_segment);
        let name = function_name(node, self.ctx);
        let is_somewhere_inside = self.is_inside_component_or_hook(node);
        let is_directly_inside = match name {
            Some((name, _)) => self.is_component_or_hook_name(name),
            None => self.is_wrapped(node),
        };
        let shortest_final_path = path
            .ends
            .all()
            .iter()
            .filter(|segment| path.segments.is_reachable(**segment))
            .map(|segment| counter.shortest_path_to_start(*segment))
            .min()
            .unwrap_or(u32::MAX);

        for (segment, hooks) in hooks_of_segments {
            let segment = *segment;
            if !path.segments.is_reachable(segment) {
                continue;
            }
            let own_path = counter.shortest_path_to_start(segment);
            let may_follow_early_return = if path.segments.next(segment).is_empty() {
                shortest_final_path <= own_path
            } else {
                shortest_final_path < own_path
            };
            let paths = counter.paths_from_start(segment) * counter.paths_to_end(segment);
            let is_cyclic = counter.cyclic.contains(&segment);

            for hook in hooks {
                let span = hook.span();
                if self.has_flow_suppression(span) {
                    continue;
                }
                let text = text_of(*hook, self.ctx);
                let is_use = is_react_function(*hook, "use");
                let is_in =
                    |check: fn(AstKind) -> bool| ancestors(*hook, self.ctx).any(|it| check(it));
                let is_in_do_while = is_in(|node| matches!(node, AstKind::DoWhileStatement(_)));
                if is_use
                    && is_in(|node| {
                        matches!(node, AstKind::TryStatement(_) | AstKind::CatchClause(_))
                    })
                {
                    self.report(
                        span,
                        format!("React Hook \"{text}\" cannot be called in a try/catch block."),
                    );
                }
                // React allows `use` in loops, conditions and callbacks
                if (is_cyclic || is_in_do_while) && !is_use {
                    self.report(span, format!("React Hook \"{text}\" may be executed more than once. Possibly because it is called in a loop. React Hooks must be called in the exact same order in every component render."));
                }
                if is_directly_inside {
                    if is_async(node) {
                        self.report(
                            span,
                            format!("React Hook \"{text}\" cannot be called in an async function."),
                        );
                    }
                    if !is_cyclic && paths != all_paths && !is_use && !is_in_do_while {
                        let hint = if may_follow_early_return {
                            " Did you accidentally call a React Hook after an early return?"
                        } else {
                            ""
                        };
                        self.report(span, format!("React Hook \"{text}\" is called conditionally. React Hooks must be called in the exact same order in every component render.{hint}"));
                    }
                } else if self.is_class_member(node) {
                    self.report(span, format!("React Hook \"{text}\" cannot be called in a class component. React Hooks must be called in a React function component or a custom React Hook function."));
                } else if let Some((name, annotation)) = name {
                    let mut name_span = name.span();
                    if let Some(annotation) = annotation {
                        name_span.end = annotation.end;
                    }
                    let name = self.ctx.source_range(name_span);
                    self.report(span, format!("React Hook \"{text}\" is called in function \"{name}\" that is neither a React function component nor a custom React Hook function. React component names must start with an uppercase letter. React Hook names must start with the word \"use\"."));
                } else if let AstKind::Program(_) = node {
                    self.report(span, format!("React Hook \"{text}\" cannot be called at the top level. React Hooks must be called in a React function component or a custom React Hook function."));
                } else if is_somewhere_inside && !is_use {
                    self.report(span, format!("React Hook \"{text}\" cannot be called inside a callback. React Hooks must be called in a React function component or a custom React Hook function."));
                }
            }
        }
    }

    /// Whether the code path is a method or the value of a field.
    fn is_class_member(&self, node: AstKind<'a>) -> bool {
        match parent(node, self.ctx) {
            AstKind::MethodDefinition(method) => method.value.node_id() == node.node_id(),
            AstKind::PropertyDefinition(property) => {
                (property.value.as_ref()).is_some_and(|value| is_expression(value, node.node_id()))
            }
            _ => false,
        }
    }
}

fn is_async(node: AstKind<'_>) -> bool {
    match node {
        AstKind::Function(function) => function.r#async,
        AstKind::ArrowFunctionExpression(function) => function.r#async,
        _ => false,
    }
}

/// Counts the ways through a function, with the caches of the original.
struct PathCounter<'p, 's> {
    path: &'p FinishedPath<'s>,
    from_start: FxHashMap<SegmentId, BigUint>,
    to_end: FxHashMap<SegmentId, BigUint>,
    /// `None` marks a segment that is being counted.
    shortest: FxHashMap<SegmentId, Option<u32>>,
    /// Segments that can run more than once.
    cyclic: FxHashSet<SegmentId>,
    /// Segments between the one that a count started from and the current one.
    history: Vec<SegmentId>,
}

impl<'p, 's> PathCounter<'p, 's> {
    fn new(path: &'p FinishedPath<'s>) -> Self {
        Self {
            path,
            from_start: FxHashMap::default(),
            to_end: FxHashMap::default(),
            shortest: FxHashMap::default(),
            cyclic: FxHashSet::default(),
            history: Vec::new(),
        }
    }

    /// Whether the count is back at a segment that it came through. Then all in between are a loop.
    fn closes_loop(&mut self, segment: SegmentId) -> bool {
        let Some(first) = self.history.iter().position(|other| *other == segment) else {
            return false;
        };
        self.cyclic.extend(&self.history[first + 1..]);
        true
    }

    /// `countPathsFromStart`: the number of ways from the start of the function to a segment.
    fn paths_from_start(&mut self, segment: SegmentId) -> BigUint {
        if self.closes_loop(segment) {
            return BigUint::ZERO;
        }
        if let Some(paths) = self.from_start.get(&segment) {
            return paths.clone();
        }
        let mut paths = BigUint::ZERO;
        let prev = self.path.segments.prev(segment);
        if !self.path.ends.thrown().contains(&segment) {
            if prev.is_empty() {
                paths += 1_u32;
            }
            self.history.push(segment);
            for prev in prev {
                paths += self.paths_from_start(*prev);
            }
            self.history.pop();
        }
        // Zero only means that a loop was in the way, so another start can find more
        if !self.path.segments.is_reachable(segment) || paths != BigUint::ZERO {
            self.from_start.insert(segment, paths.clone());
        }
        paths
    }

    /// `countPathsToEnd`: the number of ways from a segment to the end of the function.
    fn paths_to_end(&mut self, segment: SegmentId) -> BigUint {
        if self.closes_loop(segment) {
            return BigUint::ZERO;
        }
        if let Some(paths) = self.to_end.get(&segment) {
            return paths.clone();
        }
        let mut paths = BigUint::ZERO;
        let next = self.path.segments.next(segment);
        if !self.path.ends.thrown().contains(&segment) {
            if next.is_empty() {
                paths += 1_u32;
            }
            self.history.push(segment);
            for next in next {
                paths += self.paths_to_end(*next);
            }
            self.history.pop();
        }
        self.to_end.insert(segment, paths.clone());
        paths
    }

    /// `shortestPathLengthToStart`: how many segments the shortest way has. `u32::MAX` is infinity.
    fn shortest_path_to_start(&mut self, segment: SegmentId) -> u32 {
        if let Some(length) = self.shortest.get(&segment) {
            return length.unwrap_or(u32::MAX);
        }
        self.shortest.insert(segment, None);
        let prev = self.path.segments.prev(segment);
        let shortest = prev.iter().map(|prev| self.shortest_path_to_start(*prev)).min();
        let length = shortest.map_or(1, |length| length.saturating_add(1));
        self.shortest.insert(segment, Some(length));
        length
    }
}
