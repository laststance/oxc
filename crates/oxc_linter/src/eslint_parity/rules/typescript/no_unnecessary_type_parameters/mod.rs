use oxc_ast::{
    AstKind,
    ast::{TSType, TSTypeName, TSTypeParameter, TSTypeParameterDeclaration},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Token;
use oxc_semantic::{AstNode, NodeId};
use oxc_span::{GetSpan, Span};

use crate::{
    context::LintContext,
    eslint_parity::utils::scope_manager::Identifier,
    fixer::{RuleFix, RuleFixer},
    rule::Rule,
};

use usage::{Counts, count_type_parameter_usage};

mod usage;

#[derive(Debug, Default, Clone)]
pub struct NoUnnecessaryTypeParameters;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows a type parameter that a signature uses only once.
    ///
    /// ### Why is this bad?
    ///
    /// A type parameter connects several types. With one use it connects nothing, and only makes the
    /// signature harder to read.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// function second<A, B>(a: A, b: B): B {
    ///   return b;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// function second<B>(a: unknown, b: B): B {
    ///   return b;
    /// }
    /// ```
    NoUnnecessaryTypeParameters,
    typescript,
    suspicious,
    suggestion,
    tokens,
    types,
    version = "1.100.0",
    short_description = "Disallow type parameters that aren't used multiple times.",
);

impl Rule for NoUnnecessaryTypeParameters {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        // The signature ends where the body starts
        let (parameters, signature_end, descriptor) = match node.kind() {
            AstKind::ArrowFunctionExpression(it) => {
                let body = match it.body.as_expression() {
                    Some(body) => body.without_parentheses().span(),
                    None => it.body.span(),
                };
                (&it.type_parameters, Some(body.start), "function")
            }
            AstKind::Function(it) => {
                let end = match (&it.body, &it.return_type) {
                    (Some(body), _) => Some(body.span.start),
                    (None, returned) => returned.as_ref().map(|it| it.span.end),
                };
                (&it.type_parameters, end, "function")
            }
            AstKind::TSCallSignatureDeclaration(it) => {
                let end = it.return_type.as_ref().map(|it| it.span.end);
                (&it.type_parameters, end, "function")
            }
            AstKind::TSMethodSignature(it) => {
                let end = it.return_type.as_ref().map(|it| it.span.end);
                (&it.type_parameters, end, "function")
            }
            AstKind::TSConstructorType(it) => {
                (&it.type_parameters, Some(it.return_type.span.end), "function")
            }
            AstKind::TSFunctionType(it) => {
                (&it.type_parameters, Some(it.return_type.span.end), "function")
            }
            AstKind::Class(it) => (&it.type_parameters, Some(it.body.span.start), "class"),
            _ => return,
        };
        let Some(parameters) = parameters else { return };
        let scopes = ctx.scope_manager();
        let scope = scopes.scope_of(node.id(), ctx);
        let types = ctx.types();
        let ts_node = types.ts_node(node.kind());
        let mut counts: Option<Counts> = None;
        for (parameter, declaration) in parameters.params.iter().zip(ts_node.type_parameters()) {
            let Some(variable) = scopes.variable_in(scope, parameter.name.name.as_str()) else {
                continue;
            };
            let references: Vec<Identifier<'a>> = scopes.variables[variable]
                .references
                .iter()
                .map(|reference| &scopes.references[*reference])
                .filter(|reference| reference.is_type_reference())
                .map(|reference| reference.identifier)
                .collect();
            if is_repeated(parameter, &references, signature_end.unwrap_or(u32::MAX), ctx) {
                continue;
            }
            let counts = counts.get_or_insert_with(|| count_type_parameter_usage(types, ts_node));
            let uses = match declaration.name().and_then(|name| counts.get(&name)) {
                Some(1) => "never used",
                Some(2) => "used only once",
                _ => continue,
            };
            let message = format!(
                "Type parameter {} is {uses} in the {descriptor} signature.",
                parameter.name.name
            );
            let diagnostic = OxcDiagnostic::warn(message).with_label(parameter.span);
            // In `<T extends T[]>` the edits overlap, and the original stops ESLint with an error
            if references.iter().any(|it| parameter.span.contains_inclusive(it.span)) {
                ctx.diagnostic(diagnostic);
                continue;
            }
            ctx.diagnostic_with_suggestion(diagnostic, |fixer| {
                replace_with_constraint(parameters, parameter, &references, fixer, ctx)
            });
        }
    }
}

/// Closest node around a type that is not a pair of parentheses.
fn parent_of_type<'a>(node: NodeId, ctx: &LintContext<'a>) -> AstKind<'a> {
    ctx.nodes()
        .ancestor_kinds(node)
        .find(|ancestor| !matches!(ancestor, AstKind::TSParenthesizedType(_)))
        .unwrap_or_else(|| ctx.nodes().kind(node))
}

/// Whether the code itself already shows more than one use.
fn is_repeated(
    parameter: &TSTypeParameter<'_>,
    references: &[Identifier<'_>],
    signature_end: u32,
    ctx: &LintContext<'_>,
) -> bool {
    let mut total = 0;
    for reference in references {
        let is_in_declaration = parameter.span.contains_inclusive(reference.span);
        if is_in_declaration || reference.span.start > signature_end {
            continue;
        }
        // Another generic type can use its argument many times. An array needs a look at the types
        let user = ctx.nodes().parent_node(reference.node);
        if matches!(user.kind(), AstKind::TSTypeReference(_))
            && let AstKind::TSTypeParameterInstantiation(it) = parent_of_type(user.id(), ctx)
        {
            let is_array = matches!(
                ctx.nodes().parent_kind(it.node_id.get()),
                AstKind::TSTypeReference(it) if matches!(
                    &it.type_name,
                    TSTypeName::IdentifierReference(name)
                        if matches!(name.name.as_str(), "Array" | "ReadonlyArray")
                )
            );
            if !is_array {
                return true;
            }
        }
        total += 1;
        if total >= 2 {
            return true;
        }
    }
    false
}

/// Puts the constraint at each use, and removes the type parameter.
fn replace_with_constraint<'a>(
    parameters: &TSTypeParameterDeclaration<'a>,
    parameter: &TSTypeParameter<'a>,
    references: &[Identifier<'a>],
    fixer: RuleFixer<'_, 'a>,
    ctx: &LintContext<'a>,
) -> RuleFix {
    let fixer = fixer.for_multifix();
    let mut fix = fixer.new_fix_with_capacity(references.len() + 1);
    let constraint = parameter.constraint.as_ref().map(TSType::without_parenthesized);
    // As a constraint, `any` means `unknown`
    let text = match constraint {
        Some(constraint) if !matches!(constraint, TSType::TSAnyKeyword(_)) => {
            ctx.source_range(constraint.span())
        }
        _ => "unknown",
    };
    let is_weak = matches!(
        constraint,
        Some(
            TSType::TSUnionType(_)
                | TSType::TSIntersectionType(_)
                | TSType::TSConditionalType(_)
                | TSType::TSTypeOperatorType(_)
                | TSType::TSFunctionType(_)
                | TSType::TSConstructorType(_)
        )
    );
    for reference in references {
        let user = ctx.nodes().parent_node(reference.node);
        let needs_parentheses = is_weak
            && matches!(
                parent_of_type(user.id(), ctx),
                AstKind::TSArrayType(_)
                    | AstKind::TSIndexedAccessType(_)
                    | AstKind::TSIntersectionType(_)
                    | AstKind::TSUnionType(_)
                    | AstKind::TSConditionalType(_)
                    | AstKind::TSTypeOperator(_)
                    | AstKind::TSOptionalType(_)
            );
        let text = if needs_parentheses { format!("({text})") } else { text.to_string() };
        fix.push(fixer.replace(user.kind().span(), text));
    }
    fix.push(fixer.delete_range(removal_range(parameters, parameter, ctx)));
    fix.with_message("Replace all usages of type parameter with its constraint.")
}

/// The type parameter with its comma, or the whole list if there is no other one.
fn removal_range(
    parameters: &TSTypeParameterDeclaration<'_>,
    parameter: &TSTypeParameter<'_>,
    ctx: &LintContext<'_>,
) -> Span {
    if parameters.params.len() == 1 {
        return parameters.span;
    }
    let source = ctx.source_code();
    let is_first = parameters.params.first().is_some_and(|it| it.span == parameter.span);
    if is_first {
        let end = source
            .find_token_after(parameter.span.end, |token| source.value(token) == ",")
            .and_then(|comma| source.token_or_comment_after(comma.end()))
            .map_or(parameter.span.end, |next| next.start);
        return Span::new(parameter.span.start, end);
    }
    let start = source
        .find_token_before(parameter.span.start, |token| source.value(token) == ",")
        .map_or(parameter.span.start, Token::start);
    Span::new(start, parameter.span.end)
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUnnecessaryTypeParameters>();
}
