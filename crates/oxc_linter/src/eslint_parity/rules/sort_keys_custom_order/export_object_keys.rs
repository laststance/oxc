use oxc_ast::{AstKind, ast::ModuleExportName};
use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::utils::sort_keys_custom_order::{Member, SortOptions, check_order, is_ignored},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, serde::Deserialize)]
pub struct ExportObjectKeys(Box<SortOptions>);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires the names inside `export { … }` to be sorted.
    ///
    /// ### Why is this bad?
    ///
    /// Names in no order take longer to find and cause more merge conflicts.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// export { b, a };
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// export { a, b };
    /// ```
    ExportObjectKeys,
    sort_keys_custom_order,
    style,
    tokens,
    fix = fix,
    config = SortOptions,
    version = "1.100.0",
    short_description = "Require exported names to be sorted in a custom order.",
);

impl Rule for ExportObjectKeys {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<SortOptions>>(value)
            .map(|options| Self(Box::new(options.into_inner())))
    }

    fn run_once<'a>(&self, ctx: &LintContext<'a>) {
        if is_ignored(&self.0.ignore, ctx) {
            return;
        }
        for node in ctx.nodes() {
            let specifiers = match node.kind() {
                AstKind::ExportNamedDeclaration(export) => &export.specifiers,
                AstKind::ExportFromDeclaration(export) => &export.specifiers,
                _ => continue,
            };
            // A quoted name splits the list
            let members = specifiers.iter().map(|specifier| Member {
                name: match &specifier.exported {
                    ModuleExportName::StringLiteral(_) => None,
                    name => Some(name.name().to_string()),
                },
                span: specifier.span,
            });
            check_order(
                members,
                "export object",
                &self.0.ordered_keys,
                self.0.sorting,
                true,
                ctx,
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<ExportObjectKeys>();
}
