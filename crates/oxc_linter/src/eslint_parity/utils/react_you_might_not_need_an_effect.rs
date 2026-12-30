//! The analysis that all rules of `eslint-plugin-react-you-might-not-need-an-effect` share.
//!
//! The original walks from a reference to the values it comes from, and from a call to the calls
//! that it makes. Functions here have the names of the ones in its `src/util/` folder.
#![allow(dead_code, reason = "each rule of the plugin comes in its own commit")]

use std::{borrow::Cow, cell::RefCell, rc::Rc};

use rustc_hash::{FxHashMap, FxHashSet};

use oxc_ast::{
    AstKind,
    ast::{
        ArrowFunctionBody, BindingPattern, CallExpression, Expression, ModuleExportName, Statement,
    },
};
use oxc_semantic::{AstNodes, NodeId};
use oxc_span::{GetSpan, Span};
use oxc_syntax::operator::{LogicalOperator, UnaryOperator};

use crate::{
    context::LintContext,
    eslint_parity::{
        source_code::is_whitespace,
        utils::{
            estree_nodes::{is_function, parent},
            laststance_react_next::is_custom_hook_name,
            scope_manager::{
                Definition, DefinitionKind, Reference, ReferenceIndex, ScopeManager, VariableIndex,
            },
        },
    },
};

/// Packages with the hook API of React.
const REACT_MODULES: [&str; 4] = ["react", "preact/hooks", "preact/compat", "@wordpress/element"];

/// Hooks of other packages that behave like `useEffect`.
const EFFECT_HOOKS: [(&str, &[&str]); 6] = [
    ("react-use", &["useMount", "useEffectOnce", "useDeepCompareEffect", "useCustomCompareEffect"]),
    ("ahooks", &["useMount", "useDeepCompareEffect"]),
    ("@react-hookz/web", &["useMountEffect", "useDeepCompareEffect"]),
    ("@mantine/hooks", &["useShallowEffect"]),
    ("primereact/hooks", &["useMountEffect"]),
    ("use-deep-compare-effect", &["default"]),
];

/// A call of `useEffect`, or of a hook that behaves like it.
pub struct Effect {
    pub node: NodeId,
    /// The function that the effect runs.
    pub function: NodeId,
    pub fn_refs: Vec<ReferenceIndex>,
    pub deps_refs: Vec<ReferenceIndex>,
    /// What the last `return` of the effect returns.
    pub cleanup: Option<NodeId>,
}

/// What the nine rules know about one file. `FileCache` holds it, so only the first rule builds it.
#[derive(Default)]
pub struct EffectIndex {
    /// Identifiers that have a reference, in the order of the tree. Those in types are left out.
    identifiers: Vec<(NodeId, ReferenceIndex)>,
    effects: Vec<Effect>,
    /// Results of `getSynchronousCallChain`. The rules ask for the same ones many times.
    call_chains: RefCell<FxHashMap<ReferenceIndex, Rc<[ReferenceIndex]>>>,
}

impl EffectIndex {
    pub fn new(ctx: &LintContext<'_>) -> Self {
        let mut index = Self::default();
        // Without such an import, only a hook named `useEffect` is an effect
        let has_renamed_hook = ctx.module_record().import_entries.iter().any(|entry| {
            let source = entry.module_request.name();
            REACT_MODULES.contains(&source) || EFFECT_HOOKS.iter().any(|(name, _)| *name == source)
        });
        let nodes = ctx.nodes();
        let calls: Vec<_> = nodes
            .iter()
            .filter_map(|node| match node.kind() {
                AstKind::CallExpression(call) if !call.arguments.is_empty() => Some(call),
                _ => None,
            })
            .filter(|call| {
                has_renamed_hook
                    || callee_name(nodes, call.callee.node_id())
                        .is_some_and(|name| name == "useEffect")
            })
            .map(CallExpression::node_id)
            .collect();
        // Most files stop here, and pay for neither scopes nor references
        if calls.is_empty() {
            return index;
        }
        index.identifiers = collect_identifiers(ctx);
        let analysis = EffectAnalysis::with_index(ctx, &index);
        let effects = calls.into_iter().filter_map(|call| analysis.get_effect(call)).collect();
        index.effects = effects;
        index
    }
}

/// Finds the reference of every identifier, the way `getRef` finds one.
fn collect_identifiers(ctx: &LintContext<'_>) -> Vec<(NodeId, ReferenceIndex)> {
    let nodes = ctx.nodes();
    let scopes = ctx.scope_manager();
    let type_spans = collect_type_spans(ctx);
    let mut identifiers: Vec<_> = scopes
        .references
        .iter_enumerated()
        .map(|(index, reference)| (reference.identifier.node, index))
        .collect();
    identifiers.sort_unstable();
    // A default value adds a second reference to a name. The original takes the first.
    identifiers.dedup_by_key(|(node, _)| *node);
    identifiers.retain(|(node, index)| {
        let reference = &scopes.references[*index];
        let is_identifier = match nodes.kind(*node) {
            AstKind::BindingIdentifier(_) => true,
            // The name of a tag is a `JSXIdentifier` in ESTree
            AstKind::IdentifierReference(_) => !matches!(
                nodes.parent_kind(*node),
                AstKind::JSXOpeningElement(_)
                    | AstKind::JSXClosingElement(_)
                    | AstKind::JSXMemberExpression(_)
            ),
            _ => false,
        };
        let start = reference.identifier.span.start;
        let before = type_spans.partition_point(|span| span.start <= start);
        let is_type = before > 0 && start < type_spans[before - 1].end;
        // `x` in `switch (x) {}` belongs to the scope around, but `getScope` gives the inner one
        is_identifier && !is_type && scopes.scope_of(*node, ctx) == reference.from
    });
    identifiers
}

/// Parts of the file that hold types and no values. They do not overlap.
fn collect_type_spans(ctx: &LintContext<'_>) -> Vec<Span> {
    let mut spans: Vec<Span> = Vec::new();
    if !ctx.source_type().is_typescript() {
        return spans;
    }
    spans.extend(ctx.nodes().iter().filter_map(|node| match node.kind() {
        AstKind::TSTypeAnnotation(node) => Some(node.span),
        AstKind::TSTypeParameterInstantiation(node) => Some(node.span),
        AstKind::TSTypeParameterDeclaration(node) => Some(node.span),
        AstKind::TSClassImplements(node) => Some(node.span),
        AstKind::TSAsExpression(node) => Some(node.type_annotation.span()),
        AstKind::TSSatisfiesExpression(node) => Some(node.type_annotation.span()),
        AstKind::TSTypeAssertion(node) => Some(node.type_annotation.span()),
        AstKind::TSTypeAliasDeclaration(node) => Some(node.type_annotation.span()),
        _ => None,
    }));
    spans.sort_unstable_by_key(|span| (span.start, std::cmp::Reverse(span.end)));
    let mut end = 0;
    spans.retain(|span| {
        let is_outermost = span.end > end;
        end = end.max(span.end);
        is_outermost
    });
    spans
}

/// The expression inside of parentheses, a TypeScript assertion or a `ChainExpression`.
fn wrapped_expression(kind: AstKind<'_>) -> Option<NodeId> {
    Some(match kind {
        AstKind::ParenthesizedExpression(node) => node.expression.node_id(),
        AstKind::TSAsExpression(node) => node.expression.node_id(),
        AstKind::TSSatisfiesExpression(node) => node.expression.node_id(),
        AstKind::TSNonNullExpression(node) => node.expression.node_id(),
        AstKind::TSTypeAssertion(node) => node.expression.node_id(),
        AstKind::TSInstantiationExpression(node) => node.expression.node_id(),
        AstKind::ChainExpression(node) => node.expression.node_id(),
        _ => return None,
    })
}

/// `isWrapper`: the types that `unwrapExpression` sees through.
fn is_wrapper(kind: AstKind<'_>) -> bool {
    !matches!(kind, AstKind::ParenthesizedExpression(_)) && wrapped_expression(kind).is_some()
}

/// `unwrapExpression`: the expression that runs, without what TypeScript erases.
fn unwrap_expression(nodes: &AstNodes<'_>, node: NodeId) -> NodeId {
    let mut node = node;
    while let Some(inner) = wrapped_expression(nodes.kind(node)) {
        node = inner;
    }
    node
}

/// Steps into parentheses, which ESTree does not have.
fn without_parentheses(nodes: &AstNodes<'_>, node: NodeId) -> NodeId {
    let mut node = node;
    while let AstKind::ParenthesizedExpression(parentheses) = nodes.kind(node) {
        node = parentheses.expression.node_id();
    }
    node
}

/// `getCalleeName`: `useState` for both `useState` and `React.useState`.
fn callee_name<'a>(nodes: &AstNodes<'a>, callee: NodeId) -> Option<&'a str> {
    match nodes.kind(unwrap_expression(nodes, callee)) {
        AstKind::IdentifierReference(id) => Some(id.name.as_str()),
        AstKind::StaticMemberExpression(member) => Some(member.property.name.as_str()),
        _ => None,
    }
}

/// Hooks that compute what they return from their arguments. Others return a value of their own.
fn is_argument_derived_hook(name: &str) -> bool {
    matches!(name, "useMemo" | "useCallback")
}

/// `isHookName`: `use`, then an uppercase letter or a digit.
fn is_hook_name(name: &str) -> bool {
    is_custom_hook_name(name)
}

fn is_member(kind: AstKind<'_>) -> bool {
    kind.is_member_expression_kind()
}

fn is_function_expression(kind: AstKind<'_>) -> bool {
    match kind {
        AstKind::ArrowFunctionExpression(_) => true,
        AstKind::Function(function) => is_function(kind) && function.is_expression(),
        _ => false,
    }
}

fn is_async(kind: AstKind<'_>) -> bool {
    match kind {
        AstKind::ArrowFunctionExpression(function) => function.r#async,
        AstKind::Function(function) => function.r#async,
        _ => false,
    }
}

/// `getPatternName`: the name in `count` and in `count = 0`.
fn pattern_name<'a>(pattern: Option<&BindingPattern<'a>>) -> Option<&'a str> {
    match pattern? {
        BindingPattern::BindingIdentifier(id) => Some(id.name.as_str()),
        BindingPattern::AssignmentPattern(pattern) => pattern_name(Some(&pattern.left)),
        _ => None,
    }
}

/// `formatNames`: names as code, with a comma before the last one of three or more.
pub fn format_names<T: AsRef<str>>(names: &[T]) -> String {
    let spans: Vec<_> = names.iter().map(|name| format!("`{}`", name.as_ref())).collect();
    match spans.as_slice() {
        [first @ .., last] if first.len() >= 2 => format!("{}, and {last}", first.join(", ")),
        spans => spans.join(" and "),
    }
}

/// `formatExpression`: a piece of code on one line.
fn format_expression(text: &str) -> String {
    let words: Vec<_> = text.split(is_whitespace).filter(|word| !word.is_empty()).collect();
    words.join(" ")
}

/// Answers the questions of the rules about references, calls and components in one file.
///
/// Each rule makes one in `run_once` and asks it for the effects of the file.
pub struct EffectAnalysis<'c, 'a> {
    ctx: &'c LintContext<'a>,
    nodes: &'c AstNodes<'a>,
    index: &'c EffectIndex,
}

impl<'c, 'a> EffectAnalysis<'c, 'a> {
    pub fn new(ctx: &'c LintContext<'a>) -> Self {
        Self::with_index(ctx, ctx.effect_index())
    }

    fn with_index(ctx: &'c LintContext<'a>, index: &'c EffectIndex) -> Self {
        Self { ctx, nodes: ctx.nodes(), index }
    }

    /// Effects of the file in source order.
    pub fn effects(&self) -> &'c [Effect] {
        &self.index.effects
    }

    // A file without effects never asks for scopes, so this must not run earlier
    fn scopes(&self) -> &'c ScopeManager<'a> {
        self.ctx.scope_manager()
    }

    fn reference(&self, reference: ReferenceIndex) -> &'c Reference<'a> {
        &self.scopes().references[reference]
    }

    /// Identifier of a reference.
    pub fn node(&self, reference: ReferenceIndex) -> NodeId {
        self.reference(reference).identifier.node
    }

    /// Name of the identifier of a reference.
    pub fn name(&self, reference: ReferenceIndex) -> &'a str {
        self.reference(reference).identifier.name
    }

    pub fn resolved(&self, reference: ReferenceIndex) -> Option<VariableIndex> {
        self.reference(reference).resolved
    }

    /// Definitions of the variable that a reference means. A global has none.
    fn defs(&self, reference: ReferenceIndex) -> &'c [Definition] {
        self.resolved(reference).map_or(&[], |variable| &self.scopes().variables[variable].defs)
    }

    fn parent(&self, node: NodeId) -> NodeId {
        parent(node, self.ctx).id()
    }

    /// `getRef`: the reference of an identifier.
    fn get_ref(&self, identifier: NodeId) -> Option<ReferenceIndex> {
        let identifiers = &self.index.identifiers;
        let at = identifiers.binary_search_by_key(&identifier, |(node, _)| *node).ok()?;
        Some(identifiers[at].1)
    }

    /// `getDownstreamRefs`: the references in a node, in the order of the tree.
    pub fn get_downstream_refs(&self, node: NodeId) -> impl Iterator<Item = ReferenceIndex> + 'c {
        let identifiers = &self.index.identifiers;
        let references = &self.scopes().references;
        let span = self.nodes.kind(node).span();
        // Ids count up in the order of the tree, so the identifiers of a node follow each other
        identifiers[identifiers.partition_point(|(identifier, _)| *identifier < node)..]
            .iter()
            .map(|(_, reference)| *reference)
            .take_while(move |reference| {
                span.contains_inclusive(references[*reference].identifier.span)
            })
    }

    /// `getOutermostWrapper`: the node itself, or the outermost assertion around it.
    fn get_outermost_wrapper(&self, node: NodeId) -> NodeId {
        let mut node = node;
        loop {
            let parent = self.parent(node);
            if !is_wrapper(self.nodes.kind(parent)) {
                return node;
            }
            node = parent;
        }
    }

    /// `isHookRoot`: whether a value belongs to a hook, such as `useQuery(id).data`.
    fn is_hook_root(&self, node: NodeId) -> bool {
        let mut root = unwrap_expression(self.nodes, node);
        while let Some(member) = self.nodes.kind(root).as_member_expression_kind() {
            root = unwrap_expression(self.nodes, member.object().node_id());
        }
        let AstKind::CallExpression(call) = self.nodes.kind(root) else { return false };
        callee_name(self.nodes, call.callee.node_id()).is_some_and(|name| {
            (is_hook_name(name) || name == "use") && !is_argument_derived_hook(name)
        })
    }

    /// Initializer of the variable that a definition declares, without parentheses.
    fn get_variable_init(&self, def: &Definition) -> Option<NodeId> {
        if def.kind != DefinitionKind::Variable {
            return None;
        }
        let AstKind::VariableDeclarator(declarator) = self.nodes.kind(def.node) else {
            return None;
        };
        Some(without_parentheses(self.nodes, declarator.init.as_ref()?.node_id()))
    }

    /// `getDefinitionValueNode`: the node with the value of a definition, if the file has it.
    fn get_definition_value_node(&self, def: &Definition) -> Option<NodeId> {
        match self.nodes.kind(def.node) {
            AstKind::VariableDeclarator(_) => {
                self.get_variable_init(def).filter(|init| !self.is_hook_root(*init))
            }
            AstKind::Function(function) if def.kind == DefinitionKind::FunctionName => {
                Some(function.body.as_ref()?.node_id())
            }
            AstKind::Class(class) if def.kind == DefinitionKind::ClassName => {
                Some(class.body.node_id())
            }
            AstKind::CatchClause(clause) => Some(clause.body.node_id()),
            _ => None,
        }
    }

    /// `ascend`: visits a reference, then the references in each of its definitions.
    ///
    /// @param `visit` - Returns whether to go on behind this reference.
    fn ascend(&self, reference: ReferenceIndex, visit: &mut impl FnMut(ReferenceIndex) -> bool) {
        let mut visited = FxHashSet::default();
        // The next reference is at the end
        let mut pending = vec![reference];
        while let Some(reference) = pending.pop() {
            if !visited.insert(reference) || !visit(reference) {
                continue;
            }
            let first_new = pending.len();
            for def in self.defs(reference) {
                if let Some(node) = self.get_definition_value_node(def) {
                    pending.extend(self.get_downstream_refs(node));
                }
            }
            pending[first_new..].reverse();
        }
    }

    /// `getUpstreamRefs`: a reference and everything that its value comes from.
    pub fn get_upstream_refs(&self, reference: ReferenceIndex) -> Vec<ReferenceIndex> {
        let mut references = Vec::new();
        self.ascend(reference, &mut |reference| {
            references.push(reference);
            true
        });
        references
    }

    /// Whether a reference or anything its value comes from matches.
    pub fn some_upstream_ref(
        &self,
        reference: ReferenceIndex,
        check: impl Fn(ReferenceIndex) -> bool,
    ) -> bool {
        self.get_upstream_refs(reference).into_iter().any(check)
    }

    /// `getCallExpr`: the call that a reference is the callee of, as in `fn()` or `obj.fn()`.
    pub fn get_call_expr(&self, reference: ReferenceIndex) -> Option<&'a CallExpression<'a>> {
        let mut node = self.node(reference);
        loop {
            let parent = self.parent(node);
            match self.nodes.kind(parent) {
                AstKind::CallExpression(call) => {
                    let callee = without_parentheses(self.nodes, call.callee.node_id());
                    return (callee == node).then_some(call);
                }
                // This also climbs out of `fn` in `obj[fn]()`, like the original
                kind if is_member(kind) || is_wrapper(kind) => node = parent,
                _ => return None,
            }
        }
    }

    /// `getReadExpression`: the longest member access or call that starts with a reference.
    fn get_read_expression(&self, reference: ReferenceIndex) -> NodeId {
        let mut node = self.node(reference);
        loop {
            let parent = self.parent(node);
            let kind = self.nodes.kind(parent);
            let head = match kind {
                AstKind::CallExpression(call) => Some(call.callee.node_id()),
                _ => kind
                    .as_member_expression_kind()
                    .map(|member| member.object().node_id())
                    .or_else(|| wrapped_expression(kind)),
            };
            if head.is_none_or(|head| without_parentheses(self.nodes, head) != node) {
                return node;
            }
            node = parent;
        }
    }

    /// `getArgsUpstreamRefs`: where the arguments come from that reach a target.
    pub fn get_args_upstream_refs(
        &self,
        reference: ReferenceIndex,
        is_target: impl Fn(ReferenceIndex) -> bool,
    ) -> Vec<ReferenceIndex> {
        let mut references = Vec::new();
        for link in self.get_synchronous_call_chain(reference).iter() {
            // A helper can call other functions before the target. Their arguments do not count.
            if !self.get_synchronous_call_chain(*link).iter().any(|link| is_target(*link)) {
                continue;
            }
            let Some(call) = self.get_call_expr(*link) else { continue };
            for argument in &call.arguments {
                for argument in self.get_downstream_refs(argument.node_id()) {
                    references.extend(self.get_upstream_refs(argument));
                }
            }
        }
        references
    }

    /// `someVariableInit`: whether an initializer of a reference's variable matches.
    fn some_variable_init(
        &self,
        reference: ReferenceIndex,
        check: impl Fn(NodeId) -> bool,
    ) -> bool {
        self.defs(reference)
            .iter()
            .filter_map(|def| self.get_variable_init(def))
            .any(|init| check(unwrap_expression(self.nodes, init)))
    }

    /// `isSynchronous`: whether a node is done before `within` goes on.
    pub fn is_synchronous(&self, node: NodeId, within: NodeId) -> bool {
        let mut node = node;
        loop {
            let kind = self.nodes.kind(node);
            let is_function = is_function(kind);
            // What runs before the first `await` counts as asynchronous too
            if is_function && is_async(kind) {
                return false;
            }
            if node == within {
                return true;
            }
            match kind {
                AstKind::AwaitExpression(_) => return false,
                AstKind::UnaryExpression(unary) if unary.operator == UnaryOperator::Void => {
                    return false;
                }
                _ => {}
            }
            if is_function {
                let callee = self.get_outermost_wrapper(node);
                node = self.parent(callee);
                // Only a function that is called on the spot runs now
                match self.nodes.kind(node) {
                    AstKind::CallExpression(call)
                        if without_parentheses(self.nodes, call.callee.node_id()) == callee => {}
                    _ => return false,
                }
            } else {
                node = self.parent(node);
            }
        }
    }

    /// Whether a reference in an effect belongs to code that runs together with the effect.
    pub fn is_synchronous_in(&self, reference: ReferenceIndex, effect: &Effect) -> bool {
        self.is_synchronous(self.node(reference), effect.function)
    }

    /// `isCallResult`: whether a variable holds what a call returned.
    fn is_call_result(&self, reference: ReferenceIndex) -> bool {
        self.some_variable_init(reference, |init| match self.nodes.kind(init) {
            AstKind::NewExpression(_) => true,
            AstKind::CallExpression(call) => callee_name(self.nodes, call.callee.node_id())
                .is_none_or(|name| !is_argument_derived_hook(name)),
            _ => false,
        })
    }

    fn find_enclosing_function(&self, node: NodeId) -> Option<NodeId> {
        std::iter::once(node)
            .chain(self.nodes.ancestor_ids(node))
            .find(|node| is_function(self.nodes.kind(*node)))
    }

    /// Whether a reference is the value of a `const`, such as `props.onChange` in
    /// `const { a } = props.onChange`.
    fn is_alias_ref(&self, reference: ReferenceIndex) -> bool {
        let mut node = self.node(reference);
        loop {
            let parent = self.parent(node);
            let kind = self.nodes.kind(parent);
            let is_inside = match kind {
                AstKind::VariableDeclarator(declarator) => {
                    let init = declarator.init.as_ref().map(Expression::node_id);
                    return init.is_some_and(|init| without_parentheses(self.nodes, init) == node)
                        && matches!(
                            self.nodes.parent_kind(parent),
                            AstKind::VariableDeclaration(declaration) if declaration.kind.is_const()
                        );
                }
                AstKind::ObjectProperty(_)
                | AstKind::ObjectExpression(_)
                | AstKind::ArrayExpression(_)
                | AstKind::SequenceExpression(_) => true,
                _ => {
                    is_wrapper(kind)
                        || kind.as_member_expression_kind().is_some_and(|member| {
                            without_parentheses(self.nodes, member.object().node_id()) == node
                        })
                }
            };
            if !is_inside {
                return false;
            }
            node = parent;
        }
    }

    /// `getSynchronousCallChain`: a called reference, and the calls that its functions make.
    ///
    /// It is empty if the reference is not called, or not called right away.
    pub fn get_synchronous_call_chain(&self, reference: ReferenceIndex) -> Rc<[ReferenceIndex]> {
        if let Some(chain) = self.index.call_chains.borrow().get(&reference) {
            return Rc::clone(chain);
        }
        let mut chain = Vec::new();
        if self.get_call_expr(reference).is_some() {
            self.ascend(reference, &mut |link| {
                let runs_with_its_function = |node| {
                    self.find_enclosing_function(node)
                        .map(|function| self.is_synchronous(node, function))
                };
                let is_called = self
                    .get_call_expr(link)
                    .is_some_and(|call| runs_with_its_function(call.node_id()) == Some(true));
                let is_link = is_called
                    || (self.is_alias_ref(link)
                        && runs_with_its_function(self.node(link)) != Some(false));
                if is_link {
                    chain.push(link);
                }
                // The arguments of the call that made the value do not run
                is_link && !self.is_call_result(link)
            });
        }
        let chain: Rc<[_]> = chain.into();
        self.index.call_chains.borrow_mut().insert(reference, Rc::clone(&chain));
        chain
    }

    /// `getImportBinding`: the module that an identifier comes from, and its name there.
    fn get_import_binding(&self, node: NodeId) -> Option<(&'a str, &'a str)> {
        let def = self
            .defs(self.get_ref(node)?)
            .iter()
            .find(|def| def.kind == DefinitionKind::ImportBinding)?;
        // `import x = A.b` has no source
        let AstKind::ImportDeclaration(declaration) = self.nodes.parent_kind(def.node) else {
            return None;
        };
        let imported = match self.nodes.kind(def.node) {
            AstKind::ImportSpecifier(specifier) => match &specifier.imported {
                ModuleExportName::IdentifierName(name) => name.name.as_str(),
                ModuleExportName::IdentifierReference(name) => name.name.as_str(),
                ModuleExportName::StringLiteral(name) => name.value.as_str()?,
            },
            AstKind::ImportDefaultSpecifier(_) => "default",
            _ => "namespace",
        };
        Some((declaration.source.value.as_str()?, imported))
    }

    /// `getReactImport`: the name that an identifier has in React.
    fn get_react_import(&self, node: NodeId) -> Option<&'a str> {
        let (source, imported) = self.get_import_binding(node)?;
        REACT_MODULES.contains(&source).then_some(imported)
    }

    /// `isThirdPartyEffectHook`: whether a call is a hook of `EFFECT_HOOKS`.
    fn is_third_party_effect_hook(&self, call: &CallExpression<'a>) -> bool {
        let callee = unwrap_expression(self.nodes, call.callee.node_id());
        let binding = match self.nodes.kind(callee) {
            AstKind::IdentifierReference(_) => self.get_import_binding(callee),
            AstKind::StaticMemberExpression(member) => {
                let object = without_parentheses(self.nodes, member.object.node_id());
                self.get_import_binding(object)
                    .filter(|(_, imported)| *imported == "namespace")
                    .map(|(source, _)| (source, member.property.name.as_str()))
            }
            _ => None,
        };
        binding.is_some_and(|(source, imported)| {
            EFFECT_HOOKS.iter().any(|(name, hooks)| *name == source && hooks.contains(&imported))
        })
    }

    /// `isReactHook`: whether a node calls the hook, also under another name.
    fn is_react_hook(&self, node: NodeId, hook_name: &str) -> bool {
        let AstKind::CallExpression(call) = self.nodes.kind(node) else { return false };
        let callee = unwrap_expression(self.nodes, call.callee.node_id());
        match self.nodes.kind(callee) {
            AstKind::IdentifierReference(id) => {
                id.name == hook_name || self.get_react_import(callee) == Some(hook_name)
            }
            AstKind::StaticMemberExpression(member) if member.property.name == hook_name => {
                let object = unwrap_expression(self.nodes, member.object.node_id());
                let AstKind::IdentifierReference(id) = self.nodes.kind(object) else {
                    return false;
                };
                id.name == "React"
                    || matches!(self.get_react_import(object), Some("default" | "namespace"))
            }
            _ => false,
        }
    }

    fn is_use_state(&self, node: NodeId) -> bool {
        self.is_react_hook(node, "useState")
    }

    fn is_use_reducer(&self, node: NodeId) -> bool {
        self.is_react_hook(node, "useReducer")
    }

    /// `isUseContext`: `useContext(Context)` or `use(Context)`.
    fn is_use_context(&self, node: NodeId) -> bool {
        self.is_react_hook(node, "useContext")
            || (self.is_react_hook(node, "use") && self.is_context_argument(node))
    }

    /// `isContextArgument`: whether `use` got a context. It could be a promise too.
    fn is_context_argument(&self, node: NodeId) -> bool {
        let AstKind::CallExpression(call) = self.nodes.kind(node) else { return false };
        let Some(argument) = call.arguments.first() else { return false };
        let argument = unwrap_expression(self.nodes, argument.node_id());
        match self.nodes.kind(argument) {
            AstKind::IdentifierReference(_) => self.get_ref(argument).is_some_and(|reference| {
                self.some_upstream_ref(reference, |reference| {
                    self.name(reference).ends_with("Context")
                        || self.some_variable_init(reference, |init| {
                            self.is_react_hook(init, "createContext")
                        })
                })
            }),
            AstKind::StaticMemberExpression(member) => member.property.name.ends_with("Context"),
            _ => false,
        }
    }

    /// `isComponent`: a function or variable whose name starts with an uppercase letter.
    fn is_component(&self, node: NodeId) -> bool {
        self.get_component_or_hook_name(node)
            .is_some_and(|name| name.starts_with(|char: char| char.is_ascii_uppercase()))
            && match self.nodes.kind(node) {
                AstKind::VariableDeclarator(declarator) => {
                    declarator.init.as_ref().is_some_and(|init| {
                        let init = self.nodes.kind(unwrap_expression(self.nodes, init.node_id()));
                        is_function_expression(init) || matches!(init, AstKind::CallExpression(_))
                    })
                }
                _ => true,
            }
    }

    /// `isCustomHook`: a function whose name is a hook name.
    pub fn is_custom_hook(&self, node: NodeId) -> bool {
        self.get_component_or_hook_name(node).is_some_and(is_hook_name)
            && match self.nodes.kind(node) {
                AstKind::VariableDeclarator(declarator) => {
                    declarator.init.as_ref().is_some_and(|init| {
                        let init = unwrap_expression(self.nodes, init.node_id());
                        is_function_expression(self.nodes.kind(init))
                    })
                }
                _ => true,
            }
    }

    /// `isHOC`: a component that a function other than `memo` and `forwardRef` wraps.
    fn is_hoc(&self, node: NodeId) -> bool {
        let is_wrapped_by = |call: &CallExpression<'a>| {
            let callee = unwrap_expression(self.nodes, call.callee.node_id());
            matches!(self.nodes.kind(callee), AstKind::IdentifierReference(id)
                if id.name != "memo" && id.name != "forwardRef")
        };
        // The name of a function declaration has no reference, so the original never finds
        // `withRouter(Component)` for one
        let AstKind::VariableDeclarator(declarator) = self.nodes.kind(node) else { return false };
        if !self.is_component(node) {
            return false;
        }
        if let Some(init) = &declarator.init
            && let AstKind::CallExpression(call) =
                self.nodes.kind(unwrap_expression(self.nodes, init.node_id()))
            && call.arguments.first().is_some_and(|argument| {
                let argument = without_parentheses(self.nodes, argument.node_id());
                is_function_expression(self.nodes.kind(argument))
            })
            && is_wrapped_by(call)
        {
            return true;
        }
        let variable =
            self.get_ref(declarator.id.node_id()).and_then(|reference| self.resolved(reference));
        variable.is_some_and(|variable| {
            self.scopes().variables[variable].references.iter().any(|reference| {
                let node = self.node(*reference);
                let argument = self.get_outermost_wrapper(node);
                let AstKind::CallExpression(call) = self.nodes.kind(self.parent(argument)) else {
                    return false;
                };
                let is_argument = call
                    .arguments
                    .iter()
                    .any(|it| without_parentheses(self.nodes, it.node_id()) == argument);
                is_argument && is_wrapped_by(call)
            })
        })
    }

    /// `findEnclosingComponentOrHook`: the closest component or custom hook around a node.
    pub fn find_enclosing_component_or_hook(&self, node: NodeId) -> Option<NodeId> {
        std::iter::once(node)
            .chain(self.nodes.ancestor_ids(node))
            .find(|node| self.is_component(*node) || self.is_custom_hook(*node))
    }

    /// `getComponentOrHookName`: the name of a function declaration or a variable.
    fn get_component_or_hook_name(&self, node: NodeId) -> Option<&'a str> {
        match self.nodes.kind(node) {
            AstKind::Function(function) if function.is_function_declaration() => {
                function.id.as_ref().map(|id| id.name.as_str())
            }
            AstKind::VariableDeclarator(declarator) => {
                declarator.id.get_identifier_name().map(|name| name.as_str())
            }
            _ => None,
        }
    }

    /// `formatOwner`: how a message names the component or hook of an effect.
    pub fn format_owner(&self, node: Option<NodeId>) -> Cow<'static, str> {
        node.and_then(|node| self.get_component_or_hook_name(node))
            .map_or(Cow::Borrowed("this component"), |name| Cow::Owned(format!("`{name}`")))
    }

    /// `formatReference`: the code that reads a reference.
    pub fn format_reference(&self, reference: ReferenceIndex) -> String {
        let node = self.get_read_expression(reference);
        let mut span = self.nodes.kind(node).span();
        // A name includes its type annotation in ESTree
        if let AstKind::BindingIdentifier(_) = self.nodes.kind(node) {
            let annotation = match self.nodes.parent_kind(node) {
                AstKind::VariableDeclarator(declarator) => &declarator.type_annotation,
                AstKind::FormalParameter(parameter) => &parameter.type_annotation,
                AstKind::CatchParameter(parameter) => &parameter.type_annotation,
                _ => &None,
            };
            if let Some(annotation) = annotation {
                span.end = annotation.span.end;
            }
        }
        format_expression(self.ctx.source_range(span))
    }

    /// Code of an argument on one line.
    pub fn format_argument(&self, argument: NodeId) -> String {
        format_expression(self.text(without_parentheses(self.nodes, argument)))
    }

    fn text(&self, node: NodeId) -> &'a str {
        self.ctx.source_range(self.nodes.kind(node).span())
    }

    /// `isProp`: a prop, or a value from `useContext`. Props of an unknown wrapper do not count.
    pub fn is_prop(&self, reference: ReferenceIndex) -> bool {
        self.some_variable_init(reference, |init| self.is_use_context(init))
            || self.defs(reference).iter().any(|def| {
                if def.kind != DefinitionKind::Parameter {
                    return false;
                }
                let mut declaring_node = def.node;
                if is_function_expression(self.nodes.kind(declaring_node)) {
                    declaring_node = self.parent(self.get_outermost_wrapper(declaring_node));
                    if let AstKind::CallExpression(_) = self.nodes.kind(declaring_node) {
                        declaring_node = self.parent(self.get_outermost_wrapper(declaring_node));
                    }
                }
                (self.is_component(declaring_node) && !self.is_hoc(declaring_node))
                    || self.is_custom_hook(declaring_node)
            })
    }

    /// `isExternalHookValue`: a value from a hook that is not one of React's own.
    pub fn is_external_hook_value(&self, reference: ReferenceIndex) -> bool {
        self.some_variable_init(reference, |init| {
            let AstKind::CallExpression(call) = self.nodes.kind(init) else { return false };
            callee_name(self.nodes, call.callee.node_id()).is_some_and(is_hook_name)
                && !["useState", "useReducer", "useRef", "useMemo", "useCallback"]
                    .iter()
                    .any(|name| self.is_react_hook(init, name))
                && !self.is_use_context(init)
        })
    }

    /// `isExternalValue`: a value that changes outside of the component.
    pub fn is_external_value(&self, reference: ReferenceIndex) -> bool {
        self.is_prop(reference) || self.is_external_hook_value(reference)
    }

    fn is_global_ref(&self, reference: ReferenceIndex) -> bool {
        !matches!(self.name(reference), "undefined" | "arguments")
            && self.defs(reference).is_empty()
    }

    /// `isExternalSource`: a global, or a call of an imported function.
    pub fn is_external_source(&self, reference: ReferenceIndex) -> bool {
        self.is_global_ref(reference)
            || (self.defs(reference).iter().any(|def| def.kind == DefinitionKind::ImportBinding)
                && self.get_call_expr(reference).is_some())
    }

    /// `isGlobalAlias`: `w` after `const w = window`.
    pub fn is_global_alias(&self, reference: ReferenceIndex) -> bool {
        self.is_global_alias_of(reference, &mut FxHashSet::default())
    }

    fn is_global_alias_of(
        &self,
        reference: ReferenceIndex,
        seen: &mut FxHashSet<VariableIndex>,
    ) -> bool {
        let Some(variable) = self.resolved(reference) else { return false };
        let defs = self.defs(reference);
        if defs.is_empty() || !seen.insert(variable) {
            return false;
        }
        defs.iter().filter_map(|def| self.get_variable_init(def)).any(|init| {
            self.get_ref(unwrap_expression(self.nodes, init)).is_some_and(|reference| {
                self.is_global_ref(reference) || self.is_global_alias_of(reference, seen)
            })
        })
    }

    /// `isPropCall`: whether calling a reference calls a prop.
    pub fn is_prop_call(&self, reference: ReferenceIndex) -> bool {
        self.get_synchronous_call_chain(reference).iter().any(|link| self.is_prop(*link))
    }

    /// `isRef`: the result of `useRef`.
    fn is_ref(&self, reference: ReferenceIndex) -> bool {
        self.some_variable_init(reference, |init| self.is_react_hook(init, "useRef"))
    }

    /// `isRefCurrent`: whether the code reads `current` of a reference, or of a member of it.
    fn is_ref_current(&self, reference: ReferenceIndex) -> bool {
        let mut node = self.node(reference);
        loop {
            let wrapper = self.get_outermost_wrapper(node);
            let parent = self.parent(wrapper);
            let kind = self.nodes.kind(parent);
            let Some(member) = kind.as_member_expression_kind() else { return false };
            if without_parentheses(self.nodes, member.object().node_id()) != wrapper {
                return false;
            }
            let is_current = match kind {
                AstKind::StaticMemberExpression(member) => member.property.name == "current",
                // `a[current]` counts too, because the original does not check `computed`
                AstKind::ComputedMemberExpression(member) => {
                    let property = without_parentheses(self.nodes, member.expression.node_id());
                    matches!(self.nodes.kind(property), AstKind::IdentifierReference(id)
                        if id.name == "current")
                }
                _ => false,
            };
            if is_current {
                return true;
            }
            node = parent;
        }
    }

    /// `isRefCall`: whether calling a reference calls something in a React ref.
    pub fn is_ref_call(&self, reference: ReferenceIndex) -> bool {
        self.get_synchronous_call_chain(reference)
            .iter()
            .any(|link| self.is_ref_current(*link) || self.is_ref(*link))
    }

    /// `isHookTupleElement`: whether a reference is the first or second name of a hook's result.
    fn is_hook_tuple_element(
        &self,
        reference: ReferenceIndex,
        index: usize,
        is_hook: impl Fn(NodeId) -> bool,
    ) -> bool {
        self.defs(reference).iter().any(|def| {
            let Some(init) = self.get_variable_init(def) else { return false };
            let AstKind::VariableDeclarator(declarator) = self.nodes.kind(def.node) else {
                return false;
            };
            let BindingPattern::ArrayPattern(pattern) = &declarator.id else { return false };
            let element = pattern.elements.get(index).and_then(|it| it.as_binding_pattern());
            pattern.elements.len() + usize::from(pattern.rest.is_some()) <= 2
                && pattern_name(element) == Some(self.name(reference))
                && is_hook(unwrap_expression(self.nodes, init))
        })
    }

    /// `isState`: the state of `useState` or `useReducer`.
    pub fn is_state(&self, reference: ReferenceIndex) -> bool {
        self.is_hook_tuple_element(reference, 0, |init| {
            self.is_use_state(init) || self.is_use_reducer(init)
        })
    }

    /// `isStateSetter`: the setter of `useState`.
    pub fn is_state_setter(&self, reference: ReferenceIndex) -> bool {
        self.is_hook_tuple_element(reference, 1, |init| self.is_use_state(init))
    }

    /// `isStateSetterCall`: whether calling a reference sets state.
    pub fn is_state_setter_call(&self, reference: ReferenceIndex) -> bool {
        self.get_synchronous_call_chain(reference).iter().any(|link| self.is_state_setter(*link))
    }

    /// `getUseStateDeclarator`: the `useState` whose setter a reference calls.
    fn get_use_state_declarator(&self, reference: ReferenceIndex) -> Option<NodeId> {
        let chain = self.get_synchronous_call_chain(reference);
        let setter = chain.iter().find(|link| self.is_state_setter(**link))?;
        let def = self.defs(*setter).iter().find(|def| def.kind == DefinitionKind::Variable)?;
        Some(def.node)
    }

    /// `getStateName`: the name of the state that a reference sets.
    pub fn get_state_name(&self, reference: ReferenceIndex) -> Option<&'a str> {
        let AstKind::VariableDeclarator(declarator) =
            self.nodes.kind(self.get_use_state_declarator(reference)?)
        else {
            return None;
        };
        let BindingPattern::ArrayPattern(pattern) = &declarator.id else { return None };
        let name = |index: usize| {
            pattern_name(pattern.elements.get(index).and_then(|it| it.as_binding_pattern()))
        };
        name(0).or_else(|| name(1))
    }

    /// `getEffect`: the effect that a call starts.
    fn get_effect(&self, node: NodeId) -> Option<Effect> {
        let AstKind::CallExpression(call) = self.nodes.kind(node) else { return None };
        if !self.is_react_hook(node, "useEffect") && !self.is_third_party_effect_hook(call) {
            return None;
        }
        let function = self.get_effect_fn(call)?;
        let cleanup = match self.nodes.kind(function) {
            AstKind::Function(function) => Some(function.body.as_ref()?.as_ref()),
            AstKind::ArrowFunctionExpression(function) => match &function.body {
                ArrowFunctionBody::FunctionBody(body) => Some(body.as_ref()),
                _ => None,
            },
            _ => None,
        }
        .and_then(|body| {
            body.statements.iter().rev().find_map(|statement| match statement {
                Statement::ReturnStatement(statement) => statement.argument.as_ref(),
                _ => None,
            })
        })
        .map(Expression::node_id);
        let deps_refs = call.arguments.get(1).map_or_else(Vec::new, |deps| {
            self.get_downstream_refs(unwrap_expression(self.nodes, deps.node_id())).collect()
        });
        let fn_refs = self.get_downstream_refs(function).collect();
        Some(Effect { node, function, fn_refs, deps_refs, cleanup })
    }

    /// `getEffectFn`: the function in the first argument, or the one that its name means.
    fn get_effect_fn(&self, call: &CallExpression<'a>) -> Option<NodeId> {
        let argument = unwrap_expression(self.nodes, call.arguments.first()?.node_id());
        let kind = self.nodes.kind(argument);
        if is_function(kind) {
            return Some(argument);
        }
        let AstKind::IdentifierReference(_) = kind else { return None };
        let def = self.defs(self.get_ref(argument)?).first()?;
        if def.kind == DefinitionKind::FunctionName {
            return Some(def.node);
        }
        self.get_function_node(def)
    }

    /// `getFunctionNode`: the function that a definition holds.
    pub fn get_function_node(&self, def: &Definition) -> Option<NodeId> {
        if def.kind == DefinitionKind::FunctionName {
            return Some(def.node);
        }
        let value = unwrap_expression(self.nodes, self.get_definition_value_node(def)?);
        is_function(self.nodes.kind(value)).then_some(value)
    }

    /// `getRenderVariable`: the variable of a value that code can read while React renders.
    fn get_render_variable(&self, reference: ReferenceIndex) -> Option<VariableIndex> {
        let defs = self.defs(reference);
        let is_render_value = !defs.is_empty()
            && defs.iter().all(|def| def.kind != DefinitionKind::ImportBinding)
            && !self.is_ref(reference)
            && !self.is_ref_current(reference)
            && !self.is_global_alias(reference);
        self.resolved(reference).filter(|_| is_render_value)
    }

    /// `getDependencyVariables`: the variables that the dependencies come from.
    pub fn get_dependency_variables(&self, effect: &Effect) -> FxHashSet<VariableIndex> {
        effect
            .deps_refs
            .iter()
            .flat_map(|reference| self.get_upstream_refs(*reference))
            .filter_map(|reference| self.get_render_variable(reference))
            .collect()
    }

    /// Whether what a setter writes comes from one of the variables.
    pub fn is_written_from(
        &self,
        setter: ReferenceIndex,
        variables: &FxHashSet<VariableIndex>,
    ) -> bool {
        self.get_args_upstream_refs(setter, |reference| self.is_state_setter(reference))
            .into_iter()
            .filter_map(|reference| self.get_render_variable(reference))
            .any(|variable| variables.contains(&variable))
    }

    /// References in an effect that set state while it runs.
    pub fn synchronous_state_setters(
        &self,
        effect: &Effect,
    ) -> impl Iterator<Item = ReferenceIndex> {
        effect.fn_refs.iter().copied().filter(|reference| {
            self.is_synchronous_in(*reference, effect) && self.is_state_setter_call(*reference)
        })
    }

    /// `getSubscribedStateSetters`: setters in an effect that its cleanup refers to as well.
    pub fn get_subscribed_state_setters(&self, effect: &Effect) -> Vec<ReferenceIndex> {
        let Some(cleanup) = effect.cleanup else { return Vec::new() };
        let mut setters: Vec<_> = self.synchronous_state_setters(effect).collect();
        if setters.is_empty() {
            return setters;
        }
        let has_defs = |reference: &ReferenceIndex| !self.defs(*reference).is_empty();
        let cleanup_variables: FxHashSet<_> = self
            .get_downstream_refs(cleanup)
            .flat_map(|reference| self.get_upstream_refs(reference))
            .filter(has_defs)
            .filter_map(|reference| self.resolved(reference))
            .collect();
        setters.retain(|setter| {
            self.some_upstream_ref(*setter, |reference| {
                self.resolved(reference)
                    .is_some_and(|variable| cleanup_variables.contains(&variable))
            })
        });
        setters
    }

    /// Everything that the dependencies of an effect come from.
    pub fn dependency_refs(&self, effect: &Effect) -> Vec<ReferenceIndex> {
        let upstream = |reference: &ReferenceIndex| self.get_upstream_refs(*reference);
        effect.deps_refs.iter().flat_map(upstream).collect()
    }

    /// References in an effect that call a prop while it runs.
    pub fn synchronous_prop_calls(&self, effect: &Effect) -> impl Iterator<Item = ReferenceIndex> {
        effect.fn_refs.iter().copied().filter(|reference| {
            self.is_synchronous_in(*reference, effect) && self.is_prop_call(*reference)
        })
    }

    /// `getSynchronousFunctions`: the function of an effect, and those that it calls.
    pub fn get_synchronous_functions(&self, effect: &Effect) -> Vec<NodeId> {
        let mut functions = vec![effect.function];
        for reference in &effect.fn_refs {
            if !self.is_synchronous_in(*reference, effect) {
                continue;
            }
            for link in self.get_synchronous_call_chain(*reference).iter() {
                for function in
                    self.defs(*link).iter().filter_map(|def| self.get_function_node(def))
                {
                    if !functions.contains(&function) {
                        functions.push(function);
                    }
                }
            }
        }
        functions
    }

    /// `getGuardTests`: conditions that decide whether an effect does something.
    ///
    /// These are the tests of `if` without `else`, and `a` in the statement `a && b()`.
    pub fn get_guard_tests(&self, function: NodeId) -> Vec<NodeId> {
        let mut tests = Vec::new();
        for (node, kind) in self.descendants(function) {
            match kind {
                AstKind::IfStatement(statement) if statement.alternate.is_none() => {
                    tests.push(statement.test.node_id());
                }
                AstKind::LogicalExpression(logical)
                    if matches!(logical.operator, LogicalOperator::And | LogicalOperator::Or) =>
                {
                    let parent = self.parent(node);
                    // The value of the expression goes nowhere
                    if parent == function
                        || matches!(self.nodes.kind(parent), AstKind::ExpressionStatement(_))
                    {
                        tests.push(logical.left.node_id());
                    }
                }
                _ => {}
            }
        }
        tests
    }

    /// Nodes in a node, itself included, in the order of the tree.
    fn descendants(&self, node: NodeId) -> impl Iterator<Item = (NodeId, AstKind<'a>)> + 'c {
        let nodes = self.nodes;
        let span = nodes.kind(node).span();
        (node.index()..nodes.len())
            .map(NodeId::from_usize)
            .map(move |node| (node, nodes.kind(node)))
            // Ids count up in the order of the tree, so what follows is outside
            .take_while(move |(_, kind)| span.contains_inclusive(kind.span()))
    }

    /// `findPropUsedToResetAllState`: the prop in the dependencies of an effect that sets every
    /// state of its component to the first value.
    pub fn find_prop_used_to_reset_all_state(&self, effect: &Effect) -> Option<Cow<'a, str>> {
        let setters: Vec<_> = self.synchronous_state_setters(effect).collect();
        if setters.is_empty()
            || !setters.iter().all(|setter| self.is_set_state_to_initial_value(*setter))
        {
            return None;
        }
        let states: FxHashSet<_> =
            setters.iter().filter_map(|setter| self.get_use_state_declarator(*setter)).collect();
        let component = self.find_enclosing_component_or_hook(effect.node)?;
        let state_calls = self
            .descendants(component)
            .filter(|(node, _)| self.is_use_state(*node) || self.is_use_reducer(*node))
            .count();
        if states.len() != state_calls {
            return None;
        }
        effect.deps_refs.iter().find_map(|dependency| {
            let upstream = self.get_upstream_refs(*dependency);
            let trigger = upstream.into_iter().find(|reference| self.is_prop(*reference))?;
            Some(if trigger == *dependency {
                Cow::Owned(self.format_reference(*dependency))
            } else {
                Cow::Borrowed(self.name(trigger))
            })
        })
    }

    /// `isParameterIdentifier`: whether a function passes on what it got.
    fn is_parameter_identifier(&self, node: NodeId) -> bool {
        self.get_ref(unwrap_expression(self.nodes, node)).is_some_and(|reference| {
            self.defs(reference).iter().any(|def| def.kind == DefinitionKind::Parameter)
        })
    }

    /// `isSetStateToInitialValue`: whether a setter writes the same code that `useState` got.
    fn is_set_state_to_initial_value(&self, setter: ReferenceIndex) -> bool {
        // The innermost call has the value, unless it only passes on what its function got
        let chain = self.get_synchronous_call_chain(setter);
        let mut calls = chain
            .iter()
            .rev()
            .filter(|link| self.is_state_setter_call(**link))
            .filter_map(|link| self.get_call_expr(*link));
        let Some(mut call) = calls.next().or_else(|| self.get_call_expr(setter)) else {
            return false;
        };
        while let Some(argument) = call.arguments.first()
            && self.is_parameter_identifier(argument.node_id())
            && let Some(outer) = calls.next()
        {
            call = outer;
        }
        let Some(declarator) = self.get_use_state_declarator(setter) else { return false };
        let AstKind::VariableDeclarator(declarator) = self.nodes.kind(declarator) else {
            return false;
        };
        let Some(init) = &declarator.init else { return false };
        let init = unwrap_expression(self.nodes, init.node_id());
        let AstKind::CallExpression(use_state) = self.nodes.kind(init) else { return false };
        // No argument is the same as `undefined`
        let value = |call: &CallExpression<'a>| {
            call.arguments.first().map_or("undefined", |argument| {
                self.text(unwrap_expression(self.nodes, argument.node_id()))
            })
        };
        value(call) == value(use_state)
    }
}
