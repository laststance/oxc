use lazy_regex::{Captures, regex};

use oxc_ast::{
    AstKind,
    ast::{BindingIdentifier, BindingPattern, Declaration, VariableDeclarator},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        scope_manager::ScopeKind,
        storybook::{
            FactoryMeta, NonStoryExports, factory_meta, factory_story_call, is_identifier_name,
            meta_object, unwrap_expression,
        },
        variables::{find_variable, references},
    },
    fixer::{RuleFix, RuleFixer},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct PreferPascalCase;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires story exports to be named in PascalCase.
    ///
    /// ### Why is this bad?
    ///
    /// Storybook's convention is PascalCase, which sets a story apart from other values.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// export const primary_button = {};
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// export const PrimaryButton = {};
    /// ```
    PreferPascalCase,
    storybook,
    style,
    suggestion,
    version = "1.100.0",
    short_description = "Require stories to use PascalCase.",
);

impl Rule for PreferPascalCase {
    fn run_once<'a>(&self, ctx: &LintContext<'a>) {
        let mut has_stories_of = false;
        let mut is_factory = false;
        let mut filters = NonStoryExports::default();
        let mut exports: Vec<(&BindingIdentifier<'a>, &VariableDeclarator<'a>)> = Vec::new();
        for node in ctx.nodes() {
            match node.kind() {
                AstKind::ImportSpecifier(specifier) => {
                    has_stories_of |= is_identifier_name(&specifier.imported, "storiesOf");
                }
                AstKind::ExportDefaultDeclaration(export) => {
                    if let Some(meta) = meta_object(export, ctx) {
                        filters = NonStoryExports::from_meta(meta);
                    }
                }
                AstKind::CallExpression(call) => {
                    if let Some(FactoryMeta::Meta(object)) = factory_meta(call, ctx) {
                        is_factory = true;
                        if let Some(object) = object {
                            filters = NonStoryExports::from_meta(object);
                        }
                    }
                }
                AstKind::ExportDeclaration(export) => {
                    // Only the first declarator counts
                    if let Declaration::VariableDeclaration(declaration) = &export.declaration
                        && let Some(declarator) = declaration.declarations.first()
                        && let BindingPattern::BindingIdentifier(id) = &declarator.id
                    {
                        exports.push((id, declarator));
                    }
                }
                _ => {}
            }
        }
        if has_stories_of {
            return;
        }
        for (id, declarator) in exports {
            // In a CSF factory file only factory stories count
            if is_factory
                && !declarator
                    .init
                    .as_ref()
                    .is_some_and(|init| factory_story_call(unwrap_expression(init)).is_some())
            {
                continue;
            }
            let name = id.name.as_str();
            if !filters.is_story(name)
                || name == "__namedExportsOrder"
                || name.starts_with(|c: char| c == '_' || c.is_ascii_uppercase())
            {
                continue;
            }
            // ESTree puts the type annotation in the range of the identifier
            let end = declarator.type_annotation.as_ref().map_or(id.span.end, |t| t.span.end);
            let id_span = Span::new(id.span.start, end);
            ctx.diagnostic_with_suggestion(
                OxcDiagnostic::warn(format!("The story should use PascalCase notation: {name}"))
                    .with_label(id_span),
                |fixer| rename(&fixer, id_span, name, ctx),
            );
        }
    }
}

/// Renames the export, and every reference that the module scope finds under its name.
fn rename<'a>(
    fixer: &RuleFixer<'_, 'a>,
    id_span: Span,
    name: &str,
    ctx: &LintContext<'a>,
) -> RuleFix {
    let pascal = pascal_case(name);
    // The original cuts the name off by its length, to keep the type annotation
    let mut skipped = 0;
    let suffix: String = ctx
        .source_range(id_span)
        .chars()
        .skip_while(|c| {
            let skip = skipped < name.encode_utf16().count();
            skipped += c.len_utf16();
            skip
        })
        .collect();
    let mut fix = fixer.new_fix_with_capacity(1);
    fix.push(fixer.replace(id_span, format!("{pascal}{suffix}")));
    // The module scope, even for an export in a namespace
    let scopes = ctx.scope_manager();
    let module = scopes.scopes.iter_enumerated().find(|(_, scope)| scope.kind == ScopeKind::Module);
    if let Some((module, _)) = module
        && let Some(variable) = find_variable(name, module, ctx)
    {
        for reference in references(variable, ctx).filter(|reference| !reference.is_init) {
            let span = reference.identifier.span;
            // The original crashes on a type annotation that refers to its own variable
            if span.start >= id_span.end || span.end <= id_span.start {
                fix.push(fixer.replace(span, pascal.clone()));
            }
        }
    }
    fix.with_message("Use pascal case")
}

/// `toPascalCase`: drops what is not a letter, digit or `_`, and capitalizes each word.
fn pascal_case(name: &str) -> String {
    let text = regex!(r"[-_]+").replace_all(name, " ");
    let text = regex!(r"[^0-9A-Za-z_\s]").replace_all(&text, "");
    let text = regex!(r"\s+(.)([0-9A-Za-z_]+)").replace_all(&text, |found: &Captures<'_>| {
        format!("{}{}", found[1].to_ascii_uppercase_text(), found[2].to_ascii_lowercase_text())
    });
    let text = regex!(r"\s").replace_all(&text, "");
    regex!(r"[0-9A-Za-z_]")
        .replace(&text, |found: &Captures<'_>| found[0].to_ascii_uppercase_text())
        .into_owned()
}

/// Case mapping for the ASCII words that `pascal_case` handles.
trait AsciiText {
    fn to_ascii_uppercase_text(&self) -> String;
    fn to_ascii_lowercase_text(&self) -> String;
}

impl AsciiText for str {
    fn to_ascii_uppercase_text(&self) -> String {
        self.chars().map(|c| c.to_ascii_uppercase()).collect()
    }

    fn to_ascii_lowercase_text(&self) -> String {
        self.chars().map(|c| c.to_ascii_lowercase()).collect()
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<PreferPascalCase>();
}
