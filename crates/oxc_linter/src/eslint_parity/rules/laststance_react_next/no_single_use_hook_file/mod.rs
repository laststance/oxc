use std::sync::Arc;

use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;
use oxc_type_aware::TypeServices;

use crate::{AstNode, context::LintContext, rule::Rule};

use hook_ownership::HookOwnership;

mod hook_ownership;

#[derive(Debug, Default, Clone)]
pub struct NoSingleUseHookFile;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Asks to move a custom Hook into the file of the only component that uses it.
    ///
    /// It reads the whole TypeScript project. If the project has an error in its syntax, references
    /// to other projects or an import without a file, each file gets one report that says so.
    ///
    /// ### Why is this bad?
    ///
    /// A Hook in a file of its own looks like something that several components share. A reader has
    /// to open another file to see that it belongs to one.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// // useCart.ts, used only by CartPanel.tsx
    /// export function useCart() {
    ///   return 1;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```tsx
    /// // CartPanel.tsx
    /// function useCart() {
    ///   return 1;
    /// }
    ///
    /// export function CartPanel() {
    ///   return <p>{useCart()}</p>;
    /// }
    /// ```
    NoSingleUseHookFile,
    laststance_react_next,
    restriction,
    types,
    version = "1.100.0",
    short_description = "Colocate a single-use custom Hook with its production component.",
);

impl NoSingleUseHookFile {
    /// Finds the owner of each Hook of the project, or gives back what was found before.
    ///
    /// This takes long in a large project. So `type_aware.rs` calls it before the rule runs, on one thread while
    /// the others run other rules.
    pub fn analyze(types: &TypeServices) -> Arc<Result<HookOwnership, String>> {
        types.project_value(|| HookOwnership::new(types))
    }

    /// Whether the rule reports something in the file. `type_aware.rs` only runs it on such files.
    pub fn has_report(types: &TypeServices) -> bool {
        types.file.text().starts_with("#!")
            || match Self::analyze(types).as_ref() {
                Ok(ownership) => !ownership.findings_of(types.file).is_empty(),
                Err(_) => true,
            }
    }
}

impl Rule for NoSingleUseHookFile {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::Program(program) = node.kind() else { return };
        // ESLint gives the parser `//` for a hashbang, so the original sees two texts that differ
        if ctx.source_text().starts_with("#!") {
            let whole_file = Span::new(0, program.span.end);
            ctx.diagnostic(OxcDiagnostic::warn("Cannot determine all consumers of Hook \"(project)\": the ESLint text and TypeScript source snapshot differ; rerun a complete lint without --cache. No colocation decision was made.").with_label(whole_file));
            return;
        }
        let types = ctx.types();
        match Self::analyze(types).as_ref() {
            Ok(ownership) => {
                for finding in ownership.findings_of(types.file) {
                    ctx.diagnostic(
                        OxcDiagnostic::warn(finding.message.clone()).with_label(finding.span),
                    );
                }
            }
            // The original ends the lint run here
            Err(message) => {
                ctx.diagnostic(OxcDiagnostic::warn(message.clone()).with_label(Span::empty(0)));
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoSingleUseHookFile>();
}
