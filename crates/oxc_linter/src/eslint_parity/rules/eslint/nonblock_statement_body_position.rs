use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{AstKind, ast::Statement};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::source_code::is_whitespace,
    rule::{Rule, TupleRuleConfig},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct NonblockStatementBodyPosition(Box<Config>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default)]
struct Config(Position, Options);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Position {
    /// The body starts on the line of its keyword or condition.
    #[default]
    Beside,
    /// The body starts on the next line.
    Below,
    /// Either is fine.
    Any,
}

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
struct Options {
    /// A position per statement, which wins over the first option.
    overrides: Overrides,
}

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
struct Overrides {
    r#if: Option<Position>,
    r#else: Option<Position>,
    r#while: Option<Position>,
    r#do: Option<Position>,
    r#for: Option<Position>,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Enforces where a body without braces goes.
    ///
    /// ### Why is this bad?
    ///
    /// Mixed placement makes it easy to misread which statements a condition controls.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// <!-- oxfmt-ignore-start -->
    /// ```js
    /// if (foo)
    ///   bar();
    /// ```
    /// <!-- oxfmt-ignore-end -->
    ///
    /// Examples of **correct** code for this rule:
    /// <!-- oxfmt-ignore-start -->
    /// ```js
    /// if (foo) bar();
    /// ```
    /// <!-- oxfmt-ignore-end -->
    NonblockStatementBodyPosition,
    eslint,
    style,
    tokens,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Enforce the location of single-line statements.",
);

impl Rule for NonblockStatementBodyPosition {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<TupleRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let Config(position, Options { overrides }) = *self.0;
        match node.kind() {
            AstKind::IfStatement(statement) => {
                check(&statement.consequent, overrides.r#if.unwrap_or(position), ctx);
                // `else if` is one statement
                if let Some(alternate) = &statement.alternate
                    && !matches!(alternate, Statement::IfStatement(_))
                {
                    check(alternate, overrides.r#else.unwrap_or(position), ctx);
                }
            }
            AstKind::WhileStatement(statement) => {
                check(&statement.body, overrides.r#while.unwrap_or(position), ctx);
            }
            AstKind::DoWhileStatement(statement) => {
                check(&statement.body, overrides.r#do.unwrap_or(position), ctx);
            }
            AstKind::ForStatement(statement) => {
                check(&statement.body, overrides.r#for.unwrap_or(position), ctx);
            }
            AstKind::ForInStatement(statement) => {
                check(&statement.body, overrides.r#for.unwrap_or(position), ctx);
            }
            AstKind::ForOfStatement(statement) => {
                check(&statement.body, overrides.r#for.unwrap_or(position), ctx);
            }
            _ => {}
        }
    }
}

/// Reports a body without braces on the wrong line, `validateStatement` in the original.
fn check(body: &Statement<'_>, position: Position, ctx: &LintContext<'_>) {
    if matches!(body, Statement::BlockStatement(_)) || position == Position::Any {
        return;
    }
    let source_code = ctx.source_code();
    let span = body.span();
    let Some(before) = source_code.token_before(span.start) else { return };
    let same_line = source_code.is_same_line(before.end(), span.start);

    if same_line && position == Position::Below {
        ctx.diagnostic_with_fix(
            OxcDiagnostic::warn("Expected a linebreak before this statement.").with_label(span),
            |fixer| fixer.insert_text_before_range(span, "\n"),
        );
    } else if !same_line && position == Position::Beside {
        let diagnostic = OxcDiagnostic::warn("Expected no linebreak before this statement.")
            .with_label(span);
        let gap = Span::new(before.end(), span.start);
        // A comment between them must stay
        if source_code.text_of(gap).chars().all(is_whitespace) {
            ctx.diagnostic_with_fix(diagnostic, |fixer| fixer.replace(gap, " "));
        } else {
            ctx.diagnostic(diagnostic);
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NonblockStatementBodyPosition>();
}
