use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::GetSpan;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        scope_manager::{DefinitionKind, Reference, ScopeKind, ScopeManager, Variable},
        typescript_b::is_in_type_query,
        typescript_extends_b::{binding_span, is_in_initializer},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct NoUseBeforeDefine(Config);

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
#[expect(clippy::struct_excessive_bools, reason = "these are the options of the original")]
struct Config {
    /// Whether `export { a }` may come before `a`.
    allow_named_exports: bool,
    /// Whether to check classes of an outer scope.
    classes: bool,
    /// Whether to check enums of an outer scope.
    enums: bool,
    /// Whether to check functions.
    functions: bool,
    /// Whether uses as a type are allowed.
    ignore_type_references: bool,
    /// Whether to check types and interfaces.
    typedefs: bool,
    /// Whether to check variables of an outer scope.
    variables: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            allow_named_exports: false,
            classes: true,
            enums: true,
            functions: true,
            ignore_type_references: true,
            typedefs: true,
            variables: true,
        }
    }
}

/// The option can be the string `"nofunc"` instead of an object.
#[expect(dead_code, reason = "only the config schema reads this type")]
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(untagged)]
enum Options {
    NoFunctions(NoFunctions),
    Object(Config),
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
enum NoFunctions {
    #[serde(rename = "nofunc")]
    NoFunc,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows using a name above its declaration.
    ///
    /// ### Why is this bad?
    ///
    /// The value may not be there yet, and the reader has to search below for it.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// console.log(a);
    /// const a = 1;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// const a = 1;
    /// console.log(a);
    /// ```
    NoUseBeforeDefine,
    typescript,
    restriction,
    config = Options,
    version = "1.100.0",
    short_description = "Disallow the use of variables before they are defined.",
);

impl Rule for NoUseBeforeDefine {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        if value.get(0).and_then(serde_json::Value::as_str) == Some("nofunc") {
            return Ok(Self(Config { functions: false, ..Config::default() }));
        }
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(config.into_inner()))
    }

    fn run_once(&self, ctx: &LintContext<'_>) {
        let manager = ctx.scope_manager();
        for scope in &manager.scopes {
            for reference in &scope.references {
                self.check(&manager.references[*reference], manager, ctx);
            }
        }
    }
}

impl NoUseBeforeDefine {
    fn check<'a>(
        &self,
        reference: &Reference<'a>,
        manager: &ScopeManager<'a>,
        ctx: &LintContext<'a>,
    ) {
        if reference.is_init {
            return;
        }
        let variable = reference.resolved.map(|variable| &manager.variables[variable]);
        let report = || {
            ctx.diagnostic(
                OxcDiagnostic::warn(format!(
                    "'{}' was used before it was defined.",
                    reference.identifier.name
                ))
                .with_label(reference.identifier.span),
            );
        };
        if !self.0.allow_named_exports && is_named_export(reference.identifier.node, ctx) {
            // A variable that no code declares has no place to compare with
            let is_defined = variable.is_some_and(|variable| {
                variable.identifiers.is_empty() || is_defined_before_use(variable, reference, ctx)
            });
            if !is_defined {
                report();
            }
            return;
        }
        let Some(variable) = variable else { return };
        if variable.identifiers.is_empty()
            || is_defined_before_use(variable, reference, ctx)
            || !self.is_forbidden(variable, reference, manager, ctx)
            || is_in_decorator_of_its_class(variable, reference, ctx)
            || manager.scopes[reference.from].kind == ScopeKind::FunctionType
        {
            return;
        }
        report();
    }

    fn is_forbidden(
        &self,
        variable: &Variable,
        reference: &Reference,
        manager: &ScopeManager,
        ctx: &LintContext,
    ) -> bool {
        if self.0.ignore_type_references
            && ctx.source_type().is_typescript()
            && (reference.is_type_reference() || is_in_type_query(reference.identifier.node, ctx))
        {
            return false;
        }
        let is_outer = manager.scopes[variable.scope].variable_scope
            != manager.scopes[reference.from].variable_scope;
        match variable.defs.first().map(|def| def.kind) {
            Some(DefinitionKind::FunctionName) => self.0.functions,
            Some(DefinitionKind::ClassName) if is_outer => self.0.classes,
            Some(DefinitionKind::Variable) if is_outer => self.0.variables,
            Some(DefinitionKind::TsEnumName) if is_outer => self.0.enums,
            Some(DefinitionKind::Type) => self.0.typedefs,
            _ => true,
        }
    }
}

fn is_defined_before_use(variable: &Variable, reference: &Reference, ctx: &LintContext) -> bool {
    let Some(first) = variable.identifiers.first() else { return false };
    // Only the TypeScript scope manager tells values from types
    let is_value = ctx.source_type().is_typescript() && reference.is_value_reference();
    binding_span(first.node, ctx).end <= reference.identifier.span.end
        && !(is_value && is_in_initializer(variable, reference, ctx))
}

/// Whether the reference is the local name of an export specifier.
fn is_named_export(node: NodeId, ctx: &LintContext) -> bool {
    matches!(ctx.nodes().parent_kind(node), AstKind::ExportSpecifier(specifier)
        if specifier.local.span() == ctx.nodes().get_node(node).span())
}

fn is_in_decorator_of_its_class(
    variable: &Variable,
    reference: &Reference,
    ctx: &LintContext,
) -> bool {
    let Some(def) = variable.defs.first() else { return false };
    def.kind == DefinitionKind::ClassName
        && matches!(ctx.nodes().kind(def.node), AstKind::Class(class)
        if class.decorators.iter().any(|decorator| {
            decorator.span.contains_inclusive(reference.identifier.span)
        }))
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUseBeforeDefine>();
}
