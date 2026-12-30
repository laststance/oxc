use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Kind;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::SourceCode,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct MaxStatementsPerLine(Config);

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
struct Config {
    /// Most statements on one line.
    max: usize,
}

impl Default for Config {
    fn default() -> Self {
        Self { max: 1 }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Limits how many statements can share a line.
    ///
    /// ### Why is this bad?
    ///
    /// A line with several statements is easy to misread, and hard to set a breakpoint on.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// <!-- oxfmt-ignore-start -->
    /// ```js
    /// var foo = 1; var bar = 2;
    /// ```
    /// <!-- oxfmt-ignore-end -->
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// var foo = 1;
    /// var bar = 2;
    /// ```
    MaxStatementsPerLine,
    eslint,
    style,
    tokens,
    config = Config,
    version = "1.100.0",
    short_description = "Enforce a maximum number of statements allowed per line.",
);

/// The statements counted on the line that the walk is on.
struct Line<'c, 'a> {
    source_code: SourceCode<'c>,
    ctx: &'c LintContext<'a>,
    max: usize,
    number: Option<usize>,
    statements: usize,
    first_extra: Option<Span>,
}

impl Line<'_, '_> {
    /// Reports the first statement over the limit, with the final count of its line.
    fn report(&mut self) {
        if let Some(span) = self.first_extra.take() {
            let statements = if self.statements == 1 { "statement" } else { "statements" };
            self.ctx.diagnostic(
                OxcDiagnostic::warn(format!(
                    "This line has {} {statements}. Maximum allowed is {}.",
                    self.statements, self.max
                ))
                .with_label(span),
            );
        }
    }

    /// Moves to the line of `offset`, and says whether the walk was on it already.
    fn move_to(&mut self, offset: u32) -> bool {
        let number = self.source_code.line_of(offset);
        if self.number == Some(number) {
            return true;
        }
        self.report();
        self.statements = 1;
        self.number = Some(number);
        false
    }

    /// Counts a statement on its first line. The walk calls it before the statement's children.
    fn enter(&mut self, node: &AstNode<'_>) {
        // `if (a) b();` counts once, but the statement after `else` counts too
        let is_only_child = match self.ctx.nodes().parent_kind(node.id()) {
            AstKind::IfStatement(parent) => parent
                .alternate
                .as_ref()
                .is_none_or(|alternate| alternate.span() != node.span()),
            AstKind::DoWhileStatement(_)
            | AstKind::ForStatement(_)
            | AstKind::ForInStatement(_)
            | AstKind::ForOfStatement(_)
            | AstKind::LabeledStatement(_)
            | AstKind::WhileStatement(_)
            | AstKind::ExportDeclaration(_)
            | AstKind::ExportNamedDeclaration(_)
            | AstKind::ExportFromDeclaration(_)
            | AstKind::ExportDefaultDeclaration(_) => true,
            _ => false,
        };
        if is_only_child {
            return;
        }
        if self.move_to(node.span().start) {
            self.statements += 1;
        }
        if self.statements == self.max + 1 {
            self.first_extra.get_or_insert(node.span());
        }
    }

    /// Moves to the last line of a statement, so what follows it on that line counts too.
    fn leave(&mut self, node: &AstNode<'_>) {
        // A trailing `;` on its own line does not end the statement
        let tokens = self.source_code.tokens_in(node.span());
        if let Some(last) = tokens.iter().rfind(|token| token.kind() != Kind::Semicolon) {
            self.move_to(last.end());
        }
    }
}

/// Whether the original listens to this kind of node.
fn is_statement(kind: AstKind<'_>) -> bool {
    match kind {
        AstKind::Class(class) => class.is_declaration(),
        AstKind::Function(function) => {
            function.r#type == oxc_ast::ast::FunctionType::FunctionDeclaration
        }
        AstKind::BreakStatement(_)
        | AstKind::ContinueStatement(_)
        | AstKind::DebuggerStatement(_)
        | AstKind::DoWhileStatement(_)
        | AstKind::ExpressionStatement(_)
        | AstKind::Directive(_)
        | AstKind::ForInStatement(_)
        | AstKind::ForOfStatement(_)
        | AstKind::ForStatement(_)
        | AstKind::IfStatement(_)
        | AstKind::ImportDeclaration(_)
        | AstKind::LabeledStatement(_)
        | AstKind::ReturnStatement(_)
        | AstKind::SwitchStatement(_)
        | AstKind::ThrowStatement(_)
        | AstKind::TryStatement(_)
        | AstKind::VariableDeclaration(_)
        | AstKind::WhileStatement(_)
        | AstKind::WithStatement(_)
        | AstKind::ExportDeclaration(_)
        | AstKind::ExportNamedDeclaration(_)
        | AstKind::ExportFromDeclaration(_)
        | AstKind::ExportDefaultDeclaration(_)
        | AstKind::ExportAllDeclaration(_) => true,
        _ => false,
    }
}

impl Rule for MaxStatementsPerLine {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(config.into_inner()))
    }

    fn run_once(&self, ctx: &LintContext<'_>) {
        let mut line = Line {
            source_code: ctx.source_code(),
            ctx,
            max: self.0.max,
            number: None,
            statements: 0,
            first_extra: None,
        };
        let nodes = ctx.nodes();
        // Nodes come parents first, so a stack tells when a statement is left
        let mut open: Vec<NodeId> = vec![];
        for node in nodes {
            while let Some(&top) = open.last()
                && !nodes.ancestor_ids(node.id()).any(|id| id == top)
            {
                open.pop();
                line.leave(nodes.get_node(top));
            }
            if is_statement(node.kind()) {
                line.enter(node);
                open.push(node.id());
            }
        }
        while let Some(top) = open.pop() {
            line.leave(nodes.get_node(top));
        }
        line.report();
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<MaxStatementsPerLine>();
}
