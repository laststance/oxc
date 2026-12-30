//! The check behind `exhaustive-deps`.
//!
//! `eslint-plugin-react-hooks` has the original. `@eslint-react/eslint-plugin` ships it twice: as
//! `exhaustive-deps` without a change, and as `unstable-exhaustive-deps` with more options and a few
//! fixes. All of them call [`check`].

use std::{borrow::Cow, cmp::Ordering};

use indexmap::IndexMap;
use rustc_hash::{FxBuildHasher, FxHashMap, FxHashSet};

use oxc_ast::{
    AstKind,
    ast::{
        Argument, BindingPattern, CallExpression, Expression, MemberExpression, VariableDeclarator,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_semantic::{AstNodes, NodeId};
use oxc_span::{GetSpan, Span};

use crate::{
    context::LintContext,
    eslint_parity::{
        source_code::count_line_breaks,
        utils::{
            eslint_react::{
                argument_kind, callee_name, expression_kind, identifier_name, is_function,
                member_object, parent, text_of, unwrap_expression,
            },
            scope_manager::{
                Definition, DefinitionKind, ReferenceIndex, ScopeIndex, ScopeKind, ScopeManager,
                VariableIndex,
            },
        },
    },
    fixer::{FixKind, RuleFix, RuleFixer},
};

/// A set or map that keeps the order in which names came in, like the ones in JavaScript.
type NameMap<T> = IndexMap<String, T, FxBuildHasher>;
type NameSet = indexmap::IndexSet<String, FxBuildHasher>;

/// Options of all three rules.
#[derive(Debug, Default, Clone)]
pub struct Options {
    pub enable_dangerous_autofix: bool,
    pub auto_dependencies_hooks: Vec<String>,
    pub require_explicit_effect_deps: bool,
    /// Set for `unstable-exhaustive-deps`, and empty there without the option `hooks`.
    pub unstable_hooks: Option<HookConfigs>,
}

/// The option `hooks` of `unstable-exhaustive-deps`.
#[derive(Debug, Default, Clone)]
pub struct HookConfigs {
    /// Positions of the callback and of the dependencies, by the name of the hook.
    pub reactive: FxHashMap<String, (usize, usize)>,
    /// What a hook returns without ever changing it.
    pub stable: FxHashMap<String, StableResult>,
}

#[derive(Debug, Clone)]
pub enum StableResult {
    Whole,
    /// Positions in the array that the hook returns.
    Elements(Vec<usize>),
}

/// Reports Hooks whose dependency array does not fit their callback.
///
/// `react/exhaustive-deps`, `eslint_react/exhaustive-deps` and
/// `eslint_react/unstable-exhaustive-deps` call it once per file.
///
/// @param `is_additional_hook` - Tests a name against the pattern for more Hooks. The packages read
/// it from different settings.
pub fn check(ctx: &LintContext<'_>, options: &Options, is_additional_hook: &dyn Fn(&str) -> bool) {
    let mut checker = Checker {
        ctx,
        nodes: ctx.nodes(),
        options,
        is_additional_hook,
        setters: FxHashMap::default(),
        state_values: FxHashSet::default(),
        effect_events: FxHashSet::default(),
        stable_values: FxHashMap::default(),
        functions_without_captures: FxHashMap::default(),
    };
    // Earlier calls fill the caches for later ones, so the order matters
    for node in ctx.nodes() {
        if let AstKind::CallExpression(call) = node.kind() {
            checker.visit_call(call);
        }
    }
}

/// What a callback reads from the component around it.
struct Dependency {
    /// Whether React promises that the value never changes.
    is_stable: bool,
    references: Vec<ReferenceIndex>,
}

/// `isOptional` of each path, such as `props.user` in `props?.user.name`.
type OptionalChains = FxHashMap<String, bool>;

/// The call of a Hook whose callback gets checked.
#[derive(Clone, Copy)]
struct HookCall<'a> {
    call: &'a CallExpression<'a>,
    /// Name without `React.` in front.
    name: &'a str,
    is_effect: bool,
    /// Whether the option says that a compiler fills in the dependencies.
    is_auto_deps: bool,
    /// Position of the dependencies in the arguments.
    dependencies_index: usize,
}

impl<'a> HookCall<'a> {
    /// The callee, `React.useEffect` or `useEffect`.
    fn callee(self) -> AstKind<'a> {
        expression_kind(&self.call.callee)
    }
}

/// `collectRecommendations`: which dependencies are right, wrong and missing.
struct Recommendations {
    suggested: Vec<String>,
    unnecessary: NameSet,
    missing: NameSet,
    duplicate: NameSet,
}

/// The name of the state next to a setter, as in `const [count, setCount] = useState(0)`.
#[derive(Clone, Copy)]
enum StateName<'a> {
    /// `const [, setCount]`
    None,
    /// `const [{ a }, setCount]`
    Pattern,
    Name(&'a str),
}

/// An edit of a fix: the text that comes in place of the span.
type Edit = (Span, String);

/// What the rule knows about one file.
struct Checker<'c, 'a> {
    ctx: &'c LintContext<'a>,
    nodes: &'c AstNodes<'a>,
    options: &'c Options,
    is_additional_hook: &'c dyn Fn(&str) -> bool,
    /// Identifiers of setters, with the state that they set.
    setters: FxHashMap<NodeId, StateName<'a>>,
    /// Identifiers that read a state.
    state_values: FxHashSet<NodeId>,
    /// Identifiers that mean an Effect Event.
    effect_events: FxHashSet<NodeId>,
    stable_values: FxHashMap<VariableIndex, bool>,
    functions_without_captures: FxHashMap<VariableIndex, bool>,
}

/// JavaScript sorts by UTF-16 units.
fn compare(a: &str, b: &str) -> Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}

/// `isEffect`: matches `/Effect($|[^a-z])/`.
fn is_effect_name(name: &str) -> bool {
    name.match_indices("Effect").any(|(start, effect)| {
        !name[start + effect.len()..].starts_with(|char: char| char.is_ascii_lowercase())
    })
}

/// `getNodeWithoutReactNamespace`: the name in `useEffect` and `React.useEffect`.
fn name_without_react(callee: AstKind<'_>) -> Option<&str> {
    match callee {
        AstKind::StaticMemberExpression(member)
            if identifier_name(expression_kind(&member.object)) == Some("React") =>
        {
            Some(member.property.name.as_str())
        }
        AstKind::IdentifierReference(id) => Some(id.name.as_str()),
        _ => None,
    }
}

/// Steps into `value as Type`. Other assertions stay, because the original forgets them.
fn without_as(mut node: AstKind<'_>) -> AstKind<'_> {
    while let AstKind::TSAsExpression(assertion) = node {
        node = expression_kind(&assertion.expression);
    }
    node
}

fn is_function_expression(node: AstKind<'_>) -> bool {
    match node {
        AstKind::ArrowFunctionExpression(_) => true,
        AstKind::Function(function) => is_function(node) && function.is_expression(),
        _ => false,
    }
}

fn is_async(node: AstKind<'_>) -> bool {
    match node {
        AstKind::ArrowFunctionExpression(function) => function.r#async,
        AstKind::Function(function) => function.r#async,
        _ => false,
    }
}

fn is_literal(node: AstKind<'_>) -> bool {
    matches!(
        node,
        AstKind::BooleanLiteral(_)
            | AstKind::NullLiteral(_)
            | AstKind::NumericLiteral(_)
            | AstKind::BigIntLiteral(_)
            | AstKind::RegExpLiteral(_)
            | AstKind::StringLiteral(_)
    )
}

/// The `elements` of an array pattern. A hole is `None`, and `...rest` counts too.
fn pattern_elements<'a>(pattern: &'a BindingPattern<'a>) -> Option<Vec<Option<AstKind<'a>>>> {
    let BindingPattern::ArrayPattern(array) = pattern else { return None };
    let mut elements: Vec<_> = array
        .elements
        .iter()
        .map(|element| match element.as_binding_pattern()? {
            BindingPattern::BindingIdentifier(id) => Some(AstKind::BindingIdentifier(id)),
            BindingPattern::ObjectPattern(it) => Some(AstKind::ObjectPattern(it)),
            BindingPattern::ArrayPattern(it) => Some(AstKind::ArrayPattern(it)),
            BindingPattern::AssignmentPattern(it) => Some(AstKind::AssignmentPattern(it)),
        })
        .collect();
    elements.extend(array.rest.as_ref().map(|rest| Some(AstKind::BindingRestElement(rest))));
    Some(elements)
}

/// `count` in `[count = 0]`, which only `unstable-exhaustive-deps` looks at.
fn without_default<'a>(element: AstKind<'a>, nodes: &AstNodes<'a>) -> AstKind<'a> {
    match element {
        AstKind::AssignmentPattern(pattern) => nodes.kind(pattern.left.node_id()),
        _ => element,
    }
}

/// `getConstructionExpressionType`: how a message calls a value that is new in every render.
fn construction_type(node: AstKind<'_>) -> Option<&'static str> {
    fn is_construction<'a>(expression: &'a Expression<'a>) -> bool {
        construction_type(expression_kind(expression)).is_some()
    }
    Some(match node {
        AstKind::ObjectExpression(_) => "object",
        AstKind::ArrayExpression(_) => "array",
        AstKind::ArrowFunctionExpression(_) | AstKind::Function(_) => "function",
        AstKind::Class(_) => "class",
        AstKind::ConditionalExpression(it)
            if is_construction(&it.consequent) || is_construction(&it.alternate) =>
        {
            "conditional"
        }
        AstKind::LogicalExpression(it)
            if is_construction(&it.left) || is_construction(&it.right) =>
        {
            "logical expression"
        }
        AstKind::JSXFragment(_) => "JSX fragment",
        AstKind::JSXElement(_) => "JSX element",
        AstKind::AssignmentExpression(it) if is_construction(&it.right) => "assignment expression",
        AstKind::NewExpression(_) => "object construction",
        AstKind::RegExpLiteral(_) => "regular expression",
        AstKind::TSAsExpression(it) => {
            return construction_type(expression_kind(&it.expression));
        }
        _ => return None,
    })
}

/// `analyzePropertyChain`: the path that an expression reads, such as `props.user.name`.
///
/// @param `chains` - Learns which members of the path are read with `?.`.
/// @returns `None` where the original throws an error for an unsupported node.
fn analyze_property_chain(
    node: AstKind<'_>,
    mut chains: Option<&mut OptionalChains>,
) -> Option<String> {
    let (object, property, is_optional) = match node {
        AstKind::StaticMemberExpression(member) => {
            (&member.object, member.property.name.as_str(), member.optional)
        }
        AstKind::ChainExpression(chain) => match chain.expression.as_member_expression()? {
            MemberExpression::StaticMemberExpression(member) => {
                (&member.object, member.property.name.as_str(), member.optional)
            }
            // The original forgets to ask whether `a?.[b]` is computed
            MemberExpression::ComputedMemberExpression(member) => {
                let property = identifier_name(expression_kind(&member.expression))?;
                (&member.object, property, member.optional)
            }
            MemberExpression::PrivateFieldExpression(_) => return None,
        },
        _ => {
            let name = identifier_name(node)?.to_string();
            if let Some(chains) = chains {
                chains.insert(name.clone(), false);
            }
            return Some(name);
        }
    };
    let object = analyze_property_chain(expression_kind(object), chains.as_deref_mut())?;
    let path = format!("{object}.{property}");
    if let Some(chains) = chains {
        // One read without `?.` proves that the object is there
        if is_optional {
            chains.entry(path.clone()).or_insert(true);
        } else {
            chains.insert(path.clone(), false);
        }
    }
    Some(path)
}

/// `formatDependency`: a path with `?.` where the code has it.
fn format_dependency(path: &str, chains: &OptionalChains) -> String {
    let mut formatted = String::new();
    let mut end = 0;
    for member in path.split('.') {
        if end > 0 {
            end += 1;
        }
        end += member.len();
        if !formatted.is_empty() {
            let is_optional = chains.get(&path[..end]).copied().unwrap_or_default();
            formatted.push_str(if is_optional { "?." } else { "." });
        }
        formatted.push_str(member);
    }
    formatted
}

/// `joinEnglish`: `a`, `a and b`, or `a, b, and c`.
fn join_english(names: &[String]) -> String {
    match names {
        [first, second] => format!("{first} and {second}"),
        [first @ .., last] if !first.is_empty() => format!("{}, and {last}", first.join(", ")),
        names => names.concat(),
    }
}

/// `getWarningMessage`: the part of a message that lists dependencies.
fn describe_dependencies(
    dependencies: &NameSet,
    article: &str,
    label: &str,
    verb: &str,
    chains: &OptionalChains,
) -> Option<String> {
    if dependencies.is_empty() {
        return None;
    }
    let mut names: Vec<_> = dependencies.iter().cloned().collect();
    names.sort_by(|a, b| compare(a, b));
    let names: Vec<_> =
        names.iter().map(|name| format!("'{}'", format_dependency(name, chains))).collect();
    let list = join_english(&names);
    Some(if names.len() > 1 {
        format!("{label} dependencies: {list}. Either {verb} them or remove the dependency array.")
    } else {
        format!(
            "{article} {label} dependency: {list}. Either {verb} it or remove the dependency array."
        )
    })
}

fn unknown_dependencies(name: &str) -> String {
    format!(
        "React Hook {name} received a function whose dependencies are unknown. Pass an inline function instead."
    )
}

/// Dependencies as a tree, where `props.user` is below `props`.
#[derive(Default)]
struct DependencyTree {
    /// Whether the callback reads this path.
    is_used: bool,
    /// Whether the callback reads this path or one below it.
    is_subtree_used: bool,
    /// Whether the array has this path, or it never changes.
    is_satisfied: bool,
    children: NameMap<Self>,
}

impl DependencyTree {
    /// `getOrCreateNodeByPath`.
    ///
    /// @param `visit` - Gets every node on the way.
    fn node(&mut self, path: &str, mut visit: impl FnMut(&mut Self)) -> &mut Self {
        let mut node = self;
        for key in path.split('.') {
            node = node.children.entry(key.to_string()).or_default();
            visit(node);
        }
        node
    }

    /// `scanTreeRecursively`: finds the shortest paths that the array has and those that it lacks.
    fn scan(&self, path: &str, missing: &mut NameSet, satisfying: &mut NameSet) {
        for (key, child) in &self.children {
            let path = if path.is_empty() { key.clone() } else { format!("{path}.{key}") };
            if child.is_satisfied {
                if child.is_subtree_used {
                    satisfying.insert(path);
                }
            } else if child.is_used {
                missing.insert(path);
            } else {
                child.scan(&path, missing, satisfying);
            }
        }
    }
}

/// `collectRecommendations`: compares what a callback reads with the dependency array.
fn collect_recommendations(
    dependencies: &NameMap<Dependency>,
    declared: &[String],
    external: &NameSet,
    is_effect: bool,
) -> Recommendations {
    let mut tree = DependencyTree::default();
    for path in dependencies.keys() {
        tree.node(path, |node| node.is_subtree_used = true).is_used = true;
    }
    let stable = dependencies.iter().filter(|(_, it)| it.is_stable).map(|(path, _)| path);
    for path in declared.iter().chain(stable) {
        tree.node(path, |_| {}).is_satisfied = true;
    }
    let (mut missing, mut satisfying) = (NameSet::default(), NameSet::default());
    tree.scan("", &mut missing, &mut satisfying);

    let mut suggested: Vec<String> = Vec::new();
    let (mut unnecessary, mut duplicate) = (NameSet::default(), NameSet::default());
    for key in declared {
        if satisfying.contains(key) {
            if suggested.contains(key) {
                duplicate.insert(key.clone());
            } else {
                suggested.push(key.clone());
            }
        } else if is_effect && !key.ends_with(".current") && !external.contains(key) {
            // An effect can depend on a value only to run again
            if !suggested.contains(key) {
                suggested.push(key.clone());
            }
        } else {
            unnecessary.insert(key.clone());
        }
    }
    suggested.extend(missing.iter().cloned());
    Recommendations { suggested, unnecessary, missing, duplicate }
}

/// The scopes that matter for one callback.
struct CallbackScopes {
    /// Function node of the callback.
    node: NodeId,
    scope: ScopeIndex,
    /// Function that holds the call of the Hook.
    component: ScopeIndex,
    /// Scopes from the callback up to the component. Their variables are new in every render.
    pure: Vec<ScopeIndex>,
}

impl<'c, 'a> Checker<'c, 'a> {
    fn scopes(&self) -> &'c ScopeManager<'a> {
        self.ctx.scope_manager()
    }

    fn definition(&self, variable: VariableIndex) -> Option<&'c Definition> {
        self.scopes().variables[variable].defs.first()
    }

    fn declarator(&self, def: &Definition) -> Option<&'a VariableDeclarator<'a>> {
        match self.nodes.kind(def.node) {
            AstKind::VariableDeclarator(declarator) => Some(declarator),
            _ => None,
        }
    }

    fn identifier(&self, reference: ReferenceIndex) -> AstKind<'a> {
        self.nodes.kind(self.scopes().references[reference].identifier.node)
    }

    fn parent(&self, node: AstKind<'a>) -> AstKind<'a> {
        parent(node, self.ctx)
    }

    /// `reportProblem`: reports with a suggestion, which the option also turns into a fix.
    fn report(&self, span: Span, message: String, suggestion: Option<(String, Vec<Edit>)>) {
        let diagnostic = OxcDiagnostic::warn(message).with_label(span);
        let Some((title, edits)) = suggestion else {
            self.ctx.diagnostic(diagnostic);
            return;
        };
        let suggest = |fixer: RuleFixer<'_, 'a>| -> RuleFix {
            let fixer = fixer.for_multifix();
            let mut fix = fixer.new_fix_with_capacity(edits.len());
            for (span, text) in &edits {
                fix.push(fixer.replace(*span, text.clone()));
            }
            fix.with_message(title)
        };
        if self.options.enable_dangerous_autofix {
            self.ctx.diagnostics_with_multiple_fixes(
                diagnostic,
                (FixKind::Fix, suggest.clone()),
                (FixKind::Suggestion, suggest),
            );
        } else {
            self.ctx.diagnostic_with_suggestion(diagnostic, suggest);
        }
    }

    /// `getReactiveHookCallbackIndex`: the position of the callback in the arguments of a Hook.
    fn callback_index(&self, callee: AstKind<'a>, allows_additional: bool) -> Option<usize> {
        match name_without_react(callee)? {
            "useEffect" | "useLayoutEffect" | "useCallback" | "useMemo" => Some(0),
            "useImperativeHandle" => Some(1),
            name => {
                let is_plain = matches!(callee, AstKind::IdentifierReference(_));
                (allows_additional && is_plain && (self.is_additional_hook)(name)).then_some(0)
            }
        }
    }

    /// `visitCallExpression`: finds the callback and the dependencies in a call of a Hook.
    fn visit_call(&mut self, call: &'a CallExpression<'a>) {
        let callee = expression_kind(&call.callee);
        let configured = self.options.unstable_hooks.as_ref().and_then(|hooks| {
            let name = callee_name(&call.callee)?;
            hooks
                .reactive
                .get(name)
                .map(|(callback, dependencies)| (name, *callback, *dependencies))
        });
        let (name, callback_index, dependencies_index) = if let Some(configured) = configured {
            configured
        } else {
            let Some(index) = self.callback_index(callee, true) else { return };
            let Some(name) = name_without_react(callee) else { return };
            (name, index, index + 1)
        };
        let argument = |index: usize| call.arguments.get(index).map(argument_kind);
        let hook = HookCall {
            call,
            name,
            is_effect: is_effect_name(name),
            is_auto_deps: self.options.auto_dependencies_hooks.iter().any(|hook| hook == name),
            dependencies_index,
        };
        let dependencies_argument = argument(dependencies_index);
        let declared =
            dependencies_argument.filter(|node| identifier_name(*node) != Some("undefined"));
        let Some(callback) = argument(callback_index) else {
            if configured.is_some() {
                // A wrong option does not make a call wrong, unless React has the hook too
                let built_in = self.callback_index(callee, false);
                if built_in.is_none_or(|index| argument(index).is_some()) {
                    return;
                }
            }
            self.report(callee.span(), format!("React Hook {name} requires an effect callback. Did you forget to pass a callback to the hook?"), None);
            return;
        };
        if dependencies_argument.is_none()
            && hook.is_effect
            && self.options.require_explicit_effect_deps
        {
            self.report(callee.span(), format!("React Hook {name} always requires dependencies. Please add a dependency array or an explicit `undefined`"), None);
        }
        let is_left_to_compiler =
            hook.is_auto_deps && matches!(declared, Some(AstKind::NullLiteral(_)));
        if (declared.is_none() || is_left_to_compiler) && !hook.is_effect {
            if matches!(name, "useMemo" | "useCallback") {
                self.report(callee.span(), format!("React Hook {name} does nothing when called with only one argument. Did you forget to pass an array of dependencies?"), None);
            }
            return;
        }
        let callback = without_as(callback);
        if is_function_expression(callback) {
            self.visit_function(callback, declared, hook);
            return;
        }
        let AstKind::IdentifierReference(callback) = callback else {
            if configured.is_none() {
                self.report(callee.span(), unknown_dependencies(name), None);
            }
            return;
        };
        let Some(declared) = declared.filter(|_| !is_left_to_compiler) else { return };
        let callback_name = callback.name.as_str();
        if let AstKind::ArrayExpression(array) = declared
            && array.elements.iter().any(|element| {
                element.as_expression().is_some_and(|element| {
                    identifier_name(expression_kind(element)) == Some(callback_name)
                })
            })
        {
            return;
        }
        let scopes = self.scopes();
        let scope = scopes.scope_of(callback.node_id(), self.ctx);
        let Some(variable) = scopes.variable_in(scope, callback_name) else { return };
        if let Some(def) = self.definition(variable) {
            let function = match self.nodes.kind(def.node) {
                _ if def.kind == DefinitionKind::Parameter => {
                    self.report(callee.span(), unknown_dependencies(name), None);
                    return;
                }
                node @ AstKind::Function(function)
                    if def.kind == DefinitionKind::FunctionName
                        && function.is_function_declaration() =>
                {
                    Some(node)
                }
                AstKind::VariableDeclarator(declarator) => declarator
                    .init
                    .as_ref()
                    .map(expression_kind)
                    .filter(|init| is_function_expression(*init)),
                _ => None,
            };
            if let Some(function) = function {
                self.visit_function(function, Some(declared), hook);
                return;
            }
        }
        self.report(
            callee.span(),
            format!("React Hook {name} has a missing dependency: '{callback_name}'. Either include it or remove the dependency array."),
            Some((
                format!("Update the dependencies array to be: [{callback_name}]"),
                vec![(declared.span(), format!("[{callback_name}]"))],
            )),
        );
    }

    /// `isStableKnownHookValue`: whether React promises that a value never changes.
    ///
    /// It also learns about setters, states and Effect Events on the way.
    fn is_stable_value(&mut self, variable: VariableIndex) -> bool {
        if let Some(is_stable) = self.stable_values.get(&variable) {
            return *is_stable;
        }
        let is_stable = self.is_stable_known_hook_value(variable).unwrap_or_default()
            || self.is_configured_stable_hook_value(variable).unwrap_or_default();
        self.stable_values.insert(variable, is_stable);
        is_stable
    }

    fn is_stable_known_hook_value(&mut self, index: VariableIndex) -> Option<bool> {
        let is_unstable_rule = self.options.unstable_hooks.is_some();
        let scopes = self.scopes();
        let variable = &scopes.variables[index];
        let def = if is_unstable_rule {
            let mut initialized = variable.defs.iter().filter(|def| {
                def.kind == DefinitionKind::Variable
                    && self.declarator(def).is_some_and(|declarator| declarator.init.is_some())
            });
            let def = initialized.next()?;
            if initialized.next().is_some() {
                return None;
            }
            def
        } else {
            variable.defs.first()?
        };
        let declarator = self.declarator(def)?;
        let init = without_as(expression_kind(declarator.init.as_ref()?));
        if matches!(
            init,
            AstKind::StringLiteral(_) | AstKind::NumericLiteral(_) | AstKind::NullLiteral(_)
        ) && matches!(self.nodes.parent_kind(def.node), AstKind::VariableDeclaration(declaration)
            if declaration.kind.is_const())
        {
            return Some(true);
        }
        let AstKind::CallExpression(call) = init else { return None };
        let hook = name_without_react(expression_kind(&call.callee))?;
        let identifiers = |references: &[ReferenceIndex]| -> Vec<NodeId> {
            references.iter().map(|it| scopes.references[*it].identifier.node).collect()
        };
        let is_plain = matches!(declarator.id, BindingPattern::BindingIdentifier(_));
        if hook == "useRef" && is_plain {
            return Some(true);
        }
        if hook == "useEffectEvent" && is_plain {
            self.effect_events.extend(identifiers(&variable.references));
            return Some(true);
        }
        let elements = pattern_elements(&declarator.id)?;
        let is_fitting = match hook {
            "useActionState" if is_unstable_rule => elements.len() >= 2,
            "useState" | "useReducer" | "useActionState" | "useTransition" => elements.len() == 2,
            _ => false,
        };
        if !is_fitting {
            return None;
        }
        let element = |index: usize| {
            let element = elements[index]?;
            Some(if is_unstable_rule { without_default(element, self.nodes) } else { element })
        };
        let is_variable = |element: Option<AstKind<'a>>| {
            element.is_some_and(|element| {
                if is_unstable_rule {
                    variable.identifiers.iter().any(|id| id.node == element.node_id())
                } else {
                    variable.identifiers.first().is_some_and(|id| id.node == element.node_id())
                }
            })
        };
        if is_variable(element(1)) {
            if hook == "useState" {
                let state = match element(0) {
                    None => StateName::None,
                    Some(element) => {
                        identifier_name(element).map_or(StateName::Pattern, StateName::Name)
                    }
                };
                let mut writes = 0;
                for reference in &variable.references {
                    let reference = &scopes.references[*reference];
                    let is_reassigned = if is_unstable_rule {
                        reference.is_write && !reference.is_init
                    } else {
                        writes += usize::from(reference.is_write);
                        writes > 1
                    };
                    if is_reassigned {
                        return None;
                    }
                    self.setters.insert(reference.identifier.node, state);
                }
            }
            return Some(true);
        }
        if hook == "useState" && is_variable(element(0)) {
            self.state_values.extend(identifiers(&variable.references));
        }
        None
    }

    /// `isConfiguredStableHookValue`: whether the option `hooks` promises that a value never changes.
    fn is_configured_stable_hook_value(&self, index: VariableIndex) -> Option<bool> {
        let hooks =
            self.options.unstable_hooks.as_ref().filter(|hooks| !hooks.stable.is_empty())?;
        let scopes = self.scopes();
        let variable = &scopes.variables[index];
        let mut declarators = variable
            .defs
            .iter()
            .filter(|def| def.kind == DefinitionKind::Variable)
            .filter_map(|def| self.declarator(def))
            .filter(|declarator| declarator.init.is_some());
        let declarator = declarators.next()?;
        if declarators.next().is_some() {
            return None;
        }
        let AstKind::CallExpression(call) = unwrap_expression(declarator.init.as_ref()?) else {
            return None;
        };
        let result = hooks.stable.get(callee_name(&call.callee)?)?;
        let is_reassigned = variable.references.iter().any(|reference| {
            let reference = &scopes.references[*reference];
            reference.is_write && !reference.is_init
        });
        if is_reassigned {
            return None;
        }
        let StableResult::Elements(stable) = result else {
            return Some(matches!(declarator.id, BindingPattern::BindingIdentifier(_)));
        };
        let index = pattern_elements(&declarator.id)?.into_iter().position(|element| {
            element.is_some_and(|element| {
                let node = without_default(element, self.nodes).node_id();
                variable.identifiers.iter().any(|id| id.node == node)
            })
        })?;
        Some(stable.contains(&index))
    }

    /// `isFunctionWithoutCapturedValues`: a function that reads nothing from the component.
    fn is_function_without_captures(
        &mut self,
        variable: VariableIndex,
        callback: &CallbackScopes,
    ) -> bool {
        // The answer belongs to the callback that asked first, like in the original
        if let Some(is_pure) = self.functions_without_captures.get(&variable) {
            return *is_pure;
        }
        let is_pure = self.captures_nothing(variable, callback).unwrap_or_default();
        self.functions_without_captures.insert(variable, is_pure);
        is_pure
    }

    fn captures_nothing(
        &mut self,
        variable: VariableIndex,
        callback: &CallbackScopes,
    ) -> Option<bool> {
        let scopes = self.scopes();
        let def = self.definition(variable)?;
        let node = self.nodes.kind(def.node);
        let function = *scopes.scopes[callback.component].child_scopes.iter().find(|child| {
            let block = self.nodes.kind(scopes.scopes[**child].block);
            match node {
                AstKind::Function(function) if function.is_function_declaration() => {
                    function.id.is_some() && block.node_id() == def.node
                }
                AstKind::VariableDeclarator(_) => self.parent(block).node_id() == def.node,
                _ => false,
            }
        })?;
        for reference in &scopes.scopes[function].through {
            if let Some(variable) = scopes.references[*reference].resolved
                && callback.pure.contains(&scopes.variables[variable].scope)
                && !self.is_stable_value(variable)
            {
                return None;
            }
        }
        Some(true)
    }

    /// `isInsideEffectCleanup`: whether a reference is in a function that the effect returns.
    fn is_inside_cleanup(&self, reference: ReferenceIndex, callback: NodeId) -> bool {
        let scopes = self.scopes();
        let mut is_inside = false;
        let mut scope = Some(scopes.references[reference].from);
        while let Some(current) = scope {
            let current = &scopes.scopes[current];
            if current.block == callback {
                break;
            }
            if current.kind == ScopeKind::Function {
                let block = self.nodes.kind(current.block);
                is_inside = matches!(self.parent(block), AstKind::ReturnStatement(_));
            }
            scope = current.upper;
        }
        is_inside
    }

    /// `getDependency`: the longest path without a call that starts with an identifier.
    fn dependency_node(&self, identifier: AstKind<'a>) -> AstKind<'a> {
        let mut node = identifier;
        loop {
            let above = self.parent(node);
            match above {
                AstKind::StaticMemberExpression(member)
                    if expression_kind(&member.object).node_id() == node.node_id()
                        && member.property.name != "current"
                        && !self.is_callee(above) =>
                {
                    node = above;
                }
                AstKind::AssignmentExpression(assignment)
                    if assignment.left.node_id() == node.node_id() =>
                {
                    // Writing to `a.b` only needs `a`
                    return member_object(node).map_or(node, expression_kind);
                }
                _ => return node,
            }
        }
    }

    fn is_callee(&self, node: AstKind<'a>) -> bool {
        matches!(self.parent(node), AstKind::CallExpression(call)
            if expression_kind(&call.callee).node_id() == node.node_id())
    }

    /// `current` in `ref.current`, if the node is `ref`.
    fn current_property(&self, node: AstKind<'a>) -> Option<Span> {
        match self.parent(node) {
            AstKind::StaticMemberExpression(member) if member.property.name == "current" => {
                Some(member.property.span)
            }
            _ => None,
        }
    }

    /// `gatherDependenciesRecursively`: collects what a scope reads from the component.
    fn gather_dependencies(
        &mut self,
        scope: ScopeIndex,
        callback: &CallbackScopes,
        hook: HookCall<'a>,
        found: &mut Gathered<'a>,
    ) {
        let scopes = self.scopes();
        for index in &scopes.scopes[scope].references {
            let reference = &scopes.references[*index];
            let Some(variable) = reference.resolved else { continue };
            if !callback.pure.contains(&scopes.variables[variable].scope) {
                continue;
            }
            let node = self.dependency_node(self.identifier(*index));
            // Only a tag name such as `<日本 />` has no path
            let path = analyze_property_chain(node, Some(&mut found.chains))
                .unwrap_or_else(|| reference.identifier.name.to_string());
            if hook.is_effect
                && identifier_name(node).is_some()
                && self.current_property(node).is_some()
                && self.is_inside_cleanup(*index, callback.node)
            {
                found.refs_in_cleanup.insert(path.clone(), (*index, node));
            }
            if matches!(self.parent(node), AstKind::TSTypeQuery(_) | AstKind::TSTypeReference(_)) {
                continue;
            }
            let Some(def) = self.definition(variable) else { continue };
            // `const stop = useEffect(() => stop())` reads its own result
            let is_own_result = self
                .declarator(def)
                .and_then(|declarator| declarator.init.as_ref())
                .is_some_and(|init| {
                    let callback = self.nodes.kind(callback.node);
                    expression_kind(init).node_id() == self.parent(callback).node_id()
                });
            if is_own_result {
                continue;
            }
            if let Some(dependency) = found.dependencies.get_mut(&path) {
                dependency.references.push(*index);
                continue;
            }
            let is_stable = self.is_stable_value(variable)
                || self.is_function_without_captures(variable, callback);
            found.dependencies.insert(path, Dependency { is_stable, references: vec![*index] });
        }
        for child in &scopes.scopes[scope].child_scopes {
            self.gather_dependencies(*child, callback, hook, found);
        }
    }

    /// `visitFunctionWithDependencies`: compares a callback with its dependency array.
    fn visit_function(
        &mut self,
        function: AstKind<'a>,
        declared: Option<AstKind<'a>>,
        hook: HookCall<'a>,
    ) {
        if hook.is_effect && is_async(function) {
            self.report(function.span(), "Effect callbacks are synchronous to prevent race conditions. Put the async function inside:\n\nuseEffect(() => {\n  async function fetchData() {\n    // You can await here\n    const response = await MyAPI.getData(someId);\n    // ...\n  }\n  fetchData();\n}, [someId]); // Or [] if effect doesn't need props or state\n\nLearn more about data fetching with Hooks: https://react.dev/link/hooks-data-fetching".to_string(), None);
        }
        let Some(callback) = self.callback_scopes(function) else { return };
        let mut found = Gathered::default();
        self.gather_dependencies(callback.scope, &callback, hook, &mut found);
        self.report_refs_in_cleanup(&found);
        if self.report_stale_assignments(&found, hook) {
            return;
        }
        match declared {
            // The compiler fills in the dependencies
            None | Some(AstKind::NullLiteral(_)) if hook.is_auto_deps => {}
            None => self.report_endless_updates(function, &found, hook),
            Some(declared) => self.check_declared(declared, &callback, &found, hook),
        }
    }

    fn callback_scopes(&self, function: AstKind<'a>) -> Option<CallbackScopes> {
        let scopes = self.scopes();
        let scope = scopes.acquire(function.node_id())?;
        let mut pure = Vec::new();
        let mut current = scopes.scopes[scope].upper;
        while let Some(index) = current {
            pure.push(index);
            if scopes.scopes[index].kind == ScopeKind::Function {
                return Some(CallbackScopes {
                    node: function.node_id(),
                    scope,
                    component: index,
                    pure,
                });
            }
            current = scopes.scopes[index].upper;
        }
        None
    }

    /// Reports `ref.current` in a cleanup, unless the code itself sets `ref.current`.
    fn report_refs_in_cleanup(&self, found: &Gathered<'a>) {
        let scopes = self.scopes();
        for (path, (reference, node)) in &found.refs_in_cleanup {
            let is_assigned = scopes.references[*reference].resolved.is_some_and(|variable| {
                scopes.variables[variable].references.iter().any(|reference| {
                    let identifier = self.identifier(*reference);
                    let member = self.parent(identifier);
                    self.current_property(identifier).is_some()
                        && matches!(self.parent(member), AstKind::AssignmentExpression(it)
                            if it.left.node_id() == member.node_id())
                })
            });
            let Some(property) = self.current_property(*node).filter(|_| !is_assigned) else {
                continue;
            };
            self.report(property, format!("The ref value '{path}.current' will likely have changed by the time this effect cleanup function runs. If this ref points to a node rendered by React, copy '{path}.current' to a variable inside the effect, and use that variable in the cleanup function."), None);
        }
    }

    /// Reports the first assignment to each variable of the component.
    ///
    /// @returns whether there was one.
    fn report_stale_assignments(&self, found: &Gathered<'a>, hook: HookCall<'a>) -> bool {
        let scopes = self.scopes();
        let mut has_stale = false;
        for (path, dependency) in &found.dependencies {
            let value =
                dependency.references.iter().find_map(|it| scopes.references[*it].write_expr);
            let Some(value) = value else { continue };
            has_stale = true;
            let callee = text_of(hook.callee(), self.ctx);
            self.report(self.nodes.kind(value).span(), format!("Assignments to the '{path}' variable from inside React Hook {callee} will be lost after each render. To preserve the value over time, store it in a useRef Hook and keep the mutable value in the '.current' property. Otherwise, you can move this variable directly inside {callee}."), None);
        }
        has_stale
    }

    /// Reports an effect without dependencies that sets state, which starts the effect again.
    fn report_endless_updates(
        &self,
        function: AstKind<'a>,
        found: &Gathered<'a>,
        hook: HookCall<'a>,
    ) {
        let scopes = self.scopes();
        let is_direct = |reference: &ReferenceIndex| {
            let reference = &scopes.references[*reference];
            if !self.setters.contains_key(&reference.identifier.node) {
                return false;
            }
            let mut scope = Some(reference.from);
            while let Some(current) = scope
                && scopes.scopes[current].kind != ScopeKind::Function
            {
                scope = scopes.scopes[current].upper;
            }
            scope.is_some_and(|scope| scopes.scopes[scope].block == function.node_id())
        };
        let Some(setter) = found
            .dependencies
            .iter()
            .find(|(_, dependency)| dependency.references.iter().any(is_direct))
            .map(|(path, _)| path)
        else {
            return;
        };
        let suggested =
            collect_recommendations(&found.dependencies, &[], &NameSet::default(), true).suggested;
        let array = format!("[{}]", suggested.join(", "));
        let (place, edit) = if self.options.unstable_hooks.is_some() {
            let place = if hook.dependencies_index == 1 {
                Cow::Borrowed("as a second argument")
            } else {
                Cow::Owned(format!(
                    "as the dependencies argument (index {})",
                    hook.dependencies_index
                ))
            };
            (place, self.insert_dependencies(hook, &array))
        } else {
            let end = Span::empty(function.span().end);
            (Cow::Borrowed("as a second argument"), Some((end, format!(", {array}"))))
        };
        let name = hook.name;
        self.report(
            hook.callee().span(),
            format!("React Hook {name} contains a call to '{setter}'. Without a list of dependencies, this can lead to an infinite chain of updates. To fix this, pass {array} {place} to the {name} Hook."),
            edit.map(|edit| (format!("Add dependencies array: {array}"), vec![edit])),
        );
    }

    /// How `unstable-exhaustive-deps` adds the dependencies to a call, if it can.
    fn insert_dependencies(&self, hook: HookCall<'a>, array: &str) -> Option<Edit> {
        let arguments = &hook.call.arguments;
        let index = hook.dependencies_index;
        if arguments.iter().take(index + 1).any(Argument::is_spread) {
            return None;
        }
        if let Some(argument) = arguments.get(index).map(argument_kind) {
            return (identifier_name(argument) == Some("undefined"))
                .then(|| (argument.span(), array.to_string()));
        }
        if arguments.len() != index {
            return None;
        }
        let close = hook.call.span.end - 1;
        let last = Span::new(arguments.last()?.span().end, close);
        match self.find_comma(last) {
            Some(comma) => Some((Span::empty(comma + 1), format!(" {array}"))),
            None => Some((Span::empty(close), format!(", {array}"))),
        }
    }

    /// Finds the comma behind the last argument, past any comments.
    fn find_comma(&self, span: Span) -> Option<u32> {
        let mut at = span.start;
        for comment in self.ctx.comments() {
            if comment.span.start < at || comment.span.start >= span.end {
                continue;
            }
            if let Some(comma) = self.ctx.source_range(Span::new(at, comment.span.start)).find(',')
            {
                return u32::try_from(comma).ok().map(|comma| at + comma);
            }
            at = comment.span.end;
        }
        let comma = self.ctx.source_range(Span::new(at, span.end)).find(',')?;
        u32::try_from(comma).ok().map(|comma| at + comma)
    }

    /// Reads the entries of the dependency array, and reports those that it cannot check.
    ///
    /// @returns the entries, and those among them that come from outside of the component.
    fn read_declared(
        &self,
        declared: AstKind<'a>,
        callback: &CallbackScopes,
        found: &Gathered<'a>,
        hook: HookCall<'a>,
    ) -> (Vec<String>, NameSet) {
        let callee = text_of(hook.callee(), self.ctx);
        let (mut keys, mut external) = (Vec::new(), NameSet::default());
        let array = match declared {
            AstKind::TSAsExpression(assertion) => expression_kind(&assertion.expression),
            _ => declared,
        };
        let AstKind::ArrayExpression(array) = array else {
            self.report(declared.span(), format!("React Hook {callee} was passed a dependency list that is not an array literal. This means we can't statically verify whether you've passed the correct dependencies."), None);
            return (keys, external);
        };
        for element in &array.elements {
            if element.is_elision() {
                continue;
            }
            let Some(element) = element.as_expression().map(expression_kind) else {
                self.report(element.span(), format!("React Hook {callee} has a spread element in its dependency array. This means we can't statically verify whether you've passed the correct dependencies."), None);
                continue;
            };
            let span = element.span();
            if self.effect_events.contains(&element.node_id()) {
                let text = text_of(element, self.ctx);
                self.report(
                    span,
                    format!("Functions returned from `useEffectEvent` must not be included in the dependency array. Remove `{text}` from the list."),
                    Some((format!("Remove the dependency `{text}`"), vec![(span, String::new())])),
                );
            }
            let Some(key) = analyze_property_chain(element, None) else {
                let text = text_of(element, self.ctx);
                let message = if is_literal(element) {
                    let name = match element {
                        AstKind::StringLiteral(literal) => literal.value.as_str(),
                        _ => None,
                    };
                    let advice = match name {
                        Some(name) if found.dependencies.contains_key(name) => {
                            format!("Did you mean to include {name} in the array instead?")
                        }
                        _ => "You can safely remove it.".to_string(),
                    };
                    format!(
                        "The {text} literal is not a valid dependency because it never changes. {advice}"
                    )
                } else {
                    format!(
                        "React Hook {callee} has a complex expression in the dependency array. Extract it to a separate variable so it can be statically checked."
                    )
                };
                self.report(span, message, None);
                continue;
            };
            let mut root = element;
            loop {
                root = match root {
                    AstKind::ChainExpression(chain) => {
                        match chain.expression.as_member_expression() {
                            Some(member) => expression_kind(member.object()),
                            None => break,
                        }
                    }
                    _ => match member_object(root) {
                        Some(object) => expression_kind(object),
                        None => break,
                    },
                };
            }
            let scopes = self.scopes();
            let is_external = scopes.scopes[callback.component]
                .through
                .iter()
                .any(|it| scopes.references[*it].identifier.node == root.node_id());
            if is_external {
                external.insert(key.clone());
            }
            keys.push(key);
        }
        (keys, external)
    }

    /// Checks a callback against its dependency array.
    fn check_declared(
        &self,
        declared_node: AstKind<'a>,
        callback: &CallbackScopes,
        found: &Gathered<'a>,
        hook: HookCall<'a>,
    ) {
        let dependencies = &found.dependencies;
        let (declared, external) = self.read_declared(declared_node, callback, found, hook);
        let Recommendations { mut suggested, unnecessary, missing, duplicate } =
            collect_recommendations(dependencies, &declared, &external, hook.is_effect);
        if unnecessary.is_empty() && missing.is_empty() && duplicate.is_empty() {
            self.report_constructions(&declared, declared_node, callback, hook);
            return;
        }
        // Only an effect may keep entries that it does not read
        if !hook.is_effect && !missing.is_empty() {
            suggested =
                collect_recommendations(dependencies, &[], &external, hook.is_effect).suggested;
        }
        let mut sorted = declared.clone();
        sorted.sort_by(|a, b| compare(a, b));
        if declared.join(",") == sorted.join(",") {
            suggested.sort_by(|a, b| compare(a, b));
        }
        let chains = &found.chains;
        let hint = self
            .hint_for_unnecessary(&unnecessary, &external, callback)
            .or_else(|| self.hint_for_props(&missing, found, hook))
            .or_else(|| self.hint_for_callback(&missing, found, callback))
            .or_else(|| self.hint_for_setter(&missing, found, callback))
            .unwrap_or_default();
        let list = describe_dependencies(&missing, "a", "missing", "include", chains)
            .or_else(|| describe_dependencies(&unnecessary, "an", "unnecessary", "exclude", chains))
            .or_else(|| describe_dependencies(&duplicate, "a", "duplicate", "omit", chains))
            .unwrap_or_default();
        let array: Vec<_> = suggested.iter().map(|path| format_dependency(path, chains)).collect();
        let array = format!("[{}]", array.join(", "));
        let span = declared_node.span();
        self.report(
            span,
            format!("React Hook {} has {list}{hint}", text_of(hook.callee(), self.ctx)),
            Some((format!("Update the dependencies array to be: {array}"), vec![(span, array)])),
        );
    }

    /// Advice for entries that React cannot watch.
    fn hint_for_unnecessary(
        &self,
        unnecessary: &NameSet,
        external: &NameSet,
        callback: &CallbackScopes,
    ) -> Option<String> {
        if unnecessary.is_empty() {
            return None;
        }
        if let Some(path) = unnecessary.iter().find(|path| path.ends_with(".current")) {
            return Some(format!(
                " Mutable values like '{path}' aren't valid dependencies because mutating them doesn't re-render the component."
            ));
        }
        let name = external.first()?;
        self.scopes().variable_in(callback.scope, name).is_none().then(|| {
            format!(" Outer scope values like '{name}' aren't valid dependencies because mutating them doesn't re-render the component.")
        })
    }

    /// Advice for `props` where the callback only reads members of it.
    fn hint_for_props(
        &self,
        missing: &NameSet,
        found: &Gathered<'a>,
        hook: HookCall<'a>,
    ) -> Option<String> {
        let props = missing.get("props").and_then(|props| found.dependencies.get(props))?;
        let reads_members = props
            .references
            .iter()
            .all(|reference| member_object(self.parent(self.identifier(*reference))).is_some());
        reads_members.then(|| {
            format!(
                " However, 'props' will change when *any* prop changes, so the preferred fix is to destructure the 'props' object outside of the {} call and refer to those specific props inside {}.",
                hook.name,
                text_of(hook.callee(), self.ctx)
            )
        })
    }

    /// Advice for a function that the component gets as a parameter and the callback calls.
    fn hint_for_callback(
        &self,
        missing: &NameSet,
        found: &Gathered<'a>,
        callback: &CallbackScopes,
    ) -> Option<String> {
        let scopes = self.scopes();
        let path = missing.iter().find(|path| {
            let Some(variable) = scopes.variable_in(callback.component, path) else {
                return false;
            };
            let references = &found.dependencies[*path].references;
            scopes.references[references[0]].resolved == Some(variable)
                && self
                    .definition(variable)
                    .is_some_and(|def| def.kind == DefinitionKind::Parameter)
                && references.iter().any(|reference| self.is_callee(self.identifier(*reference)))
        })?;
        Some(format!(
            " If '{path}' changes too often, find the parent component that defines it and wrap that definition in useCallback."
        ))
    }

    /// Advice for a value that the callback only needs to set state.
    fn hint_for_setter(
        &self,
        missing: &NameSet,
        found: &Gathered<'a>,
        callback: &CallbackScopes,
    ) -> Option<String> {
        let scopes = self.scopes();
        let component = scopes.scopes[callback.component].block;
        for path in missing {
            for reference in &found.dependencies[path].references {
                let identifier = self.identifier(*reference);
                // The closest setter around the value decides
                let mut node = self.parent(identifier);
                let setter = loop {
                    if node.node_id() == component || matches!(node, AstKind::Program(_)) {
                        break None;
                    }
                    if let AstKind::CallExpression(call) = node {
                        let callee = expression_kind(&call.callee);
                        match self.setters.get(&callee.node_id()) {
                            None | Some(StateName::None) => {}
                            Some(state) => break Some((callee, *state)),
                        }
                    }
                    node = self.parent(node);
                };
                let Some((callee, state)) = setter else { continue };
                let setter = identifier_name(callee).unwrap_or_default();
                if matches!(state, StateName::Name(name) if name == path) {
                    // The original cuts an emoji in half, which a Rust string cannot hold
                    let initial = path.chars().next().unwrap_or_default();
                    let initial = if initial.len_utf16() == 2 { '\u{fffd}' } else { initial };
                    return Some(format!(
                        " You can also do a functional update '{setter}({initial} => ...)' if you only need '{path}' in the '{setter}' call."
                    ));
                }
                if self.state_values.contains(&identifier.node_id()) {
                    return Some(format!(
                        " You can also replace multiple useState variables with useReducer if '{setter}' needs the current value of '{path}'."
                    ));
                }
                let is_parameter = scopes.references[*reference]
                    .resolved
                    .and_then(|variable| self.definition(variable))
                    .is_some_and(|def| def.kind == DefinitionKind::Parameter);
                if is_parameter {
                    return Some(format!(
                        " If '{setter}' needs the current value of '{path}', you can also switch to useReducer instead of useState and read '{path}' in the reducer."
                    ));
                }
            }
        }
        None
    }

    /// Reports dependencies that are a new value in every render.
    fn report_constructions(
        &self,
        declared: &[String],
        declared_node: AstKind<'a>,
        callback: &CallbackScopes,
        hook: HookCall<'a>,
    ) {
        let scopes = self.scopes();
        for key in declared {
            let Some(variable) = scopes.variable_in(callback.component, key) else { continue };
            let Some(def) = self.definition(variable) else { continue };
            let node = self.nodes.kind(def.node);
            let init = self.declarator(def).and_then(|declarator| declarator.init.as_ref());
            let kind = match (def.kind, node) {
                (DefinitionKind::Variable, AstKind::VariableDeclarator(declarator))
                    if matches!(declarator.id, BindingPattern::BindingIdentifier(_)) =>
                {
                    init.and_then(|init| construction_type(expression_kind(init)))
                }
                (DefinitionKind::FunctionName, AstKind::Function(function))
                    if function.is_function_declaration() =>
                {
                    Some("function")
                }
                (DefinitionKind::ClassName, AstKind::Class(class)) if class.is_declaration() => {
                    Some("class")
                }
                _ => None,
            };
            let Some(kind) = kind else { continue };
            let is_used_outside = self.is_used_outside(variable, declared_node, callback);
            let (wrapper, part) = if kind == "function" {
                ("useCallback", "definition")
            } else {
                ("useMemo", "initialization")
            };
            let advice = format!("rap the {part} of '{key}' in its own {wrapper}() Hook.");
            let opening = if is_used_outside {
                "To fix this, w".to_string()
            } else {
                format!("Move it inside the {} callback. Alternatively, w", hook.name)
            };
            let verb = if matches!(kind, "conditional" | "logical expression") {
                "could make"
            } else {
                "makes"
            };
            let before = Span::new(0, declared_node.span().start);
            let line = count_line_breaks(self.ctx.source_range(before)) + 1;
            // The original only offers this for a function in a variable
            let edits = init.filter(|_| is_used_outside && kind == "function").map(|init| {
                let span = expression_kind(init).span();
                vec![
                    (Span::empty(span.start), "useCallback(".to_string()),
                    (Span::empty(span.end), ")".to_string()),
                ]
            });
            self.report(
                node.span(),
                format!("The '{key}' {kind} {verb} the dependencies of {} Hook (at line {line}) change on every render. {opening}{advice}", hook.name),
                edits.map(|edits| (format!("W{advice}"), edits)),
            );
        }
    }

    /// `isUsedOutsideOfHook`: whether other code than the callback reads or sets a variable.
    fn is_used_outside(
        &self,
        variable: VariableIndex,
        declared: AstKind<'a>,
        callback: &CallbackScopes,
    ) -> bool {
        let scopes = self.scopes();
        let mut has_write = false;
        scopes.variables[variable].references.iter().any(|reference| {
            let reference = &scopes.references[*reference];
            if reference.write_expr.is_some() {
                // The first write is the declaration
                return std::mem::replace(&mut has_write, true);
            }
            let mut scope = Some(reference.from);
            while let Some(current) = scope
                && current != callback.scope
            {
                scope = scopes.scopes[current].upper;
            }
            scope.is_none() && !declared.span().contains_inclusive(reference.identifier.span)
        })
    }
}

/// What one callback reads.
#[derive(Default)]
struct Gathered<'a> {
    dependencies: NameMap<Dependency>,
    chains: OptionalChains,
    /// `ref.current` in the cleanup of an effect, by the path of the ref.
    refs_in_cleanup: NameMap<(ReferenceIndex, AstKind<'a>)>,
}
