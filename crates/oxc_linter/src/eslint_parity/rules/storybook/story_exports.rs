use oxc_ast::{
    AstKind,
    ast::{BindingPattern, Declaration, ExportSpecifier, ModuleExportName},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::utils::storybook::{
        FactoryMeta, NonStoryExports, factory_meta, factory_story_call,
        first_statement_after_imports, is_identifier_name, meta_object, unwrap_expression,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct StoryExports;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires a story file to export at least one story.
    ///
    /// ### Why is this bad?
    ///
    /// Storybook shows nothing for a file without stories.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// export default { component: Button };
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// export default { component: Button };
    /// export const Primary = {};
    /// ```
    StoryExports,
    storybook,
    correctness,
    version = "1.100.0",
    short_description = "Require a story file to export at least one story.",
);

/// A named export: its name, and whether it counts in a CSF factory file.
struct Export<'a> {
    name: &'a str,
    of_factory: bool,
}

impl Rule for StoryExports {
    fn run_once<'a>(&self, ctx: &LintContext<'a>) {
        let mut has_stories_of = false;
        let mut meta = None;
        let mut is_factory = false;
        let mut filters = NonStoryExports::default();
        let mut exports: Vec<Export<'a>> = Vec::new();
        for node in ctx.nodes() {
            match node.kind() {
                AstKind::ImportSpecifier(specifier) => {
                    has_stories_of |= is_identifier_name(&specifier.imported, "storiesOf");
                }
                AstKind::ExportDefaultDeclaration(export) => {
                    // A later default export without an object clears the meta
                    meta = meta_object(export, node.scope_id(), ctx);
                    if let Some(meta) = meta {
                        filters = NonStoryExports::from_meta(meta);
                    }
                }
                AstKind::CallExpression(call) => {
                    if let Some(FactoryMeta::Meta(object)) =
                        factory_meta(call, node.scope_id(), ctx)
                    {
                        is_factory = true;
                        if let Some(object) = object {
                            meta = Some(object);
                            filters = NonStoryExports::from_meta(object);
                        }
                    }
                }
                AstKind::ExportDeclaration(export) => match &export.declaration {
                    // Only the first declarator counts
                    Declaration::VariableDeclaration(declaration) => {
                        if let Some(declarator) = declaration.declarations.first()
                            && let BindingPattern::BindingIdentifier(id) = &declarator.id
                        {
                            let of_factory = declarator.init.as_ref().is_some_and(|init| {
                                factory_story_call(unwrap_expression(init)).is_some()
                            });
                            exports.push(Export { name: id.name.as_str(), of_factory });
                        }
                    }
                    Declaration::FunctionDeclaration(function) if function.body.is_some() => {
                        if let Some(id) = &function.id {
                            exports.push(Export { name: id.name.as_str(), of_factory: false });
                        }
                    }
                    _ => {}
                },
                AstKind::ExportNamedDeclaration(export) => {
                    add_specifiers(&export.specifiers, &mut exports);
                }
                AstKind::ExportFromDeclaration(export) => {
                    add_specifiers(&export.specifiers, &mut exports);
                }
                _ => {}
            }
        }
        if has_stories_of || (meta.is_none() && !is_factory) {
            return;
        }
        let has_story = exports.iter().any(|export| {
            filters.is_story(export.name)
                && export.name != "__namedExportsOrder"
                && (!is_factory || export.of_factory)
        });
        if has_story {
            return;
        }
        let message = if filters.has_filter() {
            "The file should have at least one story export. Make sure the includeStories/excludeStories you defined are correct, otherwise Storybook will not use any stories for this file."
        } else {
            "The file should have at least one story export"
        };
        #[expect(clippy::cast_possible_truncation, reason = "files are under 4 GiB")]
        let length = ctx.source_text().len() as u32;
        let span = first_statement_after_imports(ctx.nodes().program(), length);
        ctx.diagnostic(OxcDiagnostic::warn(message).with_label(span));
    }
}

/// Every `export { a as b }` counts, unless its name is quoted.
fn add_specifiers<'a>(specifiers: &[ExportSpecifier<'a>], exports: &mut Vec<Export<'a>>) {
    for specifier in specifiers {
        let name = match &specifier.exported {
            ModuleExportName::IdentifierName(identifier) => identifier.name.as_str(),
            ModuleExportName::IdentifierReference(identifier) => identifier.name.as_str(),
            ModuleExportName::StringLiteral(_) => continue,
        };
        exports.push(Export { name, of_factory: true });
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<StoryExports>();
}
