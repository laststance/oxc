use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{Expression, Function, Statement, YieldExpression},
};
use oxc_ast_visit::Visit;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::ScopeFlags;
use oxc_span::GetSpan;

use crate::{
    context::LintContext,
    eslint_parity::utils::constant_expressions::is_constant,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct NoConstantCondition(NoConstantConditionConfig);

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct NoConstantConditionConfig {
    /// Which loops to check.
    check_loops: CheckLoops,
}

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(from = "CheckLoopsValue")]
#[schemars(with = "CheckLoopsValue")]
enum CheckLoops {
    All,
    #[default]
    AllExceptWhileTrue,
    None,
}

/// The values that the option takes. A boolean is the old form.
#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(untagged)]
enum CheckLoopsValue {
    Name(CheckLoopsName),
    Flag(bool),
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
enum CheckLoopsName {
    All,
    AllExceptWhileTrue,
    None,
}

impl From<CheckLoopsValue> for CheckLoops {
    fn from(value: CheckLoopsValue) -> Self {
        match value {
            CheckLoopsValue::Name(CheckLoopsName::All) | CheckLoopsValue::Flag(true) => Self::All,
            CheckLoopsValue::Name(CheckLoopsName::AllExceptWhileTrue) => Self::AllExceptWhileTrue,
            CheckLoopsValue::Name(CheckLoopsName::None) | CheckLoopsValue::Flag(false) => {
                Self::None
            }
        }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows a test that always gives the same answer, in `if`, `?:` and loops.
    ///
    /// ### Why is this bad?
    ///
    /// One branch can never run. It is most often what is left of debugging.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// if (false) { doSomething(); }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// if (x === 0) { doSomething(); }
    /// while (true) { if (done()) break; }
    /// ```
    NoConstantCondition,
    eslint,
    correctness,
    config = NoConstantConditionConfig,
    version = "1.100.0",
    short_description = "Disallow constant expressions in conditions.",
);

/// Finds a `yield` of the generator around a loop. A loop that yields can end from outside.
struct YieldFinder {
    found: bool,
}

impl<'a> Visit<'a> for YieldFinder {
    fn visit_yield_expression(&mut self, _: &YieldExpression<'a>) {
        self.found = true;
    }

    fn visit_function(&mut self, _: &Function<'a>, _: ScopeFlags) {}
}

fn report(test: &Expression, ctx: &LintContext) {
    ctx.diagnostic(
        OxcDiagnostic::warn("Unexpected constant condition.")
            .with_label(test.without_parentheses().span()),
    );
}

/// Whether the test of a loop is constant and no `yield` in the loop can stop it.
fn is_endless<'a>(
    test: &Expression<'a>,
    body: &Statement<'a>,
    update: Option<&Expression<'a>>,
    ctx: &LintContext<'a>,
) -> bool {
    if !is_constant(test, true, ctx) {
        return false;
    }
    let mut finder = YieldFinder { found: false };
    finder.visit_expression(test);
    finder.visit_statement(body);
    if let Some(update) = update {
        finder.visit_expression(update);
    }
    !finder.found
}

impl NoConstantCondition {
    /// The test to report once the loop ends.
    fn loop_test<'a>(
        &self,
        kind: AstKind<'a>,
        ctx: &LintContext<'a>,
    ) -> Option<&'a Expression<'a>> {
        let check_loops = self.0.check_loops;
        if matches!(check_loops, CheckLoops::None) {
            return None;
        }
        let (test, body, update) = match kind {
            AstKind::WhileStatement(statement) => {
                let is_while_true = matches!(check_loops, CheckLoops::AllExceptWhileTrue)
                    && matches!(
                        statement.test.without_parentheses(),
                        Expression::BooleanLiteral(literal) if literal.value
                    );
                if is_while_true {
                    return None;
                }
                (&statement.test, &statement.body, None)
            }
            AstKind::DoWhileStatement(statement) => (&statement.test, &statement.body, None),
            AstKind::ForStatement(statement) => {
                (statement.test.as_ref()?, &statement.body, statement.update.as_ref())
            }
            _ => return None,
        };
        is_endless(test, body, update, ctx).then_some(test)
    }
}

impl Rule for NoConstantCondition {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<NoConstantConditionConfig>>(value)
            .map(|config| Self(config.into_inner()))
    }

    fn run_once(&self, ctx: &LintContext) {
        // Loops around the current node whose test is constant, with where each one ends. The
        // original reports them when it leaves them, which shows if two reports start at one place.
        let mut loops: Vec<(u32, &Expression)> = vec![];
        for node in ctx.nodes() {
            while let Some((end, test)) = loops.last()
                && *end <= node.span().start
            {
                report(test, ctx);
                loops.pop();
            }
            match node.kind() {
                AstKind::IfStatement(statement) => {
                    if is_constant(&statement.test, true, ctx) {
                        report(&statement.test, ctx);
                    }
                }
                AstKind::ConditionalExpression(expression) => {
                    if is_constant(&expression.test, true, ctx) {
                        report(&expression.test, ctx);
                    }
                }
                kind => {
                    if let Some(test) = self.loop_test(kind, ctx) {
                        loops.push((node.span().end, test));
                    }
                }
            }
        }
        while let Some((_, test)) = loops.pop() {
            report(test, ctx);
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoConstantCondition>();
}
