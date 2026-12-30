use schemars::JsonSchema;
use serde::Deserialize;

use cow_utils::CowUtils;
use oxc_ast::{AstKind, ast::*};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::array_sort::sort_like_v8,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct SortVars(Config);

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Config {
    /// Compare names without their case.
    ignore_case: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires the variables of one declaration to be sorted by name.
    ///
    /// ### Why is this bad?
    ///
    /// A sorted list takes less time to search, and two people who add to it conflict less.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// var b, a;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// var a, b;
    /// ```
    SortVars,
    eslint,
    style,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Require variables within the same declaration block to be sorted.",
);

/// A declarator that declares a plain name, with the UTF-16 units that the rule sorts it by.
struct Named<'c, 'a> {
    declarator: &'c VariableDeclarator<'a>,
    name: Vec<u16>,
}

/// Puts the declarators in order and keeps the text between them in place.
fn sorted_text(declarators: &[Named], ctx: &LintContext) -> String {
    let mut order = (0..declarators.len()).collect::<Vec<_>>();
    // `aName > bName ? 1 : -1`
    sort_like_v8(&mut order, |a, b| declarators[*a].name <= declarators[*b].name);
    let mut text = String::new();
    for (place, from) in order.into_iter().enumerate() {
        text.push_str(ctx.source_range(declarators[from].declarator.span));
        if let Some(next) = declarators.get(place + 1) {
            let end = declarators[place].declarator.span.end;
            text.push_str(ctx.source_range(Span::new(end, next.declarator.span.start)));
        }
    }
    text
}

impl Rule for SortVars {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::VariableDeclaration(declaration) = node.kind() else { return };
        if declaration.declarations.len() < 2 {
            return;
        }
        let declarators = declaration
            .declarations
            .iter()
            .filter_map(|declarator| {
                let BindingPattern::BindingIdentifier(id) = &declarator.id else { return None };
                let name = if self.0.ignore_case {
                    id.name.cow_to_lowercase().encode_utf16().collect()
                } else {
                    id.name.encode_utf16().collect()
                };
                Some(Named { declarator, name })
            })
            .collect::<Vec<_>>();

        let mut highest = 0;
        let mut is_fixed = false;
        for index in 1..declarators.len() {
            if declarators[index].name >= declarators[highest].name {
                highest = index;
                continue;
            }
            let span = declarators[index].declarator.span();
            let diagnostic = OxcDiagnostic::warn(
                "Variables within the same declaration block should be sorted alphabetically.",
            )
            .with_label(span);
            // Only the first report fixes, and only if no value can depend on the order
            let can_fix = !is_fixed
                && declarators.iter().all(|named| {
                    named
                        .declarator
                        .init
                        .as_ref()
                        .is_none_or(|init| init.without_parentheses().is_literal())
                });
            is_fixed = true;
            if can_fix {
                let all = Span::new(
                    declarators[0].declarator.span.start,
                    declarators[declarators.len() - 1].declarator.span.end,
                );
                ctx.diagnostic_with_fix(diagnostic, |fixer| {
                    fixer.replace(all, sorted_text(&declarators, ctx))
                });
            } else {
                ctx.diagnostic(diagnostic);
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<SortVars>();
}
