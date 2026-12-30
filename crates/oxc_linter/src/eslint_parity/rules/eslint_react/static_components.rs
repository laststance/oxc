use rustc_hash::FxHashSet;

use oxc_ast::{
    AstKind,
    ast::{
        Expression, JSXElementName, JSXMemberExpression, JSXMemberExpressionObject,
        ObjectPropertyKind, PropertyKey,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::GetSpan;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        eslint_react::{
            DetectionHint, ancestors, argument_kind, class_components, expression_kind,
            function_components, identifier_name, is_api_call, is_function, is_same_node,
            is_strict_component_name, parent, unwrap,
        },
        eslint_react_values::{find_variable, initializer, return_expressions},
        scope_manager::{DefinitionKind, Variable},
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct StaticComponents;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows elements of a component that the code around them creates during render.
    ///
    /// ### Why is this bad?
    ///
    /// Every render then has a new component. React cannot tell that it is the same as before, so it
    /// throws away the state and the DOM nodes of the old one.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// function List({ items }) {
    ///   const Item = ({ text }) => <li>{text}</li>;
    ///   return <ul>{items.map((text) => <Item key={text} text={text} />)}</ul>;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// const Item = ({ text }) => <li>{text}</li>;
    /// function List({ items }) {
    ///   return <ul>{items.map((text) => <Item key={text} text={text} />)}</ul>;
    /// }
    /// ```
    StaticComponents,
    eslint_react,
    correctness,
    alias = "x-static-components",
    version = "1.100.0",
    short_description = "Disallow components that a render creates.",
);

const HINT: DetectionHint = DetectionHint::DO_NOT_INCLUDE_JSX_WITH_NUMBER_VALUE
    .union(DetectionHint::DO_NOT_INCLUDE_JSX_WITH_BOOLEAN_VALUE)
    .union(DetectionHint::DO_NOT_INCLUDE_JSX_WITH_NULL_VALUE)
    .union(DetectionHint::DO_NOT_INCLUDE_JSX_WITH_STRING_VALUE)
    .union(DetectionHint::REQUIRE_BOTH_SIDES_OF_LOGICAL_EXPRESSION_TO_BE_JSX)
    .union(DetectionHint::REQUIRE_BOTH_BRANCHES_OF_CONDITIONAL_EXPRESSION_TO_BE_JSX)
    .union(DetectionHint::DO_NOT_INCLUDE_FUNCTION_DEFINED_AS_ARRAY_PATTERN_ELEMENT)
    .union(DetectionHint::DO_NOT_INCLUDE_FUNCTION_DEFINED_AS_ARRAY_EXPRESSION_ELEMENT)
    .union(DetectionHint::DO_NOT_INCLUDE_FUNCTION_DEFINED_AS_ARRAY_MAP_CALLBACK);

/// The variable of an element name and the members behind it: `ui` and `["Button"]` in `<ui.Button>`.
fn component_usage<'a>(
    name: &'a JSXElementName<'a>,
) -> Option<(AstKind<'a>, &'a str, Vec<&'a str>)> {
    match name {
        // In ESTree every element name is a `JSXIdentifier`, a lowercase one is a DOM element
        JSXElementName::IdentifierReference(id) if is_strict_component_name(&id.name) => {
            Some((AstKind::IdentifierReference(id), id.name.as_str(), Vec::new()))
        }
        JSXElementName::MemberExpression(member) => {
            let mut path = Vec::new();
            let mut current: &'a JSXMemberExpression<'a> = member;
            loop {
                path.insert(0, current.property.name.as_str());
                match &current.object {
                    JSXMemberExpressionObject::MemberExpression(object) => current = object,
                    JSXMemberExpressionObject::IdentifierReference(id) => {
                        return Some((
                            AstKind::JSXMemberExpression(member),
                            id.name.as_str(),
                            path,
                        ));
                    }
                    JSXMemberExpressionObject::ThisExpression(_) => return None,
                }
            }
        }
        _ => None,
    }
}

/// Follows a component to the code that creates it.
struct Resolver<'c, 'a> {
    ctx: &'c LintContext<'a>,
    /// Function and class components of the file. Code in them runs during render.
    components: FxHashSet<NodeId>,
}

/// Variables that a search went through already, by the address in the scope manager.
type Seen<'a> = Vec<*const Variable<'a>>;

impl<'a> Resolver<'_, 'a> {
    fn is_inside_render(&self, node: AstKind<'a>) -> bool {
        ancestors(node, self.ctx).any(|above| self.components.contains(&above.node_id()))
    }

    /// `getMemoizedValueExpressions`: what `useCallback` and `useMemo` keep between renders.
    fn memoized_values(&self, call: AstKind<'a>) -> Option<Vec<AstKind<'a>>> {
        let AstKind::CallExpression(it) = call else { return None };
        let factory = it.arguments.first().map(argument_kind)?;
        if matches!(factory, AstKind::SpreadElement(_)) {
            return None;
        }
        if is_api_call(call, "useCallback", self.ctx) {
            return Some(vec![factory]);
        }
        if !is_api_call(call, "useMemo", self.ctx) {
            return None;
        }
        let callback = unwrap(factory);
        let is_plain = match callback {
            AstKind::Function(it) => is_function(callback) && !it.r#async && !it.generator,
            AstKind::ArrowFunctionExpression(it) => !it.r#async,
            _ => false,
        };
        is_plain.then(|| return_expressions(callback, self.ctx))
    }

    /// `resolveValueAtPath`: the value of `a.b` if the file shows the object `a`.
    fn value_at_path(
        &self,
        node: AstKind<'a>,
        path: &[&'a str],
        seen: &mut Seen<'a>,
    ) -> Option<AstKind<'a>> {
        let node = unwrap(node);
        let Some((head, rest)) = path.split_first() else { return Some(node) };
        match node {
            AstKind::ObjectExpression(object) => {
                let value = object.properties.iter().find_map(|property| {
                    let (key, value) = match property {
                        ObjectPropertyKind::ObjectProperty(it) => {
                            (&it.key, expression_kind(&it.value))
                        }
                        // `{ Item() {} }` and `{ get Item() {} }`, where the value is the function
                        ObjectPropertyKind::MethodProperty(it) => {
                            (&it.key, AstKind::Function(&it.value))
                        }
                        ObjectPropertyKind::SpreadProperty(_) => return None,
                    };
                    let name = match key {
                        PropertyKey::StaticIdentifier(id) => Some(id.name.as_str()),
                        PropertyKey::StaticStringLiteral(text) => text.value.as_str(),
                        _ => None,
                    };
                    (name == Some(*head)).then_some(value)
                })?;
                self.value_at_path(value, rest, seen)
            }
            AstKind::StaticMemberExpression(member) => {
                let mut path = path.to_vec();
                path.insert(0, member.property.name.as_str());
                self.value_at_path(expression_kind(&member.object), &path, seen)
            }
            _ => {
                let variable = find_variable(identifier_name(node)?, node, self.ctx)?;
                if seen.contains(&std::ptr::from_ref(variable)) {
                    return None;
                }
                seen.push(variable);
                self.inner_initializers(variable)
                    .into_iter()
                    .find_map(|value| self.value_at_path(value, path, seen))
            }
        }
    }

    /// First values of a variable that a component declares.
    fn inner_initializers(&self, variable: &Variable<'a>) -> Vec<AstKind<'a>> {
        let nodes = variable.defs.iter().map(|def| self.ctx.nodes().kind(def.node));
        nodes
            .filter(|node| self.is_inside_render(*node))
            .filter_map(|node| initializer(node).map(expression_kind))
            .collect()
    }

    /// `findDynamicCreationSite`: the expression that makes a new value on every render.
    fn creation_site(&self, node: AstKind<'a>, seen: &mut Seen<'a>) -> Option<AstKind<'a>> {
        let node = unwrap(node);
        if let Some(values) = self.memoized_values(node) {
            return values.into_iter().find_map(|value| self.creation_site(value, seen));
        }
        let mut either = |a: &'a Expression<'a>, b: &'a Expression<'a>| {
            self.creation_site(expression_kind(a), seen)
                .or_else(|| self.creation_site(expression_kind(b), seen))
        };
        match node {
            AstKind::ArrowFunctionExpression(_)
            | AstKind::CallExpression(_)
            | AstKind::Class(_)
            | AstKind::Function(_)
            | AstKind::NewExpression(_) => Some(node),
            AstKind::ConditionalExpression(it) => either(&it.consequent, &it.alternate),
            AstKind::LogicalExpression(it) => either(&it.left, &it.right),
            AstKind::SequenceExpression(it) => {
                self.creation_site(expression_kind(it.expressions.last()?), seen)
            }
            AstKind::StaticMemberExpression(it) => {
                let path = [it.property.name.as_str()];
                let value = self.value_at_path(expression_kind(&it.object), &path, seen)?;
                self.creation_site(value, seen)
            }
            _ => {
                let variable = find_variable(identifier_name(node)?, node, self.ctx)?;
                self.component_origin(variable, &[], seen)
            }
        }
    }

    /// `getReassignmentValues`: what plain assignments put into a variable.
    fn assigned_values(&self, variable: &Variable<'a>) -> Vec<AstKind<'a>> {
        let references = &self.ctx.scope_manager().references;
        let writes = variable.references.iter().map(|index| &references[*index]);
        writes
            .filter(|reference| reference.is_write)
            .filter_map(|reference| {
                let name = self.ctx.nodes().kind(reference.identifier.node);
                match parent(name, self.ctx) {
                    AstKind::AssignmentExpression(it) if it.left.node_id() == name.node_id() => {
                        Some(expression_kind(&it.right))
                    }
                    _ => None,
                }
            })
            .collect()
    }

    /// `resolveDynamicComponentOrigin` and `resolveDynamicMemberOrigin`: where a render creates the
    /// component in a variable, or in a member of it.
    fn component_origin(
        &self,
        variable: &Variable<'a>,
        path: &[&'a str],
        seen: &mut Seen<'a>,
    ) -> Option<AstKind<'a>> {
        if seen.contains(&std::ptr::from_ref(variable)) {
            return None;
        }
        seen.push(variable);
        for definition in &variable.defs {
            let node = self.ctx.nodes().kind(definition.node);
            if !self.is_inside_render(node) {
                continue;
            }
            let is_declaration =
                matches!(definition.kind, DefinitionKind::FunctionName | DefinitionKind::ClassName);
            if is_declaration && path.is_empty() {
                return Some(node);
            }
            if !matches!(node, AstKind::VariableDeclarator(_)) {
                continue;
            }
            let first = initializer(node).map(expression_kind);
            for value in first.into_iter().chain(self.assigned_values(variable)) {
                let site = self
                    .value_at_path(value, path, seen)
                    .and_then(|value| self.creation_site(value, seen));
                if site.is_some() {
                    return site;
                }
            }
        }
        None
    }
}

impl Rule for StaticComponents {
    fn run_once(&self, ctx: &LintContext<'_>) {
        let components: FxHashSet<_> = function_components(HINT, ctx)
            .iter()
            .map(|component| component.node.node_id())
            .chain(class_components(ctx).map(oxc_ast::ast::Class::node_id))
            .collect();
        if components.is_empty() {
            return;
        }
        let resolver = Resolver { ctx, components };
        let mut reported = Vec::new();
        for node in ctx.nodes() {
            let AstKind::JSXOpeningElement(element) = node.kind() else { continue };
            let Some((tag, name, path)) = component_usage(&element.name) else { continue };
            let Some(variable) = find_variable(name, tag, ctx) else { continue };
            let is_inner = variable
                .defs
                .iter()
                .any(|def| resolver.is_inside_render(ctx.nodes().kind(def.node)));
            if !is_inner {
                continue;
            }
            let Some(creation) = resolver.component_origin(variable, &path, &mut Vec::new()) else {
                continue;
            };
            ctx.diagnostic(
                OxcDiagnostic::warn("Cannot create components during render. Components created during render will reset their state each time they are created. Declare components outside of render.")
                    .with_label(tag.span()),
            );
            // Several elements can use one component, but it is created only once
            if !reported.iter().any(|other| is_same_node(*other, creation)) {
                reported.push(creation);
                ctx.diagnostic(
                    OxcDiagnostic::warn("The component is created during render here.")
                        .with_label(creation.span()),
                );
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<StaticComponents>();
}
