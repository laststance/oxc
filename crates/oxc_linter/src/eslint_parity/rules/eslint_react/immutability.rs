use rustc_hash::{FxHashMap, FxHashSet};

use oxc_ast::{
    AstKind,
    ast::{ArrayExpressionElement, BindingPattern, JSXAttributeValue, ObjectPropertyKind},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};
use oxc_syntax::operator::UnaryOperator;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        eslint_react::{
            DEFAULT_COMPONENT_DETECTION_HINT, NameMatcher, Settings, argument_kind, callee_name,
            enclosing_function, expression_kind, function_components, hooks, identifier_name,
            is_api_call, is_function, is_hook_call, jsx_expression_kind, member_object, params,
            unwrap, unwrap_expression,
        },
        eslint_react_values::{
            initializer, is_member, member_property, resolve_to_function, return_expressions,
            variable_index, written_targets,
        },
        scope_manager::{Definition, DefinitionKind, ScopeKind, Variable, VariableIndex},
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct Immutability;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows changes to props and state. It also reports a function that changes a variable of
    /// the component, if the component gives this function to a Hook or an element.
    ///
    /// ### Why is this bad?
    ///
    /// React compares old and new values to find out what to update. A changed object is still the
    /// same object, so the screen keeps the old content.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// function List() {
    ///   const [items, setItems] = useState([]);
    ///   return <button onClick={() => { items.push(1); setItems(items); }}>Add</button>;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// function List() {
    ///   const [items, setItems] = useState([]);
    ///   return <button onClick={() => setItems([...items, 1])}>Add</button>;
    /// }
    /// ```
    Immutability,
    eslint_react,
    correctness,
    alias = "x-immutability",
    version = "1.100.0",
    short_description = "Disallow changes to props, state and other immutable values.",
);

const MUTATING_METHODS: [&str; 13] = [
    "add",
    "clear",
    "copyWithin",
    "delete",
    "fill",
    "pop",
    "push",
    "reverse",
    "set",
    "shift",
    "sort",
    "splice",
    "unshift",
];

/// Hooks whose result has a method like `push` that does not change the object.
const HOOKS_WITH_METHODS: [&str; 5] =
    ["useHistory", "useNavigate", "useNavigation", "useRouter", "useWorld"];

/// A place that changes a variable or something in it.
struct Mutation<'a> {
    /// Whether the variable itself gets another value, as in `count = 1`.
    is_binding: bool,
    node: AstKind<'a>,
    target: AstKind<'a>,
    /// The first name in the target, `user` in `user.name.first`.
    root: AstKind<'a>,
    function: AstKind<'a>,
}

/// Why a value must not change.
enum Frozen<'c, 'a> {
    Props(&'c str),
    State(&'c str, &'a str),
    /// The variable, and the frozen value that it copies with `{ ...user }`.
    ShallowCopy(&'c str, &'c str),
    /// The variable of a loop, and the frozen value that the loop goes through.
    Iterator(&'c str, &'c str),
}

impl<'c> Frozen<'c, '_> {
    fn name(&self) -> &'c str {
        match self {
            Self::Props(name)
            | Self::State(name, _)
            | Self::ShallowCopy(name, _)
            | Self::Iterator(name, _) => name,
        }
    }
}

fn is_ref_like_name(name: &str) -> bool {
    name == "ref" || name.ends_with("Ref")
}

/// The expression at the start of a chain of members.
fn root_of(node: AstKind<'_>) -> AstKind<'_> {
    let mut root = unwrap(node);
    while let Some(object) = member_object(root) {
        root = unwrap_expression(object);
    }
    root
}

/// The definition of a variable that has no second one.
fn only_definition<'c>(variable: &'c Variable<'_>) -> Option<&'c Definition> {
    match variable.defs.as_slice() {
        [definition] => Some(definition),
        _ => None,
    }
}

/// Whether a node calls a Hook, or one that the settings list next to it.
fn calls_state_or_ref(node: AstKind<'_>, hook: &str, additional: &NameMatcher<'_>) -> bool {
    matches!(node, AstKind::CallExpression(call) if callee_name(&call.callee)
        .is_some_and(|name| name == hook || additional.is_match(name)))
}

struct Checker<'c, 'a> {
    ctx: &'c LintContext<'a>,
    components: FxHashSet<NodeId>,
    additional_ref_hooks: NameMatcher<'c>,
    additional_state_hooks: NameMatcher<'c>,
}

impl<'c, 'a> Checker<'c, 'a> {
    fn variable(&self, index: VariableIndex) -> &'c Variable<'a> {
        &self.ctx.scope_manager().variables[index]
    }

    fn variable_of(&self, node: AstKind<'a>) -> Option<VariableIndex> {
        variable_index(identifier_name(node)?, node, self.ctx)
    }

    /// Finds the changes that one node makes. Nothing outside of functions counts.
    fn mutations_of(&self, node: AstKind<'a>) -> Vec<Mutation<'a>> {
        let targets = match node {
            AstKind::CallExpression(call) => {
                let is_mutating = callee_name(&call.callee)
                    .is_some_and(|method| MUTATING_METHODS.contains(&method));
                let object = member_object(unwrap_expression(&call.callee));
                object.filter(|_| is_mutating).map(expression_kind).into_iter().collect()
            }
            AstKind::UnaryExpression(it) if it.operator == UnaryOperator::Delete => {
                Some(unwrap_expression(&it.argument))
                    .filter(|it| is_member(*it))
                    .into_iter()
                    .collect()
            }
            AstKind::UpdateExpression(it) => {
                let target = unwrap(self.ctx.nodes().kind(it.argument.node_id()));
                let is_known = identifier_name(target).is_some() || is_member(target);
                is_known.then_some(target).into_iter().collect()
            }
            _ => written_targets(node, self.ctx),
        };
        if targets.is_empty() {
            return Vec::new();
        }
        let Some(function) = enclosing_function(node, self.ctx) else { return Vec::new() };
        let is_call = matches!(node, AstKind::CallExpression(_));
        let mutations = targets.into_iter().filter_map(|target| {
            let root = root_of(target);
            identifier_name(root)?;
            let is_binding = !is_call && identifier_name(target).is_some();
            Some(Mutation { is_binding, node, target, root, function })
        });
        mutations.filter(|mutation| !self.is_harmless(mutation)).collect()
    }

    /// Whether a change is about a ref, or a call like `router.push()`.
    fn is_harmless(&self, mutation: &Mutation<'a>) -> bool {
        if let AstKind::CallExpression(call) = mutation.node
            && self.comes_from_call(expression_kind(&call.callee), |init| {
                HOOKS_WITH_METHODS.iter().any(|hook| is_api_call(init, hook, self.ctx))
            })
        {
            return true;
        }
        if let Some(name) = identifier_name(mutation.target) {
            return is_ref_like_name(name);
        }
        let mut current = unwrap(mutation.target);
        while let Some(object) = member_object(current) {
            if member_property(current).is_some_and(is_ref_like_name) {
                return true;
            }
            current = unwrap_expression(object);
        }
        identifier_name(current).is_some_and(is_ref_like_name)
            || self.comes_from_call(mutation.target, |init| {
                calls_state_or_ref(init, "useRef", &self.additional_ref_hooks)
            })
    }

    /// `isInitializedFromCall`: whether the first name of a chain holds the result of some call.
    fn comes_from_call(&self, node: AstKind<'a>, is_call: impl Fn(AstKind<'a>) -> bool) -> bool {
        let Some(variable) = self.variable_of(root_of(node)) else { return false };
        let origin = self.variable(self.origin_of(variable, false));
        only_definition(origin)
            .filter(|definition| definition.kind == DefinitionKind::Variable)
            .and_then(|definition| initializer(self.ctx.nodes().kind(definition.node)))
            .map(unwrap_expression)
            .is_some_and(|init| matches!(init, AstKind::CallExpression(_)) && is_call(init))
    }

    /// `resolveVariableOrigin`: the first variable behind a chain like `const a = b`.
    ///
    /// @param `is_binding` - Whether a new value for the variable is at stake. Then `const a = b` is
    /// a variable of its own, and only `const { a } = b` leads on.
    fn origin_of(&self, variable: VariableIndex, is_binding: bool) -> VariableIndex {
        let mut seen = FxHashSet::default();
        let mut current = variable;
        while seen.insert(current) {
            let next = only_definition(self.variable(current))
                .filter(|definition| definition.kind == DefinitionKind::Variable)
                .map(|definition| self.ctx.nodes().kind(definition.node))
                .filter(|node| {
                    !is_binding
                        || !matches!(node, AstKind::VariableDeclarator(it)
                            if it.id.is_binding_identifier())
                })
                .and_then(initializer)
                .and_then(|init| self.variable_of(unwrap_expression(init)));
            match next {
                Some(next) => current = next,
                None => break,
            }
        }
        current
    }

    /// `isComponentPropsDefinition`: whether a variable is the first parameter of a component.
    fn is_props(&self, definition: &Definition) -> bool {
        let function = self.ctx.nodes().kind(definition.node);
        definition.kind == DefinitionKind::Parameter
            && is_function(function)
            && self.components.contains(&definition.node)
            && params(function)
                .next()
                .is_some_and(|first| first.span().contains_inclusive(definition.name))
    }

    /// `classifyFrozenOrigin`: why React does not allow a change of a variable.
    fn frozen_origin(
        &self,
        variable: VariableIndex,
        is_binding: bool,
        seen: &mut FxHashSet<VariableIndex>,
    ) -> Option<Frozen<'c, 'a>> {
        if !seen.insert(variable) {
            return None;
        }
        let nodes = self.ctx.nodes();
        let origin = self.variable(self.origin_of(variable, is_binding));
        let definition = only_definition(origin)?;
        if self.is_props(definition) {
            return Some(Frozen::Props(origin.name));
        }
        if definition.kind != DefinitionKind::Variable {
            return None;
        }
        let declarator = nodes.kind(definition.node);
        let Some(init) = initializer(declarator).map(unwrap_expression) else {
            // `for (const item of items)`
            let declaration = nodes.parent_node(definition.node);
            let AstKind::ForOfStatement(statement) = nodes.parent_kind(declaration.id()) else {
                return None;
            };
            if statement.left.node_id() != declaration.id() {
                return None;
            }
            let source = self.variable_of(root_of(expression_kind(&statement.right)))?;
            let inner = self.frozen_origin(source, is_binding, seen)?;
            return Some(Frozen::Iterator(origin.name, inner.name()));
        };
        let spread = match init {
            AstKind::CallExpression(call) => {
                let is_state = calls_state_or_ref(init, "useState", &self.additional_state_hooks);
                let hook = if is_state {
                    callee_name(&call.callee)?
                } else if is_api_call(init, "useReducer", self.ctx) {
                    "useReducer"
                } else {
                    return None;
                };
                let AstKind::VariableDeclarator(declarator) = declarator else { return None };
                let BindingPattern::ArrayPattern(pattern) = &declarator.id else { return None };
                let first = match pattern.elements.first() {
                    Some(first) => first.as_binding_pattern()?.span(),
                    None => pattern.rest.as_ref()?.span,
                };
                return first
                    .contains_inclusive(definition.name)
                    .then_some(Frozen::State(origin.name, hook));
            }
            AstKind::ObjectExpression(object) => {
                let spread = object.properties.iter().filter_map(|property| match property {
                    ObjectPropertyKind::SpreadProperty(it) => Some(&it.argument),
                    _ => None,
                });
                spread.collect::<Vec<_>>()
            }
            AstKind::ArrayExpression(array) => {
                let spread = array.elements.iter().filter_map(|element| match element {
                    ArrayExpressionElement::SpreadElement(it) => Some(&it.argument),
                    _ => None,
                });
                spread.collect()
            }
            _ => return None,
        };
        spread.into_iter().find_map(|argument| {
            let source = self.variable_of(unwrap_expression(argument))?;
            let inner = self.frozen_origin(source, is_binding, seen)?;
            Some(Frozen::ShallowCopy(origin.name, inner.name()))
        })
    }

    /// `inferMutableFunctions`: functions that change a variable from outside, each with the first
    /// change in it.
    fn mutable_functions(
        &self,
        mutations: &[Mutation<'a>],
    ) -> FxHashMap<NodeId, (&'c str, AstKind<'a>)> {
        let scopes = self.ctx.scope_manager();
        let mut functions = FxHashMap::default();
        for mutation in mutations {
            let Some(mut variable) = self.variable_of(mutation.root) else { continue };
            if !mutation.is_binding {
                variable = self.origin_of(variable, false);
            }
            let origin = self.variable(variable);
            let is_global =
                matches!(scopes.scopes[origin.scope].kind, ScopeKind::Global | ScopeKind::Module);
            if origin.defs.is_empty() || is_global {
                continue;
            }
            let owner = origin
                .identifiers
                .first()
                .and_then(|name| enclosing_function(self.ctx.nodes().kind(name.node), self.ctx));
            let mut current = Some(mutation.function);
            while let Some(function) = current {
                if owner.is_some_and(|owner| owner.node_id() == function.node_id()) {
                    break;
                }
                functions.entry(function.node_id()).or_insert((origin.name, mutation.node));
                current = enclosing_function(function, self.ctx);
            }
        }
        functions
    }

    /// What a component hands to React: arguments of Hooks, props of elements, results of Hooks.
    fn sinks(&self, hooks: &[AstKind<'a>]) -> Vec<AstKind<'a>> {
        let mut sinks = Vec::new();
        for node in self.ctx.nodes() {
            match node.kind() {
                AstKind::CallExpression(call) if is_hook_call(call) => {
                    let arguments = call.arguments.iter().map(argument_kind);
                    sinks.extend(arguments.filter(|it| !matches!(it, AstKind::SpreadElement(_))));
                }
                AstKind::JSXAttribute(attribute) => {
                    if let Some(JSXAttributeValue::ExpressionContainer(container)) =
                        &attribute.value
                    {
                        sinks.extend(jsx_expression_kind(&container.expression));
                    }
                }
                _ => {}
            }
        }
        sinks.extend(hooks.iter().flat_map(|hook| return_expressions(*hook, self.ctx)));
        sinks
    }

    /// What a direct change does wrong, in the words of the original.
    fn direct_mutation(&self, mutation: &Mutation<'a>) -> Option<(&'c str, String)> {
        let variable = self.variable_of(mutation.root)?;
        let origin =
            self.frozen_origin(variable, mutation.is_binding, &mut FxHashSet::default())?;
        let detail = match (&origin, mutation.is_binding) {
            (Frozen::Props(_), true) => {
                "It is a prop of this component and must not be reassigned.".to_string()
            }
            (Frozen::Props(_), false) => {
                "It is a prop of this component and must be treated as immutable.".to_string()
            }
            (Frozen::State(_, hook), true) => {
                format!("It is a state value returned from '{hook}' and must not be reassigned.")
            }
            (Frozen::State(_, hook), false) => format!(
                "It is a state value returned from '{hook}' and must be treated as immutable."
            ),
            (Frozen::ShallowCopy(_, original), false) => {
                // `copy.name = 1` only changes the copy, `copy.user.name = 1` does not
                let target = unwrap(mutation.target);
                let changed = if matches!(mutation.node, AstKind::CallExpression(_)) {
                    target
                } else {
                    member_object(target).map_or(target, unwrap_expression)
                };
                if !is_member(changed) {
                    return None;
                }
                format!(
                    "It is a shallow copy of '{original}'; mutating nested values through it mutates '{original}' in place."
                )
            }
            (Frozen::Iterator(_, original), false) => {
                format!("It is an element of '{original}' and must be treated as immutable.")
            }
            (Frozen::ShallowCopy(..) | Frozen::Iterator(..), true) => return None,
        };
        Some((origin.name(), detail))
    }
}

impl Rule for Immutability {
    fn run_once(&self, ctx: &LintContext<'_>) {
        let settings = Settings::from_context(ctx);
        let mut checker = Checker {
            ctx,
            components: FxHashSet::default(),
            additional_ref_hooks: settings.additional_ref_hooks.matcher(),
            additional_state_hooks: settings.additional_state_hooks.matcher(),
        };
        let mutations: Vec<_> =
            ctx.nodes().iter().flat_map(|node| checker.mutations_of(node.kind())).collect();
        // Finding the components costs more than the rest, and few files need it
        if mutations.is_empty() {
            return;
        }
        checker.components = function_components(DEFAULT_COMPONENT_DETECTION_HINT, ctx)
            .iter()
            .map(|component| component.node.node_id())
            .collect();
        let report = |message: String, span: Span| {
            ctx.diagnostic(OxcDiagnostic::warn(message).with_label(span));
        };
        let mut reported = FxHashSet::default();
        let functions = checker.mutable_functions(&mutations);
        if !functions.is_empty() {
            let hooks: Vec<_> = hooks(ctx).iter().map(|hook| hook.node).collect();
            let mut reported_sinks = FxHashSet::default();
            for sink in checker.sinks(&hooks) {
                let Some((name, node)) = resolve_to_function(sink, ctx)
                    .and_then(|function| functions.get(&function.node_id()))
                else {
                    continue;
                };
                if !reported_sinks.insert(sink.node_id()) {
                    continue;
                }
                reported.insert(node.node_id());
                report(
                    format!(
                        "This function may (indirectly) reassign or modify '{name}' after render, which can cause inconsistent behavior on subsequent renders. Consider using state instead."
                    ),
                    sink.span(),
                );
                report(format!("This modifies '{name}'."), node.span());
            }
        }
        for mutation in &mutations {
            if let Some((name, detail)) = checker.direct_mutation(mutation)
                && reported.insert(mutation.node.node_id())
            {
                report(format!("Do not mutate '{name}' directly. {detail}"), mutation.node.span());
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<Immutability>();
}
