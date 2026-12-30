use oxc_ast::{
    AstKind,
    ast::{ImportDeclarationSpecifier, ModuleExportName},
};
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;

use crate::{
    context::LintContext,
    eslint_parity::utils::sort_keys_custom_order::{Member, SortOptions, check_order, is_ignored},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, serde::Deserialize)]
pub struct ImportObjectKeys(Box<SortOptions>);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires the names inside `import { … }` to be sorted.
    ///
    /// ### Why is this bad?
    ///
    /// Names in no order take longer to find and cause more merge conflicts.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// import { b, a } from 'x';
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// import { a, b } from 'x';
    /// ```
    ImportObjectKeys,
    sort_keys_custom_order,
    style,
    tokens,
    fix = fix,
    config = SortOptions,
    version = "1.100.0",
    short_description = "Require imported names to be sorted in a custom order.",
);

impl Rule for ImportObjectKeys {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<SortOptions>>(value)
            .map(|options| Self(Box::new(options.into_inner())))
    }

    fn run_once<'a>(&self, ctx: &LintContext<'a>) {
        if is_ignored(&self.0.ignore, ctx) {
            return;
        }
        for node in ctx.nodes() {
            let AstKind::ImportDeclaration(import) = node.kind() else { continue };
            // A default or namespace import, and a quoted name, split the list
            let members = import.specifiers.iter().flatten().map(|specifier| Member {
                name: match specifier {
                    ImportDeclarationSpecifier::ImportSpecifier(specifier) => {
                        match &specifier.imported {
                            ModuleExportName::StringLiteral(_) => None,
                            name => Some(name.name().to_string()),
                        }
                    }
                    _ => None,
                },
                span: specifier.span(),
            });
            check_order(
                members,
                "import object",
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
    crate::eslint_parity::tests::test_recorded_cases::<ImportObjectKeys>();
}
