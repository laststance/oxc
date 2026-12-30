use cow_utils::CowUtils;

use oxc_ast::{
    AstKind,
    ast::{ImportDeclaration, ImportDeclarationSpecifier},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::source_code::is_whitespace,
    fixer::{RuleFix, RuleFixer},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct UseStorybookTestingLibrary;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows importing from a `@testing-library` package in a story file.
    ///
    /// ### Why is this bad?
    ///
    /// `storybook/test` wraps the same functions, so that the interactions panel can show them.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// import { within } from '@testing-library/react';
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// import { within } from 'storybook/test';
    /// ```
    UseStorybookTestingLibrary,
    storybook,
    correctness,
    fix_suggestion,
    version = "1.100.0",
    short_description = "Disallow using testing-library directly in stories.",
);

impl Rule for UseStorybookTestingLibrary {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::ImportDeclaration(import) = node.kind() else { return };
        let Some(library) = import.source.value.as_str() else { return };
        if !library.contains("@testing-library") {
            return;
        }
        ctx.diagnostics_with_multiple_fixes(
            OxcDiagnostic::warn(format!(
                "Do not use `{library}` directly in the story. You should import the functions from `storybook/test` instead."
            ))
            .with_label(import.span),
            (FixKind::Fix, |fixer: RuleFixer<'_, 'a>| fix(import, &fixer, ctx)),
            (FixKind::Suggestion, |fixer: RuleFixer<'_, 'a>| {
                fix(import, &fixer, ctx).with_message("Update imports")
            }),
        );
    }
}

/// Points the import at `storybook/test`, and turns a default import into a named one.
fn fix<'a>(
    import: &ImportDeclaration<'a>,
    fixer: &RuleFixer<'_, 'a>,
    ctx: &LintContext<'a>,
) -> RuleFix {
    // Keeps the quotes
    let source = Span::new(import.source.span.start + 1, import.source.span.end - 1);
    let path = fixer.replace(source, "storybook/test");
    let Some((range, names)) = named_specifiers(import, ctx) else { return path };
    let mut fix = fixer.new_fix_with_capacity(2);
    fix.push(path);
    fix.push(fixer.replace(range, names));
    fix.with_message("Import the functions by name")
}

/// The new text of the specifiers, for an import with a default one.
fn named_specifiers(
    import: &ImportDeclaration<'_>,
    ctx: &LintContext<'_>,
) -> Option<(Span, String)> {
    let specifiers = import.specifiers.as_ref()?;
    if !specifiers
        .iter()
        .any(|specifier| matches!(specifier, ImportDeclarationSpecifier::ImportDefaultSpecifier(_)))
    {
        return None;
    }
    let start = specifiers.first()?.span().start;
    let mut end = specifiers.last()?.span().end;
    // Takes the `}` of the named specifiers along
    if let Some(brace) = ctx.source_text()[end as usize - 1..import.span.end as usize].find('}') {
        end += u32::try_from(brace).ok()?;
    }
    // A `}` behind the path would make the two fixes overlap, where the original crashes
    if end > import.source.span.start {
        return None;
    }
    let range = Span::new(start, end);
    let text = ctx.source_range(range);
    let text = text.cow_replacen('{', "", 1);
    let text = text.cow_replacen('}', "", 1);
    Some((range, format!("{{ {} }}", collapse_spaces(&text).trim_matches(is_whitespace))))
}

/// `text.replace(/\s\s+/g, " ")`.
fn collapse_spaces(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(char) = chars.next() {
        if is_whitespace(char) && chars.next_if(|next| is_whitespace(*next)).is_some() {
            while chars.next_if(|next| is_whitespace(*next)).is_some() {}
            result.push(' ');
        } else {
            result.push(char);
        }
    }
    result
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<UseStorybookTestingLibrary>();
}
