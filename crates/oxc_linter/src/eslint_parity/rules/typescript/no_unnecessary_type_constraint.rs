use oxc_ast::{AstKind, ast::TSType};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Kind;
use oxc_span::{GetSpan, Span};

use crate::{AstNode, context::LintContext, rule::Rule};

#[derive(Debug, Default, Clone)]
pub struct NoUnnecessaryTypeConstraint;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `extends any` and `extends unknown` on type parameters.
    ///
    /// ### Why is this bad?
    ///
    /// A type parameter without a constraint already accepts everything.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// interface Foo<T extends any> {}
    /// function bar<U extends unknown>() {}
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// interface Foo<T> {}
    /// function bar<U>() {}
    /// ```
    NoUnnecessaryTypeConstraint,
    typescript,
    suspicious,
    tokens,
    suggestion,
    version = "1.100.0",
    short_description = "Disallow unnecessary constraints on generic types.",
);

impl Rule for NoUnnecessaryTypeConstraint {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::TSTypeParameter(parameter) = node.kind() else { return };
        let Some(constraint) = &parameter.constraint else { return };
        let constraint = constraint.without_parenthesized();
        let constraint_name = match constraint {
            TSType::TSAnyKeyword(_) => "any",
            TSType::TSUnknownKeyword(_) => "unknown",
            _ => return,
        };
        // `infer T` and mapped types have no list of type parameters
        let AstKind::TSTypeParameterDeclaration(declaration) = ctx.nodes().parent_kind(node.id())
        else {
            return;
        };
        let parent = ctx.nodes().parent_node(ctx.nodes().parent_id(node.id()));
        // `<T,>() => {}` needs its comma where `<T>` would open a JSX element
        let needs_comma = matches!(parent.kind(), AstKind::ArrowFunctionExpression(_))
            && is_ambiguous_file(ctx)
            && declaration.params.len() == 1
            && parameter.default.is_none()
            && ctx
                .source_code()
                .token_after(parameter.span.end)
                .is_some_and(|token| token.kind() != Kind::Comma);
        let removed = Span::new(parameter.name.span.end, constraint.span().end);
        ctx.diagnostic_with_suggestion(
            OxcDiagnostic::warn(format!(
                "Constraining the generic type `{}` to `{constraint_name}` does nothing and is unnecessary.",
                parameter.name.name
            ))
            .with_label(parameter.span),
            |fixer| {
                fixer
                    .replace(removed, if needs_comma { "," } else { "" })
                    .with_message(format!(
                        "Remove the unnecessary `{constraint_name}` constraint."
                    ))
            },
        );
    }
}

/// Whether the extension of the file makes `<T>` ambiguous.
fn is_ambiguous_file(ctx: &LintContext) -> bool {
    ctx.file_extension().is_some_and(|extension| {
        ["cts", "mts", "tsx"].iter().any(|ambiguous| extension.eq_ignore_ascii_case(ambiguous))
    })
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUnnecessaryTypeConstraint>();
}
