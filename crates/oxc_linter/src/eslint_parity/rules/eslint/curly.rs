use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{IfStatement, Statement},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Kind;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::{
        SourceCode,
        utils::{eslint_tokens::can_tokens_be_adjacent, estree_nodes::nodes_at},
    },
    rule::{Rule, TupleRuleConfig},
};

#[derive(Debug, Default, Clone)]
pub struct Curly(Box<Config>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default)]
struct Config(Option<Mode>, Option<Consistency>);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
enum Mode {
    /// Every body needs braces.
    #[default]
    All,
    /// Braces only for bodies with more than one statement.
    Multi,
    /// Braces only for bodies over more than one line.
    MultiLine,
    /// Braces only for bodies that are more than a one line statement.
    MultiOrNest,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Consistency {
    /// All branches of one `if` chain have braces, or none of them.
    Consistent,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires or disallows braces around the body of control statements.
    ///
    /// ### Why is this bad?
    ///
    /// A second line added under a body without braces does not belong to the statement.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule with the default `"all"` option:
    /// ```js
    /// if (foo) foo++;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// if (foo) {
    ///   foo++;
    /// }
    /// ```
    Curly,
    eslint,
    style,
    tokens,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Enforce consistent brace style for all control statements.",
);

/// One body to check, and what the option wants for it.
struct Check<'b, 'a> {
    body: &'b Statement<'a>,
    name: &'static str,
    /// Whether the message ends with `condition`.
    has_condition: bool,
    has_braces: bool,
    /// `None` if both ways are fine.
    expected: Option<bool>,
}

/// Line of the last token of a node, and of a `;` not counting.
fn last_line(span: Span, source_code: &SourceCode) -> Option<usize> {
    let mut last = source_code.last_token(span)?;
    if last.kind() == Kind::Semicolon {
        last = source_code.token_before(last.start())?;
    }
    Some(source_code.line_of(last.end()))
}

/// Whether the statement starts and ends on one line, a last `;` not counting.
fn is_one_liner(statement: &Statement, source_code: &SourceCode) -> bool {
    matches!(statement, Statement::EmptyStatement(_))
        || source_code.first_token(statement.span()).is_some_and(|first| {
            last_line(statement.span(), source_code) == Some(source_code.line_of(first.start()))
        })
}

/// Whether an `else` behind the statement would belong to an `if` inside of it.
fn has_unsafe_if(statement: &Statement) -> bool {
    match statement {
        Statement::IfStatement(statement) => {
            statement.alternate.as_ref().is_none_or(|alternate| has_unsafe_if(alternate))
        }
        Statement::ForStatement(statement) => has_unsafe_if(&statement.body),
        Statement::ForInStatement(statement) => has_unsafe_if(&statement.body),
        Statement::ForOfStatement(statement) => has_unsafe_if(&statement.body),
        Statement::LabeledStatement(statement) => has_unsafe_if(&statement.body),
        Statement::WithStatement(statement) => has_unsafe_if(&statement.body),
        Statement::WhileStatement(statement) => has_unsafe_if(&statement.body),
        _ => false,
    }
}

/// Whether the braces around the only statement of a block cannot go.
fn are_braces_necessary(block: Span, statement: &Statement, source_code: &SourceCode) -> bool {
    let is_declaration = match statement {
        Statement::VariableDeclaration(declaration) => !declaration.kind.is_var(),
        Statement::FunctionDeclaration(_) | Statement::ClassDeclaration(_) => true,
        _ => false,
    };
    is_declaration
        || (has_unsafe_if(statement)
            && source_code.token_after(block.end).is_some_and(|token| token.kind() == Kind::Else))
}

impl Curly {
    /// What the option wants for one body.
    fn prepare<'b, 'a>(
        &self,
        body: &'b Statement<'a>,
        name: &'static str,
        has_condition: bool,
        source_code: &SourceCode,
    ) -> Check<'b, 'a> {
        let mode = self.0.0.unwrap_or_default();
        let block = match body {
            Statement::BlockStatement(block) => Some(block),
            _ => None,
        };
        // The only statement of a block
        let only = block.and_then(|block| match block.body.as_slice() {
            [only] => Some(only),
            _ => None,
        });
        let must_have_braces = block.is_some_and(|block| {
            only.is_none_or(|only| are_braces_necessary(block.span, only, source_code))
        });
        let expected = if must_have_braces {
            Some(true)
        } else {
            match mode {
                Mode::All => Some(true),
                Mode::Multi => Some(false),
                Mode::MultiLine => {
                    let span = body.span();
                    let is_collapsed = source_code.token_before(span.start).is_some_and(|before| {
                        // A `;` alone is the whole body
                        let last = last_line(span, source_code);
                        matches!(body, Statement::EmptyStatement(_))
                            || last == Some(source_code.line_of(before.start()))
                    });
                    (!is_collapsed).then_some(true)
                }
                Mode::MultiOrNest => Some(match only {
                    Some(only) => {
                        !is_one_liner(only, source_code)
                            || !source_code.comments_before(only.span().start).is_empty()
                    }
                    None => !is_one_liner(body, source_code),
                }),
            }
        };
        Check { body, name, has_condition, has_braces: block.is_some(), expected }
    }

    /// Checks all bodies of an `if` chain together, because `consistent` compares them.
    fn check_if<'a>(&self, statement: &IfStatement<'a>, ctx: &LintContext<'a>) {
        let source_code = ctx.source_code();
        let mut checks = vec![];
        let mut current = statement;
        loop {
            let span = current.span;
            checks.push((span, self.prepare(&current.consequent, "if", true, &source_code)));
            match &current.alternate {
                Some(Statement::IfStatement(next)) => current = next,
                Some(alternate) => {
                    checks.push((span, self.prepare(alternate, "else", false, &source_code)));
                    break;
                }
                None => break,
            }
        }
        if self.0.1 == Some(Consistency::Consistent) {
            let expected =
                checks.iter().any(|(_, check)| check.expected.unwrap_or(check.has_braces));
            for (_, check) in &mut checks {
                check.expected = Some(expected);
            }
        }
        for (_, check) in checks {
            report(&check, ctx);
        }
    }
}

/// Whether taking the braces away would join the body with the code behind it.
fn needs_semicolon(closing: Span, ctx: &LintContext) -> bool {
    let source_code = ctx.source_code();
    let Some(before) = source_code.token_before(closing.start) else { return false };
    let Some(after) = source_code.token_after(closing.end) else { return false };
    if before.kind() == Kind::Semicolon {
        return false;
    }
    if let Some(node) = nodes_at(ctx, &[before.start()])[0] {
        match node.kind() {
            AstKind::BlockStatement(_) => return false,
            // A block in ESTree too, but the one of a function expression can be called
            AstKind::FunctionBody(_) => {
                let is_expression = match ctx.nodes().parent_kind(node.id()) {
                    AstKind::Function(function) => function.is_expression(),
                    AstKind::ArrowFunctionExpression(_) => true,
                    _ => false,
                };
                if !is_expression {
                    return false;
                }
            }
            _ => {}
        }
    }
    source_code.is_same_line(before.end(), after.start())
        || source_code.value(after).starts_with(['(', '[', '/', '`', '+', '-'])
        || matches!(before.kind(), Kind::Plus2 | Kind::Minus2)
}

/// Reports a body whose braces differ from what the option wants, with a fix.
fn report<'a>(check: &Check<'_, 'a>, ctx: &LintContext<'a>) {
    let Some(expected) = check.expected.filter(|expected| *expected != check.has_braces) else {
        return;
    };
    let body = check.body.span();
    let condition = if check.has_condition { " condition" } else { "" };
    let what = if expected { "Expected" } else { "Unnecessary" };
    let diagnostic = OxcDiagnostic::warn(format!("{what} {{ after '{}'{condition}.", check.name))
        .with_label(body);
    if expected {
        ctx.diagnostic_with_fix(diagnostic, |fixer| {
            fixer.replace(body, format!("{{{}}}", ctx.source_range(body)))
        });
        return;
    }
    ctx.diagnostic_with_fix(diagnostic, |fixer| {
        let source_code = ctx.source_code();
        let tokens = source_code.tokens_in(body);
        let [opening, second, .., closing] = tokens else { return fixer.noop() };
        let Some(before) = source_code.token_before(body.start) else { return fixer.noop() };
        if needs_semicolon(closing.span(), ctx) {
            return fixer.noop();
        }
        let space = if before.end() == body.start
            && !can_tokens_be_adjacent(
                before.kind(),
                Some(second.kind()),
                source_code.value(second),
            ) {
            " "
        } else {
            ""
        };
        let inside = ctx.source_range(Span::new(opening.end(), closing.start()));
        fixer.replace(body, format!("{space}{inside}"))
    });
}

impl Rule for Curly {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<TupleRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let (body, name, has_condition) = match node.kind() {
            AstKind::IfStatement(statement) => {
                let is_else_if = matches!(
                    ctx.nodes().parent_kind(node.id()),
                    AstKind::IfStatement(around)
                        if around.alternate.as_ref().is_some_and(|it| it.span() == statement.span)
                );
                if !is_else_if {
                    self.check_if(statement, ctx);
                }
                return;
            }
            AstKind::WhileStatement(statement) => (&statement.body, "while", true),
            AstKind::DoWhileStatement(statement) => (&statement.body, "do", false),
            AstKind::ForStatement(statement) => (&statement.body, "for", true),
            AstKind::ForInStatement(statement) => (&statement.body, "for-in", false),
            AstKind::ForOfStatement(statement) => (&statement.body, "for-of", false),
            _ => return,
        };
        report(&self.prepare(body, name, has_condition, &ctx.source_code()), ctx);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<Curly>();
}
