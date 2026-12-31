use oxc_ast::{
    AstKind,
    ast::{ImportDeclaration, ImportDeclarationSpecifier},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::{Kind, Token};
use oxc_span::Span;

use crate::{
    context::LintContext,
    eslint_parity::utils::import::Original,
    fixer::{RuleFix, RuleFixer},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoEmptyNamedBlocks;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports an import with empty braces.
    ///
    /// ### Why is this bad?
    ///
    /// The braces do nothing. They are most often left over after somebody removed the last name.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// import a, {} from "a";
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// import a from "a";
    /// ```
    NoEmptyNamedBlocks,
    import,
    suspicious,
    tokens,
    fix_suggestion,
    version = "1.100.0",
    short_description = "Disallow empty braces in an import.",
);

impl Rule for NoEmptyNamedBlocks {
    fn run_once(&self, ctx: &LintContext) {
        check(ctx, Original::Import);
    }
}

/// The body of the rule. `rules/import_x/no_empty_named_blocks.rs` runs it too.
pub fn check(ctx: &LintContext, original: Original) {
    let source_code = ctx.source_code();
    for node in ctx.nodes().iter() {
        let AstKind::ImportDeclaration(import) = node.kind() else { continue };
        let has_names =
            import.specifiers.iter().flatten().any(|specifier| {
                matches!(specifier, ImportDeclarationSpecifier::ImportSpecifier(_))
            });
        if has_names {
            continue;
        }
        let end = match original {
            // This one also finds the braces in `with {}`
            Original::Import => import.span.end,
            Original::ImportX => import.source.span.start,
        };
        let tokens = source_code.tokens_in(Span::new(import.span.start, end));
        for open in tokens.iter().filter(|token| token.kind() == Kind::LCurly) {
            let close = source_code.token_after(open.end());
            let Some(close) = close.filter(|token| token.kind() == Kind::RCurly) else { continue };
            // The comma or the word `type` in front of the braces goes with them
            let start = source_code
                .token_before(open.start())
                .filter(|token| matches!(source_code.value(token), "," | "type" | "typeof"))
                .map_or(open.start(), Token::start);
            let block = Span::new(start, close.end());
            let diagnostic =
                OxcDiagnostic::warn("Unexpected empty named import block").with_label(import.span);
            if takes_something(import, tokens, ctx, original) {
                ctx.diagnostic_with_fix(diagnostic, |fixer| fixer.delete_range(block));
            } else {
                let fixer = RuleFixer::new(crate::fixer::FixKind::Suggestion, ctx);
                let without_block = remove_block(start, tokens, ctx, original, fixer);
                ctx.diagnostic_with_suggestions(
                    diagnostic,
                    std::iter::once(
                        fixer.delete_range(import.span).with_message("Remove unused import"),
                    )
                    .chain(without_block),
                );
            }
        }
    }
}

/// Whether the import has a default name or a namespace.
fn takes_something(
    import: &ImportDeclaration,
    tokens: &[Token],
    ctx: &LintContext,
    original: Original,
) -> bool {
    if original == Original::ImportX {
        return import.specifiers.iter().flatten().next().is_some();
    }
    let is_typescript = ctx.source_type().is_typescript();
    tokens.iter().enumerate().any(|(index, token)| {
        let is_key = tokens.get(index + 1).is_some_and(|next| next.kind() == Kind::Colon);
        let is_keyword = if is_key {
            // This one takes the keys in `with { … }` for names. Only espree calls these keywords there
            !is_typescript && matches!(token.kind(), Kind::Let | Kind::Static | Kind::Yield)
        } else {
            matches!(token.kind(), Kind::Import | Kind::With)
        };
        token.kind().is_identifier_name()
            && !is_keyword
            && !matches!(ctx.source_code().value(token), "from" | "type" | "typeof")
    })
}

/// Turns `import {} from "a"` into `import "a"`.
fn remove_block(
    start: u32,
    tokens: &[Token],
    ctx: &LintContext,
    original: Original,
    fixer: RuleFixer<'_, '_>,
) -> Option<RuleFix> {
    let source_code = ctx.source_code();
    // One original looks for these words in the whole file, and so can find those of another import
    let tokens = if original == Original::Import { source_code.tokens() } else { tokens };
    let find = |word: &str| tokens.iter().find(|token| source_code.value(token) == word);
    let from = find("from")?;
    let import = if original == Original::Import { find("import") } else { tokens.first() }?;
    let after_from = source_code.token_after(from.end())?.start();
    let end = from.end() + u32::from(source_code.is_space_between(from.end(), after_from));
    // The order of the two does not matter to the original
    let (left, right) = if import.end() <= after_from {
        (import.end(), after_from)
    } else {
        (source_code.token_after(from.end())?.end(), import.start())
    };
    let mut text =
        if source_code.is_space_between(left, right) { String::new() } else { " ".to_string() };
    let mut removed = Span::new(start, end.max(start));
    if end < start {
        // JavaScript takes such a range, and then repeats the text between the two places
        text.push_str(source_code.text_of(Span::new(end, start)));
        removed = Span::empty(start);
    }
    Some(fixer.replace(removed, text).with_message("Remove empty import block"))
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoEmptyNamedBlocks>();
}
