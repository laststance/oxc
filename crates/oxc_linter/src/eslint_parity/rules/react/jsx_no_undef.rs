use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{JSXElementName, JSXMemberExpression, JSXMemberExpressionObject},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        estree_nodes::is_module,
        scope_manager::{ScopeIndex, ScopeKind, ScopeManager},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct JsxNoUndef(Config);

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
struct Config {
    /// In a module, also accept names that are only globals.
    allow_globals: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows a component that JSX names but nothing declares.
    ///
    /// ### Why is this bad?
    ///
    /// The code throws a `ReferenceError` when it renders.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <Hello />;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// import Hello from "./hello";
    /// <Hello />;
    /// ```
    JsxNoUndef,
    react,
    correctness,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow undeclared variables in JSX.",
);

/// The leftmost name of `a.b.c` and where it is, or `None` for `this.b`.
fn root<'a>(member: &JSXMemberExpression<'a>) -> Option<(&'a str, Span)> {
    match &member.object {
        JSXMemberExpressionObject::IdentifierReference(identifier) => {
            Some((identifier.name.as_str(), identifier.span))
        }
        JSXMemberExpressionObject::MemberExpression(member) => root(member),
        JSXMemberExpressionObject::ThisExpression(_) => None,
    }
}

/// Whether the original finds a variable for a name: in the scopes from the one around the tag up
/// to the module or global scope, and in the first child scope there and its first child.
fn is_declared(scopes: &ScopeManager, scope: ScopeIndex, name: &str, to_module: bool) -> bool {
    let holds = |scope: ScopeIndex| scopes.variable_in(scope, name).is_some();
    let mut current = scope;
    loop {
        if holds(current) {
            return true;
        }
        let kind = scopes.scopes[current].kind;
        if kind == ScopeKind::Global || (to_module && kind == ScopeKind::Module) {
            break;
        }
        let Some(upper) = scopes.scopes[current].upper else { break };
        current = upper;
    }
    let first_child = |scope: ScopeIndex| scopes.scopes[scope].child_scopes.first().copied();
    let child = first_child(current);
    child.is_some_and(holds) || child.and_then(first_child).is_some_and(holds)
}

impl Rule for JsxNoUndef {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXOpeningElement(element) = node.kind() else { return };
        let target = match &element.name {
            // A lowercase name is an HTML element
            JSXElementName::IdentifierReference(identifier) => {
                Some((identifier.name.as_str(), identifier.span))
                    .filter(|(name, _)| !name.starts_with(|char: char| char.is_ascii_lowercase()))
            }
            JSXElementName::Identifier(identifier) => {
                Some((identifier.name.as_str(), identifier.span))
                    .filter(|(name, _)| !name.starts_with(|char: char| char.is_ascii_lowercase()))
            }
            JSXElementName::MemberExpression(member) => root(member),
            JSXElementName::NamespacedName(_) | JSXElementName::ThisExpression(_) => None,
        };
        let Some((name, span)) = target else { return };
        if name == "this" {
            return;
        }
        let scopes = ctx.scope_manager();
        let to_module = !self.0.allow_globals && is_module(ctx);
        if is_declared(scopes, scopes.scope_of(node.id(), ctx), name, to_module) {
            return;
        }
        // The global scope also holds the globals of the config and the environment
        if !to_module && scopes.configured_global(name, ctx).is_some() {
            return;
        }
        ctx.diagnostic(OxcDiagnostic::warn(format!("'{name}' is not defined.")).with_label(span));
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<JsxNoUndef>();
}
