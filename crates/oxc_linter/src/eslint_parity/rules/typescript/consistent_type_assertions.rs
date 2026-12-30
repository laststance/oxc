use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{ChainElement, Expression, TSType, TSTypeName},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};
use oxc_syntax::operator::{AssignmentOperator, BinaryOperator, LogicalOperator};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::estree_nodes,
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

/// `OperatorPrecedence` of typescript-eslint, with the levels that this rule meets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Precedence(i8);

impl Precedence {
    const INVALID: Self = Self(-1);
    const COMMA: Self = Self(0);
    const SPREAD: Self = Self(1);
    const YIELD: Self = Self(2);
    const ASSIGNMENT: Self = Self(3);
    const CONDITIONAL: Self = Self(4);
    const LOGICAL_OR: Self = Self(5);
    const LOGICAL_AND: Self = Self(6);
    const BITWISE_OR: Self = Self(7);
    const BITWISE_XOR: Self = Self(8);
    const BITWISE_AND: Self = Self(9);
    const EQUALITY: Self = Self(10);
    const RELATIONAL: Self = Self(11);
    const SHIFT: Self = Self(12);
    const ADDITIVE: Self = Self(13);
    const MULTIPLICATIVE: Self = Self(14);
    const EXPONENTIATION: Self = Self(15);
    const UNARY: Self = Self(16);
    const UPDATE: Self = Self(17);
    const LEFT_HAND_SIDE: Self = Self(18);
    const MEMBER: Self = Self(19);
    const PRIMARY: Self = Self(20);
}

/// Precedence of a binary operator, as the original's `getOperatorPrecedence` numbers it.
fn binary_precedence(operator: BinaryOperator) -> Precedence {
    use BinaryOperator as Op;
    match operator {
        Op::Subtraction | Op::Addition => Precedence::ADDITIVE,
        Op::Equality | Op::Inequality | Op::StrictEquality | Op::StrictInequality => {
            Precedence::EQUALITY
        }
        Op::Multiplication | Op::Division | Op::Remainder => Precedence::MULTIPLICATIVE,
        Op::Exponential => Precedence::EXPONENTIATION,
        Op::BitwiseAnd => Precedence::BITWISE_AND,
        Op::BitwiseXOR => Precedence::BITWISE_XOR,
        Op::BitwiseOR => Precedence::BITWISE_OR,
        Op::LessThan
        | Op::LessEqualThan
        | Op::GreaterThan
        | Op::GreaterEqualThan
        | Op::In
        | Op::Instanceof => Precedence::RELATIONAL,
        Op::ShiftLeft | Op::ShiftRight | Op::ShiftRightZeroFill => Precedence::SHIFT,
    }
}

/// Precedence of a logical operator, on the same scale as [`binary_precedence`].
fn logical_precedence(operator: LogicalOperator) -> Precedence {
    match operator {
        LogicalOperator::Or => Precedence::LOGICAL_OR,
        LogicalOperator::And => Precedence::LOGICAL_AND,
        // `??` shares its level with the conditional operator
        LogicalOperator::Coalesce => Precedence::CONDITIONAL,
    }
}

/// `getOperatorPrecedenceForNode` of typescript-eslint.
fn expression_precedence(expression: &Expression) -> Precedence {
    match expression.without_parentheses() {
        Expression::YieldExpression(_) | Expression::ArrowFunctionExpression(_) => {
            Precedence::YIELD
        }
        Expression::ConditionalExpression(_) => Precedence::CONDITIONAL,
        Expression::SequenceExpression(_) => Precedence::COMMA,
        Expression::AssignmentExpression(assignment) => {
            if assignment.operator == AssignmentOperator::Assign {
                // The original has no precedence for a plain `=`
                Precedence::INVALID
            } else {
                Precedence::ASSIGNMENT
            }
        }
        // The original files `==` with the assignments
        Expression::BinaryExpression(binary) if binary.operator == BinaryOperator::Equality => {
            Precedence::ASSIGNMENT
        }
        Expression::BinaryExpression(binary) => binary_precedence(binary.operator),
        Expression::LogicalExpression(logical) => logical_precedence(logical.operator),
        Expression::TSTypeAssertion(_)
        | Expression::TSNonNullExpression(_)
        | Expression::UnaryExpression(_)
        | Expression::AwaitExpression(_) => Precedence::UNARY,
        Expression::UpdateExpression(update) => {
            if update.prefix {
                Precedence::UNARY
            } else {
                Precedence::UPDATE
            }
        }
        Expression::ChainExpression(chain) => match &chain.expression {
            ChainElement::CallExpression(_) => Precedence::LEFT_HAND_SIDE,
            ChainElement::TSNonNullExpression(_) => Precedence::UNARY,
            _ => Precedence::MEMBER,
        },
        Expression::CallExpression(_) => Precedence::LEFT_HAND_SIDE,
        Expression::NewExpression(new) => {
            if new.arguments.is_empty() {
                Precedence::LEFT_HAND_SIDE
            } else {
                Precedence::MEMBER
            }
        }
        Expression::TaggedTemplateExpression(_)
        | Expression::ComputedMemberExpression(_)
        | Expression::StaticMemberExpression(_)
        | Expression::PrivateFieldExpression(_)
        | Expression::ImportMeta(_)
        | Expression::NewTarget(_) => Precedence::MEMBER,
        Expression::TSAsExpression(_) | Expression::PrivateInExpression(_) => {
            Precedence::RELATIONAL
        }
        Expression::ThisExpression(_)
        | Expression::Super(_)
        | Expression::Identifier(_)
        | Expression::BooleanLiteral(_)
        | Expression::NullLiteral(_)
        | Expression::NumericLiteral(_)
        | Expression::BigIntLiteral(_)
        | Expression::RegExpLiteral(_)
        | Expression::StringLiteral(_)
        | Expression::ArrayExpression(_)
        | Expression::ObjectExpression(_)
        | Expression::FunctionExpression(_)
        | Expression::ClassExpression(_)
        | Expression::TemplateLiteral(_)
        | Expression::JSXElement(_)
        | Expression::JSXFragment(_) => Precedence::PRIMARY,
        _ => Precedence::INVALID,
    }
}

/// `getOperatorPrecedence` of the TypeScript node around an assertion that has no parentheses.
fn parent_precedence(node: &AstNode, ctx: &LintContext) -> Precedence {
    let parent = ctx.nodes().parent_node(node.id());
    match parent.kind() {
        // A spread in an object is another node than in an array or a call
        AstKind::SpreadElement(_) => {
            if matches!(ctx.nodes().parent_kind(parent.id()), AstKind::ObjectExpression(_)) {
                Precedence::INVALID
            } else {
                Precedence::SPREAD
            }
        }
        AstKind::YieldExpression(_) => Precedence::YIELD,
        AstKind::ConditionalExpression(_) => Precedence::CONDITIONAL,
        AstKind::AssignmentExpression(_) | AstKind::AssignmentTargetWithDefault(_) => {
            Precedence::ASSIGNMENT
        }
        AstKind::SequenceExpression(_) => Precedence::COMMA,
        AstKind::BinaryExpression(binary) => binary_precedence(binary.operator),
        AstKind::LogicalExpression(logical) => logical_precedence(logical.operator),
        AstKind::TSTypeAssertion(_)
        | AstKind::TSNonNullExpression(_)
        | AstKind::UnaryExpression(_)
        | AstKind::AwaitExpression(_) => Precedence::UNARY,
        AstKind::UpdateExpression(update) => {
            if update.prefix {
                Precedence::UNARY
            } else {
                Precedence::UPDATE
            }
        }
        // TypeScript reads `import(x)` as a call
        AstKind::CallExpression(_) | AstKind::ImportExpression(_) => Precedence::LEFT_HAND_SIDE,
        AstKind::NewExpression(new) => {
            if new.arguments.is_empty() {
                Precedence::LEFT_HAND_SIDE
            } else {
                Precedence::MEMBER
            }
        }
        AstKind::TaggedTemplateExpression(_)
        | AstKind::ComputedMemberExpression(_)
        | AstKind::StaticMemberExpression(_)
        | AstKind::PrivateFieldExpression(_) => Precedence::MEMBER,
        AstKind::TSAsExpression(_)
        | AstKind::TSSatisfiesExpression(_)
        | AstKind::PrivateInExpression(_) => Precedence::RELATIONAL,
        AstKind::ArrayExpression(_) | AstKind::ArrowFunctionExpression(_) => Precedence::PRIMARY,
        _ => Precedence::INVALID,
    }
}

/// Whether a type is the `const` of `as const`.
fn is_const(node: &TSType) -> bool {
    matches!(
        node,
        TSType::TSTypeReference(reference) if matches!(
            &reference.type_name,
            TSTypeName::IdentifierReference(name) if name.name == "const"
        )
    )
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
            Style::Never if is_const(annotation) => return,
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
            let code = if expression_precedence(expression) > Precedence::RELATIONAL {
                code.to_string()
            } else {
                format!("({code})")
            };
            let text = format!("{code} as {cast}");
            let is_parenthesized =
                matches!(ctx.nodes().parent_kind(node.id()), AstKind::ParenthesizedExpression(_));
            let text = if is_parenthesized || Precedence::RELATIONAL > parent_precedence(node, ctx)
            {
                text
            } else {
                format!("({text})")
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
            || is_const(annotation)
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
