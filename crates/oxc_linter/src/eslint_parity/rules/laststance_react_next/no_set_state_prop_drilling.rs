use rustc_hash::{FxHashMap, FxHashSet};
use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, de::Error};

use oxc_ast::{
    AstKind,
    ast::{
        ArrayPatternElement, ArrowFunctionBody, BindingPattern, Expression, FunctionBody,
        FunctionType,
        JSXAttributeItem, JSXAttributeName, JSXAttributeValue, JSXElementName, ObjectExpression,
        ObjectPropertyKind, PropertyKey, Statement,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};

use crate::{
    context::LintContext,
    eslint_parity::utils::laststance_react_next::{
        callee_name, estree_parent, is_jsx, is_pascal_case,
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct NoSetStatePropDrilling(Config);

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
struct Config {
    /// How many components a setter may be passed down.
    #[serde(deserialize_with = "integer")]
    depth: u64,
}

/// JSON Schema counts `1.0` as an integer, so this does too.
fn integer<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u64, D::Error> {
    let number = f64::deserialize(deserializer)?;
    if number.fract() != 0.0 || number < 0.0 {
        return Err(D::Error::custom("`depth` must be a whole number of 0 or more"));
    }
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    Ok(number as u64)
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows passing the setter of `useState` through props.
    ///
    /// ### Why is this bad?
    ///
    /// The child then depends on how the parent stores its state. A handler named after what
    /// happens does not.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// function Counter() {
    ///   const [count, setCount] = useState(0);
    ///   return <Buttons setCount={setCount} />;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// function Counter() {
    ///   const [count, setCount] = useState(0);
    ///   return <Buttons onIncrement={() => setCount(count + 1)} />;
    /// }
    /// ```
    NoSetStatePropDrilling,
    laststance_react_next,
    restriction,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow passing `useState` setters through props.",
);

/// What one component knows about its setters and props.
#[derive(Default)]
struct Frame<'a> {
    setters: FxHashSet<&'a str>,
    /// Local name of a destructured prop to the prop name.
    props: FxHashMap<&'a str, &'a str>,
    /// Name of the props object, if the first parameter is not destructured.
    props_object: Option<&'a str>,
}

/// Props handed to another element.
struct Pass<'a, 'b> {
    report: Span,
    from: NodeId,
    to: Option<&'a str>,
    intrinsic: bool,
    entries: Vec<(Option<&'a str>, &'b Expression<'a>)>,
}

/// A value that comes from a setter.
struct Origin<'a> {
    depth: u64,
    name: &'a str,
    /// Set for a value passed as it is, not one inside an object.
    propagates: bool,
}

type Depths<'a> = FxHashMap<NodeId, FxHashMap<&'a str, u64>>;

impl Rule for NoSetStatePropDrilling {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(config.into_inner()))
    }

    fn run_once(&self, ctx: &LintContext) {
        let allowed = self.0.depth;
        let mut frames: FxHashMap<NodeId, Frame> = FxHashMap::default();
        // The last component of a name is the one that elements of that name mean
        let mut by_name: FxHashMap<&str, NodeId> = FxHashMap::default();
        let mut passes: Vec<Pass> = Vec::new();
        for node in ctx.nodes() {
            match node.kind() {
                AstKind::Function(_) | AstKind::ArrowFunctionExpression(_) => {
                    let Some(name) = component_name(node.id(), ctx) else { continue };
                    frames.insert(node.id(), frame_of(node.kind()));
                    by_name.insert(name, node.id());
                }
                AstKind::VariableDeclarator(declarator) => {
                    let Some(owner) = current_component(node.id(), &frames, ctx) else { continue };
                    let BindingPattern::ArrayPattern(pattern) = &declarator.id else { continue };
                    let Some(Expression::CallExpression(call)) =
                        declarator.init.as_ref().map(Expression::without_parentheses)
                    else {
                        continue;
                    };
                    if callee_name(&call.callee) != Some("useState") {
                        continue;
                    }
                    if let Some(ArrayPatternElement::BindingIdentifier(setter)) =
                        pattern.elements.get(1)
                        && let Some(frame) = frames.get_mut(&owner)
                    {
                        frame.setters.insert(setter.name.as_str());
                    }
                }
                AstKind::JSXOpeningElement(element) => {
                    // A pass outside every component is never looked at
                    let Some(from) = current_component(node.id(), &frames, ctx) else { continue };
                    let (to, intrinsic) = match &element.name {
                        JSXElementName::Identifier(name) => component_or_intrinsic(&name.name),
                        JSXElementName::IdentifierReference(name) => {
                            component_or_intrinsic(&name.name)
                        }
                        JSXElementName::ThisExpression(_) => (None, true),
                        _ => (None, false),
                    };
                    for attribute in &element.attributes {
                        let JSXAttributeItem::Attribute(attribute) = attribute else { continue };
                        let Some(JSXAttributeValue::ExpressionContainer(container)) =
                            &attribute.value
                        else {
                            continue;
                        };
                        let Some(expression) = container.expression.as_expression() else {
                            continue;
                        };
                        let prop = match &attribute.name {
                            JSXAttributeName::Identifier(name) => Some(name.name.as_str()),
                            JSXAttributeName::NamespacedName(_) => None,
                        };
                        let entries = vec![(prop, expression)];
                        passes.push(Pass { report: attribute.span, from, to, intrinsic, entries });
                    }
                }
                AstKind::CallExpression(call) => {
                    if callee_name(&call.callee) != Some("createElement") || call.arguments.len() < 2
                    {
                        continue;
                    }
                    let Some(from) = current_component(node.id(), &frames, ctx) else { continue };
                    let (to, intrinsic) = match call.arguments[0]
                        .as_expression()
                        .map(Expression::without_parentheses)
                    {
                        Some(Expression::Identifier(target)) => (
                            Some(target.name.as_str()).filter(|name| is_pascal_case(name)),
                            false,
                        ),
                        Some(Expression::StringLiteral(_)) => (None, true),
                        _ => (None, false),
                    };
                    let entries = match call.arguments[1]
                        .as_expression()
                        .map(Expression::without_parentheses)
                    {
                        Some(Expression::ObjectExpression(props)) => entries_of(props),
                        _ => Vec::new(),
                    };
                    passes.push(Pass { report: call.span, from, to, intrinsic, entries });
                }
                _ => {}
            }
        }
        let depths = propagate(allowed, &frames, &by_name, &passes);
        report(allowed, &frames, &depths, &passes, ctx);
    }
}

fn component_or_intrinsic(name: &str) -> (Option<&str>, bool) {
    if is_pascal_case(name) { (Some(name), false) } else { (None, true) }
}

/// The nearest function around a node that is a component.
fn current_component(
    node_id: NodeId,
    frames: &FxHashMap<NodeId, Frame<'_>>,
    ctx: &LintContext<'_>,
) -> Option<NodeId> {
    ctx.nodes().ancestor_ids(node_id).find(|id| frames.contains_key(id))
}

/// `createElement(...)` or `anything.createElement(...)`.
fn is_create_element(expression: &Expression<'_>) -> bool {
    matches!(expression.without_parentheses(), Expression::CallExpression(call)
        if callee_name(&call.callee) == Some("createElement"))
}

fn is_element(expression: &Expression<'_>) -> bool {
    is_jsx(expression) || is_create_element(expression)
}

fn body_returns_element(body: &FunctionBody<'_>) -> bool {
    body.statements.iter().any(|statement| {
        matches!(statement, Statement::ReturnStatement(statement) if statement.argument.as_ref().is_some_and(is_element))
    })
}

/// `resolveComponentName`: the name of a function that returns an element, if it has one.
fn component_name<'a>(node_id: NodeId, ctx: &LintContext<'a>) -> Option<&'a str> {
    let (returns_element, own_name) = match ctx.nodes().kind(node_id) {
        AstKind::Function(function) => {
            if !matches!(
                function.r#type,
                FunctionType::FunctionDeclaration | FunctionType::FunctionExpression
            ) {
                return None;
            }
            (
                function.body.as_deref().is_some_and(body_returns_element),
                function.id.as_ref().map(|id| id.name.as_str()),
            )
        }
        AstKind::ArrowFunctionExpression(arrow) => (
            match &arrow.body {
                ArrowFunctionBody::FunctionBody(body) => body_returns_element(body),
                body => body.as_expression().is_some_and(is_element),
            },
            None,
        ),
        _ => return None,
    };
    if !returns_element {
        return None;
    }
    if let Some(name) = own_name.filter(|name| is_pascal_case(name)) {
        return Some(name);
    }
    let declared = |id: NodeId, child: Span| match ctx.nodes().kind(id) {
        AstKind::VariableDeclarator(declarator)
            if declarator.init.as_ref().is_some_and(|init| init.span() == child) =>
        {
            declarator.id.get_identifier_name().map(|name| name.as_str())
        }
        _ => None,
    };
    let (parent_id, child) = estree_parent(node_id, ctx);
    let name = match ctx.nodes().kind(parent_id) {
        AstKind::CallExpression(call)
            if callee_name(&call.callee) == Some("memo")
                && call.arguments.first().is_some_and(|first| first.span() == child) =>
        {
            let (grandparent, call_span) = estree_parent(parent_id, ctx);
            declared(grandparent, call_span)
        }
        _ => declared(parent_id, child),
    };
    name.filter(|name| is_pascal_case(name))
}

/// `createComponentFrame`: notes the props that the first parameter binds.
fn frame_of<'a>(function: AstKind<'a>) -> Frame<'a> {
    let mut frame = Frame::default();
    let params = match function {
        AstKind::Function(function) => {
            // ESTree counts `this` as the first parameter
            if function.this_param.is_some() {
                frame.props_object = Some("this");
                return frame;
            }
            &function.params
        }
        AstKind::ArrowFunctionExpression(arrow) => &arrow.params,
        _ => return frame,
    };
    let Some(first) = params.items.first() else { return frame };
    match &first.pattern {
        BindingPattern::BindingIdentifier(identifier) => {
            frame.props_object = Some(identifier.name.as_str());
        }
        BindingPattern::ObjectPattern(pattern) => {
            for property in &pattern.properties {
                let Some(prop) = static_name(&property.key) else { continue };
                let local = match &property.value {
                    BindingPattern::BindingIdentifier(local) => local,
                    BindingPattern::AssignmentPattern(pattern) => match &pattern.left {
                        BindingPattern::BindingIdentifier(local) => local,
                        _ => continue,
                    },
                    _ => continue,
                };
                frame.props.insert(local.name.as_str(), prop);
            }
        }
        _ => {}
    }
    frame
}

/// The name of a key that is not computed and not empty, bare or in quotes.
fn static_name<'a>(key: &PropertyKey<'a>) -> Option<&'a str> {
    let name = match key {
        PropertyKey::StaticIdentifier(key) => Some(key.name.as_str()),
        PropertyKey::StaticStringLiteral(key) => key.value.as_str(),
        _ => None,
    };
    name.filter(|name| !name.is_empty())
}

/// The props of a `createElement` object. A method is a function, which is never reported.
fn entries_of<'a, 'b>(
    props: &'b ObjectExpression<'a>,
) -> Vec<(Option<&'a str>, &'b Expression<'a>)> {
    props
        .properties
        .iter()
        .filter_map(|property| {
            let ObjectPropertyKind::ObjectProperty(property) = property else { return None };
            Some((Some(static_name(&property.key)?), &property.value))
        })
        .collect()
}

/// `collectSetterOrigins`: where the value of an expression got its setter from.
fn origins<'a>(
    expression: &Expression<'a>,
    owner: NodeId,
    frame: &Frame<'a>,
    depths: &Depths<'a>,
    found: &mut Vec<Origin<'a>>,
) {
    let depth_of = |prop: &str| depths.get(&owner).and_then(|props| props.get(prop)).copied();
    match expression.without_parentheses() {
        Expression::Identifier(identifier) => {
            let name = identifier.name.as_str();
            let depth = if frame.setters.contains(name) {
                Some(0)
            } else {
                frame.props.get(name).and_then(|prop| depth_of(prop))
            };
            found.extend(depth.map(|depth| Origin { depth, name, propagates: true }));
        }
        Expression::StaticMemberExpression(member) => {
            if let Expression::Identifier(object) = member.object.without_parentheses()
                && frame.props_object == Some(object.name.as_str())
            {
                let name = member.property.name.as_str();
                let origin = depth_of(name).map(|depth| Origin { depth, name, propagates: true });
                found.extend(origin);
            }
        }
        Expression::ObjectExpression(object) => {
            let from = found.len();
            for property in &object.properties {
                if let ObjectPropertyKind::ObjectProperty(property) = property
                    && !property.key.is_computed()
                {
                    origins(&property.value, owner, frame, depths, found);
                }
            }
            for origin in &mut found[from..] {
                origin.propagates = false;
            }
        }
        _ => {}
    }
}

/// Follows setters from component to component, as far as `depth` allows.
fn propagate<'a>(
    allowed: u64,
    frames: &FxHashMap<NodeId, Frame<'a>>,
    by_name: &FxHashMap<&'a str, NodeId>,
    passes: &[Pass<'a, '_>],
) -> Depths<'a> {
    let mut depths = Depths::default();
    if allowed == 0 {
        return depths;
    }
    let mut updated = true;
    let mut found = Vec::new();
    while updated {
        updated = false;
        for pass in passes {
            let Some(&target) = pass.to.filter(|_| !pass.intrinsic).and_then(|to| by_name.get(to))
            else {
                continue;
            };
            let Some(frame) = frames.get(&pass.from) else { continue };
            for (prop, expression) in &pass.entries {
                let Some(prop) = prop else { continue };
                found.clear();
                origins(expression, pass.from, frame, &depths, &mut found);
                for origin in &found {
                    let next = origin.depth.saturating_add(1);
                    if !origin.propagates || next > allowed {
                        continue;
                    }
                    let props = depths.entry(target).or_default();
                    if props.get(prop).is_none_or(|&existing| next < existing) {
                        props.insert(prop, next);
                        updated = true;
                    }
                }
            }
        }
    }
    depths
}

fn report<'a>(
    allowed: u64,
    frames: &FxHashMap<NodeId, Frame<'a>>,
    depths: &Depths<'a>,
    passes: &[Pass<'a, '_>],
    ctx: &LintContext<'a>,
) {
    let mut found = Vec::new();
    for pass in passes {
        let Some(frame) = frames.get(&pass.from) else { continue };
        let mut reported = None;
        for (_, expression) in &pass.entries {
            found.clear();
            origins(expression, pass.from, frame, depths, &mut found);
            let too_deep = found.iter().find(|origin| {
                if pass.intrinsic {
                    origin.depth == 0 || origin.depth > allowed
                } else {
                    origin.depth.saturating_add(1) > allowed
                }
            });
            // The original names the setter of the last prop that has one
            if let Some(origin) = too_deep {
                reported = Some(origin.name);
            }
        }
        if let Some(name) = reported {
            ctx.diagnostic(
                OxcDiagnostic::warn(format!(
                    "Avoid prop-drilling a React.useState updater ({name}). It tightly couples components and can cause unnecessary re-renders due to unstable function identity. Prefer exposing a semantic handler (e.g., onIncrement) or use a state management library (e.g., Zustand, Redux, Jotai)."
                ))
                .with_label(pass.report),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoSetStatePropDrilling>();
}
