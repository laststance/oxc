use oxc_ast::{
    AstKind,
    ast::{Declaration, Expression, VariableDeclaration, VariableDeclarationKind},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        import::Original, import_module::name_of, import_statements::NamedExport,
        scope_manager::DefinitionKind,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoMutableExports;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports an export of a variable that is declared with `let` or `var`.
    ///
    /// ### Why is this bad?
    ///
    /// The value can change while other files use it, and nothing in those files shows that.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// export let count = 1;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// export const count = 1;
    /// ```
    NoMutableExports,
    import,
    suspicious,
    version = "1.100.0",
    short_description = "Disallow exports of variables that can change.",
);

impl Rule for NoMutableExports {
    fn run_once(&self, ctx: &LintContext) {
        check(ctx, Original::Import);
    }
}

/// The body of the rule. `rules/import_x/no_mutable_exports.rs` runs it too.
pub fn check(ctx: &LintContext, _original: Original) {
    for node in ctx.nodes().iter() {
        if let AstKind::ExportDefaultDeclaration(export) = node.kind() {
            let value = export.declaration.as_expression().map(Expression::without_parentheses);
            if let Some(Expression::Identifier(name)) = value {
                check_name(&name.name, node.id(), ctx);
            }
            continue;
        }
        let Some(export) = NamedExport::new(node.kind()) else { continue };
        if let Some(Declaration::VariableDeclaration(declaration)) = export.declaration {
            check_declaration(declaration, ctx);
        } else if export.source.is_none() {
            for specifier in export.specifiers {
                check_name(&name_of(&specifier.local), node.id(), ctx);
            }
        }
    }
}

/// Checks the declarations of a name in the scope around a node.
fn check_name(name: &str, node: NodeId, ctx: &LintContext) {
    let manager = ctx.scope_manager();
    let Some(variable) = manager.variable_in(manager.scope_of(node, ctx), name) else { return };
    for definition in &manager.variables[variable].defs {
        if definition.kind == DefinitionKind::Variable
            && let AstKind::VariableDeclaration(declaration) =
                ctx.nodes().parent_kind(definition.node)
        {
            check_declaration(declaration, ctx);
        }
    }
}

fn check_declaration(declaration: &VariableDeclaration, ctx: &LintContext) {
    let kind = match declaration.kind {
        VariableDeclarationKind::Var => "var",
        VariableDeclarationKind::Let => "let",
        _ => return,
    };
    ctx.diagnostic(
        OxcDiagnostic::warn(format!("Exporting mutable '{kind}' binding, use 'const' instead."))
            .with_label(declaration.span),
    );
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoMutableExports>();
}
