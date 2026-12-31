use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{AstKind, ast::TSType};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    fixer::RuleFixer,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct ConsistentTypeDefinitions(Style);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Style {
    /// Object types are interfaces.
    #[default]
    Interface,
    /// Object types are type aliases.
    Type,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires object types to be written as `interface` or as `type`.
    ///
    /// ### Why is this bad?
    ///
    /// Two ways to write one type make code harder to read.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// type T = { x: number };
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// interface T {
    ///   x: number;
    /// }
    /// ```
    ConsistentTypeDefinitions,
    typescript,
    style,
    tokens,
    fix,
    config = Style,
    version = "1.100.0",
    short_description =
        "Enforce type definitions to consistently use either `interface` or `type`.",
);

impl Rule for ConsistentTypeDefinitions {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Style>>(value)
            .map(|style| Self(style.into_inner()))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            AstKind::TSTypeAliasDeclaration(alias) if self.0 == Style::Interface => {
                let literal = alias.type_annotation.without_parenthesized();
                if !matches!(literal, TSType::TSTypeLiteral(_)) {
                    return;
                }
                let diagnostic = OxcDiagnostic::warn("Use an `interface` instead of a `type`.")
                    .with_label(alias.id.span);
                ctx.diagnostic_with_fix(diagnostic, |fixer| {
                    let source_code = ctx.source_code();
                    let mut fix = fixer.new_fix_with_capacity(4);
                    let keyword = source_code.find_token_before(alias.id.span.start, |token| {
                        source_code.value(token) == "type"
                    });
                    if let Some(keyword) = keyword {
                        fix.push(fixer.replace(keyword.span(), "interface"));
                    }
                    let name_end = alias
                        .type_parameters
                        .as_ref()
                        .map_or(alias.id.span.end, |parameters| parameters.span.end);
                    // The `=` and any `(`, each up to what follows it
                    let between = Span::new(name_end, literal.span().start);
                    for token in source_code.tokens_in(between) {
                        let next = source_code
                            .token_or_comment_after(token.end())
                            .map_or(token.end(), |next| next.start);
                        fix.push(fixer.delete_range(Span::new(token.start(), next)));
                    }
                    // Also without a `;`, because it makes the fix reach over the body. Without that,
                    // `consistent-indexed-object-style` could change the body in the same pass
                    fix.push(fixer.delete_range(Span::new(literal.span().end, alias.span.end)));
                    fix.with_message("Use an interface")
                });
            }
            AstKind::TSInterfaceDeclaration(interface) if self.0 == Style::Type => {
                let diagnostic = OxcDiagnostic::warn("Use a `type` instead of an `interface`.")
                    .with_label(interface.id.span);
                // A type alias cannot add to a global interface
                let is_global = ctx.nodes().ancestor_kinds(node.id()).any(
                    |kind| matches!(kind, AstKind::TSGlobalDeclaration(global) if global.declare),
                );
                if is_global {
                    ctx.diagnostic(diagnostic);
                    return;
                }
                ctx.diagnostic_with_fix(diagnostic, |fixer: RuleFixer<'_, 'a>| {
                    let source_code = ctx.source_code();
                    let mut fix = fixer.new_fix_with_capacity(4);
                    let body = interface.body.span;
                    if let Some(keyword) = source_code.token_before(interface.id.span.start) {
                        fix.push(fixer.replace(keyword.span(), "type"));
                        let name_end = interface
                            .type_parameters
                            .as_ref()
                            .map_or(interface.id.span.end, |parameters| parameters.span.end);
                        fix.push(fixer.replace(Span::new(name_end, body.start), " = "));
                    }
                    let mut after = String::new();
                    for heritage in &interface.extends {
                        after.push_str(" & ");
                        after.push_str(ctx.source_range(heritage.span));
                    }
                    let parent = ctx.nodes().parent_node(node.id());
                    if let AstKind::ExportDefaultDeclaration(export) = parent.kind() {
                        fix.push(
                            fixer.delete_range(Span::new(export.span.start, interface.span.start)),
                        );
                        after.push_str("\nexport default ");
                        after.push_str(&interface.id.name);
                    }
                    if !after.is_empty() {
                        fix.push(fixer.insert_text_after(&body, after));
                    }
                    fix.with_message("Use a type alias")
                });
            }
            _ => {}
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<ConsistentTypeDefinitions>();
}
