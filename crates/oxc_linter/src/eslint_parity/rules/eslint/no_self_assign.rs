use cow_utils::CowUtils;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{
        ArrayExpressionElement, AssignmentTarget, AssignmentTargetProperty, Expression,
        MemberExpression, ObjectPropertyKind,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};
use oxc_syntax::operator::AssignmentOperator;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::{
        source_code::is_whitespace,
        utils::{
            ast_utils::get_static_property_name,
            same_reference::{Keys, Side, is_same_reference},
        },
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct NoSelfAssign {
    /// Whether to compare properties too, such as `a.b = a.b`.
    props: bool,
}

impl Default for NoSelfAssign {
    fn default() -> Self {
        Self { props: true }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows assignments where both sides are the same.
    ///
    /// ### Why is this bad?
    ///
    /// They change nothing, and are often left over from a refactoring.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// foo = foo;
    /// [a, b] = [a, b];
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// foo = bar;
    /// [a, b] = [b, a];
    /// ```
    NoSelfAssign,
    eslint,
    correctness,
    config = NoSelfAssign,
    version = "1.100.0",
    short_description = "Disallow assignments where both sides are exactly the same.",
);

/// The member expression that an expression is, `astUtils.skipChainExpression`.
fn as_member<'e, 'a>(expression: &'e Expression<'a>) -> Option<&'e MemberExpression<'a>> {
    match expression.without_parentheses() {
        Expression::ChainExpression(chain) => chain.expression.as_member_expression(),
        expression => expression.as_member_expression(),
    }
}

/// What a pattern of an assignment is in ESTree.
#[derive(Clone, Copy)]
enum Target<'t, 'a> {
    Plain(&'t AssignmentTarget<'a>),
    Rest(&'t AssignmentTarget<'a>),
}

/// What the other side is in ESTree.
#[derive(Clone, Copy)]
enum Source<'t, 'a> {
    Plain(&'t Expression<'a>),
    Spread(&'t Expression<'a>),
}

struct Checker<'c, 'a> {
    props: bool,
    ctx: &'c LintContext<'a>,
}

impl<'a> Checker<'_, 'a> {
    fn report(&self, span: Span) {
        let name = self.ctx.source_range(span).cow_replace(is_whitespace, "");
        self.ctx.diagnostic(
            OxcDiagnostic::warn(format!("'{name}' is assigned to itself.")).with_label(span),
        );
    }

    /// `eachSelfAssignment`.
    fn check(&self, left: Target<'_, 'a>, right: Source<'_, 'a>) {
        let ((Target::Plain(left), Source::Plain(right))
        | (Target::Rest(left), Source::Spread(right))) = (left, right)
        else {
            return;
        };
        let value = right.without_parentheses();
        match (left, value) {
            (AssignmentTarget::AssignmentTargetIdentifier(left), Expression::Identifier(id)) => {
                if left.name == id.name {
                    self.report(id.span);
                }
                return;
            }
            (AssignmentTarget::ArrayAssignmentTarget(left), Expression::ArrayExpression(right)) => {
                let length = left.elements.len() + usize::from(left.rest.is_some());
                for index in 0..length.min(right.elements.len()) {
                    let element = &right.elements[index];
                    let target = if let Some(target) = left.elements.get(index) {
                        // A hole and a target with a default value match nothing
                        target.as_assignment_target().map(Target::Plain)
                    } else {
                        // `[...a] = [...a, 1]` changes `a`
                        if index < right.elements.len() - 1 {
                            break;
                        }
                        left.rest.as_ref().map(|rest| Target::Rest(&rest.target))
                    };
                    let source = match element {
                        ArrayExpressionElement::SpreadElement(spread) => {
                            Some(Source::Spread(&spread.argument))
                        }
                        element => element.as_expression().map(Source::Plain),
                    };
                    if let (Some(target), Some(source)) = (target, source) {
                        self.check(target, source);
                    }
                    // The places behind a spread are not known
                    if matches!(element, ArrayExpressionElement::SpreadElement(_)) {
                        break;
                    }
                }
                return;
            }
            (
                AssignmentTarget::ObjectAssignmentTarget(left),
                Expression::ObjectExpression(right),
            ) => {
                // Properties before the last spread can be overwritten by it
                let start = right
                    .properties
                    .iter()
                    .rposition(|property| matches!(property, ObjectPropertyKind::SpreadProperty(_)))
                    .unwrap_or_default();
                for target in &left.properties {
                    for source in &right.properties[start..] {
                        self.check_property(target, source);
                    }
                }
                return;
            }
            _ => {}
        }
        if self.props
            && let Some(left) = left.as_member_expression()
            && let Some(member) = as_member(value)
            && is_same_reference(Side::Member(left), Side::Member(member), Keys::ByName)
        {
            self.report(value.span());
        }
    }

    fn check_property(&self, left: &AssignmentTargetProperty<'a>, right: &ObjectPropertyKind<'a>) {
        // Methods and accessors are no `init` properties without `method`
        let ObjectPropertyKind::ObjectProperty(right) = right else { return };
        let Some(right_name) = get_static_property_name(&right.key) else { return };
        match left {
            AssignmentTargetProperty::AssignmentTargetPropertyIdentifier(left) => {
                if left.binding.name == right_name.as_str()
                    && left.init.is_none()
                    && let Expression::Identifier(id) = right.value.without_parentheses()
                    && left.binding.name == id.name
                {
                    self.report(id.span);
                }
            }
            AssignmentTargetProperty::AssignmentTargetPropertyProperty(left) => {
                if get_static_property_name(&left.name).is_some_and(|name| name == right_name)
                    && let Some(target) = left.binding.as_assignment_target()
                {
                    self.check(Target::Plain(target), Source::Plain(&right.value));
                }
            }
        }
    }
}

impl Rule for NoSelfAssign {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::AssignmentExpression(assignment) = node.kind() else { return };
        if matches!(
            assignment.operator,
            AssignmentOperator::Assign
                | AssignmentOperator::LogicalAnd
                | AssignmentOperator::LogicalOr
                | AssignmentOperator::LogicalNullish
        ) {
            let checker = Checker { props: self.props, ctx };
            checker.check(Target::Plain(&assignment.left), Source::Plain(&assignment.right));
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoSelfAssign>();
}
