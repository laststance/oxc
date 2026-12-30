use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{AstKind, ast::PropertyDefinitionType};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::{Kind, Token};
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::SourceCode,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct SemiStyle(Mode);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Mode {
    /// The semicolon ends the line of its statement.
    #[default]
    Last,
    /// The semicolon starts the line of the next statement.
    First,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Enforces where a semicolon goes when it is next to a line break.
    ///
    /// ### Why is this bad?
    ///
    /// Mixed styles make it harder to see where statements end.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// <!-- oxfmt-ignore-start -->
    /// ```js
    /// foo()
    /// ;[1, 2].forEach(bar);
    /// ```
    /// <!-- oxfmt-ignore-end -->
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// foo();
    /// [1, 2].forEach(bar);
    /// ```
    SemiStyle,
    eslint,
    style,
    tokens,
    fix = fix,
    config = Mode,
    version = "1.100.0",
    short_description = "Enforce location of semicolons.",
);

impl Rule for SemiStyle {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Mode>>(value).map(|mode| Self(mode.into_inner()))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            AstKind::BreakStatement(_)
            | AstKind::ContinueStatement(_)
            | AstKind::DebuggerStatement(_)
            | AstKind::DoWhileStatement(_)
            | AstKind::ExportAllDeclaration(_)
            | AstKind::ExportDefaultDeclaration(_)
            | AstKind::ExportDeclaration(_)
            | AstKind::ExportNamedDeclaration(_)
            | AstKind::ExportFromDeclaration(_)
            | AstKind::ExpressionStatement(_)
            | AstKind::Directive(_)
            | AstKind::ImportDeclaration(_)
            | AstKind::ReturnStatement(_)
            | AstKind::ThrowStatement(_)
            | AstKind::VariableDeclaration(_) => self.check_last_token(node, ctx),
            AstKind::PropertyDefinition(property)
                if property.r#type == PropertyDefinitionType::PropertyDefinition =>
            {
                self.check_last_token(node, ctx);
            }
            AstKind::ForStatement(statement) => {
                let source_code = ctx.source_code();
                let init = statement.init.as_ref().map(GetSpan::span);
                let test = statement.test.as_ref().map(GetSpan::span);
                for span in [init, test].into_iter().flatten() {
                    if let Some(token) = source_code.token_after_of(span.end, Kind::Semicolon) {
                        check(token, Mode::Last, &source_code, ctx);
                    }
                }
            }
            _ => {}
        }
    }
}

impl SemiStyle {
    /// Checks the `;` that ends a statement, the listener for every node but `for`.
    fn check_last_token<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        // A statement before `}`, `else` or `while` has no next one to start
        if self.0 == Mode::First && is_last_child(node, ctx) {
            return;
        }
        let source_code = ctx.source_code();
        if let Some(token) = source_code.last_token(node.kind().span())
            && token.kind() == Kind::Semicolon
        {
            check(token, self.0, &source_code, ctx);
        }
    }
}

/// `isLastChild` in the original.
fn is_last_child<'a>(node: &AstNode<'a>, ctx: &LintContext<'a>) -> bool {
    let span = node.kind().span();
    let ends_list = |statements: &[oxc_ast::ast::Statement<'a>]| {
        statements.last().is_some_and(|last| last.span() == span)
    };
    match ctx.nodes().parent_kind(node.id()) {
        AstKind::IfStatement(parent) => {
            parent.consequent.span() == span && parent.alternate.is_some()
        }
        AstKind::DoWhileStatement(_) => true,
        AstKind::BlockStatement(parent) => ends_list(&parent.body),
        AstKind::StaticBlock(parent) => ends_list(&parent.body),
        AstKind::SwitchCase(parent) => ends_list(&parent.consequent),
        AstKind::ClassBody(parent) => parent.body.last().is_some_and(|last| last.span() == span),
        // ESTree lists directives with the statements
        AstKind::Program(parent) => {
            ends_list(&parent.body)
                || (parent.body.is_empty()
                    && parent.directives.last().is_some_and(|last| last.span == span))
        }
        AstKind::FunctionBody(parent) => {
            ends_list(&parent.statements)
                || (parent.statements.is_empty()
                    && parent.directives.last().is_some_and(|last| last.span == span))
        }
        _ => false,
    }
}

/// Reports a semicolon on the wrong side of a line break.
fn check(token: &Token, expected: Mode, source_code: &SourceCode<'_>, ctx: &LintContext<'_>) {
    let previous = source_code.token_before(token.start());
    let next = source_code.token_after(token.end());
    let is_fine = match expected {
        Mode::Last => {
            previous.is_none_or(|previous| source_code.is_same_line(previous.end(), token.start()))
        }
        Mode::First => next.is_none_or(|next| source_code.is_same_line(token.end(), next.start())),
    };
    if is_fine {
        return;
    }
    let (message, text) = match expected {
        Mode::Last => ("Expected this semicolon to be at the end of the previous line.", ";\n"),
        Mode::First => ("Expected this semicolon to be at the beginning of the next line.", "\n;"),
    };
    let diagnostic = OxcDiagnostic::warn(message).with_label(token.span());
    if let (Some(previous), Some(next)) = (previous, next)
        && source_code.comments_exist_between(previous.end(), next.start())
    {
        ctx.diagnostic(diagnostic);
        return;
    }
    let range = Span::new(
        previous.map_or(token.start(), Token::end),
        next.map_or(token.end(), Token::start),
    );
    ctx.diagnostic_with_fix(diagnostic, |fixer| fixer.replace(range, text));
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<SemiStyle>();
}
