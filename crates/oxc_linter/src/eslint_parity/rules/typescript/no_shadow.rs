use rustc_hash::FxHashSet;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{AstKind, ast::ImportOrExportKind};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        scope_manager::{
            DefinitionKind, ScopeIndex, ScopeKind, ScopeManager, Variable, VariableIndex,
        },
        typescript_b::is_definition_file,
        typescript_extends_b::{binding_span, is_init_pattern_node, is_on_initializer},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct NoShadow(Box<Config>);

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
struct Config {
    /// Names that may shadow.
    allow: FxHashSet<String>,
    /// Whether shadowing a built-in global is an error.
    builtin_globals: bool,
    /// Which declarations below count although the inner one comes first.
    hoist: Hoist,
    /// Whether a parameter name in a function type may shadow a value.
    ignore_function_type_parameter_name_value_shadow: bool,
    /// Whether to ignore shadowing inside a call that gives the outer variable its value.
    ignore_on_initialization: bool,
    /// Whether a type and a value of one name are fine.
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
            hoist: Hoist::FunctionsAndTypes,
            ignore_function_type_parameter_name_value_shadow: true,
            ignore_on_initialization: false,
            ignore_type_value_shadow: true,
        }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows a declaration that hides a name of an outer scope.
    ///
    /// ### Why is this bad?
    ///
    /// The reader cannot tell which of the two a use means.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// const a = 1;
    /// function f() {
    ///   const a = 2;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// const a = 1;
    /// function f() {
    ///   const b = 2;
    /// }
    /// ```
    NoShadow,
    typescript,
    suspicious,
    tokens,
    config = Config,
    version = "1.100.0",
    short_description =
        "Disallow variable declarations from shadowing variables declared in the outer scope.",
);

/// What a name means outside of the scope that declares it again.
struct Outer {
    /// `None` for a global that only the config or `lib.d.ts` declares.
    variable: Option<VariableIndex>,
    is_value: bool,
    is_eslint_global: bool,
}

impl Rule for NoShadow {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run_once(&self, ctx: &LintContext<'_>) {
        let manager = ctx.scope_manager();
        let mut scopes = manager.global_scope().child_scopes.clone();
        while let Some(scope) = scopes.pop() {
            // Everything in `declare global` adds to the global scope
            if matches!(
                ctx.nodes().kind(manager.scopes[scope].block),
                AstKind::TSGlobalDeclaration(_)
            ) {
                continue;
            }
            scopes.extend(&manager.scopes[scope].child_scopes);
            for &variable in &manager.scopes[scope].variables {
                self.check(scope, &manager.variables[variable], manager, ctx);
            }
        }
    }
}

impl NoShadow {
    fn check<'a>(
        &self,
        scope: ScopeIndex,
        variable: &Variable<'a>,
        manager: &ScopeManager<'a>,
        ctx: &LintContext<'a>,
    ) {
        let Some(identifier) = variable.identifiers.first() else { return };
        let Some(def) = variable.defs.first() else { return };
        if def.kind == DefinitionKind::Parameter && variable.name == "this" {
            return;
        }
        // The name of a class or an enum is declared once more inside of it
        let is_own_name = match ctx.nodes().kind(manager.scopes[scope].block) {
            AstKind::Class(class) => {
                class.is_declaration()
                    && class.id.as_ref().is_some_and(|id| id.node_id.get() == identifier.node)
            }
            AstKind::TSEnumDeclaration(declaration) => {
                declaration.id.node_id.get() == identifier.node
            }
            _ => false,
        };
        if is_own_name || self.0.allow.contains(variable.name) || is_declared(variable, ctx) {
            return;
        }
        let Some(upper) = manager.scopes[scope].upper else { return };
        let Some(outer) = find_outer(upper, variable.name, manager, ctx) else { return };
        let is_typescript = ctx.source_type().is_typescript();
        let outer_variable = outer.variable.map(|variable| &manager.variables[variable]);
        let is_value = is_value_variable(variable);
        if is_typescript {
            let is_outer_value = match outer_variable.and_then(|outer| outer.defs.first()) {
                Some(first) => !is_type_import(first.node, ctx) && outer.is_value,
                None => true,
            };
            if self.0.ignore_type_value_shadow && is_value != is_outer_value {
                return;
            }
            if self.0.ignore_function_type_parameter_name_value_shadow
                && outer.is_value
                && variable.defs.iter().all(|def| is_signature(def.node, ctx))
            {
                return;
            }
            if let Some(outer) = outer_variable
                && is_generic_of_static_method(variable, ctx)
                && is_generic_of_class(outer, ctx)
            {
                return;
            }
        }
        if let Some(outer) = outer_variable
            && is_merged_with_import(scope, variable, outer, manager, ctx)
        {
            return;
        }
        let identifiers = outer_variable.map_or(&[][..], |variable| &variable.identifiers);
        if identifiers.is_empty() && !(self.0.builtin_globals && outer.is_eslint_global) {
            return;
        }
        if let Some(outer) = outer_variable
            && (is_on_initializer(variable, outer, ctx)
                || (self.0.ignore_on_initialization
                    && is_init_pattern_node(variable, outer, manager, ctx))
                || (self.0.hoist != Hoist::All && self.is_in_tdz(variable, outer, ctx)))
        {
            return;
        }
        report(identifier.node, variable.name, outer_variable, ctx);
    }

    /// Whether the outer declaration comes later, so the inner one does not hide it yet.
    fn is_in_tdz(&self, variable: &Variable, outer: &Variable, ctx: &LintContext) -> bool {
        let (Some(inner), Some(outer)) = (variable.defs.first(), outer.defs.first()) else {
            return false;
        };
        if inner.name.end >= outer.name.start {
            return false;
        }
        let kind = ctx.nodes().kind(outer.node);
        let is_function = matches!(kind, AstKind::Function(function)
            if function.is_declaration() && function.body.is_some());
        let is_type =
            matches!(kind, AstKind::TSInterfaceDeclaration(_) | AstKind::TSTypeAliasDeclaration(_));
        match self.0.hoist {
            Hoist::Functions => !is_function,
            Hoist::Types => !is_type,
            Hoist::FunctionsAndTypes => !is_function && !is_type,
            Hoist::All | Hoist::Never => true,
        }
    }
}

fn report(identifier: NodeId, name: &str, outer: Option<&Variable>, ctx: &LintContext) {
    let span = binding_span(identifier, ctx);
    let message = match outer.and_then(|outer| Some((outer, outer.identifiers.first()?))) {
        Some((outer, first)) => {
            let source_code = ctx.source_code();
            let line = source_code.line_of(first.span.start) + 1;
            let column = source_code.column_of(first.span.start) + 1;
            if outer.defs.iter().any(|def| def.kind == DefinitionKind::TsEnumName) {
                format!(
                    "Enum members are added to the enum scope, so references to '{name}' in enum member initializers resolve to this member instead of the declaration in the upper scope on line {line} column {column}."
                )
            } else {
                format!(
                    "'{name}' is already declared in the upper scope on line {line} column {column}."
                )
            }
        }
        None => format!("'{name}' is already a global variable."),
    };
    ctx.diagnostic(OxcDiagnostic::warn(message).with_label(span));
}

/// `isValueVariable` of the TypeScript scope manager, for a variable from code.
fn is_value_variable(variable: &Variable) -> bool {
    variable.defs.is_empty() || variable.defs.iter().any(|def| def.kind != DefinitionKind::Type)
}

/// `findVariable` from a scope outwards, also for globals that the file never mentions.
fn find_outer<'a>(
    scope: ScopeIndex,
    name: &str,
    manager: &ScopeManager<'a>,
    ctx: &LintContext<'a>,
) -> Option<Outer> {
    let variable = manager.variable_by_name(scope, name);
    let is_global =
        variable.is_none_or(|variable| manager.variables[variable].scope == ScopeManager::GLOBAL);
    let is_typescript = ctx.source_type().is_typescript();
    let lib = (is_global && is_typescript).then(|| ScopeManager::lib_global(name)).flatten();
    let is_configured = is_global && manager.configured_global(name, ctx).is_some();
    if variable.is_none() && lib.is_none() && !is_configured {
        return None;
    }
    // A variable from `lib.d.ts` keeps what that says, whatever the code adds to it
    let is_value = match lib {
        Some((is_value, _)) => is_value,
        None => variable.is_none_or(|variable| is_value_variable(&manager.variables[variable])),
    };
    Some(Outer { variable, is_value, is_eslint_global: lib.is_some() || is_configured })
}

/// Whether a `.d.ts` file only declares that the value exists.
fn is_declared(variable: &Variable, ctx: &LintContext) -> bool {
    if !is_definition_file(ctx) {
        return false;
    }
    variable.defs.iter().any(|def| match ctx.nodes().kind(def.node) {
        AstKind::VariableDeclarator(_) => matches!(
            ctx.nodes().parent_kind(def.node),
            AstKind::VariableDeclaration(declaration) if declaration.declare
        ),
        AstKind::Class(class) => class.declare,
        AstKind::TSEnumDeclaration(declaration) => {
            def.kind == DefinitionKind::TsEnumName && declaration.declare
        }
        AstKind::TSNamespaceDeclaration(declaration) => declaration.declare,
        _ => false,
    })
}

fn is_type_import(definition: NodeId, ctx: &LintContext) -> bool {
    let is_type_declaration = |id| {
        matches!(ctx.nodes().kind(id), AstKind::ImportDeclaration(import)
            if import.import_kind == ImportOrExportKind::Type)
    };
    match ctx.nodes().kind(definition) {
        AstKind::ImportSpecifier(specifier) => {
            specifier.import_kind == ImportOrExportKind::Type
                || is_type_declaration(ctx.nodes().parent_id(definition))
        }
        AstKind::ImportDefaultSpecifier(_) | AstKind::ImportNamespaceSpecifier(_) => {
            is_type_declaration(ctx.nodes().parent_id(definition))
        }
        AstKind::TSImportEqualsDeclaration(import) => {
            import.import_kind == ImportOrExportKind::Type
        }
        _ => false,
    }
}

/// Whether the function of a parameter is only a type.
fn is_signature(function: NodeId, ctx: &LintContext) -> bool {
    match ctx.nodes().kind(function) {
        AstKind::TSCallSignatureDeclaration(_)
        | AstKind::TSFunctionType(_)
        | AstKind::TSMethodSignature(_)
        | AstKind::TSConstructSignatureDeclaration(_)
        | AstKind::TSConstructorType(_) => true,
        AstKind::Function(function) => function.body.is_none(),
        _ => false,
    }
}

/// Node around the list that declares this type parameter.
fn owner_of_type_parameter<'a>(variable: &Variable<'a>, ctx: &LintContext<'a>) -> Option<NodeId> {
    let is_type = variable.defs.is_empty()
        || variable.defs.iter().any(|def| {
            !matches!(
                def.kind,
                DefinitionKind::Variable
                    | DefinitionKind::Parameter
                    | DefinitionKind::CatchClause
                    | DefinitionKind::FunctionName
            )
        });
    let identifier = variable.identifiers.first().filter(|_| is_type)?;
    let parameter = ctx.nodes().parent_id(identifier.node);
    let declaration = ctx.nodes().parent_id(parameter);
    let is_parameter = matches!(ctx.nodes().kind(parameter), AstKind::TSTypeParameter(_))
        && matches!(ctx.nodes().kind(declaration), AstKind::TSTypeParameterDeclaration(_));
    is_parameter.then(|| ctx.nodes().parent_id(declaration))
}

fn is_generic_of_static_method<'a>(variable: &Variable<'a>, ctx: &LintContext<'a>) -> bool {
    owner_of_type_parameter(variable, ctx).is_some_and(|function| {
        matches!(ctx.nodes().kind(function), AstKind::Function(it) if !it.is_declaration())
            && matches!(ctx.nodes().parent_kind(function), AstKind::MethodDefinition(method)
                if method.r#static)
    })
}

fn is_generic_of_class<'a>(variable: &Variable<'a>, ctx: &LintContext<'a>) -> bool {
    owner_of_type_parameter(variable, ctx)
        .is_some_and(|class| matches!(ctx.nodes().kind(class), AstKind::Class(_)))
}

/// Whether a type adds to one that `declare module "x"` shares with a type import from `"x"`.
fn is_merged_with_import(
    scope: ScopeIndex,
    variable: &Variable,
    outer: &Variable,
    manager: &ScopeManager,
    ctx: &LintContext,
) -> bool {
    let (Some(inner), Some(import)) = (variable.defs.first(), outer.defs.first()) else {
        return false;
    };
    if import.kind != DefinitionKind::ImportBinding || !is_type_import(import.node, ctx) {
        return false;
    }
    let block = manager.scopes[scope].block;
    let AstKind::TSExternalModuleDeclaration(module) = ctx.nodes().kind(block) else {
        return false;
    };
    let source = std::iter::once(import.node)
        .chain(ctx.nodes().ancestor_ids(import.node))
        .find_map(|id| match ctx.nodes().kind(id) {
            AstKind::ImportDeclaration(declaration) => Some(&declaration.source.value),
            _ => None,
        });
    source.is_some_and(|source| *source == module.id.value)
        && manager.scopes[scope].kind == ScopeKind::TsModule
        && matches!(
            ctx.nodes().kind(inner.node),
            AstKind::TSInterfaceDeclaration(_) | AstKind::TSTypeAliasDeclaration(_)
        )
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoShadow>();
}
