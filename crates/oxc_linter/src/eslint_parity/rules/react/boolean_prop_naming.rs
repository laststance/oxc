use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use rustc_hash::FxHashMap;
use schemars::JsonSchema;
use serde::Deserialize;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        ecma_regex::EcmaRegex,
        estree_tree::EstreeId,
        react::{END, Kind, Node, React, RuleComponents, Time},
        react_prop_types::is_prop_wrapper_function,
    },
    rule::{DefaultRuleConfig, Rule},
};

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires boolean props to follow a naming pattern, such as `isEnabled` or `hasAccess`.
    ///
    /// The rule only runs if the config gives it options. `rule` is the pattern, with `^(is|has)[A-Z]([A-Za-z0-9]?)+` as its default. `propTypeNames` lists the prop types that count as boolean.
    ///
    /// ### Why is this bad?
    ///
    /// With one pattern, a reader sees from the name alone that a prop is a boolean.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// // options: [{ "rule": "^(is|has)[A-Z]([A-Za-z0-9]?)+" }]
    /// class Hello extends React.Component {
    ///   static propTypes = { enabled: PropTypes.bool };
    ///   render() {
    ///     return <div />;
    ///   }
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// // options: [{ "rule": "^(is|has)[A-Z]([A-Za-z0-9]?)+" }]
    /// class Hello extends React.Component {
    ///   static propTypes = { isEnabled: PropTypes.bool };
    ///   render() {
    ///     return <div />;
    ///   }
    /// }
    /// ```
    BooleanPropNaming,
    react,
    style,
    config = Config,
    version = "1.100.0",
    short_description = "Require boolean props to follow a naming pattern.",
);

#[derive(Debug, Default, Clone)]
pub struct BooleanPropNaming(Option<Box<Config>>);

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Config {
    /// Names of the prop types that count as boolean.
    prop_type_names: Vec<String>,
    /// Regular expression for the names of boolean props.
    rule: String,
    /// Text of the report. It can have `{{ propName }}`, `{{ component }}` and `{{ pattern }}`.
    message: Option<String>,
    /// Whether to look into `PropTypes.shape` too.
    validate_nested: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            prop_type_names: vec!["bool".to_string()],
            rule: "^(is|has)[A-Z]([A-Za-z0-9]?)+".to_string(),
            message: None,
            validate_nested: false,
        }
    }
}

/// Props of one component whose names do not fit.
#[derive(Default)]
struct Found(Vec<EstreeId>);

impl Rule for BooleanPropNaming {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        // Without options, the original has no pattern and does nothing
        let has_options = value.as_array().is_some_and(|options| !options.is_empty());
        if !has_options {
            return Ok(Self(None));
        }
        let config = DefaultRuleConfig::<Config>::from_value(value)?.into_inner();
        EcmaRegex::new(&config.rule, "").map_err(serde::de::Error::custom)?;
        Ok(Self(Some(Box::new(config))))
    }

    fn run_once(&self, ctx: &LintContext) {
        let Some(config) = &self.0 else { return };
        let Ok(pattern) = EcmaRegex::new(&config.rule, "") else { return };
        let react = ctx.react();
        let mut checker = Checker {
            react,
            config,
            pattern,
            components: RuleComponents::new(react),
            types: FxHashMap::default(),
        };
        for node in react.nodes() {
            match node.kind() {
                Kind::PropertyDefinition if node.is_prop_types_declaration() => {
                    checker.visit_field(node);
                }
                Kind::MemberExpression if node.is_prop_types_declaration() => {
                    checker.visit_member(node);
                }
                Kind::ObjectExpression => {
                    for property in node.nodes("properties") {
                        if property.is_prop_types_declaration() {
                            let props = property.get("value");
                            checker.check(node, node.enter(), props, "properties");
                        }
                    }
                }
                Kind::TSTypeAliasDeclaration => {
                    checker.collect_types(node.get("id"), node.get("typeAnnotation"));
                }
                Kind::TSInterfaceDeclaration => {
                    checker.collect_types(node.get("id"), node.get("body"));
                }
                _ => {}
            }
        }
        for component in react.components() {
            let component = react.node(component.node);
            checker.check_type_of(component);
            checker.report(component);
        }
    }
}

struct Checker<'c, 'a, 'o> {
    react: React<'c, 'a>,
    config: &'o Config,
    pattern: EcmaRegex,
    components: RuleComponents<'c, 'a, Found>,
    /// Object types and interfaces by name. A name can have several.
    types: FxHashMap<&'c str, Vec<Node<'c, 'a>>>,
}

impl<'c, 'a> Checker<'c, 'a, '_> {
    fn visit_field(&mut self, node: Node<'c, 'a>) {
        let now = node.enter();
        let value = node.get("value");
        if value.is_some_and(|value| self.is_wrapped(value)) {
            self.check_arguments(node, now, value);
        }
        if value.is_some_and(|value| value.has_list("properties")) {
            self.check(node, now, value, "properties");
        }
        // The original takes TypeScript for Flow here and finds nothing. It still starts a new list
        if node.get("typeAnnotation").is_some() {
            self.check(node, now, None, "properties");
        }
    }

    fn visit_member(&mut self, node: Node<'c, 'a>) {
        let now = node.enter();
        let Some(component) = self.components.add_related(node) else { return };
        let right = node.parent().and_then(|parent| parent.get("right"));
        let Some(right) = right else { return };
        if self.is_wrapped(right) {
            self.check_arguments(component, now, Some(right));
        } else {
            self.check(component, now, Some(right), "properties");
        }
    }

    /// Whether the props are in a call such as `forbidExtraProps({ ... })`.
    fn is_wrapped(&self, value: Node) -> bool {
        value.is(Kind::CallExpression)
            && is_prop_wrapper_function(self.react, value.get("callee").map(Node::text))
    }

    /// `checkPropWrapperArguments`.
    fn check_arguments(&mut self, node: Node, now: Time, call: Option<Node<'c, 'a>>) {
        for object in call.into_iter().flat_map(|call| call.nodes("arguments")) {
            if object.is(Kind::ObjectExpression) {
                self.check(node, now, Some(object), "properties");
            }
        }
    }

    /// `validatePropNaming`: notes the props with a wrong name in the component of a node.
    ///
    /// The list starts anew if the node itself is no component, as in the original.
    fn check(&mut self, node: Node, now: Time, owner: Option<Node<'c, 'a>>, field: &str) {
        let known = self.components.get(node, now).and_then(|it| self.components.data(it));
        let mut found = known.map_or_else(Vec::new, |found| found.0.clone());
        self.collect(owner, field, &mut found);
        if let Some(stored) = self.components.set(node, now) {
            stored.0 = found;
        }
    }

    /// `runCheck`.
    fn collect(&self, owner: Option<Node<'c, 'a>>, field: &str, found: &mut Vec<EstreeId>) {
        for prop in owner.into_iter().flat_map(|owner| owner.nodes(field)) {
            let value = prop.get("value").filter(|_| prop.is(Kind::Property));
            if self.config.validate_nested
                && let Some(call) = value.filter(|value| value.is(Kind::CallExpression))
            {
                self.collect(call.nodes("arguments").next(), "properties", found);
                continue;
            }
            let is_boolean = if prop.is(Kind::TSPropertySignature) {
                prop.get("typeAnnotation")
                    .and_then(|annotation| annotation.get("typeAnnotation"))
                    .is_some_and(|types| types.is(Kind::TSBooleanKeyword))
            } else {
                prop_type_name(prop).is_some_and(|name| {
                    self.config.prop_type_names.iter().any(|boolean| boolean == name)
                })
            };
            if is_boolean && !self.pattern.is_match(name_of(prop)) {
                found.push(prop.id());
            }
        }
    }

    /// `findAllTypeAnnotations`.
    fn collect_types(&mut self, id: Option<Node<'c, 'a>>, types: Option<Node<'c, 'a>>) {
        let (Some(name), Some(types)) = (id.and_then(Node::name), types) else { return };
        match types.kind() {
            Kind::TSTypeLiteral | Kind::TSInterfaceBody => {
                self.types.entry(name).or_default().push(types);
            }
            Kind::TSIntersectionType | Kind::TSUnionType => {
                for part in types.nodes("types") {
                    self.collect_types(id, Some(part));
                }
            }
            _ => {}
        }
    }

    /// Checks the TypeScript type of the props of a component.
    fn check_type_of(&mut self, component: Node<'c, 'a>) {
        let Some(annotation) = props_type(component) else { return };
        let named = |types: Node<'c, 'a>| {
            let name = types.get("typeName").and_then(Node::name);
            name.and_then(|name| self.types.get(name)).cloned().unwrap_or_default()
        };
        let types = match annotation.kind() {
            Kind::TSTypeLiteral => vec![annotation],
            Kind::TSTypeReference => named(annotation),
            Kind::TSIntersectionType => annotation
                .nodes("types")
                .flat_map(
                    |part| {
                        if part.is(Kind::TSTypeReference) { named(part) } else { vec![part] }
                    },
                )
                .collect(),
            _ => return,
        };
        for types in types {
            let field = if types.has_list("members") { "members" } else { "body" };
            self.check(component, END, Some(types), field);
        }
    }

    fn report(&self, component: Node) {
        let Some(found) = self.components.data(component) else { return };
        for prop in &found.0 {
            let prop = self.react.node(*prop);
            let name = name_of(prop);
            let message = self.config.message.as_deref().filter(|message| !message.is_empty());
            let message =
                message.unwrap_or("Prop name `{{propName}}` doesn’t match rule `{{pattern}}`");
            let message = fill_placeholders(message, |placeholder| match placeholder {
                "propName" | "component" => Some(name),
                "pattern" => Some(&self.config.rule),
                _ => None,
            });
            self.react.context().diagnostic(OxcDiagnostic::warn(message).with_label(prop.span()));
        }
    }
}

/// `getPropName`. The original turns a missing name into text.
fn name_of<'c>(prop: Node<'c, '_>) -> &'c str {
    prop.get("key").and_then(Node::name).unwrap_or("undefined")
}

/// `getPropKey`: `bool` in `PropTypes.bool.isRequired`.
fn prop_type_name<'c>(prop: Node<'c, '_>) -> Option<&'c str> {
    let value = prop.get("value")?;
    if value.get("property").is_none() {
        return if value.is(Kind::Identifier) { value.name() } else { None };
    }
    match value.property_name() {
        Some("isRequired") => value.get("object")?.property_name(),
        name => name,
    }
}

/// `getComponentTypeAnnotation`: the type of the props of a function component.
fn props_type<'c, 'a>(component: Node<'c, 'a>) -> Option<Node<'c, 'a>> {
    let is_function =
        matches!(component.kind(), Kind::FunctionDeclaration | Kind::ArrowFunctionExpression);
    let parameter = component.nodes("params").next().filter(|_| is_function);
    if let Some(annotation) = parameter.and_then(|parameter| parameter.get("typeAnnotation")) {
        return annotation.get("typeAnnotation");
    }
    // `const A: FC<Props> = ...`
    let id = component.parent().filter(|parent| parent.is(Kind::VariableDeclarator))?.get("id")?;
    let types = id.get("typeAnnotation").filter(|_| id.is(Kind::Identifier))?;
    let arguments = types.get("typeAnnotation")?.type_arguments()?;
    arguments
        .nodes("params")
        .filter(|_| arguments.is(Kind::TSTypeParameterInstantiation))
        .find(|argument| argument.is(Kind::TSTypeReference))
}

/// Fills `{{ name }}` in a message like ESLint. Unknown names stay as they are.
fn fill_placeholders<'t>(message: &str, value_of: impl Fn(&str) -> Option<&'t str>) -> String {
    let mut filled = String::new();
    let mut rest = message;
    while let Some(start) = rest.find("{{") {
        // A name has no braces, so the last two in front of it open the placeholder
        let braces = rest[start..].chars().take_while(|char| *char == '{').count();
        let name_start = start + braces;
        filled.push_str(&rest[..name_start - 2]);
        let name = &rest[name_start..];
        let length = name.find(['{', '}']).unwrap_or(name.len());
        let value =
            name[length..].starts_with("}}").then(|| value_of(name[..length].trim())).flatten();
        if let Some(value) = value {
            filled.push_str(value);
            rest = &name[length + 2..];
        } else {
            filled.push_str("{{");
            rest = name;
        }
    }
    filled + rest
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<BooleanPropNaming>();
}
