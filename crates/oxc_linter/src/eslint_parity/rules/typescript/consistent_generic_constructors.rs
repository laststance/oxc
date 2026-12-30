use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{
        AccessorPropertyType, Expression, FormalParameter, FunctionType, NewExpression,
        PropertyDefinitionType, PropertyKey, TSType, TSTypeAnnotation, TSTypeName, TSTypeReference,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Token;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::scope_manager::language_option,
    eslint_parity::utils::typescript_a::is_optional_accessor,
    fixer::RuleFixer,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct ConsistentGenericConstructors(Style);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
enum Style {
    /// Type arguments belong to the constructor call.
    #[default]
    Constructor,
    /// Type arguments belong to the type annotation.
    TypeAnnotation,
}

/// Constructors whose type annotation may name something else than what `new` builds.
const BUILT_IN_ARRAYS: [&str; 9] = [
    "Float32Array",
    "Float64Array",
    "Int16Array",
    "Int32Array",
    "Int8Array",
    "Uint16Array",
    "Uint32Array",
    "Uint8Array",
    "Uint8ClampedArray",
];

/// Where a missing annotation goes.
#[derive(Clone, Copy)]
enum Target<'a, 'b> {
    /// Behind the name or the pattern.
    Binding(Span),
    /// Behind the key of a field, its `]` and its `?`.
    Field(&'b PropertyKey<'a>, bool),
}

/// Whether a name of a built-in array means the global one.
fn is_global<'a>(node: &AstNode<'a>, name: Span, text: &str, ctx: &LintContext<'a>) -> bool {
    let scopes = ctx.scope_manager();
    let reference = std::iter::successors(Some(scopes.scope_of(node.id(), ctx)), |&scope| {
        scopes.scopes[scope].upper
    })
    .find_map(|scope| {
        scopes.scopes[scope].references.iter().map(|&reference| &scopes.references[reference]).find(
            |reference| {
                reference.identifier.name == text
                    && name.contains_inclusive(reference.identifier.span)
            },
        )
    });
    reference
        .and_then(|reference| reference.resolved)
        .is_none_or(|variable| scopes.variables[variable].defs.is_empty())
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires the type arguments of a `new` call to be written in one place, on the constructor
    /// or on the type annotation.
    ///
    /// ### Why is this bad?
    ///
    /// Two ways to say the same thing make code harder to read.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// const map: Map<string, number> = new Map();
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// const map = new Map<string, number>();
    /// ```
    ConsistentGenericConstructors,
    typescript,
    style,
    tokens,
    fix,
    config = Style,
    version = "1.100.0",
    short_description = "Enforce where to specify the type arguments of a constructor call.",
);

impl Rule for ConsistentGenericConstructors {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Style>>(value)
            .map(|style| Self(style.into_inner()))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            AstKind::VariableDeclarator(declarator) => self.check(
                node,
                declarator.type_annotation.as_deref(),
                declarator.init.as_ref(),
                Target::Binding(declarator.id.span()),
                ctx,
            ),
            AstKind::PropertyDefinition(property)
                if property.r#type == PropertyDefinitionType::PropertyDefinition =>
            {
                self.check(
                    node,
                    property.type_annotation.as_deref(),
                    property.value.as_ref(),
                    Target::Field(&property.key, property.optional),
                    ctx,
                );
            }
            AstKind::AccessorProperty(property)
                if property.r#type == AccessorPropertyType::AccessorProperty =>
            {
                self.check(
                    node,
                    property.type_annotation.as_deref(),
                    property.value.as_ref(),
                    Target::Field(&property.key, is_optional_accessor(property, ctx)),
                    ctx,
                );
            }
            AstKind::FormalParameter(parameter) if is_default_of_function(node, parameter, ctx) => {
                self.check(
                    node,
                    parameter.type_annotation.as_deref(),
                    parameter.initializer.as_deref(),
                    Target::Binding(parameter.pattern.span()),
                    ctx,
                );
            }
            _ => {}
        }
    }
}

/// Whether ESTree has an `AssignmentPattern` for a parameter right below a function that is no
/// arrow function.
fn is_default_of_function(node: &AstNode, parameter: &FormalParameter, ctx: &LintContext) -> bool {
    let is_property =
        parameter.accessibility.is_some() || parameter.readonly || parameter.r#override;
    !is_property
        && matches!(
            ctx.nodes().ancestor_kinds(node.id()).nth(1),
            Some(AstKind::Function(function)) if matches!(
                function.r#type,
                FunctionType::FunctionDeclaration | FunctionType::FunctionExpression
            )
        )
}

impl ConsistentGenericConstructors {
    /// Compares the type arguments of an annotation with those of its `new`. Each declaration calls it.
    fn check<'a>(
        &self,
        node: &AstNode<'a>,
        annotation: Option<&TSTypeAnnotation<'a>>,
        value: Option<&Expression<'a>>,
        target: Target<'a, '_>,
        ctx: &LintContext<'a>,
    ) {
        let Some(Expression::NewExpression(new)) = value.map(Expression::without_parentheses)
        else {
            return;
        };
        let Expression::Identifier(callee) = new.callee.without_parentheses() else { return };
        let mut reference: Option<&TSTypeReference<'a>> = None;
        if let Some(annotation) = annotation {
            let TSType::TSTypeReference(found) = annotation.type_annotation.without_parenthesized()
            else {
                return;
            };
            let TSTypeName::IdentifierReference(name) = &found.type_name else { return };
            if name.name != callee.name
                || BUILT_IN_ARRAYS.contains(&name.name.as_str())
                    && is_global(node, name.span, name.name.as_str(), ctx)
            {
                return;
            }
            reference = Some(found);
        }
        match self.0 {
            Style::TypeAnnotation => {
                if annotation.is_none()
                    && let Some(arguments) = &new.type_arguments
                {
                    let text = format!(
                        "{}{}",
                        ctx.source_range(callee.span),
                        ctx.source_range(arguments.span)
                    );
                    let diagnostic = OxcDiagnostic::warn(
                        "The generic type arguments should be specified as part of the type \
                         annotation.",
                    )
                    .with_label(node.span());
                    ctx.diagnostic_with_fix(diagnostic, |fixer| {
                        let at = annotation_offset(&target, ctx);
                        let mut fix = fixer.new_fix_with_capacity(2);
                        fix.push(fixer.delete_range(arguments.span));
                        fix.push(fixer.insert_text_after(&Span::empty(at), format!(": {text}")));
                        fix.with_message("Move the type arguments to the type annotation")
                    });
                }
            }
            Style::Constructor => {
                let is_isolated = language_option(ctx, "/parserOptions/isolatedDeclarations")
                    .is_some_and(|value| value == true);
                if !is_isolated
                    && let (Some(annotation), Some(reference)) = (annotation, reference)
                    && let Some(arguments) = &reference.type_arguments
                    && new.type_arguments.is_none()
                {
                    let diagnostic = OxcDiagnostic::warn(
                        "The generic type arguments should be specified as part of the \
                         constructor type arguments.",
                    )
                    .with_label(node.span());
                    ctx.diagnostic_with_fix(diagnostic, |fixer: RuleFixer<'_, 'a>| {
                        move_to_constructor(fixer, annotation, arguments.span, new, ctx)
                    });
                }
            }
        }
    }
}

/// End of what a new type annotation follows.
fn annotation_offset(target: &Target, ctx: &LintContext) -> u32 {
    match target {
        Target::Binding(span) => span.end,
        Target::Field(key, optional) => {
            let source_code = ctx.source_code();
            let mut end = key
                .as_expression()
                .map_or_else(|| key.span(), |key| key.without_parentheses().span())
                .end;
            // Behind the `]` of a computed key, and then behind the `?`
            if key.is_computed() {
                end = source_code.token_after(end).map_or(end, Token::end);
            }
            if *optional {
                end = source_code.token_after(end).map_or(end, Token::end);
            }
            end
        }
    }
}

/// Moves `<…>` from the annotation behind the name of the constructor.
fn move_to_constructor<'a>(
    fixer: RuleFixer<'_, 'a>,
    annotation: &TSTypeAnnotation<'a>,
    arguments: Span,
    new: &NewExpression<'a>,
    ctx: &LintContext<'a>,
) -> crate::fixer::RuleFix {
    let callee = new.callee.without_parentheses().span();
    let source_code = ctx.source_code();
    let has_parentheses =
        source_code.token_after(callee.end).is_some_and(|token| source_code.value(token) == "(");
    let mut text = String::new();
    // The comments of the annotation that the type arguments do not hold move along
    for comment in source_code.comments_in(annotation.span) {
        if arguments.contains_inclusive(comment.span) {
            continue;
        }
        text.push_str(ctx.source_range(comment.span));
        // A line comment would take the type arguments with it
        if comment.is_line() {
            text.push('\n');
        }
    }
    text.push_str(ctx.source_range(arguments));
    if !has_parentheses {
        text.push_str("()");
    }
    let mut fix = fixer.new_fix_with_capacity(2);
    fix.push(fixer.delete_range(annotation.span));
    fix.push(fixer.insert_text_after(&callee, text));
    fix.with_message("Move the type arguments to the constructor")
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<ConsistentGenericConstructors>();
}
