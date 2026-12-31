use rustc_hash::FxHashSet;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{ImportDeclarationSpecifier, ImportOrExportKind},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        scope_manager::{DefinitionKind, ScopeIndex, ScopeManager, Variable},
        typescript::is_type_import,
        typescript_extends_b::{
            find_outer_variable, is_init_pattern_node, is_on_initializer, is_signature,
            is_value_variable,
        },
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct NoShadow(Box<Config>);

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct Config {
    /// Names that may be declared again.
    allow: FxHashSet<String>,
    /// Whether to report names such as `Object` too.
    builtin_globals: bool,
    /// Which outer names count when their declaration comes later.
    hoist: Hoist,
    /// Whether parameters in a function type may have any name.
    ignore_function_type_parameter_name_value_shadow: bool,
    /// Whether to ignore a callback that gives the outer variable its first value.
    ignore_on_initialization: bool,
    /// Whether a type and a value may have the same name.
    ignore_type_value_shadow: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
enum Hoist {
    All,
    Functions,
    FunctionsAndTypes,
    Never,
    Types,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            allow: FxHashSet::default(),
            builtin_globals: false,
            hoist: Hoist::Functions,
            ignore_function_type_parameter_name_value_shadow: true,
            ignore_on_initialization: false,
            ignore_type_value_shadow: true,
        }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows a variable with the name of a variable from the code around it.
    ///
    /// ### Why is this bad?
    ///
    /// The inner variable hides the outer one. A reader can take one for the other, and the inner
    /// code cannot reach the outer value.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// const count = 3;
    /// function show() {
    ///   const count = 10;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const count = 3;
    /// function show() {
    ///   const limit = 10;
    /// }
    /// ```
    NoShadow,
    eslint,
    suspicious,
    tokens,
    config = Config,
    version = "1.100.0",
    short_description =
        "Disallow variable declarations from shadowing variables declared in the outer scope.",
);

/// Whether the scope lies in `declare global`, which adds to the global scope.
fn is_global_augmentation(scope: ScopeIndex, manager: &ScopeManager, ctx: &LintContext) -> bool {
    std::iter::successors(Some(scope), |scope| manager.scopes[*scope].upper).any(|scope| {
        matches!(ctx.nodes().kind(manager.scopes[scope].block), AstKind::TSGlobalDeclaration(_))
    })
}

/// Whether the variable is the name of the class or enum once more, inside of it.
fn is_own_name(variable: &Variable, manager: &ScopeManager, ctx: &LintContext) -> bool {
    let Some(identifier) = variable.identifiers.first() else { return false };
    match ctx.nodes().kind(manager.scopes[variable.scope].block) {
        AstKind::Class(class) => {
            class.is_declaration()
                && class.id.as_ref().is_some_and(|id| id.node_id.get() == identifier.node)
        }
        AstKind::TSEnumDeclaration(declaration) => declaration.id.node_id.get() == identifier.node,
        _ => false,
    }
}

/// Whether a `.d.ts` file declares the variable with `declare`.
fn is_declared_in_definition_file(variable: &Variable, ctx: &LintContext) -> bool {
    let is_definition_file = ctx.file_path().to_str().is_some_and(|path| {
        [".d.ts", ".d.cts", ".d.mts"].iter().any(|extension| path.ends_with(extension))
    });
    is_definition_file
        && variable.defs.iter().any(|definition| {
            match (definition.kind, ctx.nodes().kind(definition.node)) {
                (DefinitionKind::Variable, _) => matches!(
                    ctx.nodes().parent_kind(definition.node),
                    AstKind::VariableDeclaration(declaration) if declaration.declare
                ),
                (DefinitionKind::ClassName, AstKind::Class(class)) => class.declare,
                (DefinitionKind::TsEnumName, AstKind::TSEnumDeclaration(it)) => it.declare,
                (DefinitionKind::TsModuleName, AstKind::TSNamespaceDeclaration(it)) => it.declare,
                _ => false,
            }
        })
}

/// Whether the variable is a type parameter of a static member. Those of the class do not reach it.
fn is_type_parameter_of_static_member(variable: &Variable, ctx: &LintContext) -> bool {
    let nodes = ctx.nodes();
    let Some(identifier) = variable.identifiers.first() else { return false };
    let mut around = nodes.ancestors(identifier.node).skip(1);
    if !around
        .next()
        .is_some_and(|node| matches!(node.kind(), AstKind::TSTypeParameterDeclaration(_)))
    {
        return false;
    }
    // The function, and then what holds it
    match around.nth(1).map(crate::AstNode::kind) {
        Some(AstKind::MethodDefinition(method)) => method.r#static,
        Some(AstKind::PropertyDefinition(property)) => property.r#static,
        Some(AstKind::AccessorProperty(property)) => property.r#static,
        _ => false,
    }
}

/// Whether the variable adds to a type from the module that the outer variable is imported from.
fn merges_with_import(variable: &Variable, outer: &Variable, ctx: &LintContext) -> bool {
    let nodes = ctx.nodes();
    let Some(definition) = outer.defs.first() else { return false };
    let AstKind::ImportDeclaration(import) = nodes.parent_kind(definition.node) else {
        return false;
    };
    let is_type = import.import_kind == ImportOrExportKind::Type
        || import.specifiers.iter().flatten().any(|specifier| {
            matches!(
                specifier,
                ImportDeclarationSpecifier::ImportSpecifier(it)
                    if it.import_kind == ImportOrExportKind::Type
                        && it.local.name.as_str() == outer.name
            )
        });
    let Some(identifier) = variable.identifiers.first().filter(|_| is_type) else { return false };
    let mut around = nodes.ancestors(identifier.node);
    around
        .find_map(|node| match node.kind() {
            AstKind::TSExternalModuleDeclaration(module) => {
                Some(module.id.value == import.source.value)
            }
            // `namespace a.b` has no single name
            AstKind::TSNamespaceDeclaration(module) => Some(
                import.source.value == module.id.name.as_str()
                    && !matches!(nodes.parent_kind(node.id()), AstKind::TSNamespaceDeclaration(_)),
            ),
            AstKind::TSGlobalDeclaration(_) => Some(import.source.value == "global"),
            _ => None,
        })
        .unwrap_or(false)
}

impl NoShadow {
    /// Whether the outer declaration comes later and does not count yet.
    fn comes_too_late(&self, variable: &Variable, outer: &Variable, ctx: &LintContext) -> bool {
        let (Some(inner), Some(outer)) = (variable.defs.first(), outer.defs.first()) else {
            return false;
        };
        if self.0.hoist == Hoist::All || inner.name.end >= outer.name.start {
            return false;
        }
        let (is_function, is_type) = match ctx.nodes().kind(outer.node) {
            AstKind::Function(function) => (function.is_function_declaration(), false),
            AstKind::TSInterfaceDeclaration(_) | AstKind::TSTypeAliasDeclaration(_) => {
                (false, true)
            }
            _ => (false, false),
        };
        match self.0.hoist {
            Hoist::Functions => !is_function,
            Hoist::Types => !is_type,
            Hoist::FunctionsAndTypes => !is_function && !is_type,
            Hoist::All | Hoist::Never => true,
        }
    }

    fn check(&self, scope: ScopeIndex, variable: &Variable, ctx: &LintContext) {
        let manager = ctx.scope_manager();
        let Some(identifier) = variable.identifiers.first() else { return };
        let name = variable.name;
        if name == "this"
            || self.0.allow.contains(name)
            || is_own_name(variable, manager, ctx)
            || is_declared_in_definition_file(variable, ctx)
        {
            return;
        }
        let Some(upper) = manager.scopes[scope].upper else { return };
        let Some(outer) = find_outer_variable(upper, name, manager, ctx) else { return };
        let outer_variable = outer.variable.map(|variable| &manager.variables[variable]);
        let declared_at = outer_variable.and_then(|outer| outer.identifiers.first());
        if declared_at.is_none() && !(self.0.builtin_globals && outer.is_eslint_global) {
            return;
        }
        if let Some(outer) = outer_variable
            && (is_on_initializer(variable, outer, ctx)
                || (self.0.ignore_on_initialization
                    && is_init_pattern_node(variable, outer, true, manager, ctx))
                || self.comes_too_late(variable, outer, ctx)
                || merges_with_import(variable, outer, ctx))
        {
            return;
        }
        // Only the TypeScript scope manager tells values from types
        if self.0.ignore_type_value_shadow && ctx.source_type().is_typescript() {
            let is_outer_value = outer_variable
                .and_then(|outer| outer.defs.first())
                .is_none_or(|first| !is_type_import(first.node, ctx) && outer.is_value);
            if is_value_variable(variable) != is_outer_value {
                return;
            }
        }
        if (self.0.ignore_function_type_parameter_name_value_shadow
            && variable.defs.iter().any(|definition| is_signature(definition.node, ctx)))
            || is_type_parameter_of_static_member(variable, ctx)
        {
            return;
        }
        let message = match declared_at {
            Some(first) => {
                let source_code = ctx.source_code();
                let line = source_code.line_of(first.span.start) + 1;
                let column = source_code.column_of(first.span.start) + 1;
                format!(
                    "'{name}' is already declared in the upper scope on line {line} column \
                     {column}."
                )
            }
            None => format!("'{name}' is already a global variable."),
        };
        ctx.diagnostic(OxcDiagnostic::warn(message).with_label(identifier.span));
    }
}

impl Rule for NoShadow {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run_once(&self, ctx: &LintContext) {
        let manager = ctx.scope_manager();
        for (index, scope) in manager.scopes.iter_enumerated() {
            // Nothing lies around the global scope
            if scope.variables.is_empty() || index == ScopeManager::GLOBAL {
                continue;
            }
            if ctx.source_type().is_typescript() && is_global_augmentation(index, manager, ctx) {
                continue;
            }
            for variable in &scope.variables {
                self.check(index, &manager.variables[*variable], ctx);
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoShadow>();
}
