use oxc_ast::{
    AstKind,
    ast::{BindingPattern, Declaration, FunctionType},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::nextjs::{after_pages, parse_path},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoTypos;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Finds misspelled data fetching functions in the `pages` folder.
    ///
    /// ### Why is this bad?
    ///
    /// Next.js never calls a function with a misspelled name.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule, in `pages/index.js`:
    /// ```js
    /// export async function getStaticProp() {}
    /// ```
    ///
    /// Examples of **correct** code for this rule, in `pages/index.js`:
    /// ```js
    /// export async function getStaticProps() {}
    /// ```
    NoTypos,
    nextjs,
    correctness,
    version = "1.100.0",
    short_description = "Disallow typos in data fetching functions.",
);

const FUNCTIONS: [&str; 3] = ["getStaticProps", "getStaticPaths", "getServerSideProps"];

impl Rule for NoTypos {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::ExportDeclaration(export) = node.kind() else { return };
        let filename = ctx.file_path().to_string_lossy();
        // API routes have no data fetching functions
        if after_pages(&filename).is_none_or(|page| parse_path(page).0.starts_with("/api")) {
            return;
        }
        match &export.declaration {
            Declaration::FunctionDeclaration(function)
                if function.r#type == FunctionType::FunctionDeclaration =>
            {
                if let Some(id) = &function.id {
                    check(&id.name, export.span, ctx);
                }
            }
            Declaration::VariableDeclaration(declaration) => {
                for declarator in &declaration.declarations {
                    if let BindingPattern::BindingIdentifier(id) = &declarator.id {
                        check(&id.name, export.span, ctx);
                    }
                }
            }
            _ => {}
        }
    }
}

/// Reports `name` if one change turns one of the three names into it. With the same distance for
/// all of them, the first one is the suggestion.
fn check(name: &str, span: Span, ctx: &LintContext<'_>) {
    if FUNCTIONS.contains(&name) {
        return;
    }
    if let Some(function) = FUNCTIONS.iter().find(|function| is_one_edit(function, name)) {
        ctx.diagnostic(
            OxcDiagnostic::warn(format!("{name} may be a typo. Did you mean {function}?"))
                .with_label(span),
        );
    }
}

/// Whether the Levenshtein distance of two different texts is 1, counted in UTF-16 units.
fn is_one_edit(a: &str, b: &str) -> bool {
    let a: Vec<u16> = a.encode_utf16().collect();
    let b: Vec<u16> = b.encode_utf16().collect();
    let prefix = a.iter().zip(&b).take_while(|(a, b)| a == b).count();
    let (a, b) = (&a[prefix..], &b[prefix..]);
    match (a.len(), b.len()) {
        (0, 0) => false,
        (long, short) if long == short + 1 => a[1..] == *b,
        (short, long) if long == short + 1 => *a == b[1..],
        (first, second) => first == second && a[1..] == b[1..],
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoTypos>();
}
