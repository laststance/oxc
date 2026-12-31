use rustc_hash::{FxHashMap, FxHashSet};

use oxc_ast::{
    AstKind,
    ast::{
        ArrowFunctionBody, BindingPattern, CallExpression, Expression, FunctionBody, FunctionType,
        JSXAttributeItem, JSXAttributeName, JSXAttributeValue, JSXElement, JSXElementName,
        JSXFragment, MemberExpression, ModuleExportName, ObjectExpression, ObjectPropertyKind,
        VariableDeclarator,
    },
};
use oxc_ast_visit::{Visit, walk};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        estree_nodes::identifier_name,
        js_text::js_text_in,
        laststance_react_next::{
            estree_parent, is_imported_from_react, is_pascal_case, is_react_namespace,
            return_arguments, written_key,
        },
        scope_manager::{Definition, Reference, VariableIndex},
        variables::{references, scope_of},
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoPropDrilling;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows a received prop that is passed on through two or more components of the file.
    ///
    /// ### Why is this bad?
    ///
    /// Components in the middle have to carry a value that they do not use.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// const Name = ({ user }) => <b>{user}</b>;
    /// const Header = ({ user }) => <Name user={user} />;
    /// const Card = ({ user }) => <Header user={user} />;
    /// const Page = () => <Card user="Ada" />;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// const Card = ({ children }) => <section>{children}</section>;
    /// const Page = () => <Card><Name /></Card>;
    /// ```
    NoPropDrilling,
    laststance_react_next,
    restriction,
    version = "1.100.0",
    short_description = "Disallow forwarding props through two or more component levels.",
);

/// Stands for all props, as a spread passes them.
const ALL: &str = "*";

/// A component of the file and the variables that hold its props.
#[derive(Default)]
struct Component<'a> {
    props: FxHashMap<VariableIndex, &'a str>,
    /// The first parameter, if it is not destructured.
    props_object: Option<VariableIndex>,
}

/// Where a value is passed on.
#[derive(Clone, Copy)]
struct Site {
    function: Option<NodeId>,
    start: u32,
}

/// A value handed to a prop of another component.
struct Pass<'a, 'b> {
    report: Span,
    from: NodeId,
    target: Option<VariableIndex>,
    prop: &'a str,
    value: &'b Expression<'a>,
    site: Site,
}

impl Rule for NoPropDrilling {
    fn run_once(&self, ctx: &LintContext) {
        let mut graph =
            Graph { ctx, components: FxHashMap::default(), by_definition: FxHashMap::default() };
        let mut passes = Vec::new();
        for node in ctx.nodes() {
            match node.kind() {
                AstKind::Function(_) | AstKind::ArrowFunctionExpression(_) => {
                    graph.enter(node.id());
                }
                AstKind::VariableDeclarator(declarator) => graph.alias(node.id(), declarator),
                AstKind::JSXOpeningElement(element) => {
                    let Some(from) = graph.current_component(node.id()) else { continue };
                    // Oxc keeps every name with a capital letter as a reference
                    let JSXElementName::IdentifierReference(name) = &element.name else { continue };
                    if !is_pascal_case(&name.name) {
                        continue;
                    }
                    let target = graph.resolve(&name.name, node.id());
                    let function = graph.owning_function(node.id());
                    for attribute in &element.attributes {
                        let (report, prop, value) = match attribute {
                            JSXAttributeItem::Attribute(attribute) => {
                                let JSXAttributeName::Identifier(prop) = &attribute.name else {
                                    continue;
                                };
                                let Some(JSXAttributeValue::ExpressionContainer(container)) =
                                    &attribute.value
                                else {
                                    continue;
                                };
                                let Some(value) = container.expression.as_expression() else {
                                    continue;
                                };
                                (attribute.span, prop.name.as_str(), value)
                            }
                            JSXAttributeItem::SpreadAttribute(spread) => {
                                (spread.span, ALL, &spread.argument)
                            }
                        };
                        let site =
                            Site { function, start: value.without_parentheses().span().start };
                        passes.push(Pass { report, from, target, prop, value, site });
                    }
                }
                AstKind::CallExpression(call) => {
                    let Some(from) = graph.current_component(node.id()) else { continue };
                    let [target, props, ..] = call.arguments.as_slice() else { continue };
                    let Some(target) = target.as_expression().and_then(identifier_name) else {
                        continue;
                    };
                    let Some(Expression::ObjectExpression(props)) =
                        props.as_expression().map(Expression::without_parentheses)
                    else {
                        continue;
                    };
                    if !is_pascal_case(target) || !graph.is_react_api(&call.callee, "createElement")
                    {
                        continue;
                    }
                    let target = graph.resolve(target, node.id());
                    let function = graph.owning_function(node.id());
                    for (report, prop, value) in entries_of(props, ctx) {
                        let site =
                            Site { function, start: value.without_parentheses().span().start };
                        passes.push(Pass { report, from, target, prop, value, site });
                    }
                }
                _ => {}
            }
        }
        graph.report(&passes);
    }
}

/// The props of a `createElement` object. A method is a function, which forwards no prop.
fn entries_of<'a, 'b>(
    props: &'b ObjectExpression<'a>,
    ctx: &LintContext<'a>,
) -> Vec<(Span, &'a str, &'b Expression<'a>)> {
    let entry = |property: &'b ObjectPropertyKind<'a>| match property {
        ObjectPropertyKind::SpreadProperty(spread) => Some((spread.span, ALL, &spread.argument)),
        ObjectPropertyKind::ObjectProperty(property) => {
            Some((property.span, written_key(&property.key, ctx)?, &property.value))
        }
        ObjectPropertyKind::MethodProperty(_) => None,
    };
    props.properties.iter().filter_map(entry).collect()
}

/// The `name` in `object.name` or `object["name"]`.
fn member_name<'a>(member: &MemberExpression<'a>, ctx: &LintContext<'a>) -> Option<&'a str> {
    match member {
        MemberExpression::ComputedMemberExpression(member) => {
            match member.expression.without_parentheses() {
                Expression::StringLiteral(property) => Some(js_text_in(property.value, ctx)),
                _ => None,
            }
        }
        MemberExpression::StaticMemberExpression(member) => Some(member.property.name.as_str()),
        MemberExpression::PrivateFieldExpression(_) => None,
    }
}

struct Graph<'a, 'c> {
    ctx: &'c LintContext<'a>,
    components: FxHashMap<NodeId, Component<'a>>,
    /// The declaration that ESLint keeps for a component's name, and the component's function.
    by_definition: FxHashMap<NodeId, NodeId>,
}

impl<'a> Graph<'a, '_> {
    /// `findVariableByName`, from the scope of a node.
    fn resolve(&self, name: &str, node: NodeId) -> Option<VariableIndex> {
        self.ctx.scope_manager().variable_by_name(scope_of(node, self.ctx), name)
    }

    /// What defines a variable. A global has no definition.
    fn definitions(&self, variable: VariableIndex) -> &[Definition] {
        &self.ctx.scope_manager().variables[variable].defs
    }

    fn owning_function(&self, node_id: NodeId) -> Option<NodeId> {
        self.ctx.nodes().ancestors(node_id).find_map(|ancestor| match ancestor.kind() {
            AstKind::ArrowFunctionExpression(_) => Some(ancestor.id()),
            AstKind::Function(function) => matches!(
                function.r#type,
                FunctionType::FunctionDeclaration | FunctionType::FunctionExpression
            )
            .then_some(ancestor.id()),
            _ => None,
        })
    }

    fn current_component(&self, node_id: NodeId) -> Option<NodeId> {
        self.ctx.nodes().ancestor_ids(node_id).find(|id| self.components.contains_key(id))
    }

    /// Whether a callee is the export `api` of React, by what its name is bound to.
    fn is_react_api(&self, callee: &Expression<'a>, api: &str) -> bool {
        match callee.without_parentheses() {
            Expression::Identifier(name) => {
                let Some(variable) = self.resolve(&name.name, name.node_id()) else { return false };
                self.definitions(variable).iter().any(|definition| {
                    matches!(self.ctx.nodes().kind(definition.node), AstKind::ImportSpecifier(specifier)
                        if !matches!(specifier.imported, ModuleExportName::StringLiteral(_))
                            && specifier.imported.name() == api
                            && is_imported_from_react(definition.node, self.ctx))
                })
            }
            callee => callee.as_member_expression().is_some_and(|member| {
                member_name(member, self.ctx) == Some(api)
                    && is_react_namespace(member.object(), false, self.ctx)
            }),
        }
    }

    /// Whether JSX or `createElement` shows up in an expression, outside nested functions.
    fn has_element(&self, expression: &Expression<'a>) -> bool {
        let mut finder = ElementFinder { graph: self, found: false };
        finder.visit_expression(expression);
        finder.found
    }

    fn body_returns_element(&self, body: &FunctionBody<'a>) -> bool {
        return_arguments(body).into_iter().any(|argument| self.has_element(argument))
    }

    /// The name of a component function, and the node that declares that name.
    fn component_definition(&self, node_id: NodeId) -> Option<NodeId> {
        let ctx = self.ctx;
        let own_name = match ctx.nodes().kind(node_id) {
            AstKind::Function(function) => {
                if !matches!(
                    function.r#type,
                    FunctionType::FunctionDeclaration | FunctionType::FunctionExpression
                ) || !function
                    .body
                    .as_deref()
                    .is_some_and(|body| self.body_returns_element(body))
                {
                    return None;
                }
                function.id.as_ref().map(|id| id.name.as_str())
            }
            AstKind::ArrowFunctionExpression(arrow) => {
                let returns = match &arrow.body {
                    ArrowFunctionBody::FunctionBody(body) => self.body_returns_element(body),
                    body => body.as_expression().is_some_and(|body| self.has_element(body)),
                };
                if !returns {
                    return None;
                }
                None
            }
            _ => return None,
        };
        let (parent_id, child) = estree_parent(node_id, ctx);
        // The declarator around the function, also behind `memo(...)`
        let declarator = match ctx.nodes().kind(parent_id) {
            AstKind::VariableDeclarator(declarator) => Some((parent_id, declarator, child)),
            AstKind::CallExpression(call) if self.is_react_api(&call.callee, "memo") => {
                let (grandparent_id, call_span) = estree_parent(parent_id, ctx);
                match ctx.nodes().kind(grandparent_id) {
                    AstKind::VariableDeclarator(declarator) => {
                        let first =
                            call.arguments.first().is_some_and(|first| first.span() == child);
                        Some((
                            grandparent_id,
                            declarator,
                            if first { call_span } else { Span::default() },
                        ))
                    }
                    _ => None,
                }
            }
            _ => None,
        };
        let definition = declarator.map_or(node_id, |(id, _, _)| id);
        if own_name.is_some_and(is_pascal_case) {
            return Some(definition);
        }
        let (_, declarator, value) = declarator?;
        let named = declarator.init.as_ref().is_some_and(|init| init.span() == value)
            && declarator.id.get_binding_identifier().is_some_and(|id| is_pascal_case(&id.name));
        named.then_some(definition)
    }

    /// `enterComponent`: registers a function that is a component, with its props.
    fn enter(&mut self, node_id: NodeId) {
        let Some(definition) = self.component_definition(node_id) else { return };
        let ctx = self.ctx;
        let mut component = Component::default();
        let (params, has_this) = match ctx.nodes().kind(node_id) {
            AstKind::Function(function) => (&function.params, function.this_param.is_some()),
            AstKind::ArrowFunctionExpression(arrow) => (&arrow.params, false),
            _ => return,
        };
        // ESTree counts `this` as the first parameter, and it declares no variable
        if let (false, Some(first)) = (has_this, params.items.first()) {
            let resolve = |name: &str| self.resolve(name, node_id);
            match &first.pattern {
                BindingPattern::BindingIdentifier(identifier) => {
                    component.props_object = resolve(&identifier.name);
                }
                BindingPattern::ObjectPattern(pattern) => {
                    if let Some(rest) = &pattern.rest
                        && let BindingPattern::BindingIdentifier(rest) = &rest.argument
                        && let Some(variable) = resolve(&rest.name)
                    {
                        component.props.insert(variable, ALL);
                    }
                    for property in &pattern.properties {
                        let Some(prop) = written_key(&property.key, ctx) else { continue };
                        if let Some(local) = local_name(&property.value)
                            && let Some(variable) = resolve(local)
                        {
                            component.props.insert(variable, prop);
                        }
                    }
                }
                _ => {}
            }
        }
        self.components.insert(node_id, component);
        self.by_definition.insert(definition, node_id);
    }

    /// `collectPropAlias`: `const alias = props.name` in a component keeps the prop.
    fn alias(&mut self, node_id: NodeId, declarator: &VariableDeclarator<'a>) {
        let Some(owner) = self.current_component(node_id) else { return };
        let Some(init) = &declarator.init else { return };
        if self.owning_function(node_id) != Some(owner) {
            return;
        }
        let site = Site { function: Some(owner), start: init.without_parentheses().span().start };
        let Some(source) = self.source_prop(init, &self.components[&owner], site) else { return };
        let mut aliases = Vec::new();
        let mut add = |local: &str, prop| {
            if let Some(variable) = self.resolve(local, node_id) {
                aliases.push((variable, prop));
            }
        };
        match &declarator.id {
            BindingPattern::BindingIdentifier(identifier) => add(&identifier.name, source),
            BindingPattern::ObjectPattern(pattern) => {
                if let Some(rest) = &pattern.rest
                    && let BindingPattern::BindingIdentifier(rest) = &rest.argument
                {
                    add(&rest.name, source);
                }
                for property in &pattern.properties {
                    // A computed key has no name to hand on
                    if property.key.is_computed() {
                        continue;
                    }
                    let Some(local) = local_name(&property.value) else { continue };
                    let prop = if source == ALL {
                        written_key(&property.key, self.ctx)
                    } else {
                        Some(source)
                    };
                    if let Some(prop) = prop {
                        add(local, prop);
                    }
                }
            }
            _ => {}
        }
        if let Some(component) = self.components.get_mut(&owner) {
            component.props.extend(aliases);
        }
    }

    /// The references to a variable that come before the site, in the same function.
    fn references_before(
        &self,
        variable: Option<VariableIndex>,
        site: Site,
    ) -> Vec<&Reference<'a>> {
        let Some(variable) = variable else { return vec![] };
        references(&self.ctx.scope_manager().variables[variable], self.ctx)
            .filter(|reference| {
                reference.identifier.span.start < site.start
                    && self.owning_function(reference.identifier.node) == site.function
            })
            .collect()
    }

    /// Whether the variable is assigned before the site, in the same function.
    fn written_before(&self, variable: Option<VariableIndex>, site: Site) -> bool {
        self.references_before(variable, site)
            .iter()
            .any(|reference| reference.is_write && !reference.is_init)
    }

    /// Whether `object.prop` is assigned, updated or deleted before the site.
    fn member_written_before(
        &self,
        variable: Option<VariableIndex>,
        prop: &str,
        site: Site,
    ) -> bool {
        self.references_before(variable, site).iter().any(|reference| {
            self.mutated_prop(reference.identifier.node)
                .is_some_and(|mutated| prop == ALL || mutated == ALL || mutated == prop)
        })
    }

    /// The first key after a reference that an assignment, `++` or `delete` changes.
    fn mutated_prop(&self, node_id: NodeId) -> Option<&'a str> {
        let nodes = self.ctx.nodes();
        let (parent_id, child) = estree_parent(node_id, self.ctx);
        let first = nodes.kind(parent_id).as_member_expression_kind()?;
        if first.object().span() != child {
            return None;
        }
        let name = match nodes.kind(parent_id) {
            AstKind::StaticMemberExpression(member) => Some(member.property.name.as_str()),
            AstKind::ComputedMemberExpression(member) => {
                match member.expression.without_parentheses() {
                    Expression::StringLiteral(property) => {
                        Some(js_text_in(property.value, self.ctx))
                    }
                    _ => None,
                }
            }
            _ => None,
        };
        let mut target = parent_id;
        loop {
            let (above, span) = estree_parent(target, self.ctx);
            match nodes.kind(above).as_member_expression_kind() {
                Some(member) if member.object().span() == span => target = above,
                _ => break,
            }
        }
        let (above, span) = estree_parent(target, self.ctx);
        let changes = match nodes.kind(above) {
            AstKind::AssignmentExpression(assignment) => assignment.left.span() == span,
            AstKind::UpdateExpression(_) => true,
            AstKind::UnaryExpression(unary) => unary.operator.is_delete(),
            _ => false,
        };
        changes.then(|| name.unwrap_or(ALL))
    }

    /// `resolveSourcePropName`: which received prop an expression reads.
    ///
    /// The original compares variables with `===`, so two names without a variable are equal. In a
    /// component with a destructured parameter, an undeclared `a` or `f().b` counts as a prop.
    fn source_prop(
        &self,
        expression: &Expression<'a>,
        component: &Component<'a>,
        site: Site,
    ) -> Option<&'a str> {
        let expression = expression.without_parentheses();
        if let Expression::Identifier(identifier) = expression {
            let variable = self.resolve(&identifier.name, identifier.node_id());
            if self.written_before(variable, site) {
                return None;
            }
            if variable == component.props_object {
                return (!self.member_written_before(variable, ALL, site)).then_some(ALL);
            }
            return component.props.get(&variable?).copied();
        }
        let member = expression.as_member_expression()?;
        let variable = match member.object().without_parentheses() {
            Expression::Identifier(object) => self.resolve(&object.name, object.node_id()),
            _ => None,
        };
        let name = member_name(member, self.ctx);
        // `prop.name` where `prop` is a destructured object
        if variable.is_some_and(|variable| component.props.contains_key(&variable))
            && self.member_written_before(variable, name.unwrap_or(ALL), site)
        {
            return None;
        }
        if variable == component.props_object {
            if self.written_before(variable, site) {
                return None;
            }
            let name = name.filter(|name| !name.is_empty())?;
            return (!self.member_written_before(variable, name, site)).then_some(name);
        }
        self.source_prop(member.object(), component, site)
    }

    /// The component that an element name means, by the declarations of its variable.
    fn target_of(&self, variable: Option<VariableIndex>) -> Option<NodeId> {
        // A parameter is defined by its function, so it can resolve to that component
        self.definitions(variable?)
            .iter()
            .find_map(|definition| self.by_definition.get(&definition.node).copied())
    }

    /// Reports each received prop that is passed on by a component which got it from another one.
    ///
    /// The original counts levels until nothing changes. One pass into a component is already the
    /// first level, so what that component passes on is always the second.
    fn report(&self, passes: &[Pass<'a, '_>]) {
        let mut received: FxHashMap<NodeId, FxHashSet<&str>> = FxHashMap::default();
        let mut forwarded = Vec::new();
        for pass in passes {
            let Some(component) = self.components.get(&pass.from) else { continue };
            let Some(target) = self.target_of(pass.target) else { continue };
            let Some(source) = self.source_prop(pass.value, component, pass.site) else { continue };
            received.entry(target).or_default().insert(pass.prop);
            forwarded.push((pass, source));
        }
        for (pass, source) in forwarded {
            let Some(props) = received.get(&pass.from) else { continue };
            if source == ALL || props.contains(ALL) || props.contains(source) {
                let name = if source == ALL { "props" } else { source };
                self.ctx.diagnostic(
                    OxcDiagnostic::warn(format!(
                        "Avoid forwarding the received prop \"{name}\" through two or more component levels. Read the value closer to its owner or use composition or state management."
                    ))
                    .with_label(pass.report),
                );
            }
        }
    }
}

/// The variable that a destructured property binds, `b` in `{ a: b = 1 }`.
fn local_name<'a>(pattern: &BindingPattern<'a>) -> Option<&'a str> {
    match pattern {
        BindingPattern::BindingIdentifier(local) => Some(local.name.as_str()),
        BindingPattern::AssignmentPattern(pattern) => match &pattern.left {
            BindingPattern::BindingIdentifier(local) => Some(local.name.as_str()),
            _ => None,
        },
        _ => None,
    }
}

/// `containsReactElementExpression` as a walk over the expression.
struct ElementFinder<'a, 'c, 'g> {
    graph: &'g Graph<'a, 'c>,
    found: bool,
}

impl<'a> Visit<'a> for ElementFinder<'a, '_, '_> {
    fn visit_jsx_element(&mut self, _: &JSXElement<'a>) {
        self.found = true;
    }

    fn visit_jsx_fragment(&mut self, _: &JSXFragment<'a>) {
        self.found = true;
    }

    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        if self.graph.is_react_api(&call.callee, "createElement") {
            self.found = true;
        } else {
            walk::walk_call_expression(self, call);
        }
    }

    // A nested function has returns of its own
    fn visit_function(&mut self, _: &oxc_ast::ast::Function<'a>, _: oxc_semantic::ScopeFlags) {}

    fn visit_arrow_function_expression(&mut self, _: &oxc_ast::ast::ArrowFunctionExpression<'a>) {}
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoPropDrilling>();
}
