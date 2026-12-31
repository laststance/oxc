use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{AstKind, ast::*};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        estree_nodes::{self, estree_span},
        typescript::unparenthesized,
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct Typedef(Box<Config>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
#[expect(clippy::struct_excessive_bools, reason = "the options of the original")]
pub struct Config {
    /// Whether to require a type on variables from an array pattern.
    array_destructuring: bool,
    /// Whether to require a type on the parameters of arrow functions.
    arrow_parameter: bool,
    /// Whether to require a type on the properties of classes.
    member_variable_declaration: bool,
    /// Whether to require a type on variables from an object pattern.
    object_destructuring: bool,
    /// Whether to require a type on the parameters of functions and methods.
    parameter: bool,
    /// Whether to require a type on the properties of interfaces and object types.
    property_declaration: bool,
    /// Whether to require a type on variables without a pattern.
    variable_declaration: bool,
    /// Whether variables that hold a function are fine without a type.
    variable_declaration_ignore_function: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires types at the places that the options turn on.
    ///
    /// ### Why is this bad?
    ///
    /// TypeScript infers most types, so this rule is only for a codebase that wants to write them
    /// all down.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule with `{ "parameter": true }`:
    /// ```ts
    /// function double(value) {
    ///   return value * 2;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule with `{ "parameter": true }`:
    /// ```ts
    /// function double(value: number) {
    ///   return value * 2;
    /// }
    /// ```
    Typedef,
    typescript,
    style,
    none,
    config = Config,
    version = "1.100.0",
    short_description = "Require type annotations in certain places.",
);

impl Rule for Typedef {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::error::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let config = &self.0;
        match node.kind() {
            AstKind::ArrayPattern(_) if config.array_destructuring => {
                check_pattern(node, ctx);
            }
            AstKind::ArrayAssignmentTarget(_) if config.array_destructuring => {
                // `[a] = b` is fine, but `[[a]] = b` is not
                let parent = estree_nodes::parent(node.id(), ctx);
                if !matches!(parent.kind(), AstKind::AssignmentExpression(_)) {
                    check_pattern(node, ctx);
                }
            }
            AstKind::ObjectPattern(_) if config.object_destructuring => {
                check_pattern(node, ctx);
            }
            AstKind::ObjectAssignmentTarget(_) if config.object_destructuring => {
                check_pattern(node, ctx);
            }
            AstKind::ArrowFunctionExpression(it) if config.arrow_parameter => {
                check_parameters(None, &it.params, ctx);
            }
            AstKind::Function(it) if config.parameter && it.body.is_some() => {
                check_parameters(it.this_param.as_deref(), &it.params, ctx);
            }
            AstKind::PropertyDefinition(it)
                if config.member_variable_declaration
                    && !it.r#type.is_abstract()
                    && it.type_annotation.is_none()
                    && !self.is_ignored_function(it.value.as_ref()) =>
            {
                report(it.span, key_name(&it.key), ctx);
            }
            AstKind::TSPropertySignature(it)
                if config.property_declaration && it.type_annotation.is_none() =>
            {
                report(it.span, key_name(&it.key), ctx);
            }
            // The parser gives `[key: string];` an empty type in place of the missing one
            AstKind::TSIndexSignature(it)
                if config.property_declaration && it.type_annotation.span.is_empty() =>
            {
                report(it.span, None, ctx);
            }
            AstKind::VariableDeclarator(it) if config.variable_declaration => {
                self.check_variable(node.id(), it, ctx);
            }
            _ => {}
        }
    }
}

impl Typedef {
    fn is_ignored_function(&self, value: Option<&Expression>) -> bool {
        self.0.variable_declaration_ignore_function
            && value.is_some_and(|value| {
                matches!(
                    unparenthesized(value),
                    Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_)
                )
            })
    }

    fn check_variable(&self, node: NodeId, variable: &VariableDeclarator, ctx: &LintContext) {
        let is_off = match &variable.id {
            BindingPattern::ArrayPattern(_) => !self.0.array_destructuring,
            BindingPattern::ObjectPattern(_) => !self.0.object_destructuring,
            _ => false,
        };
        if is_off
            || variable.type_annotation.is_some()
            || self.is_ignored_function(variable.init.as_ref())
        {
            return;
        }
        // The loop gives the variable its type
        let declaration = ctx.nodes().parent_node(node);
        let around = ctx.nodes().parent_kind(declaration.id());
        if matches!(around, AstKind::ForOfStatement(_) | AstKind::ForInStatement(_)) {
            return;
        }
        let name = variable.id.get_identifier_name();
        report(variable.span, name.as_ref().map(oxc_str::Ident::as_str), ctx);
    }
}

fn report(span: Span, name: Option<&str>, ctx: &LintContext) {
    let message = match name {
        Some(name) => format!("Expected {name} to have a type annotation."),
        None => "Expected a type annotation.".to_string(),
    };
    ctx.diagnostic(OxcDiagnostic::warn(message).with_label(span));
}

/// Name of a key that is an identifier, also in `[key]`.
fn key_name<'a>(key: &'a PropertyKey<'a>) -> Option<&'a str> {
    match key {
        PropertyKey::StaticIdentifier(it) => Some(it.name.as_str()),
        key => key.as_expression().and_then(estree_nodes::identifier_name),
    }
}

fn check_parameters(
    this_parameter: Option<&TSThisParameter>,
    parameters: &FormalParameters,
    ctx: &LintContext,
) {
    if let Some(it) = this_parameter
        && it.type_annotation.is_none()
    {
        report(it.span, Some("this"), ctx);
    }
    for parameter in &parameters.items {
        if parameter.type_annotation.is_some() {
            continue;
        }
        let is_property =
            parameter.accessibility.is_some() || parameter.readonly || parameter.r#override;
        // ESTree has the decorators only in a parameter property
        let start = if is_property { parameter.span.start } else { parameter.pattern.span().start };
        let is_plain = !is_property && parameter.initializer.is_none();
        let name = parameter.pattern.get_identifier_name().filter(|_| is_plain);
        let span = Span::new(start, parameter.span.end);
        report(span, name.as_ref().map(oxc_str::Ident::as_str), ctx);
    }
    if let Some(it) = &parameters.rest
        && it.type_annotation.is_none()
    {
        report(it.rest.span, None, ctx);
    }
}

fn check_pattern<'a>(node: &AstNode<'a>, ctx: &LintContext<'a>) {
    if !is_in_for_of(node.id(), ctx) && !has_type_around(node.id(), ctx) {
        report(estree_span(ctx, node), None, ctx);
    }
}

/// Whether a `for…of` loop gives the pattern its type.
fn is_in_for_of(node: NodeId, ctx: &LintContext) -> bool {
    for ancestor in ctx.nodes().ancestor_kinds(node) {
        match ancestor {
            // A default value ends the search
            AstKind::VariableDeclarator(_)
            | AstKind::VariableDeclaration(_)
            | AstKind::ObjectPattern(_)
            | AstKind::ArrayPattern(_)
            | AstKind::BindingProperty(_)
            | AstKind::ObjectAssignmentTarget(_)
            | AstKind::ArrayAssignmentTarget(_)
            | AstKind::AssignmentTargetPropertyProperty(_) => {}
            AstKind::ForOfStatement(_) => return true,
            _ => return false,
        }
    }
    false
}

/// Whether the pattern or one around it has a type.
fn has_type_around(node: NodeId, ctx: &LintContext) -> bool {
    let mut child = node;
    for ancestor in ctx.nodes().ancestors(node) {
        let is_typed = match ancestor.kind() {
            // Only the pattern has the type, not the value that it takes apart
            AstKind::VariableDeclarator(it) => {
                it.type_annotation.is_some() && it.id.node_id() == child
            }
            AstKind::FormalParameter(it) => {
                it.type_annotation.is_some() && it.pattern.node_id() == child
            }
            AstKind::FormalParameterRest(it) => {
                // The type belongs to `...[a]`, and the original only looks at the closest `...`
                it.type_annotation.is_some()
                    && it.rest.argument.node_id() == node
                    && matches!(it.rest.argument, BindingPattern::ArrayPattern(_))
            }
            AstKind::CatchParameter(it) => {
                it.type_annotation.is_some() && it.pattern.node_id() == child
            }
            _ => false,
        };
        if is_typed {
            return true;
        }
        child = ancestor.id();
    }
    false
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<Typedef>();
}
