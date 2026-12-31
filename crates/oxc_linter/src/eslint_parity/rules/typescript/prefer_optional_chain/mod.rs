use rustc_hash::FxHashSet;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use oxc_ast::{
    AstKind,
    ast::{
        BinaryOperator, ConditionalExpression, Expression, IfStatement, LogicalExpression,
        LogicalOperator, Statement,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::GetSpan;
use oxc_type_aware::checker::TypeFlags;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        estree_nodes,
        type_utils::is_type_flag_set,
        typescript::{
            OperatorPrecedence, get_operator_precedence_for_node, skip_chain_expression,
            unparenthesized,
        },
    },
    rule::{DefaultRuleConfig, Rule},
};

use chain::{ChainAnalyzer, Place, optional_chain};
use compare_nodes::{Comparison, NodeComparer};
use operands::{Operand, gather_logical_operands, node_of};

mod chain;
mod compare_nodes;
mod operands;

const MESSAGE: &str =
    "Prefer using an optional chain expression instead, as it's more concise and easier to read.";
const SUGGESTION: &str = "Change to an optional chain.";

#[derive(Debug, Default, Clone, Deserialize)]
pub struct PreferOptionalChain(Box<Config>);

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
#[expect(clippy::struct_excessive_bools, reason = "the options of the original")]
pub struct Config {
    /// Whether to fix code whose type changes. This can break the build.
    allow_potentially_unsafe_fixes_that_modify_the_return_type_i_know_what_im_doing: bool,
    /// Whether to check `a && a.b` if `a` is `any`.
    check_any: bool,
    /// Whether to check `a && a.b` if `a` is a bigint.
    check_big_int: bool,
    /// Whether to check `a && a.b` if `a` is a boolean.
    check_boolean: bool,
    /// Whether to check `if (a) a.b();`.
    check_if_statements: bool,
    /// Whether to check `a && a.b` if `a` is a number.
    check_number: bool,
    /// Whether to check `a && a.b` if `a` is a string.
    check_string: bool,
    /// Whether to check `a && a.b` if `a` is `unknown`.
    check_unknown: bool,
    /// Whether to only check values that can be `null` or `undefined`.
    require_nullish: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            allow_potentially_unsafe_fixes_that_modify_the_return_type_i_know_what_im_doing: false,
            check_any: true,
            check_big_int: true,
            check_boolean: true,
            check_if_statements: false,
            check_number: true,
            check_string: true,
            check_unknown: true,
            require_nullish: false,
        }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires `a?.b` in place of `a && a.b`.
    ///
    /// ### Why is this bad?
    ///
    /// The longer form repeats the start of the chain in every part.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// user && user.address && user.address.city;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// user?.address?.city;
    /// ```
    PreferOptionalChain,
    typescript,
    style,
    fix_suggestion,
    tokens,
    types,
    config = Config,
    version = "1.100.0",
    short_description = "Enforce using concise optional chain expressions instead of chained logical ands, negated logical ors, or empty objects.",
);

impl Rule for PreferOptionalChain {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::error::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn to_configuration(&self) -> Option<Result<serde_json::Value, serde_json::Error>> {
        Some(serde_json::to_value(&self.0))
    }

    fn run_once(&self, ctx: &LintContext) {
        let mut check = Check {
            options: &self.0,
            comparer: NodeComparer::new(ctx),
            seen: FxHashSet::default(),
            ctx,
        };
        for node in ctx.nodes() {
            match node.kind() {
                AstKind::ConditionalExpression(it) => check.check_conditional(it),
                AstKind::IfStatement(it) if self.0.check_if_statements => check.check_if(it),
                AstKind::LogicalExpression(it) => {
                    if it.operator != LogicalOperator::Coalesce {
                        check.check_logical(it);
                    }
                    if it.operator != LogicalOperator::And {
                        check.check_empty_object(it);
                    }
                }
                _ => {}
            }
        }
    }
}

struct Check<'c, 'a> {
    options: &'c Config,
    comparer: NodeComparer<'c, 'a>,
    /// Logical expressions that a chain around them already covers.
    seen: FxHashSet<NodeId>,
    ctx: &'c LintContext<'a>,
}

fn is_undefined(node: &Expression<'_>) -> bool {
    matches!(unparenthesized(node), Expression::Identifier(it) if it.name == "undefined")
}

/// Whether the type of an operand has `null` or `undefined`.
fn has_nullish_type<'a>(node: &'a Expression<'a>, ctx: &LintContext<'a>) -> bool {
    is_type_flag_set(ctx.types().type_of(node), TypeFlags::Null | TypeFlags::Undefined)
}

impl<'a> Check<'_, 'a> {
    /// Checks `a == null ? undefined : a.b`.
    fn check_conditional(&self, node: &'a ConditionalExpression<'a>) {
        let Expression::BinaryExpression(test) = unparenthesized(&node.test) else { return };
        let is_nullish = |node: &Expression<'a>| {
            matches!(unparenthesized(node), Expression::NullLiteral(_)) || is_undefined(node)
        };
        let compared = if is_nullish(&test.right) {
            &test.left
        } else if is_nullish(&test.left) {
            &test.right
        } else {
            return;
        };
        let (nullish_branch, other_branch) = match test.operator {
            BinaryOperator::Equality => (&node.consequent, &node.alternate),
            BinaryOperator::Inequality => (&node.alternate, &node.consequent),
            _ => return,
        };
        if !is_undefined(nullish_branch) {
            return;
        }
        let chain = skip_chain_expression(unparenthesized(other_branch));
        let compared_node = node_of(compared);
        // The fix would lose the `!` of `a.b!`
        if matches!(chain, AstKind::TSNonNullExpression(_))
            || self.comparer.compare(compared_node, chain) != Comparison::Subset
            || self.options.require_nullish && !has_nullish_type(compared, self.ctx)
        {
            return;
        }
        let diagnostic = OxcDiagnostic::warn(MESSAGE).with_label(node.span);
        // So would every comment
        if !self.ctx.source_code().comments_in(node.span).is_empty() {
            self.ctx.diagnostic(diagnostic);
            return;
        }
        self.ctx.diagnostic_with_fix(diagnostic, |fixer| {
            fixer.replace(node.span, optional_chain(&[compared_node, chain], self.ctx).0)
        });
    }

    /// Checks `if (a) { a.b(); }`.
    fn check_if(&mut self, node: &'a IfStatement<'a>) {
        if node.alternate.is_some() {
            return;
        }
        let body = match &node.consequent {
            Statement::BlockStatement(it) if it.body.len() == 1 => &it.body[0],
            body => body,
        };
        let Statement::ExpressionStatement(body) = body else { return };
        let operator = LogicalOperator::And;
        let (logicals, operands) =
            gather_logical_operands(&node.test, operator, &body.expression, self.options, self.ctx);
        let chain: Option<Vec<_>> = operands
            .into_iter()
            .map(|operand| match operand {
                Operand::Valid(it) => Some(it),
                _ => None,
            })
            .collect();
        let Some(chain) = chain else { return };
        if self.analyzer(Place::If(node), operator).analyze(&chain, None) {
            self.seen.extend(logicals.iter().map(|it| it.node_id.get()));
        }
    }

    fn check_logical(&mut self, node: &'a LogicalExpression<'a>) {
        if self.seen.contains(&node.node_id.get()) {
            return;
        }
        let (logicals, operands) =
            gather_logical_operands(&node.left, node.operator, &node.right, self.options, self.ctx);
        self.seen.extend(logicals.iter().map(|it| it.node_id.get()));
        let analyzer = self.analyzer(Place::Logical(node.span), node.operator);
        let mut chain = vec![];
        for operand in operands {
            let last = match operand {
                Operand::Valid(it) => {
                    chain.push(it);
                    continue;
                }
                Operand::Last(it) => Some(it),
                Operand::Invalid => None,
            };
            analyzer.analyze(&chain, last);
            chain.clear();
        }
        analyzer.analyze(&chain, None);
    }

    fn analyzer(&self, place: Place<'a>, operator: LogicalOperator) -> ChainAnalyzer<'_, 'a> {
        ChainAnalyzer {
            place,
            operator,
            options: self.options,
            comparer: &self.comparer,
            ctx: self.ctx,
        }
    }

    /// Checks `(a || {}).b`.
    fn check_empty_object(&self, node: &'a LogicalExpression<'a>) {
        let is_empty = matches!(
            unparenthesized(&node.right),
            Expression::ObjectExpression(it) if it.properties.is_empty()
        );
        if !is_empty {
            return;
        }
        let member = estree_nodes::parent(node.node_id.get(), self.ctx).kind();
        let (is_optional, property) = match member {
            AstKind::StaticMemberExpression(it) => {
                (it.optional, self.ctx.source_range(it.property.span).to_string())
            }
            AstKind::PrivateFieldExpression(it) => {
                (it.optional, self.ctx.source_range(it.field.span).to_string())
            }
            AstKind::ComputedMemberExpression(it) => {
                let property = unparenthesized(&it.expression).span();
                (it.optional, format!("[{}]", self.ctx.source_range(property)))
            }
            _ => return,
        };
        if is_optional || self.options.require_nullish && !has_nullish_type(&node.left, self.ctx) {
            return;
        }
        let left = unparenthesized(&node.left);
        // The original asks TypeScript here, which has other groups than its own list
        let needs_parentheses = match left {
            Expression::ArrowFunctionExpression(_) | Expression::ImportExpression(_) => false,
            left => {
                get_operator_precedence_for_node(AstKind::from_expression(left))
                    < OperatorPrecedence::LeftHandSide
            }
        };
        let text = self.ctx.source_range(left.span());
        let text = if needs_parentheses { format!("({text})") } else { text.to_string() };
        self.ctx.diagnostic_with_suggestion(
            OxcDiagnostic::warn(MESSAGE).with_label(member.span()),
            |fixer| {
                fixer.replace(member.span(), format!("{text}?.{property}")).with_message(SUGGESTION)
            },
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<PreferOptionalChain>();
}
