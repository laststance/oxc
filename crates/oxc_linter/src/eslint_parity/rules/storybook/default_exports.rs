use oxc_ast::{
    AstKind,
    ast::{ImportDeclarationSpecifier, Statement},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;

use crate::{
    context::LintContext,
    eslint_parity::utils::storybook::{
        factory_meta, first_statement_after_imports, is_identifier_name,
    },
    fixer::RuleFixer,
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct DefaultExports;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires a story file to have a default export.
    ///
    /// ### Why is this bad?
    ///
    /// Storybook reads the meta of a story file from its default export.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// export const Primary = {};
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// export default { component: Button };
    /// export const Primary = {};
    /// ```
    DefaultExports,
    storybook,
    correctness,
    fix_suggestion,
    version = "1.100.0",
    short_description = "Require a default export in story files.",
);

impl Rule for DefaultExports {
    fn run_once<'a>(&self, ctx: &LintContext<'a>) {
        let excused = ctx.nodes().iter().any(|node| match node.kind() {
            AstKind::ExportDefaultDeclaration(_) => true,
            AstKind::ImportSpecifier(specifier) => {
                is_identifier_name(&specifier.imported, "storiesOf")
            }
            // Any `preview.meta()` marks a CSF factory file
            AstKind::CallExpression(call) => factory_meta(call, node.scope_id(), ctx).is_some(),
            _ => false,
        });
        if excused {
            return;
        }
        #[expect(clippy::cast_possible_truncation, reason = "files are under 4 GiB")]
        let length = ctx.source_text().len() as u32;
        let span = first_statement_after_imports(ctx.nodes().program(), length);
        let meta = match component_name(ctx) {
            Some(name) => format!("export default {{ component: {name} }}\n"),
            None => "export default {}\n".to_string(),
        };
        let at = Span::empty(span.start);
        ctx.diagnostics_with_multiple_fixes(
            OxcDiagnostic::warn("The file should have a default export.").with_label(span),
            (FixKind::Fix, |fixer: RuleFixer<'_, 'a>| fixer.replace(at, meta.clone())),
            (FixKind::Suggestion, |fixer: RuleFixer<'_, 'a>| {
                fixer.replace(at, meta.clone()).with_message("Add default export")
            }),
        );
    }
}

/// The name of the file, if the file imports a component of that name from its own folder.
fn component_name<'a>(ctx: &LintContext<'a>) -> Option<&'a str> {
    let file_name = ctx.file_path().file_name()?.to_str()?;
    let name = file_name.split('.').next()?;
    let path = format!("./{name}");
    ctx.nodes().program().body.iter().find_map(|statement| {
        let Statement::ImportDeclaration(import) = statement else { return None };
        if !import.source.value.as_str().is_some_and(|source| source.starts_with(&path)) {
            return None;
        }
        import.specifiers.iter().flatten().find_map(|specifier| {
            let local = match specifier {
                ImportDeclarationSpecifier::ImportSpecifier(specifier) => &specifier.local,
                ImportDeclarationSpecifier::ImportDefaultSpecifier(specifier) => &specifier.local,
                ImportDeclarationSpecifier::ImportNamespaceSpecifier(specifier) => &specifier.local,
            };
            (local.name == name).then(|| local.name.as_str())
        })
    })
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<DefaultExports>();
}
