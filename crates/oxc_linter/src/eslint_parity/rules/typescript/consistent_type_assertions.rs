use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{Expression, TSType},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        estree_nodes,
        typescript::{OperatorPrecedence, get_operator_precedence_for_node, is_const_type},
    },
    fixer::{RuleFix, RuleFixer},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct ConsistentTypeAssertions(Config);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
enum Style {
    /// `x as T`
    #[default]
    As,
    /// `<T>x`
    AngleBracket,
    /// No type assertions at all.
    Never,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
enum Literals {
    #[default]
    Allow,
    AllowAsParameter,
    Never,
}

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Config {
    /// Which syntax type assertions have to use.
    assertion_style: Style,
    /// Whether an array literal may be asserted.
    array_literal_type_assertions: Literals,
    /// Whether an object literal may be asserted.
    object_literal_type_assertions: Literals,
}

/// Whether TypeScript's `getOperatorPrecedence` puts the node around an assertion at the level of `as`
/// or above, so that `as` needs parentheses there.
fn binds_tight(parent: AstKind) -> bool {
    match parent {
        AstKind::BinaryExpression(_) => {
            get_operator_precedence_for_node(parent) >= OperatorPrecedence::Relational
        }
        AstKind::TSTypeAssertion(_)
        | AstKind::UnaryExpression(_)
        | AstKind::AwaitExpression(_)
        // TypeScript reads `import(x)` as a call
        | AstKind::CallExpression(_)
        | AstKind::ImportExpression(_)
        | AstKind::NewExpression(_)
        | AstKind::ComputedMemberExpression(_)
        | AstKind::TSAsExpression(_)
        | AstKind::TSSatisfiesExpression(_)
        | AstKind::PrivateInExpression(_)
        | AstKind::ArrayExpression(_)
        | AstKind::ArrowFunctionExpression(_) => true,
        _ => false,
    }
}

/// Text of an expression with the closest pair of parentheses around it, if there is one.
fn text_with_parentheses<'a>(expression: &Expression<'a>, ctx: &LintContext<'a>) -> &'a str {
    let mut expression = expression;
    while let Expression::ParenthesizedExpression(parentheses) = expression
        && matches!(parentheses.expression, Expression::ParenthesizedExpression(_))
    {
        expression = &parentheses.expression;
    }
    ctx.source_range(expression.span())
}

/// Whether an assertion is passed on right away, which `allow-as-parameter` accepts.
fn is_parameter(node: &AstNode, ctx: &LintContext) -> bool {
    let parent = estree_nodes::parent(node.id(), ctx);
    match parent.kind() {
        AstKind::NewExpression(_)
        | AstKind::CallExpression(_)
        | AstKind::ThrowStatement(_)
        | AstKind::AssignmentPattern(_)
        | AstKind::FormalParameter(_)
        | AstKind::AssignmentTargetWithDefault(_)
        | AstKind::AssignmentTargetPropertyIdentifier(_)
        | AstKind::JSXExpressionContainer(_) => true,
        AstKind::TemplateLiteral(_) => {
            matches!(ctx.nodes().parent_kind(parent.id()), AstKind::TaggedTemplateExpression(_))
        }
        _ => false,
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires one syntax for type assertions, and can ban them on object and array literals.
    ///
    /// ### Why is this bad?
    ///
    /// An assertion on a literal hides missing and extra properties that an annotation would find.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// const x = <T>y;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// const x = y as T;
    /// ```
    ConsistentTypeAssertions,
    typescript,
    style,
    fix_suggestion,
    config = Config,
    version = "1.100.0",
    short_description = "Enforce consistent usage of type assertions.",
);

impl Rule for ConsistentTypeAssertions {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(config.into_inner()))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let (span, expression, annotation, style) = match node.kind() {
            AstKind::TSAsExpression(assertion) => {
                (assertion.span, &assertion.expression, &assertion.type_annotation, Style::As)
            }
            AstKind::TSTypeAssertion(assertion) => (
                assertion.span,
                &assertion.expression,
                &assertion.type_annotation,
                Style::AngleBracket,
            ),
            _ => return,
        };
        let annotation = annotation.without_parenthesized();
        if self.0.assertion_style == style {
            self.check_literal(node, span, expression, annotation, ctx);
        } else {
            self.report_style(node, span, expression, annotation, ctx);
        }
    }
}

impl ConsistentTypeAssertions {
    /// Reports an assertion in the style that is not configured. Both forms of assertion call it.
    fn report_style<'a>(
        &self,
        node: &AstNode<'a>,
        span: Span,
        expression: &Expression<'a>,
        annotation: &TSType<'a>,
        ctx: &LintContext<'a>,
    ) {
        let cast = ctx.source_range(annotation.span());
        let message = match self.0.assertion_style {
            Style::Never if is_const_type(annotation) => return,
            Style::Never => "Do not use any type assertions.".to_string(),
            Style::As => format!("Use 'as {cast}' instead of '<{cast}>'."),
            Style::AngleBracket => format!("Use '<{cast}>' instead of 'as {cast}'."),
        };
        let diagnostic = OxcDiagnostic::warn(message).with_label(span);
        if self.0.assertion_style != Style::As {
            ctx.diagnostic(diagnostic);
            return;
        }
        ctx.diagnostic_with_fix(diagnostic, |fixer| {
            let expression = expression.without_parentheses();
            let code = ctx.source_range(expression.span());
            let precedence = get_operator_precedence_for_node(AstKind::from_expression(expression));
            let code = if precedence > OperatorPrecedence::Relational {
                code.to_string()
            } else {
                format!("({code})")
            };
            let text = format!("{code} as {cast}");
            let text = if binds_tight(ctx.nodes().parent_kind(node.id())) {
                format!("({text})")
            } else {
                text
            };
            fixer.replace(span, text)
        });
    }

    /// Reports an assertion on an object or an array literal.
    fn check_literal<'a>(
        &self,
        node: &AstNode<'a>,
        span: Span,
        expression: &Expression<'a>,
        annotation: &TSType<'a>,
        ctx: &LintContext<'a>,
    ) {
        if self.0.assertion_style == Style::Never {
            return;
        }
        let (allowed, kind) = match expression.without_parentheses() {
            Expression::ObjectExpression(_) => (self.0.object_literal_type_assertions, "Object"),
            Expression::ArrayExpression(_) => (self.0.array_literal_type_assertions, "Array"),
            _ => return,
        };
        if allowed == Literals::Allow
            || allowed == Literals::AllowAsParameter && is_parameter(node, ctx)
            || matches!(annotation, TSType::TSAnyKeyword(_) | TSType::TSUnknownKeyword(_))
            || is_const_type(annotation)
        {
            return;
        }
        let shape = if kind == "Object" { "{ ... }" } else { "[ ... ]" };
        let (target, list) = if kind == "Object" { ("T", "{ ... }") } else { ("T[]", "[ ... ]") };
        let message = format!("Always prefer const x: {target} = {list}.");
        let cast = ctx.source_range(annotation.span());
        let text = text_with_parentheses(expression, ctx);
        let mut suggestions: Vec<RuleFix> = Vec::with_capacity(2);
        let fixer = RuleFixer::new(crate::fixer::FixKind::Suggestion, ctx);
        if let AstKind::VariableDeclarator(declarator) = estree_nodes::parent(node.id(), ctx).kind()
            && declarator.type_annotation.is_none()
        {
            let mut fix = fixer.new_fix_with_capacity(2);
            fix.push(fixer.insert_text_after(&declarator.id.span(), format!(": {cast}")));
            fix.push(fixer.replace(span, text.to_string()));
            suggestions.push(fix.with_message(format!("Use const x: {cast} = {shape} instead.")));
        }
        let mut fix = fixer.new_fix_with_capacity(2);
        fix.push(fixer.replace(span, text.to_string()));
        fix.push(fixer.insert_text_after(&span, format!(" satisfies {cast}")));
        suggestions
            .push(fix.with_message(format!("Use const x = {shape} satisfies {cast} instead.")));
        ctx.diagnostic_with_suggestions(OxcDiagnostic::warn(message).with_label(span), suggestions);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<ConsistentTypeAssertions>();
}
