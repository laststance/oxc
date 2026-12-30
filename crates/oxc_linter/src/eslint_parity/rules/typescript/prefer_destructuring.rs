use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use oxc_ast::{AstKind, ast::*};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};
use oxc_type_aware::{
    checker::{Checker, Type},
    core::P,
};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        ts_api_utils::get_well_known_symbol_property_of_type, type_utils::is_type_any_type,
        typescript::unparenthesized,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct PreferDestructuring(Box<Config>);

#[derive(Debug, Default, Clone, Serialize, JsonSchema)]
pub struct Config(Kinds, Enforcement);

/// Which assignments and declarations have to use a pattern.
#[derive(Debug, Clone, Copy, Serialize, JsonSchema)]
#[serde(rename_all = "PascalCase")]
pub struct Kinds {
    variable_declarator: Patterns,
    assignment_expression: Patterns,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Patterns {
    /// Whether to report `const a = b[0]`.
    array: bool,
    /// Whether to report `const a = b.a`.
    object: bool,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Enforcement {
    /// Whether to also report variables with a type annotation.
    enforce_for_declaration_with_type_annotation: bool,
    /// Whether to also report `const a = b.c`, where the names differ.
    enforce_for_renamed_properties: bool,
}

/// The first option as people write it: for both kinds of code at once, or for each.
#[derive(Deserialize)]
#[serde(untagged)]
enum KindsOption {
    Both(Patterns),
    Each {
        #[serde(rename = "VariableDeclarator")]
        variable_declarator: Option<Patterns>,
        #[serde(rename = "AssignmentExpression")]
        assignment_expression: Option<Patterns>,
    },
}

impl Default for Kinds {
    fn default() -> Self {
        let all = Patterns { array: true, object: true };
        Self { variable_declarator: all, assignment_expression: all }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires a pattern to take a value out of an array or object.
    ///
    /// Unlike the rule of ESLint, it knows types. `a[0]` is only an array access if `a` is iterable.
    ///
    /// ### Why is this bad?
    ///
    /// `const name = user.name` says the name twice.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// const name = user.name;
    ///
    /// declare const names: string[];
    /// const first = names[0];
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// const { name } = user;
    ///
    /// declare const names: string[];
    /// const [first] = names;
    ///
    /// declare const byIndex: { 0: string };
    /// const zero = byIndex[0];
    /// ```
    PreferDestructuring,
    typescript,
    style,
    fix,
    tokens,
    types,
    config = Config,
    version = "1.100.0",
    short_description = "Require destructuring from arrays and/or objects.",
);

impl Rule for PreferDestructuring {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::error::Error> {
        let mut options = match value {
            serde_json::Value::Array(options) => options.into_iter(),
            _ => vec![].into_iter(),
        };
        let kinds = options.next().map(parse_kinds).transpose()?.unwrap_or_default();
        let enforcement = options.next().map(serde_json::from_value).transpose()?;
        Ok(Self(Box::new(Config(kinds, enforcement.unwrap_or_default()))))
    }

    fn to_configuration(&self) -> Option<Result<serde_json::Value, serde_json::Error>> {
        Some(serde_json::to_value(&self.0))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            AstKind::AssignmentExpression(it) if it.operator == AssignmentOperator::Assign => {
                let name = match &it.left {
                    AssignmentTarget::AssignmentTargetIdentifier(it) => Some(it.name.as_str()),
                    _ => None,
                };
                self.check(it.span, name, unparenthesized(&it.right), None, ctx);
            }
            AstKind::VariableDeclarator(it) => {
                let Some(init) = &it.init else { return };
                let Config(_, options) = &*self.0;
                if it.type_annotation.is_some()
                    && !options.enforce_for_declaration_with_type_annotation
                {
                    return;
                }
                let name = it.id.get_identifier_name();
                let name = name.as_ref().map(oxc_str::Ident::as_str);
                self.check(it.span, name, unparenthesized(init), Some(it), ctx);
            }
            _ => {}
        }
    }
}

/// Reads the first option. A kind of code that it does not name is off.
fn parse_kinds(value: serde_json::Value) -> Result<Kinds, serde_json::Error> {
    Ok(match serde_json::from_value(value)? {
        KindsOption::Both(patterns) => {
            Kinds { variable_declarator: patterns, assignment_expression: patterns }
        }
        KindsOption::Each { variable_declarator, assignment_expression } => Kinds {
            variable_declarator: variable_declarator.unwrap_or_default(),
            assignment_expression: assignment_expression.unwrap_or_default(),
        },
    })
}

impl PreferDestructuring {
    /// Checks `name = value`, which `span` covers.
    fn check<'a>(
        &self,
        span: Span,
        name: Option<&str>,
        value: &'a Expression<'a>,
        variable: Option<&'a VariableDeclarator<'a>>,
        ctx: &LintContext<'a>,
    ) {
        let Config(kinds, options) = &*self.0;
        let patterns = if variable.is_some() {
            kinds.variable_declarator
        } else {
            kinds.assignment_expression
        };
        let report =
            |kind: &str| OxcDiagnostic::warn(format!("Use {kind} destructuring.")).with_label(span);
        let object = match value {
            Expression::StaticMemberExpression(it) => &it.object,
            Expression::ComputedMemberExpression(it) => &it.object,
            _ => return,
        };
        if matches!(object, Expression::Super(_)) {
            return;
        }
        let is_index = matches!(value, Expression::ComputedMemberExpression(it)
            if matches!(unparenthesized(&it.expression), Expression::NumericLiteral(it) if it.value.fract() == 0.0));
        if is_index {
            let types = ctx.types();
            let ty = types.type_of(object);
            if !is_any_or_iterable(&mut types.checker(), ty) {
                if options.enforce_for_renamed_properties && patterns.object {
                    ctx.diagnostic(report("object"));
                }
                return;
            }
        }
        // A pattern cannot declare a resource
        if variable.is_some_and(|it| is_resource(it, ctx)) {
            return;
        }
        if is_index {
            if patterns.array {
                ctx.diagnostic(report("array"));
            }
            return;
        }
        if !patterns.object {
            return;
        }
        let has_same_name = name.is_some_and(|name| match value {
            Expression::StaticMemberExpression(it) => it.property.name == name,
            Expression::ComputedMemberExpression(it) => {
                matches!(unparenthesized(&it.expression), Expression::StringLiteral(it) if it.value == name)
            }
            _ => false,
        });
        if !has_same_name && !options.enforce_for_renamed_properties {
            return;
        }
        let new_code = match (value, variable) {
            (Expression::StaticMemberExpression(it), Some(variable))
                if has_same_name && variable.type_annotation.is_none() =>
            {
                destructuring(variable, it, ctx)
            }
            _ => None,
        };
        match new_code {
            Some(code) => {
                ctx.diagnostic_with_fix(report("object"), |fixer| fixer.replace(span, code));
            }
            None => ctx.diagnostic(report("object")),
        }
    }
}

fn is_resource(variable: &VariableDeclarator<'_>, ctx: &LintContext<'_>) -> bool {
    matches!(ctx.nodes().parent_kind(variable.node_id.get()), AstKind::VariableDeclaration(it)
        if matches!(it.kind, VariableDeclarationKind::Using | VariableDeclarationKind::AwaitUsing))
}

/// `{ a } = b` for `a = b.a`, or `None` if that would lose a comment.
fn destructuring<'a>(
    variable: &VariableDeclarator<'a>,
    member: &'a StaticMemberExpression<'a>,
    ctx: &LintContext<'a>,
) -> Option<String> {
    let source = ctx.source_code();
    let object = unparenthesized(&member.object);
    if source.comments_in(variable.span).len() > source.comments_in(object.span()).len() {
        return None;
    }
    // ESLint does not know the nodes of TypeScript, so it adds parentheses to be safe
    let needs_parentheses = matches!(
        object,
        Expression::SequenceExpression(_)
            | Expression::TSAsExpression(_)
            | Expression::TSSatisfiesExpression(_)
            | Expression::TSTypeAssertion(_)
            | Expression::TSNonNullExpression(_)
            | Expression::TSInstantiationExpression(_)
    );
    let text = source.text_of(object.span());
    let name = member.property.name;
    Some(if needs_parentheses {
        format!("{{{name}}} = ({text})")
    } else {
        format!("{{{name}}} = {text}")
    })
}

fn is_any_or_iterable(checker: &mut Checker, ty: P<Type>) -> bool {
    if is_type_any_type(ty) {
        return true;
    }
    if ty.is_union() {
        return ty.types().iter().all(|part| is_any_or_iterable(checker, *part));
    }
    get_well_known_symbol_property_of_type(checker, ty, "iterator").is_some()
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<PreferDestructuring>();
}
