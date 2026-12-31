use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{AssignmentTarget, Expression, MemberExpression, VariableDeclarator},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::ast_utils::precedence_of,
    rule::{Rule, TupleRuleConfig},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct PreferDestructuring(Box<Config>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default)]
pub struct Config(Option<Types>, Renamed);

/// Which destructuring to ask for, for all places or for each kind of place.
#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
struct Types {
    array: Option<bool>,
    object: Option<bool>,
    #[serde(rename = "VariableDeclarator")]
    variable_declarator: Option<Kinds>,
    #[serde(rename = "AssignmentExpression")]
    assignment_expression: Option<Kinds>,
}

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
struct Kinds {
    array: bool,
    object: bool,
}

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct Renamed {
    /// Also report `const b = object.a`, where the names differ.
    enforce_for_renamed_properties: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires destructuring for a variable that takes one element or property.
    ///
    /// ### Why is this bad?
    ///
    /// Destructuring names the property once, and takes several of them in one statement.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// const foo = object.foo;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const { foo } = object;
    /// ```
    PreferDestructuring,
    eslint,
    style,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Require destructuring from arrays and/or objects.",
);

/// Where the value of a member goes.
struct Place<'c, 'a> {
    /// The name on the left, if it is a plain name.
    name: Option<&'c str>,
    span: Span,
    /// Set for a declaration, the only place that the fix handles.
    declarator: Option<&'c VariableDeclarator<'a>>,
}

/// Whether `[…]` holds a whole number.
fn is_array_index(member: &MemberExpression) -> bool {
    matches!(
        member,
        MemberExpression::ComputedMemberExpression(member) if matches!(
            member.expression.without_parentheses(),
            Expression::NumericLiteral(literal) if literal.value.fract() == 0.0
        )
    )
}

/// Whether the property and the variable have the same name.
fn has_same_name(member: &MemberExpression, name: &str) -> bool {
    match member {
        MemberExpression::StaticMemberExpression(member) => member.property.name == name,
        MemberExpression::ComputedMemberExpression(member) => matches!(
            member.expression.without_parentheses(),
            Expression::StringLiteral(literal) if literal.value.as_str() == Some(name)
        ),
        MemberExpression::PrivateFieldExpression(_) => false,
    }
}

impl PreferDestructuring {
    /// Whether the config asks for this destructuring in this place.
    fn kinds(&self, is_declaration: bool) -> Kinds {
        let Some(types) = self.0.0 else { return Kinds { array: true, object: true } };
        if types.array.is_some() || types.object.is_some() {
            return Kinds {
                array: types.array.unwrap_or_default(),
                object: types.object.unwrap_or_default(),
            };
        }
        let kinds =
            if is_declaration { types.variable_declarator } else { types.assignment_expression };
        kinds.unwrap_or_default()
    }

    fn check<'a>(&self, place: &Place<'_, 'a>, value: &Expression<'a>, ctx: &LintContext<'a>) {
        let value = value.without_parentheses();
        let Some(member) = value.as_member_expression() else { return };
        if matches!(member.object().without_parentheses(), Expression::Super(_))
            || matches!(member, MemberExpression::PrivateFieldExpression(_))
        {
            return;
        }
        let kinds = self.kinds(place.declarator.is_some());
        let report = |kind: &str| {
            OxcDiagnostic::warn(format!("Use {kind} destructuring.")).with_label(place.span)
        };
        if is_array_index(member) {
            if kinds.array {
                ctx.diagnostic(report("array"));
            }
            return;
        }
        let is_same_name = place.name.is_some_and(|name| has_same_name(member, name));
        if !kinds.object || !(self.0.1.enforce_for_renamed_properties || is_same_name) {
            return;
        }
        // Only `const a = object.a` is simple enough to rewrite
        let (Some(declarator), MemberExpression::StaticMemberExpression(member)) =
            (place.declarator, member)
        else {
            ctx.diagnostic(report("object"));
            return;
        };
        let object = member.object.without_parentheses();
        let comments = |span: Span| ctx.comments_range(span.start..span.end).count();
        // Only comments inside of the object survive the fix
        if !is_same_name || comments(declarator.span) > comments(object.span()) {
            ctx.diagnostic(report("object"));
            return;
        }
        ctx.diagnostic_with_fix(report("object"), |fixer| {
            let kind = ctx.nodes().get_node(object.node_id()).kind();
            let mut text = ctx.source_range(object.span()).to_string();
            // Anything looser than an assignment needs parentheses
            if precedence_of(kind) < 1 {
                text = format!("({text})");
            }
            fixer.replace(declarator.span, format!("{{{}}} = {text}", member.property.name))
        });
    }
}

impl Rule for PreferDestructuring {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<TupleRuleConfig<Self>>(value).map(TupleRuleConfig::into_inner)
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            AstKind::VariableDeclarator(declarator) => {
                let Some(value) = &declarator.init else { return };
                // `using` cannot destructure
                if matches!(
                    ctx.nodes().parent_kind(node.id()),
                    AstKind::VariableDeclaration(declaration) if declaration.kind.is_using()
                ) {
                    return;
                }
                let place = Place {
                    name: declarator.id.get_identifier_name().map(|name| name.as_str()),
                    span: declarator.span,
                    declarator: Some(declarator),
                };
                self.check(&place, value, ctx);
            }
            AstKind::AssignmentExpression(assignment) if assignment.operator.is_assign() => {
                let name = match &assignment.left {
                    AssignmentTarget::AssignmentTargetIdentifier(id) => Some(id.name.as_str()),
                    _ => None,
                };
                let place = Place { name, span: assignment.span, declarator: None };
                self.check(&place, &assignment.right, ctx);
            }
            _ => {}
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<PreferDestructuring>();
}
