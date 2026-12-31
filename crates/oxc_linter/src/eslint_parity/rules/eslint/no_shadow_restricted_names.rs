use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        estree_nodes::is_function,
        scope_manager::{Definition, ScopeManager, Variable},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct NoShadowRestrictedNames(Config);

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct Config {
    /// Whether `globalThis` counts as a restricted name.
    report_global_this: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self { report_global_this: true }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows declaring a name that JavaScript already uses for a fixed value, such as
    /// `undefined`, `NaN`, `Infinity`, `arguments`, `eval` or `globalThis`.
    ///
    /// ### Why is this bad?
    ///
    /// Code below the declaration that reads `undefined` or `NaN` gets another value than its
    /// author expects.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// function NaN() {}
    /// const undefined = 5;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// function isNotNumber() {}
    /// let undefined;
    /// ```
    NoShadowRestrictedNames,
    eslint,
    correctness,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow identifiers from shadowing restricted names.",
);

/// Whether `undefined` keeps its value, because the code only declares it.
fn safely_shadows_undefined(variable: &Variable, scopes: &ScopeManager, ctx: &LintContext) -> bool {
    variable.name == "undefined"
        && variable.references.iter().all(|reference| !scopes.references[*reference].is_write)
        && variable.defs.iter().all(|def| {
            matches!(
                ctx.nodes().kind(def.node),
                AstKind::VariableDeclarator(declarator) if declarator.init.is_none()
            )
        })
}

/// Whether one of the nodes that the original visits declares the name.
///
/// Types, enums and namespaces are not among them.
fn is_checked(definition: &Definition, ctx: &LintContext) -> bool {
    match ctx.nodes().kind(definition.node) {
        AstKind::VariableDeclarator(_)
        | AstKind::CatchClause(_)
        | AstKind::Class(_)
        | AstKind::ImportSpecifier(_)
        | AstKind::ImportDefaultSpecifier(_)
        | AstKind::ImportNamespaceSpecifier(_) => true,
        kind => is_function(kind),
    }
}

impl Rule for NoShadowRestrictedNames {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(config.into_inner()))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::BindingIdentifier(id) = node.kind() else { return };
        match id.name.as_str() {
            "undefined" | "NaN" | "Infinity" | "arguments" | "eval" => {}
            "globalThis" if self.0.report_global_this => {}
            _ => return,
        }
        let scopes = ctx.scope_manager();
        let mut scope = Some(scopes.scope_of(node.id(), ctx));
        // A class name is a variable inside of the class and one outside
        while let Some(current) = scope {
            scope = scopes.scopes[current].upper;
            let Some(variable) = scopes.variable_in(current, &id.name) else { continue };
            let variable = &scopes.variables[variable];
            let Some(definition) = variable.defs.iter().find(|def| def.name.start == id.span.start)
            else {
                continue;
            };
            // One checked declaration makes the original report all of the same variable
            if variable.defs.iter().any(|def| is_checked(def, ctx))
                && !safely_shadows_undefined(variable, scopes, ctx)
            {
                ctx.diagnostic(
                    OxcDiagnostic::warn(format!("Shadowing of global property '{}'.", id.name))
                        .with_label(definition.name),
                );
                return;
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoShadowRestrictedNames>();
}
