use rustc_hash::FxHashMap;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{
        BindingPattern, Class, ClassElement, Expression, FormalParameter, Function,
        MemberExpression, MethodDefinitionKind, PropertyDefinition, PropertyDefinitionType,
        PropertyKey, Statement, TSAccessibility, TSTypeAnnotation,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::estree_nodes::identifier_name,
    rule::{DefaultRuleConfig, Rule},
};

/// The modifiers of a property, as the option writes them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
enum Modifier {
    #[serde(rename = "readonly")]
    Readonly,
    #[serde(rename = "private")]
    Private,
    #[serde(rename = "protected")]
    Protected,
    #[serde(rename = "public")]
    Public,
    #[serde(rename = "private readonly")]
    PrivateReadonly,
    #[serde(rename = "protected readonly")]
    ProtectedReadonly,
    #[serde(rename = "public readonly")]
    PublicReadonly,
}

impl Modifier {
    /// `getModifiers` of the original. It does not look at `static`, `override` and `declare`.
    fn of(accessibility: Option<TSAccessibility>, is_readonly: bool) -> Option<Self> {
        match (accessibility, is_readonly) {
            (None, false) => None,
            (None, true) => Some(Self::Readonly),
            (Some(TSAccessibility::Private), false) => Some(Self::Private),
            (Some(TSAccessibility::Protected), false) => Some(Self::Protected),
            (Some(TSAccessibility::Public), false) => Some(Self::Public),
            (Some(TSAccessibility::Private), true) => Some(Self::PrivateReadonly),
            (Some(TSAccessibility::Protected), true) => Some(Self::ProtectedReadonly),
            (Some(TSAccessibility::Public), true) => Some(Self::PublicReadonly),
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
enum Prefer {
    /// A field in the class.
    #[default]
    ClassProperty,
    /// A parameter of the constructor with a modifier.
    ParameterProperty,
}

#[derive(Debug, Default, Clone)]
pub struct ParameterProperties(Box<ParameterPropertiesConfig>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct ParameterPropertiesConfig {
    /// Properties with these modifiers are not checked.
    allow: Vec<Modifier>,
    /// Where properties have to be.
    prefer: Prefer,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires properties of a class either in the class or in the parameters of its constructor.
    ///
    /// ### Why is this bad?
    ///
    /// `constructor(private name: string)` declares a property and gives it a value at once. Who
    /// does not know that syntax misses the property. Two ways in one project make it hard to find
    /// all properties of a class.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// class User {
    ///   constructor(private name: string) {}
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// class User {
    ///   private name: string;
    ///   constructor(name: string) {
    ///     this.name = name;
    ///   }
    /// }
    /// ```
    ParameterProperties,
    typescript,
    style,
    config = ParameterPropertiesConfig,
    version = "1.100.0",
    short_description = "Require or disallow parameter properties in class constructors.",
);

/// What a class says about one name.
#[derive(Default)]
struct Found<'b, 'a> {
    property: Option<&'b PropertyDefinition<'a>>,
    is_assigned: bool,
    parameter: Option<&'b FormalParameter<'a>>,
}

impl Rule for ParameterProperties {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        let config =
            DefaultRuleConfig::<ParameterPropertiesConfig>::from_value(value)?.into_inner();
        Ok(Self(Box::new(config)))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            AstKind::FormalParameter(parameter) if self.0.prefer == Prefer::ClassProperty => {
                self.check_parameter(parameter, ctx);
            }
            AstKind::Class(class) if self.0.prefer == Prefer::ParameterProperty => {
                self.check_class(class, ctx);
            }
            _ => {}
        }
    }
}

impl ParameterProperties {
    fn is_allowed(&self, modifier: Option<Modifier>) -> bool {
        modifier.is_some_and(|modifier| self.0.allow.contains(&modifier))
    }

    fn check_parameter(&self, parameter: &FormalParameter, ctx: &LintContext) {
        let modifier = Modifier::of(parameter.accessibility, parameter.readonly);
        // TypeScript refuses a modifier before a pattern
        if let BindingPattern::BindingIdentifier(name) = &parameter.pattern
            && parameter.has_modifier()
            && !self.is_allowed(modifier)
        {
            report(parameter.span, &name.name, "class", ctx);
        }
    }

    /// Looks for a property that only holds a parameter of the constructor.
    fn check_class(&self, class: &Class, ctx: &LintContext) {
        let mut names: FxHashMap<&str, Found> = FxHashMap::default();
        for element in &class.body.body {
            match element {
                ClassElement::PropertyDefinition(property)
                    if property.r#type == PropertyDefinitionType::PropertyDefinition
                        && property.value.is_none()
                        && !self.is_allowed(Modifier::of(
                            property.accessibility,
                            property.readonly,
                        )) =>
                {
                    if let Some(name) = key_name(&property.key) {
                        names.entry(name).or_default().property = Some(&**property);
                    }
                }
                ClassElement::MethodDefinition(method)
                    if method.kind == MethodDefinitionKind::Constructor =>
                {
                    for parameter in &method.value.params.items {
                        // `a = 1` and `private a` are other nodes in ESTree
                        if let BindingPattern::BindingIdentifier(name) = &parameter.pattern
                            && parameter.initializer.is_none()
                            && !parameter.has_modifier()
                        {
                            names.entry(name.name.as_str()).or_default().parameter =
                                Some(parameter);
                        }
                    }
                    for name in assigned_names(&method.value) {
                        names.entry(name).or_default().is_assigned = true;
                    }
                }
                _ => {}
            }
        }
        for (name, found) in names {
            if let Found { property: Some(property), is_assigned: true, parameter: Some(parameter) } =
                found
                && type_text(property.type_annotation.as_deref(), ctx)
                    == type_text(parameter.type_annotation.as_deref(), ctx)
            {
                report(property.span, name, "parameter", ctx);
            }
        }
    }
}

fn report(span: Span, name: &str, place: &str, ctx: &LintContext) {
    ctx.diagnostic(
        OxcDiagnostic::warn(format!("Property {name} should be declared as a {place} property."))
            .with_label(span),
    );
}

/// `key.name` of an `Identifier`, which `[a]` has too.
fn key_name<'a>(key: &PropertyKey<'a>) -> Option<&'a str> {
    match key {
        PropertyKey::StaticIdentifier(name) => Some(name.name.as_str()),
        key => key.as_expression().and_then(identifier_name),
    }
}

/// Reads `this.a = b` at the start of a constructor, up to the first other statement.
///
/// @returns The names on the right side. The original does not compare them with the left side.
fn assigned_names<'a>(constructor: &Function<'a>) -> Vec<&'a str> {
    let Some(body) = &constructor.body else { return vec![] };
    // In ESTree, `"use strict"` is a statement too
    if !body.directives.is_empty() {
        return vec![];
    }
    body.statements.iter().map_while(assigned_name).collect()
}

fn assigned_name<'a>(statement: &Statement<'a>) -> Option<&'a str> {
    let Statement::ExpressionStatement(statement) = statement else { return None };
    let Expression::AssignmentExpression(assignment) = statement.expression.without_parentheses()
    else {
        return None;
    };
    let member = assignment.left.as_member_expression()?;
    let is_name = match member {
        MemberExpression::StaticMemberExpression(_) => true,
        MemberExpression::ComputedMemberExpression(it) => identifier_name(&it.expression).is_some(),
        MemberExpression::PrivateFieldExpression(_) => false,
    };
    let is_this = matches!(member.object().without_parentheses(), Expression::ThisExpression(_));
    if is_name && is_this { identifier_name(&assignment.right) } else { None }
}

/// The type with its `:`, as it stands in the code.
fn type_text<'a>(annotation: Option<&TSTypeAnnotation>, ctx: &LintContext<'a>) -> Option<&'a str> {
    annotation.map(|annotation| ctx.source_range(annotation.span))
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<ParameterProperties>();
}
