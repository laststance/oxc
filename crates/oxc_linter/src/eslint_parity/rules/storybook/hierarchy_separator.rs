use cow_utils::CowUtils;

use oxc_ast::{AstKind, ast::ObjectExpression};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::storybook::{
        FactoryMeta, factory_meta, find_property, is_literal, meta_object,
    },
    fixer::RuleFixer,
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct HierarchySeparator;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `|` in the `title` of a story file's meta.
    ///
    /// ### Why is this bad?
    ///
    /// Storybook no longer reads `|` as a level of the sidebar. `/` does that.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// export default { title: 'Components|Button' };
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// export default { title: 'Components/Button' };
    /// ```
    HierarchySeparator,
    storybook,
    correctness,
    fix_suggestion,
    version = "1.100.0",
    short_description = "Disallow the old hierarchy separator in `title`.",
);

impl Rule for HierarchySeparator {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            AstKind::ExportDefaultDeclaration(export) => {
                if let Some(meta) = meta_object(export, node.scope_id(), ctx) {
                    check(meta, ctx);
                }
            }
            AstKind::CallExpression(call) => {
                if let Some(FactoryMeta::Meta(Some(meta))) =
                    factory_meta(call, node.scope_id(), ctx)
                {
                    check(meta, ctx);
                }
            }
            _ => {}
        }
    }
}

fn check<'a>(meta: &ObjectExpression<'a>, ctx: &LintContext<'a>) {
    let Some(title) = find_property(meta, "title") else { return };
    let Some(value) = title.value.filter(|value| is_literal(value)) else { return };
    // The original searches the source of any literal, quotes included
    let raw = ctx.source_range(value.span());
    if !raw.contains('|') {
        return;
    }
    let fixed = raw.cow_replace('|', "/").into_owned();
    ctx.diagnostics_with_multiple_fixes(
        OxcDiagnostic::warn(format!(
            "Deprecated hierarchy separator in title property: {raw}."
        ))
        .with_label(title.span),
        (FixKind::Fix, |fixer: RuleFixer<'_, 'a>| {
            fixer.replace(value.span(), fixed.clone())
        }),
        (FixKind::Suggestion, |fixer: RuleFixer<'_, 'a>| {
            fixer.replace(value.span(), fixed.clone()).with_message("Use correct separators")
        }),
    );
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<HierarchySeparator>();
}
