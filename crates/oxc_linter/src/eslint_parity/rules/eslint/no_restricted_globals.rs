use rustc_hash::FxHashMap;
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::Value;

use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::{AstNode, NodeId};
use oxc_span::Span;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        eslint_blocks::{is_heritage_member, member_expression},
        estree_nodes::parent,
        member_name::member_node_name,
        scope_manager::{ReferenceIndex, ScopeManager},
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct Config {
    /// Each restricted name with its own message.
    globals: FxHashMap<String, Option<String>>,
    /// Whether `window.name` and the like count too.
    check_global_object: bool,
    /// The names of the global object, in the order in which the original looks at them.
    global_objects: Vec<String>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum Restriction {
    Name(String),
    WithMessage(WithMessage),
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WithMessage {
    name: String,
    message: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WithOptions {
    globals: Vec<Restriction>,
    #[serde(default)]
    check_global_object: bool,
    #[serde(default)]
    global_objects: Vec<String>,
}

/// The shape of the options for the config schema.
#[derive(JsonSchema)]
#[schemars(rename = "NoRestrictedGlobals", untagged)]
#[expect(dead_code, reason = "only the schema reads it")]
pub enum ConfigSchema {
    Globals(Vec<Restriction>),
    Options(Vec<WithOptions>),
}

#[derive(Debug, Default, Clone)]
pub struct NoRestrictedGlobals(Box<Config>);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows the global variables that the options list.
    ///
    /// ### Why is this bad?
    ///
    /// Some globals, such as `event`, are easy to use by mistake when a local of that name is
    /// missing.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule with `["event"]`:
    /// ```js
    /// function onClick() { console.log(event); }
    /// ```
    ///
    /// Examples of **correct** code for this rule with the same option:
    /// ```js
    /// function onClick(event) { console.log(event); }
    /// ```
    NoRestrictedGlobals,
    eslint,
    restriction,
    config = ConfigSchema,
    version = "1.100.0",
    short_description = "Disallow specified global variables.",
);

fn report(name: &str, message: Option<&str>, span: Span, ctx: &LintContext) {
    let text = match message {
        Some(message) if !message.is_empty() => format!("Unexpected use of '{name}'. {message}"),
        _ => format!("Unexpected use of '{name}'."),
    };
    ctx.diagnostic(OxcDiagnostic::warn(text).with_label(span));
}

/// Whether the name stands for a type, by the list of node types in the original.
fn is_in_type_context(node: NodeId, ctx: &LintContext) -> bool {
    let around = ctx.nodes().parent_node(node);
    match around.kind() {
        AstKind::TSTypeReference(_)
        | AstKind::TSInterfaceHeritage(_)
        | AstKind::TSClassImplements(_)
        | AstKind::TSTypeQuery(_) => true,
        // `implements a.B` is a member expression in ESTree
        AstKind::TSQualifiedName(_) => !is_heritage_member(around, ctx),
        _ => false,
    }
}

/// Whether the node is a member access of the given property, `isSpecificMemberAccess`.
fn is_access_of<'a>(node: &AstNode<'a>, name: &str, ctx: &LintContext<'a>) -> bool {
    let node = match node.kind() {
        AstKind::ChainExpression(chain) => ctx.nodes().get_node(chain.expression.node_id()),
        _ => node,
    };
    member_expression(node, ctx).is_some() && member_node_name(node).as_deref() == Some(name)
}

impl NoRestrictedGlobals {
    fn check_reference(&self, reference: ReferenceIndex, scopes: &ScopeManager, ctx: &LintContext) {
        let identifier = &scopes.references[reference].identifier;
        if let Some(message) = self.0.globals.get(identifier.name)
            && !is_in_type_context(identifier.node, ctx)
        {
            report(identifier.name, message.as_deref(), identifier.span, ctx);
        }
    }

    /// Reports `window.name`, also behind `window.window`.
    fn check_property(&self, reference: ReferenceIndex, object: &str, ctx: &LintContext) {
        let id = ctx.scope_manager().references[reference].identifier.node;
        let mut around = parent(id, ctx);
        while is_access_of(around, object, ctx) {
            around = parent(around.id(), ctx);
        }
        let Some(member) = member_expression(around, ctx) else { return };
        let Some(name) = member_node_name(around) else { return };
        if let Some(message) = self.0.globals.get(name.as_ref()) {
            report(&name, message.as_deref(), member.property, ctx);
        }
    }
}

/// Reads both shapes of the options.
fn config(value: Value) -> Result<Config, serde_json::Error> {
    let Value::Array(items) = value else { return Ok(Config::default()) };
    let is_object = items.first().is_some_and(|first| first.get("globals").is_some());
    let options = if is_object {
        serde_json::from_value::<WithOptions>(items.into_iter().next().unwrap_or_default())?
    } else {
        WithOptions {
            globals: serde_json::from_value(Value::Array(items))?,
            check_global_object: false,
            global_objects: Vec::new(),
        }
    };
    let globals = options
        .globals
        .into_iter()
        .map(|restriction| match restriction {
            Restriction::Name(name) => (name, None),
            Restriction::WithMessage(it) => (it.name, it.message),
        })
        .collect();
    let mut global_objects: Vec<String> =
        ["globalThis", "self", "window"].map(String::from).to_vec();
    for name in options.global_objects {
        if !global_objects.contains(&name) {
            global_objects.push(name);
        }
    }
    Ok(Config { globals, check_global_object: options.check_global_object, global_objects })
}

impl Rule for NoRestrictedGlobals {
    fn from_configuration(value: Value) -> Result<Self, serde_json::Error> {
        config(value).map(|config| Self(Box::new(config)))
    }

    fn run_once(&self, ctx: &LintContext) {
        if self.0.globals.is_empty() {
            return;
        }
        let scopes = ctx.scope_manager();
        let global = scopes.global_scope();
        // Globals that the config declares
        for &variable in &global.variables {
            let variable = &scopes.variables[variable];
            if variable.defs.is_empty() {
                for &reference in &variable.references {
                    self.check_reference(reference, scopes, ctx);
                }
            }
        }
        // Names that nothing declares
        for &reference in &global.through {
            self.check_reference(reference, scopes, ctx);
        }

        if !self.0.check_global_object {
            return;
        }
        for object in &self.0.global_objects {
            let Some(variable) = scopes.variable_in(ScopeManager::GLOBAL, object) else {
                continue;
            };
            for &reference in &scopes.variables[variable].references {
                self.check_property(reference, object, ctx);
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoRestrictedGlobals>();
}
