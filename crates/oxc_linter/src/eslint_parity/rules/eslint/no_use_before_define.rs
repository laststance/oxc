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
        estree_nodes::is_expression,
        scope_manager::{
            Definition, DefinitionKind, Reference, Scope, ScopeKind, ScopeManager, Variable,
        },
        typescript_b::estree_parent,
        typescript_extends_b::is_in_first_value,
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct NoUseBeforeDefine(Config);

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
#[expect(clippy::struct_excessive_bools, reason = "these are the options of the original")]
struct Config {
    /// Whether to leave names in `export { name }` alone.
    allow_named_exports: bool,
    /// Whether to check classes that a function uses early.
    classes: bool,
    /// Whether to check enums.
    enums: bool,
    /// Whether to check functions.
    functions: bool,
    /// Whether to leave names in types alone.
    ignore_type_references: bool,
    /// Whether to check types.
    typedefs: bool,
    /// Whether to check variables that a function uses early.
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

/// The option can be `"nofunc"` alone.
#[expect(dead_code, reason = "only the config schema reads this type")]
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(untagged)]
enum Options {
    NoFunctions(NoFunctions),
    Object(Config),
}

/// Same as `{ "functions": false }`.
#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
enum NoFunctions {
    #[serde(rename = "nofunc")]
    NoFunc,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports a name that the code uses above its declaration.
    ///
    /// ### Why is this bad?
    ///
    /// A `var` is `undefined` there, and a `let`, `const` or class throws a `ReferenceError`. Code
    /// that declares first is easier to follow.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// alert(count);
    /// const count = 10;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const count = 10;
    /// alert(count);
    /// ```
    NoUseBeforeDefine,
    eslint,
    restriction,
    config = Options,
    version = "1.100.0",
    short_description = "Disallow the use of variables before they are defined.",
);

/// Whether the name stands in a type, also as a part of `name.other`.
fn is_type_reference(node: NodeId, ctx: &LintContext) -> bool {
    let mut around = estree_parent(node, ctx);
    loop {
        match around.kind() {
            AstKind::TSTypeReference(_)
            | AstKind::TSTypeQuery(_)
            | AstKind::TSClassImplements(_)
            | AstKind::TSInterfaceHeritage(_) => return true,
            AstKind::TSQualifiedName(_)
            | AstKind::StaticMemberExpression(_)
            | AstKind::ComputedMemberExpression(_)
            | AstKind::PrivateFieldExpression(_) => around = estree_parent(around.id(), ctx),
            _ => return false,
        }
    }
}

/// Whether the code of the scope runs as soon as the code around it gets there.
fn runs_at_once(scope: &Scope, ctx: &LintContext) -> bool {
    match scope.kind {
        ScopeKind::ClassStaticBlock => true,
        ScopeKind::ClassFieldInitializer => std::iter::once(ctx.nodes().kind(scope.block))
            .chain(ctx.nodes().ancestor_kinds(scope.block))
            .find_map(|kind| match kind {
                AstKind::PropertyDefinition(property) => Some(property.r#static),
                AstKind::AccessorProperty(property) => Some(property.r#static),
                _ => None,
            })
            .unwrap_or(false),
        ScopeKind::Function => {
            let is_plain = match ctx.nodes().kind(scope.block) {
                AstKind::Function(function) => !function.r#async && !function.generator,
                AstKind::ArrowFunctionExpression(arrow) => !arrow.r#async,
                _ => false,
            };
            is_plain
                && matches!(
                    estree_parent(scope.block, ctx).kind(),
                    AstKind::CallExpression(call) if is_expression(&call.callee, scope.block)
                )
        }
        _ => false,
    }
}

/// Whether the use sits in a function that can run later than the code around the declaration.
fn runs_separately(
    reference: &Reference,
    variable: &Variable,
    manager: &ScopeManager,
    ctx: &LintContext,
) -> bool {
    let home = manager.scopes[variable.scope].variable_scope;
    let mut scope = manager.scopes[reference.from].variable_scope;
    while scope != home {
        let current = &manager.scopes[scope];
        let Some(upper) = current.upper.filter(|_| runs_at_once(current, ctx)) else {
            return true;
        };
        scope = manager.scopes[upper].variable_scope;
    }
    false
}

/// Whether the use runs while the variable gets its first value, as in `const a = a`.
fn runs_during_initialization(
    reference: &Reference,
    variable: &Variable,
    definition: &Definition,
    manager: &ScopeManager,
    ctx: &LintContext,
) -> bool {
    if runs_separately(reference, variable, manager, ctx) {
        return false;
    }
    let end = reference.identifier.span.end;
    if definition.kind != DefinitionKind::ClassName {
        return is_in_first_value(variable, end, ctx);
    }
    let AstKind::Class(class) = ctx.nodes().kind(definition.node) else { return false };
    let holds = |span: oxc_span::Span| span.start <= end && end <= span.end;
    // Static fields and blocks run when the class has its name already
    holds(class.span)
        && !class.body.body.iter().any(|element| match element {
            oxc_ast::ast::ClassElement::StaticBlock(block) => holds(block.span),
            oxc_ast::ast::ClassElement::PropertyDefinition(property) => {
                property.r#static
                    && property
                        .value
                        .as_ref()
                        .is_some_and(|value| holds(value.without_parentheses().span()))
            }
            _ => false,
        })
}

impl NoUseBeforeDefine {
    /// Whether the options let the rule look at this use.
    fn is_checked(
        &self,
        reference: &Reference,
        variable: &Variable,
        definition: &Definition,
        manager: &ScopeManager,
        ctx: &LintContext,
    ) -> bool {
        let options = &self.0;
        let node = reference.identifier.node;
        if options.allow_named_exports
            && matches!(
                ctx.nodes().parent_kind(node),
                AstKind::ExportSpecifier(specifier)
                    if specifier.local.span() == reference.identifier.span
            )
        {
            return false;
        }
        let is_ignored = match definition.kind {
            DefinitionKind::FunctionName => !options.functions,
            // In the same function, the use really throws
            DefinitionKind::Variable => {
                !options.variables && runs_separately(reference, variable, manager, ctx)
            }
            DefinitionKind::ClassName => {
                !options.classes && runs_separately(reference, variable, manager, ctx)
            }
            DefinitionKind::TsEnumName => !options.enums,
            DefinitionKind::Type => !options.typedefs,
            _ => false,
        };
        if is_ignored || (options.ignore_type_references && is_type_reference(node, ctx)) {
            return false;
        }
        // `import a = b.c`
        if matches!(ctx.nodes().parent_kind(node), AstKind::TSQualifiedName(_)) {
            return true;
        }
        // A decorator runs after its class has a name
        !(definition.kind == DefinitionKind::ClassName
            && matches!(
                ctx.nodes().kind(definition.node),
                AstKind::Class(class) if class.decorators.iter().any(|decorator| {
                    decorator.span.contains_inclusive(reference.identifier.span)
                })
            ))
    }
}

impl Rule for NoUseBeforeDefine {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        if value.get(0).and_then(serde_json::Value::as_str) == Some("nofunc") {
            return Ok(Self(Config { functions: false, ..Config::default() }));
        }
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(config.into_inner()))
    }

    fn run_once(&self, ctx: &LintContext) {
        let manager = ctx.scope_manager();
        for reference in &manager.references {
            let Some(variable) = reference.resolved else { continue };
            let variable = &manager.variables[variable];
            let Some(definition) = variable.defs.first() else { continue };
            if reference.is_init || !self.is_checked(reference, variable, definition, manager, ctx)
            {
                continue;
            }
            let identifier = &reference.identifier;
            if identifier.span.end < definition.name.end
                || (runs_during_initialization(reference, variable, definition, manager, ctx)
                    && !is_type_reference(identifier.node, ctx))
            {
                ctx.diagnostic(
                    OxcDiagnostic::warn(format!(
                        "'{}' was used before it was defined.",
                        identifier.name
                    ))
                    .with_label(identifier.span),
                );
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUseBeforeDefine>();
}
