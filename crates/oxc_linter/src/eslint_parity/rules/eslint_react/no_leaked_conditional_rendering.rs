use rustc_hash::FxHashSet;

use oxc_ast::{AstKind, ast::Expression};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;
use oxc_syntax::operator::{LogicalOperator, UnaryOperator};

use crate::{
    AstNode,
    context::{ContextHost, LintContext},
    eslint_parity::utils::{
        eslint_react::Settings,
        eslint_react_types::is_safe_condition,
        static_value::{Value, static_value},
        typescript::{constrained_type_of, unparenthesized},
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoLeakedConditionalRendering;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `value && <Element />` where React can show the value itself.
    ///
    /// ### Why is this bad?
    ///
    /// If `value` is `0` or `NaN`, the page shows `0` or `NaN` instead of nothing.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```tsx
    /// function Inbox({ count }: { count: number }) {
    ///   return <div>{count && <Badge />}</div>;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```tsx
    /// function Inbox({ count }: { count: number }) {
    ///   return <div>{count > 0 && <Badge />}</div>;
    /// }
    /// ```
    NoLeakedConditionalRendering,
    eslint_react,
    suspicious,
    types,
    alias = "x-no-leaked-conditional-rendering",
    version = "1.100.0",
    short_description = "Disallow values on the left of `&&` that React can show.",
);

impl Rule for NoLeakedConditionalRendering {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXExpressionContainer(it) = node.kind() else { return };
        let Some(expression) = it.expression.as_expression() else { return };
        // React 18 stopped showing empty texts
        let mut search = Search { ctx, is_empty_text_safe: None, seen: FxHashSet::default() };
        if let Some(leaked) = search.find(expression) {
            let span = leaked.span();
            let message = format!(
                "Potential leaked value {} that might cause unintentionally rendered values or rendering crashes.",
                ctx.source_range(span)
            );
            ctx.diagnostic(OxcDiagnostic::warn(message).with_label(span));
        }
    }

    fn should_run(&self, ctx: &ContextHost) -> bool {
        ctx.source_text().contains("&&")
    }
}

struct Search<'c, 'a> {
    ctx: &'c LintContext<'a>,
    is_empty_text_safe: Option<bool>,
    /// Names whose value the search already followed.
    seen: FxHashSet<&'a str>,
}

impl<'a> Search<'_, 'a> {
    /// The first value that React can show.
    fn find(&mut self, node: &'a Expression<'a>) -> Option<&'a Expression<'a>> {
        match unparenthesized(node) {
            Expression::TSAsExpression(it) => self.find(&it.expression),
            Expression::TSSatisfiesExpression(it) => self.find(&it.expression),
            Expression::TSTypeAssertion(it) => self.find(&it.expression),
            Expression::TSNonNullExpression(it) => self.find(&it.expression),
            Expression::TSInstantiationExpression(it) => self.find(&it.expression),
            Expression::LogicalExpression(it) if it.operator == LogicalOperator::And => {
                let left = unparenthesized(&it.left);
                if self.is_safe(left) { self.find(&it.right) } else { Some(left) }
            }
            Expression::ConditionalExpression(it) => {
                self.find(&it.consequent).or_else(|| self.find(&it.alternate))
            }
            Expression::Identifier(it) => {
                let name = it.name.as_str();
                if !self.seen.insert(name) {
                    return None;
                }
                let ctx = self.ctx;
                let scopes = ctx.scope_manager();
                let variable =
                    scopes.variable_by_name(scopes.scope_of(it.node_id.get(), ctx), name)?;
                let definition = scopes.variables[variable].defs.first()?;
                match ctx.nodes().kind(definition.node) {
                    AstKind::VariableDeclarator(it) => self.find(it.init.as_ref()?),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    fn is_safe(&mut self, left: &'a Expression<'a>) -> bool {
        match left {
            // Always a boolean
            Expression::UnaryExpression(it) if it.operator == UnaryOperator::LogicalNot => {
                return true;
            }
            Expression::Identifier(it) if it.name == "NaN" => return false,
            _ => {}
        }
        // The original also stops at the text `'NaN'`
        if matches!(static_value(left, self.ctx), Some(Value::String(text)) if text == "NaN") {
            return false;
        }
        let ctx = self.ctx;
        let is_empty_text_safe = *self
            .is_empty_text_safe
            .get_or_insert_with(|| !Settings::from_context(ctx).is_react_below(18));
        is_safe_condition(constrained_type_of(ctx.types(), left), is_empty_text_safe)
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoLeakedConditionalRendering>();
}
