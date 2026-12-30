use std::{cell::RefCell, collections::BTreeSet};

use lazy_regex::regex_is_match;
use rustc_hash::{FxHashMap, FxHashSet};

use oxc_ast::{
    AstKind,
    ast::{
        ArrayExpressionElement, BindingPattern, CallExpression, JSXAttributeName,
        JSXAttributeValue, ObjectPropertyKind, Statement,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};
use oxc_syntax::operator::AssignmentOperator;

use crate::{
    AstNode,
    context::{ContextHost, LintContext},
    eslint_parity::utils::{
        eslint_react::{
            NameMatcher, Param, Settings, ancestors, argument_kind, callee_name,
            enclosing_function, expression_kind, identifier_name, is_api_call, is_function,
            is_function_or_class, is_same_node, is_type_or_chain_expression, jsx_expression_kind,
            member_object, params, parent, qualified_name, unwrap, unwrap_expression,
        },
        eslint_react_values::{
            initializer, is_terminating, resolve_origin, return_expressions, variable_index,
        },
        scope_manager::{Definition, DefinitionKind, Variable, VariableIndex},
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct SetStateInEffect;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows an effect that sets state right away, also through functions that it calls. Setting
    /// state later, in a callback, is fine, and so is a value that comes from a ref.
    ///
    /// ### Why is this bad?
    ///
    /// The effect runs after React has put the component on the screen. Setting state there makes
    /// React render everything a second time.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// function Name({ first, last }) {
    ///   const [full, setFull] = useState('');
    ///   useEffect(() => {
    ///     setFull(first + last);
    ///   }, [first, last]);
    ///   return <p>{full}</p>;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// function Name({ first, last }) {
    ///   const full = first + last;
    ///   return <p>{full}</p>;
    /// }
    /// ```
    SetStateInEffect,
    eslint_react,
    correctness,
    alias = "x-set-state-in-effect",
    version = "1.100.0",
    short_description = "Disallow setting state directly in an effect.",
);

/// What a callee or an argument can be: the setter of a state, or a function of the file.
#[derive(Clone, Copy)]
enum Target<'a> {
    Setter(AstKind<'a>),
    Function(AstKind<'a>),
}

/// Drops targets that stand at the same place. Same as `uniqueTargets`.
fn unique(targets: Vec<Target<'_>>) -> Vec<Target<'_>> {
    let mut seen = FxHashSet::default();
    let is_new = |target: &Target<'_>| match target {
        Target::Setter(node) => seen.insert((true, node.span().start)),
        Target::Function(node) => seen.insert((false, node.span().start)),
    };
    let mut targets = targets;
    targets.retain(is_new);
    targets
}

/// Parameters that got a value from a ref, by the place of their names.
type RefParams = BTreeSet<u32>;

/// Searches that ran already, so that a loop of variables ends.
type Seen = FxHashSet<(u32, u32)>;

/// Whether a search follows the value of a variable or looks at an argument of a call.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Initializer,
    Argument,
}

/// A value that a variable may have when some code reads it.
struct Candidate<'a> {
    /// The branch that has to run for it. Another value in the same branch replaces this one.
    branch: Option<NodeId>,
    position: (u32, u8),
    /// The variable itself, for `total += 1`.
    previous: Option<AstKind<'a>>,
    value: AstKind<'a>,
}

/// Where a write to a variable takes effect.
struct Visibility {
    branch: Option<NodeId>,
    position: (u32, u8),
}

fn is_ref_like_name(name: &str) -> bool {
    name == "ref" || name.ends_with("Ref")
}

/// Whether a member is `a.current`, without brackets.
fn is_current(node: AstKind<'_>) -> bool {
    matches!(node, AstKind::StaticMemberExpression(member) if member.property.name == "current")
}

fn is_async_or_generator(function: AstKind<'_>) -> bool {
    is_async(function) || matches!(function, AstKind::Function(it) if it.generator)
}

fn is_async(function: AstKind<'_>) -> bool {
    match function {
        AstKind::Function(it) => it.r#async,
        AstKind::ArrowFunctionExpression(it) => it.r#async,
        _ => false,
    }
}

/// `createSetStateResolver`.
struct Resolver<'c, 'a> {
    ctx: &'c LintContext<'a>,
    additional_ref_hooks: NameMatcher<'c>,
    additional_state_hooks: NameMatcher<'c>,
    additional_effect_hooks: NameMatcher<'c>,
    /// Values of all `ref` attributes.
    jsx_refs: Vec<AstKind<'a>>,
    state_held_nodes: RefCell<FxHashMap<VariableIndex, bool>>,
}

impl<'c, 'a> Resolver<'c, 'a> {
    fn new(ctx: &'c LintContext<'a>, settings: &'c Settings<'c>) -> Self {
        let jsx_refs = ctx.nodes().iter().filter_map(|node| {
            let AstKind::JSXAttribute(attribute) = node.kind() else { return None };
            let is_ref = matches!(&attribute.name, JSXAttributeName::Identifier(name)
                if name.name == "ref");
            match &attribute.value {
                Some(JSXAttributeValue::ExpressionContainer(it)) if is_ref => {
                    jsx_expression_kind(&it.expression)
                }
                _ => None,
            }
        });
        Self {
            ctx,
            additional_ref_hooks: settings.additional_ref_hooks.matcher(),
            additional_state_hooks: settings.additional_state_hooks.matcher(),
            additional_effect_hooks: settings.additional_effect_hooks.matcher(),
            jsx_refs: jsx_refs.collect(),
            state_held_nodes: RefCell::default(),
        }
    }

    fn variable(&self, index: VariableIndex) -> &'c Variable<'a> {
        &self.ctx.scope_manager().variables[index]
    }

    fn variable_of(&self, node: AstKind<'a>) -> Option<VariableIndex> {
        variable_index(identifier_name(node)?, node, self.ctx)
    }

    fn is_use_ref_call(&self, node: AstKind<'a>) -> bool {
        matches!(node, AstKind::CallExpression(call) if callee_name(&call.callee)
            .is_some_and(|name| name == "useRef" || self.additional_ref_hooks.is_match(name)))
    }

    fn is_use_state_call(&self, node: AstKind<'a>) -> bool {
        matches!(node, AstKind::CallExpression(call) if callee_name(&call.callee)
            .is_some_and(|name| name == "useState" || self.additional_state_hooks.is_match(name)))
    }

    /// `isUseEffectLikeCall`.
    fn is_effect_call(&self, call: &CallExpression<'a>) -> bool {
        callee_name(&call.callee).is_some_and(|name| {
            regex_is_match!(r"^use[A-Za-z0-9_]*Effect$", name)
                || self.additional_effect_hooks.is_match(name)
        })
    }

    /// `isSetStateId`: whether an identifier is the setter of a state.
    fn is_setter(&self, id: AstKind<'a>) -> bool {
        let Some(name) = identifier_name(id) else { return false };
        let Some(origin) = resolve_origin(id, self.ctx).map(unwrap) else { return false };
        if !self.is_use_state_call(origin) {
            return false;
        }
        let above = ancestors(origin, self.ctx).find(|it| !is_type_or_chain_expression(*it));
        let Some(AstKind::VariableDeclarator(declarator)) = above else { return false };
        let BindingPattern::ArrayPattern(pattern) = &declarator.id else { return false };
        pattern.elements.iter().position(|element| {
            matches!(element.as_binding_pattern(), Some(BindingPattern::BindingIdentifier(id))
                if id.name == name)
        }) == Some(1)
    }

    /// `resolveValues`: the setters and functions that an expression can give.
    fn values_of(&self, node: AstKind<'a>, seen: &mut FxHashSet<VariableIndex>) -> Vec<Target<'a>> {
        let node = unwrap(node);
        if self.is_setter(node) {
            return vec![Target::Setter(node)];
        }
        if is_function(node) {
            return vec![Target::Function(node)];
        }
        match node {
            AstKind::ConditionalExpression(it) => {
                let mut targets =
                    self.values_of(expression_kind(&it.consequent), &mut seen.clone());
                targets.extend(self.values_of(expression_kind(&it.alternate), &mut seen.clone()));
                unique(targets)
            }
            AstKind::CallExpression(call) => self.call_values(node, call, seen),
            _ => self.identifier_values(node, seen),
        }
    }

    fn all_values_of(&self, node: AstKind<'a>) -> Vec<Target<'a>> {
        self.values_of(node, &mut FxHashSet::default())
    }

    fn identifier_values(
        &self,
        node: AstKind<'a>,
        seen: &mut FxHashSet<VariableIndex>,
    ) -> Vec<Target<'a>> {
        let Some(index) = self.variable_of(node).filter(|it| !seen.contains(it)) else {
            return Vec::new();
        };
        let [definition] = self.variable(index).defs.as_slice() else { return Vec::new() };
        let nodes = self.ctx.nodes();
        let declaration = nodes.kind(definition.node);
        match definition.kind {
            DefinitionKind::FunctionName if is_function(declaration) => {
                vec![Target::Function(declaration)]
            }
            DefinitionKind::Variable => {
                let is_plain = matches!(declaration, AstKind::VariableDeclarator(it)
                    if it.id.is_binding_identifier());
                let is_const = matches!(nodes.parent_kind(definition.node),
                    AstKind::VariableDeclaration(it) if it.kind.is_const());
                let Some(init) = initializer(declaration).filter(|_| is_plain && is_const) else {
                    return Vec::new();
                };
                seen.insert(index);
                self.values_of(expression_kind(init), seen)
            }
            _ => Vec::new(),
        }
    }

    fn call_values(
        &self,
        node: AstKind<'a>,
        call: &'a CallExpression<'a>,
        seen: &mut FxHashSet<VariableIndex>,
    ) -> Vec<Target<'a>> {
        let argument = call.arguments.first().map(argument_kind);
        let Some(argument) = argument.filter(|it| !matches!(it, AstKind::SpreadElement(_))) else {
            return Vec::new();
        };
        if is_api_call(node, "useCallback", self.ctx)
            || callee_name(&call.callee) == Some("useEffectEvent")
        {
            return self.values_of(argument, seen);
        }
        if !is_api_call(node, "useMemo", self.ctx) {
            return Vec::new();
        }
        let mut targets = Vec::new();
        for factory in self.values_of(argument, seen) {
            if let Target::Function(function) = factory
                && !is_async(function)
            {
                for value in return_expressions(function, self.ctx) {
                    targets.extend(self.values_of(value, &mut seen.clone()));
                }
            }
        }
        unique(targets)
    }

    /// `isStateHeldDomNode`: whether an element puts its DOM node into a state, as in
    /// `<div ref={setNode} />`.
    fn is_state_held_node(&self, index: VariableIndex) -> bool {
        if let Some(known) = self.state_held_nodes.borrow().get(&index) {
            return *known;
        }
        let found = self
            .variable(index)
            .defs
            .iter()
            .filter_map(|definition| self.setter_next_to(definition))
            .any(|setter| {
                self.jsx_refs.iter().any(|value| {
                    self.all_values_of(*value)
                        .into_iter()
                        .any(|target| self.sets_with(target, setter))
                })
            });
        self.state_held_nodes.borrow_mut().insert(index, found);
        found
    }

    /// `getStateSetterVariable`: `setNode` for `node` in `const [node, setNode] = useState()`.
    fn setter_next_to(&self, definition: &Definition) -> Option<VariableIndex> {
        let node = self.ctx.nodes().kind(definition.node);
        let init = unwrap_expression(initializer(node)?);
        let AstKind::VariableDeclarator(declarator) = node else { return None };
        let BindingPattern::ArrayPattern(pattern) = &declarator.id else { return None };
        let element = |index: usize| match pattern.elements.get(index)?.as_binding_pattern()? {
            BindingPattern::BindingIdentifier(id) => Some(id),
            _ => None,
        };
        if element(0)?.span.start != definition.name.start || !self.is_use_state_call(init) {
            return None;
        }
        self.variable_of(AstKind::BindingIdentifier(element(1)?))
    }

    /// `isJsxRefTargetForSetter`.
    fn sets_with(&self, target: Target<'a>, setter: VariableIndex) -> bool {
        match target {
            Target::Setter(node) => self.variable_of(node) == Some(setter),
            Target::Function(function) => {
                let scopes = self.ctx.scope_manager();
                !is_async(function)
                    && self.variable(setter).references.iter().any(|reference| {
                        let name = scopes.references[*reference].identifier.span;
                        function.span().contains_inclusive(name)
                    })
            }
        }
    }

    /// `getRefDerivedParams`: the parameters that a call fills with something from a ref.
    fn ref_params_of(
        &self,
        call: &'a CallExpression<'a>,
        function: AstKind<'a>,
        current: &RefParams,
    ) -> RefParams {
        let names: Vec<_> = params(function)
            .map(|param| {
                let is_name = match param {
                    Param::This(_) => true,
                    Param::Rest(_) => false,
                    Param::Formal(_) => {
                        param.pattern().is_some_and(BindingPattern::is_binding_identifier)
                    }
                };
                is_name.then(|| param.span().start)
            })
            .collect();
        let mut found = current.clone();
        for name in names.iter().flatten() {
            found.remove(name);
        }
        for (index, name) in names.into_iter().enumerate() {
            let argument = call.arguments.get(index).map(argument_kind);
            if let Some(name) = name
                && let Some(argument) = argument
                && !matches!(argument, AstKind::SpreadElement(_))
                && self.uses_ref_value(argument, current)
            {
                found.insert(name);
            }
        }
        found
    }

    /// `getConditionalBranch`: the closest branch or loop body around a node in its function.
    fn conditional_branch(&self, node: AstKind<'a>) -> Option<NodeId> {
        let mut child = node.node_id();
        for above in ancestors(node, self.ctx).take_while(|above| !is_function(*above)) {
            let is_branch = match above {
                AstKind::WhileStatement(it) => it.body.node_id() == child,
                AstKind::DoWhileStatement(it) => it.body.node_id() == child,
                AstKind::ForStatement(it) => it.body.node_id() == child,
                AstKind::ForInStatement(it) => it.body.node_id() == child,
                AstKind::ForOfStatement(it) => it.body.node_id() == child,
                AstKind::IfStatement(it) => {
                    it.consequent.node_id() == child
                        || it.alternate.as_ref().is_some_and(|it| it.node_id() == child)
                }
                AstKind::ConditionalExpression(it) => {
                    expression_kind(&it.consequent).node_id() == child
                        || expression_kind(&it.alternate).node_id() == child
                }
                AstKind::LogicalExpression(it) => expression_kind(&it.right).node_id() == child,
                AstKind::SwitchCase(_) => return Some(above.node_id()),
                _ => false,
            };
            if is_branch {
                return Some(child);
            }
            child = above.node_id();
        }
        None
    }

    /// `getImmediateInvocation`: the call around a function that calls it at once.
    fn immediate_call(&self, function: AstKind<'a>) -> Option<AstKind<'a>> {
        let above = ancestors(function, self.ctx).find(|it| !is_type_or_chain_expression(*it))?;
        matches!(above, AstKind::CallExpression(call)
            if is_same_node(unwrap_expression(&call.callee), function))
        .then_some(above)
    }

    /// `isDeferredInvocation`: whether a call only runs for a default value or a new object.
    fn is_deferred(&self, call: AstKind<'a>) -> bool {
        for above in ancestors(call, self.ctx).take_while(|above| !is_function(*above)) {
            match above {
                AstKind::AssignmentPattern(_)
                | AstKind::AssignmentTargetWithDefault(_)
                | AstKind::FormalParameter(_) => return true,
                AstKind::AssignmentTargetPropertyIdentifier(it) if it.init.is_some() => {
                    return true;
                }
                AstKind::PropertyDefinition(it) => {
                    return !it.r#static
                        && it
                            .value
                            .as_ref()
                            .is_some_and(|value| value.span().contains_inclusive(call.span()));
                }
                _ => {}
            }
        }
        false
    }

    /// `getVisibleWriteLocation`: where code after a write sees it, or `None` if it may never do.
    fn visible_write(&self, value: AstKind<'a>, id: AstKind<'a>) -> Option<Visibility> {
        let mut branch = self.conditional_branch(value);
        let mut position = (value.span().end, 1);
        let mut boundary = enclosing_function(value, self.ctx);
        while let Some(function) = boundary {
            if ancestors(id, self.ctx).any(|above| is_same_node(above, function)) {
                break;
            }
            if is_async_or_generator(function) {
                return None;
            }
            let call = self.immediate_call(function).filter(|call| !self.is_deferred(*call))?;
            branch = branch.or_else(|| self.conditional_branch(call));
            position = (call.span().end, 0);
            boundary = enclosing_function(call, self.ctx);
        }
        Some(Visibility { branch, position })
    }

    /// `isInitializedFromRef`: whether a variable holds something from a ref where code reads it.
    fn comes_from_ref(&self, id: AstKind<'a>, ref_params: &RefParams, seen: &mut Seen) -> bool {
        let Some(index) = self.variable_of(id) else { return false };
        let variable = self.variable(index);
        let start = id.span().start;
        let declared_at = variable.identifiers.first().map_or(u32::MAX, |name| name.span.start);
        if !seen.insert((declared_at, start)) {
            return false;
        }
        if self.is_state_held_node(index) {
            return true;
        }
        let candidates = self.surviving_values(variable, id, ref_params);
        if candidates.is_empty() {
            return variable.defs.iter().any(|definition| {
                definition.kind == DefinitionKind::Parameter
                    && (ref_params.contains(&definition.name.start)
                        || is_ref_like_name(variable.name))
            });
        }
        candidates.iter().any(|candidate| {
            candidate
                .previous
                .is_some_and(|previous| self.comes_from_ref(previous, ref_params, seen))
                || self.is_ref_value(candidate.value, ref_params, seen, Mode::Initializer)
        })
    }

    /// The values that a variable can have where an identifier reads it.
    fn surviving_values(
        &self,
        variable: &Variable<'a>,
        id: AstKind<'a>,
        ref_params: &RefParams,
    ) -> Vec<Candidate<'a>> {
        let nodes = self.ctx.nodes();
        let start = id.span().start;
        let mut candidates: Vec<Candidate<'a>> = Vec::new();
        let mut add = |value: AstKind<'a>, visibility: Visibility, previous| {
            let is_known = candidates.iter().any(|it| is_same_node(it.value, value));
            if visibility.position.0 <= start && !is_known {
                let Visibility { branch, position } = visibility;
                candidates.push(Candidate { branch, position, previous, value });
            }
        };
        for definition in &variable.defs {
            if definition.kind == DefinitionKind::Variable
                && let Some(init) = initializer(nodes.kind(definition.node)).map(expression_kind)
            {
                let branch = self.conditional_branch(init);
                add(init, Visibility { branch, position: (init.span().end, 1) }, None);
            }
        }
        let is_ref_param = variable.defs.iter().any(|definition| {
            definition.kind == DefinitionKind::Parameter
                && ref_params.contains(&definition.name.start)
        });
        let references = &self.ctx.scope_manager().references;
        for reference in variable.references.iter().map(|index| &references[*index]) {
            let Some(value) = reference.write_expr.filter(|_| reference.is_write) else { continue };
            // The default value of a parameter does not count if the call gives one
            if reference.is_init && is_ref_param {
                continue;
            }
            let value = nodes.kind(value);
            let Some(visibility) = self.visible_write(value, id) else { continue };
            let name = nodes.kind(reference.identifier.node);
            let previous = match parent(name, self.ctx) {
                AstKind::AssignmentExpression(it)
                    if it.operator != AssignmentOperator::Assign
                        && it.left.node_id() == name.node_id() =>
                {
                    Some(name)
                }
                _ => None,
            };
            add(value, visibility, previous);
        }
        candidates.sort_by_key(|candidate| candidate.position);
        let mut surviving: Vec<Candidate<'a>> = Vec::new();
        for candidate in candidates {
            match candidate.branch {
                // This always runs, so nothing before it counts
                None => surviving.clear(),
                Some(branch) => {
                    if let Some(index) = surviving.iter().position(|it| it.branch == Some(branch)) {
                        surviving.remove(index);
                    }
                }
            }
            surviving.push(candidate);
        }
        surviving
    }

    fn is_parameter(&self, id: AstKind<'a>) -> bool {
        self.variable_of(id).is_some_and(|variable| {
            let mut definitions = self.variable(variable).defs.iter();
            definitions.any(|definition| definition.kind == DefinitionKind::Parameter)
        })
    }

    /// Whether the chain `a.b.current.c` names a ref in the middle.
    fn has_ref_in_chain(&self, member: AstKind<'a>) -> bool {
        let mut current = member;
        while let Some(object) = member_object(current).map(unwrap_expression) {
            if is_current(current) {
                let name = identifier_name(object).or(match object {
                    AstKind::StaticMemberExpression(it) => Some(it.property.name.as_str()),
                    _ => None,
                });
                if name.is_some_and(is_ref_like_name) || self.is_parameter(object) {
                    return true;
                }
            }
            current = object;
        }
        identifier_name(current).is_some_and(is_ref_like_name)
    }

    /// `isRefValue`: whether an expression reads something from a ref.
    fn is_ref_value(
        &self,
        node: AstKind<'a>,
        ref_params: &RefParams,
        seen: &mut Seen,
        mode: Mode,
    ) -> bool {
        let node = unwrap(node);
        if self.is_use_ref_call(node) {
            return true;
        }
        let mut is_ref = |node: AstKind<'a>| self.is_ref_value(node, ref_params, seen, mode);
        match node {
            AstKind::IdentifierReference(_) | AstKind::BindingIdentifier(_) => {
                // An element name is no `Identifier` in ESTree
                !is_element_name(node, self.ctx) && self.comes_from_ref(node, ref_params, seen)
            }
            AstKind::StaticMemberExpression(_)
            | AstKind::ComputedMemberExpression(_)
            | AstKind::PrivateFieldExpression(_) => {
                let Some(object) = member_object(node).map(unwrap_expression) else { return false };
                if is_current(node) && self.is_parameter(object)
                    || mode == Mode::Initializer && self.has_ref_in_chain(node)
                {
                    return true;
                }
                is_ref(object)
                    || matches!(node, AstKind::ComputedMemberExpression(it)
                        if is_ref(expression_kind(&it.expression)))
            }
            AstKind::CallExpression(call) => {
                for target in self.all_values_of(expression_kind(&call.callee)) {
                    let Target::Function(function) = target else { continue };
                    // The second number keeps these apart from identifiers
                    if is_async(function) || !seen.insert((function.span().start, u32::MAX)) {
                        continue;
                    }
                    let inner = self.ref_params_of(call, function, ref_params);
                    if return_expressions(function, self.ctx)
                        .into_iter()
                        .any(|value| self.is_ref_value(value, &inner, seen, mode))
                    {
                        return true;
                    }
                }
                self.is_ref_value(expression_kind(&call.callee), ref_params, seen, mode)
                    || call
                        .arguments
                        .iter()
                        .any(|it| self.is_ref_value(argument_kind(it), ref_params, seen, mode))
            }
            AstKind::BinaryExpression(it) => {
                is_ref(expression_kind(&it.left)) || is_ref(expression_kind(&it.right))
            }
            AstKind::PrivateInExpression(it) => is_ref(expression_kind(&it.right)),
            AstKind::LogicalExpression(it) => {
                is_ref(expression_kind(&it.left)) || is_ref(expression_kind(&it.right))
            }
            AstKind::UnaryExpression(it) => is_ref(expression_kind(&it.argument)),
            AstKind::UpdateExpression(it) => is_ref(self.ctx.nodes().kind(it.argument.node_id())),
            AstKind::ConditionalExpression(it) => {
                mode == Mode::Initializer && is_ref(expression_kind(&it.test))
                    || is_ref(expression_kind(&it.consequent))
                    || is_ref(expression_kind(&it.alternate))
            }
            AstKind::SequenceExpression(it) => {
                it.expressions.iter().any(|it| is_ref(expression_kind(it)))
            }
            AstKind::TemplateLiteral(it) => {
                it.expressions.iter().any(|it| is_ref(expression_kind(it)))
            }
            AstKind::TaggedTemplateExpression(it) => {
                is_ref(expression_kind(&it.tag))
                    || it.quasi.expressions.iter().any(|it| is_ref(expression_kind(it)))
            }
            AstKind::ObjectExpression(it) => it.properties.iter().any(|property| match property {
                ObjectPropertyKind::ObjectProperty(it) => is_ref(expression_kind(&it.value)),
                ObjectPropertyKind::SpreadProperty(it) => is_ref(expression_kind(&it.argument)),
                ObjectPropertyKind::MethodProperty(_) => false,
            }),
            AstKind::ArrayExpression(it) => it.elements.iter().any(|element| match element {
                ArrayExpressionElement::SpreadElement(it) => is_ref(expression_kind(&it.argument)),
                element => element.as_expression().is_some_and(|it| is_ref(expression_kind(it))),
            }),
            AstKind::SpreadElement(it) => is_ref(expression_kind(&it.argument)),
            AstKind::AssignmentExpression(it) => is_ref(expression_kind(&it.right)),
            AstKind::AwaitExpression(it) => is_ref(expression_kind(&it.argument)),
            _ => false,
        }
    }

    /// `isArgumentUsingRefValue`: whether an argument is or, for a callback, reads something from a
    /// ref.
    fn uses_ref_value(&self, argument: AstKind<'a>, ref_params: &RefParams) -> bool {
        let mut seen = Seen::default();
        if self.is_ref_value(argument, ref_params, &mut seen, Mode::Argument) {
            return true;
        }
        let body = match unwrap(argument) {
            node @ AstKind::Function(_) if is_function(node) => node.node_id(),
            AstKind::ArrowFunctionExpression(it) => {
                it.body.as_expression().map_or(it.node_id(), |body| expression_kind(body).node_id())
            }
            _ => return false,
        };
        let scopes = self.ctx.scope_manager();
        scopes.scopes[scopes.scope_of(body, self.ctx)].references.iter().any(|reference| {
            let name = self.ctx.nodes().kind(scopes.references[*reference].identifier.node);
            self.is_ref_value(name, ref_params, &mut seen, Mode::Argument)
        })
    }

    /// `isRefInExpression`: whether a condition reads something from a ref.
    fn reads_ref(&self, condition: AstKind<'a>, ref_params: &RefParams) -> bool {
        self.ctx.nodes().iter().map(AstNode::kind).any(|node| {
            matches!(node, AstKind::IdentifierReference(_))
                && condition.span().contains_inclusive(node.span())
                && !is_element_name(node, self.ctx)
                && !std::iter::once(node)
                    .chain(ancestors(node, self.ctx))
                    .take_while(|above| condition.span().contains_inclusive(above.span()))
                    .any(|above| is_function_or_class(above) || above.is_type())
                && self.comes_from_ref(node, ref_params, &mut Seen::default())
        })
    }

    /// `isRefGatedTerminator`: whether a statement leaves the function because of a ref.
    fn is_gate(&self, statement: &'a Statement<'a>, ref_params: &RefParams) -> bool {
        let has_gate = |statements: &'a [Statement<'a>]| {
            statements.iter().any(|statement| self.is_gate(statement, ref_params))
        };
        match statement {
            Statement::IfStatement(it) => {
                (is_terminating(&it.consequent)
                    || it.alternate.as_ref().is_some_and(is_terminating))
                    && self.reads_ref(expression_kind(&it.test), ref_params)
            }
            Statement::BlockStatement(it) => has_gate(&it.body),
            Statement::TryStatement(it) => {
                it.finalizer.as_ref().is_some_and(|block| has_gate(&block.body))
                    || it
                        .handler
                        .as_ref()
                        .is_none_or(|handler| handler.body.body.iter().any(is_terminating))
                        && has_gate(&it.block.body)
            }
            _ => false,
        }
    }

    /// `isRefGatedContext`: whether a node only runs if something in a ref allows it.
    fn is_gated(&self, node: AstKind<'a>, ref_params: &RefParams) -> bool {
        let mut child = node.node_id();
        for above in ancestors(node, self.ctx).take_while(|above| !is_function(*above)) {
            let has_exit_before = |statements: &'a [Statement<'a>]| {
                let index = statements.iter().position(|it| it.node_id() == child);
                index.is_some_and(|index| {
                    statements[..index].iter().any(|it| self.is_gate(it, ref_params))
                })
            };
            let reads = |condition| self.reads_ref(expression_kind(condition), ref_params);
            let is_gated = match above {
                AstKind::IfStatement(it) => {
                    (it.consequent.node_id() == child
                        || it.alternate.as_ref().is_some_and(|it| it.node_id() == child))
                        && reads(&it.test)
                }
                AstKind::ConditionalExpression(it) => {
                    (expression_kind(&it.consequent).node_id() == child
                        || expression_kind(&it.alternate).node_id() == child)
                        && reads(&it.test)
                }
                AstKind::LogicalExpression(it) => {
                    expression_kind(&it.right).node_id() == child && reads(&it.left)
                }
                AstKind::WhileStatement(it) => it.body.node_id() == child && reads(&it.test),
                AstKind::ForStatement(it) => {
                    let is_repeated = it.body.node_id() == child
                        || it
                            .update
                            .as_ref()
                            .is_some_and(|it| expression_kind(it).node_id() == child);
                    is_repeated && it.test.as_ref().is_some_and(reads)
                }
                AstKind::BlockStatement(it) => has_exit_before(&it.body),
                AstKind::FunctionBody(it) => has_exit_before(&it.statements),
                AstKind::SwitchCase(it) => has_exit_before(&it.consequent),
                _ => false,
            };
            if is_gated {
                return true;
            }
            child = above.node_id();
        }
        false
    }
}

fn is_element_name<'a>(node: AstKind<'a>, ctx: &LintContext<'a>) -> bool {
    matches!(
        ctx.nodes().parent_kind(node.node_id()),
        AstKind::JSXOpeningElement(_)
            | AstKind::JSXClosingElement(_)
            | AstKind::JSXMemberExpression(_)
    )
}

/// A function that an effect runs before it returns.
struct Running<'a> {
    function: AstKind<'a>,
    /// Whether it only runs if something in a ref allows it.
    is_gated: bool,
    ref_params: RefParams,
    /// Where to report. `None` reports the call of the setter itself.
    report_at: Option<AstKind<'a>>,
}

impl Rule for SetStateInEffect {
    fn run_once(&self, ctx: &LintContext<'_>) {
        let settings = Settings::from_context(ctx);
        let resolver = Resolver::new(ctx, &settings);
        let mut effects = Vec::new();
        let mut calls: FxHashMap<NodeId, Vec<&CallExpression<'_>>> = FxHashMap::default();
        for node in ctx.nodes() {
            let AstKind::CallExpression(call) = node.kind() else { continue };
            if resolver.is_use_state_call(node.kind()) {
                continue;
            }
            if resolver.is_effect_call(call) {
                effects.extend(call.arguments.first().map(argument_kind));
            } else if let Some(function) = enclosing_function(node.kind(), ctx) {
                calls.entry(function.node_id()).or_default().push(call);
            }
        }

        // One place can set several states, and then the order in which the search finds them stays
        let mut found: Vec<(Span, String)> = Vec::new();
        let mut report = |setter, node: AstKind<'_>| {
            let report = (node.span(), qualified_name(setter, ctx).into_owned());
            if !found.contains(&report) {
                found.push(report);
            }
        };
        let mut pending: Vec<Running<'_>> = Vec::new();
        for setup in effects {
            for target in resolver.all_values_of(setup) {
                match target {
                    Target::Setter(setter) => {
                        if !resolver.is_gated(setup, &RefParams::default()) {
                            report(setter, setup);
                        }
                    }
                    Target::Function(function) => pending.push(Running {
                        function,
                        is_gated: false,
                        ref_params: RefParams::default(),
                        report_at: (!is_same_node(unwrap(setup), function)).then_some(setup),
                    }),
                }
            }
        }
        // The first way to a function decides where its calls are reported, so this is a queue
        let mut visited = FxHashSet::default();
        let mut next = 0;
        while next < pending.len() {
            let Running { function, is_gated, ref_params, report_at } = &pending[next];
            let (function, is_gated, ref_params, report_at) =
                (*function, *is_gated, ref_params.clone(), *report_at);
            next += 1;
            if is_async(function)
                || !visited.insert((function.span().start, is_gated, ref_params.clone()))
            {
                continue;
            }
            for call in calls.get(&function.node_id()).into_iter().flatten() {
                let node = AstKind::CallExpression(call);
                for target in resolver.all_values_of(expression_kind(&call.callee)) {
                    match target {
                        Target::Setter(setter) => {
                            let is_allowed = is_gated
                                || resolver.is_gated(node, &ref_params)
                                || call.arguments.iter().any(|argument| {
                                    resolver.uses_ref_value(argument_kind(argument), &ref_params)
                                });
                            if !is_allowed {
                                report(setter, report_at.unwrap_or(node));
                            }
                        }
                        Target::Function(callee) => pending.push(Running {
                            function: callee,
                            is_gated: is_gated || resolver.is_gated(node, &ref_params),
                            ref_params: resolver.ref_params_of(call, callee, &ref_params),
                            report_at: Some(report_at.unwrap_or(node)),
                        }),
                    }
                }
            }
        }
        found.sort_by_key(|(span, _)| (span.start, span.end));
        for (span, name) in found {
            ctx.diagnostic(
                OxcDiagnostic::warn(format!("Do not call the 'set' function '{name}' of 'useState' synchronously in an effect. This can lead to unnecessary re-renders and performance issues."))
                    .with_label(span),
            );
        }
    }

    fn should_run(&self, ctx: &ContextHost) -> bool {
        regex_is_match!(r"use[A-Za-z0-9_]*Effect", ctx.source_text())
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<SetStateInEffect>();
}
