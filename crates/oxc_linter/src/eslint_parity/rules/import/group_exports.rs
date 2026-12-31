use std::borrow::Cow;

use rustc_hash::FxHashMap;

use oxc_ast::{
    AstKind,
    ast::{Expression, MemberExpression},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        import::Original,
        import_statements::{NamedExport, is_in_module_block},
        js_text::js_text,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct GroupExports;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires one `export { … }` for all named exports, or one `module.exports`.
    ///
    /// ### Why is this bad?
    ///
    /// A reader finds what a file offers in one place, and does not have to search all of it.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// export const a = 1;
    /// export const b = 2;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const a = 1;
    /// const b = 2;
    /// export { a, b };
    /// ```
    GroupExports,
    import,
    style,
    version = "1.100.0",
    short_description = "Require all named exports in one statement.",
);

impl Rule for GroupExports {
    fn run_once(&self, ctx: &LintContext) {
        check(ctx, Original::Import);
    }
}

/// The body of the rule. `rules/import_x/group_exports.rs` runs it too.
pub fn check(ctx: &LintContext, original: Original) {
    // Exports by whether they are types and by the module that they come from
    let mut groups: FxHashMap<(bool, Option<Cow<str>>), Vec<Span>> = FxHashMap::default();
    let mut common_js: Vec<Span> = vec![];
    for node in ctx.nodes().iter() {
        if let AstKind::AssignmentExpression(assignment) = node.kind() {
            if let Some(member) = assignment.left.as_member_expression()
                && is_export(member, original)
            {
                common_js.push(assignment.span);
            }
            continue;
        }
        let Some(export) = NamedExport::new(node.kind()) else { continue };
        if original == Original::ImportX && is_in_module_block(node.id(), ctx) {
            continue;
        }
        let source = export.source.map(|source| js_text(source.value));
        groups.entry((export.is_type, source)).or_default().push(export.span);
    }
    for span in groups.into_values().filter(|spans| spans.len() > 1).flatten() {
        ctx.diagnostic(
            OxcDiagnostic::warn("Multiple named export declarations; consolidate all named exports into a single export declaration")
                .with_label(span),
        );
    }
    if common_js.len() > 1 {
        for span in common_js {
            ctx.diagnostic(
                OxcDiagnostic::warn("Multiple CommonJS exports; consolidate all exports into a single assignment to `module.exports`")
                    .with_label(span),
            );
        }
    }
}

/// Whether this is `module.exports`, `module.exports.a` or `exports.a`.
fn is_export(member: &MemberExpression, original: Original) -> bool {
    // The names from the right to the left
    let mut chain: Vec<Option<String>> = vec![];
    let mut current = Some(member);
    while let Some(member) = current {
        let name = match member {
            MemberExpression::StaticMemberExpression(member) => {
                Some(member.property.name.to_string())
            }
            MemberExpression::PrivateFieldExpression(member) => Some(member.field.name.to_string()),
            MemberExpression::ComputedMemberExpression(member) => {
                match member.expression.without_parentheses() {
                    Expression::Identifier(name) => Some(name.name.to_string()),
                    // One original also reads `exports["a"]`
                    Expression::StringLiteral(text) if original == Original::ImportX => {
                        Some(js_text(text.value).into_owned())
                    }
                    literal if literal.is_literal() && original == Original::ImportX => {
                        Some("\0literal".to_string())
                    }
                    _ => None,
                }
            }
        };
        // The other one counts what it cannot read
        if name.is_some() || original == Original::Import {
            chain.push(name);
        }
        let object = member.object().without_parentheses();
        if let Expression::Identifier(name) = object {
            chain.push(Some(name.name.to_string()));
        }
        current = object.as_member_expression();
    }
    chain.reverse();
    let name = |index: usize| chain.get(index).and_then(Option::as_deref);
    (name(0) == Some("module") && name(1) == Some("exports") && chain.len() <= 3)
        || (name(0) == Some("exports") && chain.len() == 2)
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<GroupExports>();
}
