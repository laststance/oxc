//! The core `no-magic-numbers`, which both versions of the rule call.

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::estree_nodes::{self},
};
use oxc_ast::{
    AstKind,
    ast::{Argument, Expression, PropertyDefinitionType, VariableDeclarationKind},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_semantic::NodeId;
use oxc_span::GetSpan;
use oxc_syntax::operator::UnaryOperator;

/// Options of the core `no-magic-numbers`.
#[derive(Debug, Default, Clone)]
pub struct MagicNumberOptions {
    pub detect_objects: bool,
    pub enforce_const: bool,
    pub ignore: Vec<MagicNumber>,
    pub ignore_array_indexes: bool,
    pub ignore_default_values: bool,
    pub ignore_class_field_initial_values: bool,
    pub ignore_enums: bool,
    pub ignore_numeric_literal_types: bool,
    pub ignore_readonly_class_properties: bool,
    pub ignore_type_indexes: bool,
}

/// The value of a number or bigint literal, with the sign that stands in front of it.
#[derive(Debug, Clone, PartialEq)]
pub enum MagicNumber {
    Number(f64),
    /// Whether it is below zero, and its digits in base 10.
    BigInt(bool, String),
}

impl MagicNumber {
    /// Reads an entry of the `ignore` option, such as `1` or `"-1n"`.
    pub fn from_option(value: &serde_json::Value) -> Option<Self> {
        if let Some(number) = value.as_f64() {
            return Some(Self::Number(number));
        }
        let digits = value.as_str()?.strip_suffix('n')?;
        let (is_negative, digits) = match digits.strip_prefix('-') {
            Some(digits) => (true, digits),
            None => (false, digits.strip_prefix('+').unwrap_or(digits)),
        };
        if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        Some(Self::bigint(is_negative, digits))
    }

    fn bigint(is_negative: bool, digits: &str) -> Self {
        // `-0n` is `0n`
        Self::BigInt(is_negative && digits != "0", digits.to_string())
    }

    /// The literal, negated if asked.
    pub fn of_literal(literal: AstKind, negate: bool) -> Option<Self> {
        match literal {
            AstKind::NumericLiteral(literal) => {
                Some(Self::Number(if negate { -literal.value } else { literal.value }))
            }
            AstKind::BigIntLiteral(literal) => Some(Self::bigint(negate, &literal.value)),
            _ => None,
        }
    }

    /// Whether the value can be the index of an array.
    fn is_array_index(&self) -> bool {
        const MAX_ARRAY_LENGTH: u64 = 4_294_967_295;
        match self {
            #[expect(clippy::cast_precision_loss, reason = "the constant is exact")]
            Self::Number(value) => {
                value.fract() == 0.0 && *value >= 0.0 && *value < MAX_ARRAY_LENGTH as f64
            }
            Self::BigInt(is_negative, digits) => {
                !is_negative && digits.parse::<u64>().is_ok_and(|value| value < MAX_ARRAY_LENGTH)
            }
        }
    }
}

/// Closest node around that is no union or intersection type.
pub fn outside_unions<'c, 'a>(node: NodeId, ctx: &'c LintContext<'a>) -> &'c AstNode<'a> {
    let mut parent = estree_nodes::parent(node, ctx);
    while matches!(parent.kind(), AstKind::TSUnionType(_) | AstKind::TSIntersectionType(_)) {
        parent = estree_nodes::parent(parent.id(), ctx);
    }
    parent
}

/// Whether a number is the default of a rest parameter, `f(...a = 1)`. It does not compile, and
/// typescript-estree drops it. `[...a = 1]` keeps its default there.
pub fn is_rest_parameter_default(node: &AstNode, ctx: &LintContext) -> bool {
    let mut around = ctx.nodes().ancestor_kinds(node.id());
    matches!(around.next(), Some(AstKind::AssignmentPattern(_)))
        && matches!(around.next(), Some(AstKind::BindingRestElement(_)))
        && matches!(around.next(), Some(AstKind::FormalParameterRest(_)))
}

/// `no-magic-numbers`: reports a number that has no name.
///
/// @param `node` - A `NumericLiteral` or `BigIntLiteral`.
pub fn check_magic_number(node: &AstNode, options: &MagicNumberOptions, ctx: &LintContext) {
    if is_rest_parameter_default(node, ctx) {
        return;
    }
    let mut full = node;
    let mut parent = estree_nodes::parent(node.id(), ctx);
    let mut sign = "";
    if let AstKind::UnaryExpression(unary) = parent.kind()
        && matches!(unary.operator, UnaryOperator::UnaryNegation | UnaryOperator::UnaryPlus)
    {
        sign = unary.operator.as_str();
        full = parent;
        parent = estree_nodes::parent(full.id(), ctx);
    }
    let Some(value) = MagicNumber::of_literal(node.kind(), sign == "-") else { return };
    if options.ignore.contains(&value) {
        return;
    }
    let span = full.span();
    let is_full = |expression: &Expression| expression.without_parentheses().span() == span;
    let is_ignored = match parent.kind() {
        AstKind::FormalParameter(param) => {
            options.ignore_default_values && param.initializer.as_deref().is_some_and(is_full)
        }
        AstKind::AssignmentPattern(pattern) => {
            options.ignore_default_values && is_full(&pattern.right)
        }
        AstKind::AssignmentTargetWithDefault(target) => {
            options.ignore_default_values && is_full(&target.init)
        }
        AstKind::AssignmentTargetPropertyIdentifier(property) => {
            options.ignore_default_values && property.init.as_ref().is_some_and(is_full)
        }
        AstKind::PropertyDefinition(property)
            if property.r#type == PropertyDefinitionType::PropertyDefinition =>
        {
            (options.ignore_class_field_initial_values
                && property.value.as_ref().is_some_and(is_full))
                || (options.ignore_readonly_class_properties && property.readonly)
        }
        AstKind::TSEnumMember(_) => options.ignore_enums,
        AstKind::CallExpression(call) => {
            call.arguments.get(1).and_then(Argument::as_expression).is_some_and(is_full)
                && is_parse_int(&call.callee)
        }
        AstKind::JSXExpressionContainer(_)
        | AstKind::JSXSpreadChild(_)
        | AstKind::JSXSpreadAttribute(_) => true,
        AstKind::ComputedMemberExpression(member) => {
            options.ignore_array_indexes && is_full(&member.expression) && value.is_array_index()
        }
        _ => false,
    };
    if is_ignored
        || (options.ignore_numeric_literal_types && is_in_type_alias(parent, ctx))
        || (options.ignore_type_indexes
            && matches!(outside_unions(parent.id(), ctx).kind(), AstKind::TSIndexedAccessType(_)))
    {
        return;
    }
    let report = |message: String| {
        ctx.diagnostic(OxcDiagnostic::warn(message).with_label(span));
    };
    if matches!(parent.kind(), AstKind::VariableDeclarator(_)) {
        let is_const = matches!(
            ctx.nodes().parent_kind(parent.id()),
            AstKind::VariableDeclaration(declaration)
                if declaration.kind == VariableDeclarationKind::Const
        );
        if options.enforce_const && !is_const {
            report("Number constants declarations must use 'const'.".to_string());
        }
        return;
    }
    let is_allowed_parent = !options.detect_objects
        && match parent.kind() {
            AstKind::ObjectExpression(_)
            | AstKind::ObjectProperty(_)
            | AstKind::ObjectMethodProperty(_)
            | AstKind::BindingProperty(_)
            | AstKind::AssignmentTargetPropertyProperty(_) => true,
            AstKind::AssignmentExpression(assignment) => !matches!(
                assignment.left,
                oxc_ast::ast::AssignmentTarget::AssignmentTargetIdentifier(_)
            ),
            _ => false,
        };
    if !is_allowed_parent {
        report(format!("No magic number: {sign}{}.", ctx.source_range(node.span())));
    }
}

/// Whether the parent of a number is a member of a type alias, also inside unions.
fn is_in_type_alias(parent: &AstNode, ctx: &LintContext) -> bool {
    let mut above = estree_nodes::parent(parent.id(), ctx);
    while matches!(above.kind(), AstKind::TSUnionType(_)) {
        above = estree_nodes::parent(above.id(), ctx);
    }
    matches!(above.kind(), AstKind::TSTypeAliasDeclaration(_))
}

/// Whether this is `parseInt` or `Number.parseInt`, whose second argument is a radix.
fn is_parse_int(callee: &Expression) -> bool {
    let callee = callee.without_parentheses();
    if let Expression::Identifier(id) = callee {
        return id.name == "parseInt";
    }
    let member = match callee {
        Expression::ChainExpression(chain) => chain.expression.as_member_expression(),
        _ => callee.as_member_expression(),
    };
    member.is_some_and(|member| {
        matches!(member.object().without_parentheses(), Expression::Identifier(id) if id.name == "Number")
            && member.static_property_name().is_some_and(|name| name == "parseInt")
    })
}
