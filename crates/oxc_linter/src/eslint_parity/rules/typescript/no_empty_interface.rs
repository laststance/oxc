use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        scope_manager::{DefinitionKind, ScopeKind},
        typescript_a::is_definition_file,
    },
    fixer::RuleFixer,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct NoEmptyInterface {
    /// Allows an empty interface that extends a single one.
    allow_single_extends: bool,
}

const EMPTY_WITH_SUPER: &str = "An interface declaring no members is equivalent to its supertype.";

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows empty interfaces.
    ///
    /// ### Why is this bad?
    ///
    /// An empty interface allows any value but `null` and `undefined`, or says the same as the
    /// interface that it extends.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// interface Foo {}
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// interface Foo {
    ///   name: string;
    /// }
    /// ```
    NoEmptyInterface,
    typescript,
    style,
    fix_suggestion,
    config = NoEmptyInterface,
    version = "1.100.0",
    short_description = "Disallow the declaration of empty interfaces.",
);

impl Rule for NoEmptyInterface {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::TSInterfaceDeclaration(interface) = node.kind() else { return };
        if !interface.body.body.is_empty() {
            return;
        }
        let id = interface.id.span;
        let [heritage] = interface.extends.as_slice() else {
            if interface.extends.is_empty() {
                ctx.diagnostic(
                    OxcDiagnostic::warn("An empty interface is equivalent to `{}`.").with_label(id),
                );
            }
            return;
        };
        if self.allow_single_extends {
            return;
        }
        let scopes = ctx.scope_manager();
        // The scope of the interface itself if it has type parameters
        let scope = scopes.scope_of(node.id(), ctx);
        let merges_with_class =
            scopes.variable_in(scope, interface.id.name.as_str()).is_some_and(|variable| {
                scopes.variables[variable].defs.iter().any(|def| {
                    def.kind == DefinitionKind::ClassName
                        && matches!(
                            ctx.nodes().kind(def.node),
                            AstKind::Class(class) if class.is_declaration()
                        )
                })
            });
        let is_in_ambient_block = scopes.scopes[scope].kind == ScopeKind::TsModule
            && ctx.nodes().ancestor_kinds(node.id()).find_map(|kind| match kind {
                AstKind::TSNamespaceDeclaration(module) => Some(module.declare),
                AstKind::TSExternalModuleDeclaration(module) => Some(module.declare),
                AstKind::TSGlobalDeclaration(module) => Some(module.declare),
                _ => None,
            }) == Some(true)
            && is_definition_file(ctx);
        let diagnostic = OxcDiagnostic::warn(EMPTY_WITH_SUPER).with_label(id);
        let fix = |fixer: RuleFixer<'_, 'a>| {
            let type_parameters = interface
                .type_parameters
                .as_ref()
                .map_or("", |parameters| ctx.source_range(parameters.span));
            let text = format!(
                "type {}{type_parameters} = {}",
                ctx.source_range(id),
                ctx.source_range(heritage.span)
            );
            fixer.replace(interface.span, text).with_message(EMPTY_WITH_SUPER)
        };
        if merges_with_class {
            ctx.diagnostic(diagnostic);
        } else if is_in_ambient_block {
            ctx.diagnostic_with_suggestion(diagnostic, fix);
        } else {
            ctx.diagnostic_with_fix(diagnostic, fix);
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoEmptyInterface>();
}
