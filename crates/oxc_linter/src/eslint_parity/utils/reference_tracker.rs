//! `ReferenceTracker` of `@eslint-community/eslint-utils`: follows a global through aliases,
//! member accesses and destructuring to the places that use it.

use smallvec::SmallVec;

use oxc_ast::{
    AstKind,
    ast::{AssignmentTarget, BindingPattern, Expression, PropertyKey},
};
use oxc_semantic::{AstNode, NodeId};
use oxc_span::GetSpan;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        eslint_blocks::member_expression,
        estree_nodes::{default_value, parent},
        scope_manager::{ScopeManager, VariableIndex},
        static_value::{static_value_without_names, to_string},
    },
};

/// The paths below a global that a rule asks for, a `TraceMap` of the original.
///
/// Rules declare it as a constant and pass it to [`global_references`].
#[derive(Debug, Clone, Copy)]
pub struct TraceMap {
    pub is_read: bool,
    pub is_called: bool,
    pub is_constructed: bool,
    pub properties: &'static [(&'static str, TraceMap)],
}

impl TraceMap {
    /// Asks for nothing by itself, as a base for the other constants.
    pub const NONE: Self =
        Self { is_read: false, is_called: false, is_constructed: false, properties: &[] };
    /// `{ [CALL]: true, [CONSTRUCT]: true }`.
    pub const CALL_OR_CONSTRUCT: Self =
        Self { is_called: true, is_constructed: true, ..Self::NONE };
}

/// One place that uses what a [`TraceMap`] asks for.
#[derive(Debug)]
pub struct TrackedReference {
    /// The call, `new`, member expression, identifier or pattern property.
    pub node: NodeId,
    /// The names that lead there, without the global object.
    pub path: SmallVec<&'static str, 2>,
}

/// `iterateGlobalReferences(traceMap)`, with the default names of the global object.
///
/// @param `globals` - The names of the trace map in the order of the original, which decides the
/// order of two reports at one place.
///
/// @returns Every use, in the order in which the original yields them.
pub fn global_references(
    ctx: &LintContext,
    globals: &'static [(&'static str, TraceMap)],
) -> Vec<TrackedReference> {
    let mut tracker = Tracker {
        ctx,
        scopes: ctx.scope_manager(),
        variables: Vec::new(),
        path: SmallVec::new(),
        found: Vec::new(),
    };
    for (name, map) in globals {
        if let Some(variable) = tracker.unmodified_global(name) {
            tracker.path.push(name);
            tracker.variable_references(variable, map, true);
            tracker.path.pop();
        }
    }
    // The same names behind the global object
    let map = TraceMap { properties: globals, ..TraceMap::NONE };
    for name in ["global", "globalThis", "self", "window"] {
        if let Some(variable) = tracker.unmodified_global(name) {
            tracker.variable_references(variable, &map, false);
        }
    }
    tracker.found
}

struct Tracker<'c, 'a> {
    ctx: &'c LintContext<'a>,
    scopes: &'c ScopeManager<'a>,
    /// The variables that are being followed, so that `a = a` ends.
    variables: Vec<VariableIndex>,
    path: SmallVec<&'static str, 2>,
    found: Vec<TrackedReference>,
}

impl<'c, 'a> Tracker<'c, 'a> {
    /// The global of a name that the code neither declares nor writes to.
    fn unmodified_global(&self, name: &str) -> Option<VariableIndex> {
        let index = self.scopes.variable_in(ScopeManager::GLOBAL, name)?;
        let variable = &self.scopes.variables[index];
        (variable.defs.is_empty()
            && variable
                .references
                .iter()
                .all(|reference| !self.scopes.references[*reference].is_write))
        .then_some(index)
    }

    fn report(&mut self, node: NodeId) {
        self.found.push(TrackedReference { node, path: self.path.clone() });
    }

    fn variable_references(&mut self, variable: VariableIndex, map: &TraceMap, is_reported: bool) {
        if self.variables.contains(&variable) {
            return;
        }
        self.variables.push(variable);
        let scopes = self.scopes;
        for reference in &scopes.variables[variable].references {
            let reference = &scopes.references[*reference];
            if !reference.is_read {
                continue;
            }
            let node = reference.identifier.node;
            if is_reported && map.is_read {
                self.report(node);
            }
            self.property_references(self.ctx.nodes().get_node(node), map);
        }
        self.variables.pop();
    }

    /// Looks at what happens with the value of an expression.
    fn property_references(&mut self, node: &'c AstNode<'a>, map: &TraceMap) {
        let ctx = self.ctx;
        let mut node = node;
        let mut around = parent(node.id(), ctx);
        while is_passed_through(node.id(), around.kind()) {
            node = around;
            around = parent(node.id(), ctx);
        }
        let id = node.id();
        let is_this = |expression: &Expression| expression.without_parentheses().node_id() == id;
        if let Some(member) = member_expression(around, ctx) {
            if member.object == node.span()
                && let Some(key) = member_key(around, ctx)
                && let Some((name, next)) = map.properties.iter().find(|(name, _)| *name == key)
            {
                self.path.push(name);
                if next.is_read {
                    self.report(around.id());
                }
                self.property_references(around, next);
                self.path.pop();
            }
            return;
        }
        match around.kind() {
            AstKind::CallExpression(call) if is_this(&call.callee) && map.is_called => {
                self.report(around.id());
            }
            AstKind::NewExpression(new) if is_this(&new.callee) && map.is_constructed => {
                self.report(around.id());
            }
            AstKind::AssignmentExpression(assignment) if is_this(&assignment.right) => {
                self.target_references(&assignment.left, map);
                self.property_references(around, map);
            }
            AstKind::VariableDeclarator(declarator)
                if declarator.init.as_ref().is_some_and(is_this) =>
            {
                self.pattern_references(&declarator.id, map);
            }
            kind if default_value(kind).is_some_and(is_this) => match kind {
                AstKind::AssignmentPattern(pattern) => {
                    self.pattern_references(&pattern.left, map);
                }
                AstKind::FormalParameter(parameter) => {
                    self.pattern_references(&parameter.pattern, map);
                }
                AstKind::AssignmentTargetWithDefault(target) => {
                    self.target_references(&target.binding, map);
                }
                AstKind::AssignmentTargetPropertyIdentifier(property) => {
                    self.name_references(&property.binding.name, property.binding.node_id(), map);
                }
                _ => {}
            },
            _ => {}
        }
    }

    /// Follows the variable that a name in a pattern stands for.
    fn name_references(&mut self, name: &str, node: NodeId, map: &TraceMap) {
        let scope = self.scopes.scope_of(node, self.ctx);
        if let Some(variable) = self.scopes.variable_by_name(scope, name) {
            self.variable_references(variable, map, false);
        }
    }

    /// One property of an object pattern. `value` follows what the property binds.
    fn pattern_property(
        &mut self,
        key: Option<&str>,
        property: NodeId,
        map: &TraceMap,
        value: impl FnOnce(&mut Self, &TraceMap),
    ) {
        let Some((name, next)) =
            key.and_then(|key| map.properties.iter().find(|(name, _)| *name == key))
        else {
            return;
        };
        self.path.push(name);
        if next.is_read {
            self.report(property);
        }
        value(self, next);
        self.path.pop();
    }

    /// The names that a declaration binds.
    fn pattern_references(&mut self, pattern: &'a BindingPattern<'a>, map: &TraceMap) {
        match pattern {
            BindingPattern::BindingIdentifier(id) => {
                self.name_references(&id.name, id.node_id(), map);
            }
            BindingPattern::ObjectPattern(object) => {
                for property in &object.properties {
                    let key = property_key(&property.key, self.ctx);
                    self.pattern_property(
                        key.as_deref(),
                        property.node_id(),
                        map,
                        |tracker, next| {
                            tracker.pattern_references(&property.value, next);
                        },
                    );
                }
            }
            BindingPattern::AssignmentPattern(pattern) => {
                self.pattern_references(&pattern.left, map);
            }
            BindingPattern::ArrayPattern(_) => {}
        }
    }

    /// The names that an assignment writes to.
    fn target_references(&mut self, target: &'a AssignmentTarget<'a>, map: &TraceMap) {
        match target {
            AssignmentTarget::AssignmentTargetIdentifier(id) => {
                self.name_references(&id.name, id.node_id(), map);
            }
            AssignmentTarget::ObjectAssignmentTarget(object) => {
                use oxc_ast::ast::AssignmentTargetProperty as Property;
                for property in &object.properties {
                    match property {
                        Property::AssignmentTargetPropertyIdentifier(property) => {
                            let name = property.binding.name.as_str();
                            let binding = property.binding.node_id();
                            self.pattern_property(
                                Some(name),
                                property.node_id(),
                                map,
                                |tracker, next| tracker.name_references(name, binding, next),
                            );
                        }
                        Property::AssignmentTargetPropertyProperty(property) => {
                            let key = property_key(&property.name, self.ctx);
                            self.pattern_property(
                                key.as_deref(),
                                property.node_id(),
                                map,
                                |tracker, next| {
                                    use oxc_ast::ast::AssignmentTargetMaybeDefault as Maybe;
                                    if let Maybe::AssignmentTargetWithDefault(with_default) =
                                        &property.binding
                                    {
                                        tracker.target_references(&with_default.binding, next);
                                    } else if let Some(target) =
                                        property.binding.as_assignment_target()
                                    {
                                        tracker.target_references(target, next);
                                    }
                                },
                            );
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

/// Whether the parent takes the value of the node as its own, `isPassThrough`.
fn is_passed_through(node: NodeId, parent: AstKind) -> bool {
    let is_node = |expression: &Expression| expression.without_parentheses().node_id() == node;
    match parent {
        AstKind::ConditionalExpression(conditional) => {
            is_node(&conditional.consequent) || is_node(&conditional.alternate)
        }
        AstKind::SequenceExpression(sequence) => sequence.expressions.last().is_some_and(is_node),
        AstKind::LogicalExpression(_)
        | AstKind::ChainExpression(_)
        | AstKind::TSAsExpression(_)
        | AstKind::TSSatisfiesExpression(_)
        | AstKind::TSTypeAssertion(_)
        | AstKind::TSNonNullExpression(_)
        | AstKind::TSInstantiationExpression(_) => true,
        _ => false,
    }
}

/// `String(getStaticValue(node))` without a scope, for a computed key.
fn constant_text<'a>(expression: &'a Expression<'a>, ctx: &LintContext<'a>) -> Option<String> {
    static_value_without_names(expression, ctx).and_then(|value| to_string(&value))
}

/// `getPropertyName` for a member expression.
fn member_key<'a>(member: &AstNode<'a>, ctx: &LintContext<'a>) -> Option<String> {
    match member.kind() {
        AstKind::StaticMemberExpression(member) => Some(member.property.name.to_string()),
        AstKind::ComputedMemberExpression(member) => constant_text(&member.expression, ctx),
        AstKind::TSQualifiedName(name) => Some(name.right.name.to_string()),
        _ => None,
    }
}

/// `getPropertyName` for the key of a pattern property.
fn property_key<'a>(key: &'a PropertyKey<'a>, ctx: &LintContext<'a>) -> Option<String> {
    match key {
        PropertyKey::StaticIdentifier(id) => Some(id.name.to_string()),
        PropertyKey::PrivateIdentifier(_) => None,
        PropertyKey::StaticStringLiteral(literal) => Some(literal.value.display().to_string()),
        // `String(node.key.value)`
        PropertyKey::StaticNumericLiteral(literal) => {
            Some(oxc_syntax::number::ToJsString::to_js_string(&literal.value))
        }
        PropertyKey::StaticBigIntLiteral(literal) => Some(literal.value.to_string()),
        key => constant_text(key.as_expression()?, ctx),
    }
}

#[test]
fn test() {
    crate::eslint_parity::port_cases::test("reference_tracker");
}
