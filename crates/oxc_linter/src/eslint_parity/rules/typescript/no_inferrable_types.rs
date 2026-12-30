use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{
        AccessorPropertyType, Expression, FunctionType, PropertyDefinitionType, TSType,
        TSTypeAnnotation, TSTypeName, UnaryOperator,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct NoInferrableTypes(Config);

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
struct Config {
    /// Whether to ignore function parameters.
    ignore_parameters: bool,
    /// Whether to ignore class properties.
    ignore_properties: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows a type annotation on a variable, parameter or class property whose first value
    /// already gives the type.
    ///
    /// ### Why is this bad?
    ///
    /// TypeScript infers the same type, so the annotation only adds text to keep up to date.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// const count: number = 0;
    /// function greet(name: string = 'you') {}
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// const count = 0;
    /// function greet(name = 'you') {}
    /// ```
    NoInferrableTypes,
    typescript,
    style,
    tokens,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow type annotations that a literal value already gives.",
);

impl Rule for NoInferrableTypes {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(config.into_inner()))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            AstKind::VariableDeclarator(declarator) => {
                if let (Some(annotation), Some(init)) =
                    (&declarator.type_annotation, &declarator.init)
                {
                    // The original keeps the `!` of a variable
                    report(ctx, declarator.span, annotation, init, false);
                }
            }
            AstKind::Function(function) => {
                // ESTree has other node types for functions without a body
                if matches!(
                    function.r#type,
                    FunctionType::FunctionDeclaration | FunctionType::FunctionExpression
                ) {
                    self.check_parameters(&function.params, ctx);
                }
            }
            AstKind::ArrowFunctionExpression(arrow) => self.check_parameters(&arrow.params, ctx),
            AstKind::PropertyDefinition(property) => {
                if self.0.ignore_properties
                    || property.r#type == PropertyDefinitionType::TSAbstractPropertyDefinition
                    || property.readonly
                    || property.optional
                {
                    return;
                }
                if let (Some(annotation), Some(value)) =
                    (&property.type_annotation, &property.value)
                {
                    report(ctx, property.span, annotation, value, property.definite);
                }
            }
            AstKind::AccessorProperty(accessor) => {
                if self.0.ignore_properties
                    || accessor.r#type == AccessorPropertyType::TSAbstractAccessorProperty
                {
                    return;
                }
                if let (Some(annotation), Some(value)) =
                    (&accessor.type_annotation, &accessor.value)
                {
                    // The original keeps the `!` of an accessor
                    report(ctx, accessor.span, annotation, value, false);
                }
            }
            _ => {}
        }
    }
}

impl NoInferrableTypes {
    /// Reports each parameter whose default value gives its type.
    ///
    /// `run` calls it for every function that has a body.
    fn check_parameters<'a>(
        &self,
        params: &oxc_ast::ast::FormalParameters<'a>,
        ctx: &LintContext<'a>,
    ) {
        if self.0.ignore_parameters {
            return;
        }
        for parameter in &params.items {
            if let (Some(annotation), Some(init)) =
                (&parameter.type_annotation, &parameter.initializer)
            {
                // ESTree starts the pattern after decorators and modifiers
                let span = Span::new(parameter.pattern.span().start, parameter.span.end);
                report(ctx, span, annotation, init, parameter.optional);
            }
        }
    }
}

/// Reports the annotation if the value gives the same type.
///
/// @param span - What the report covers.
/// @param has_mark - Whether the `?` or `!` before the annotation goes away with it.
fn report<'a>(
    ctx: &LintContext<'a>,
    span: Span,
    annotation: &TSTypeAnnotation<'a>,
    value: &Expression<'a>,
    has_mark: bool,
) {
    let Some(type_name) = inferred_type(&annotation.type_annotation, value) else { return };
    let diagnostic = OxcDiagnostic::warn(format!(
        "Type {type_name} trivially inferred from a {type_name} literal, remove type annotation."
    ))
    .with_label(span);
    let annotation = annotation.span;
    if has_mark {
        ctx.diagnostic_with_fix(diagnostic, |fixer| {
            let mark =
                ctx.source_code().token_before(annotation.start).map(oxc_parser::Token::span);
            let mut fix = fixer.new_fix_with_capacity(2);
            if let Some(mark) = mark {
                fix.push(fixer.delete_range(mark));
            }
            fix.push(fixer.delete_range(annotation));
            fix.with_message("Remove the type annotation")
        });
    } else {
        ctx.diagnostic_with_fix(diagnostic, |fixer| fixer.delete_range(annotation));
    }
}

/// Name of the annotated type, if the value alone already has it.
fn inferred_type(annotation: &TSType, value: &Expression) -> Option<&'static str> {
    let value = value.without_parentheses();
    let (name, is_inferrable) = match annotation.without_parenthesized() {
        TSType::TSBigIntKeyword(_) => {
            let value = without_operator(value, &[UnaryOperator::UnaryNegation]);
            // Any literal counts here, as in the original
            ("bigint", is_call_of(value, "BigInt") || is_literal(value))
        }
        TSType::TSBooleanKeyword(_) => (
            "boolean",
            has_operator(value, UnaryOperator::LogicalNot)
                || is_call_of(value, "Boolean")
                || matches!(value, Expression::BooleanLiteral(_)),
        ),
        TSType::TSNumberKeyword(_) => {
            let value =
                without_operator(value, &[UnaryOperator::UnaryPlus, UnaryOperator::UnaryNegation]);
            (
                "number",
                is_name(value, "Infinity")
                    || is_name(value, "NaN")
                    || is_call_of(value, "Number")
                    || matches!(value, Expression::NumericLiteral(_)),
            )
        }
        TSType::TSNullKeyword(_) => ("null", matches!(value, Expression::NullLiteral(_))),
        TSType::TSStringKeyword(_) => (
            "string",
            is_call_of(value, "String")
                || matches!(value, Expression::StringLiteral(_) | Expression::TemplateLiteral(_)),
        ),
        TSType::TSSymbolKeyword(_) => ("symbol", is_call_of(value, "Symbol")),
        TSType::TSTypeReference(reference) => (
            "RegExp",
            matches!(&reference.type_name, TSTypeName::IdentifierReference(id) if id.name == "RegExp")
                && (matches!(value, Expression::RegExpLiteral(_))
                    || is_call_of(value, "RegExp")
                    || matches!(value, Expression::NewExpression(new)
                        if is_name(new.callee.without_parentheses(), "RegExp"))),
        ),
        TSType::TSUndefinedKeyword(_) => {
            ("undefined", has_operator(value, UnaryOperator::Void) || is_name(value, "undefined"))
        }
        _ => return None,
    };
    is_inferrable.then_some(name)
}

/// The argument of the value if it starts with one of the operators, or else the value itself.
fn without_operator<'b, 'a>(
    value: &'b Expression<'a>,
    operators: &[UnaryOperator],
) -> &'b Expression<'a> {
    match value {
        Expression::UnaryExpression(unary) if operators.contains(&unary.operator) => {
            unary.argument.without_parentheses()
        }
        _ => value,
    }
}

fn has_operator(value: &Expression, operator: UnaryOperator) -> bool {
    matches!(value, Expression::UnaryExpression(unary) if unary.operator == operator)
}

fn is_name(value: &Expression, name: &str) -> bool {
    matches!(value, Expression::Identifier(identifier) if identifier.name == name)
}

/// What ESTree calls a `Literal`.
fn is_literal(value: &Expression) -> bool {
    matches!(
        value,
        Expression::BooleanLiteral(_)
            | Expression::NullLiteral(_)
            | Expression::NumericLiteral(_)
            | Expression::BigIntLiteral(_)
            | Expression::RegExpLiteral(_)
            | Expression::StringLiteral(_)
    )
}

/// Whether the value calls a function by this plain name, also as `name?.()`.
fn is_call_of(value: &Expression, name: &str) -> bool {
    let call = match value {
        Expression::CallExpression(call) => call,
        Expression::ChainExpression(chain) => match &chain.expression {
            oxc_ast::ast::ChainElement::CallExpression(call) => call,
            _ => return false,
        },
        _ => return false,
    };
    is_name(call.callee.without_parentheses(), name)
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoInferrableTypes>();
}
