use std::cell::OnceCell;

use lazy_regex::Lazy;
use rustc_hash::FxHashSet;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{ChainElement, Directive, Expression, FunctionType, Statement, SwitchCase},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::{Kind, Token};
use oxc_span::{GetSpan, Span};

use crate::{
    context::LintContext,
    eslint_parity::{SourceCode, utils::ecma_regex::EcmaRegex},
    rule::Rule,
};

static CJS_EXPORT: Lazy<EcmaRegex> =
    Lazy::new(|| EcmaRegex::new(r"^(?:module\s*\.\s*)?exports(?:\s*\.|\s*\[|$)", "u").unwrap());

const LINE_BREAKS: [char; 4] = ['\n', '\r', '\u{2028}', '\u{2029}'];

#[derive(Debug, Default, Clone)]
pub struct PaddingLineBetweenStatements(Box<Config>);

/// Each entry sets the blank line between two kinds of statements. The last match wins.
#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
struct Config(Vec<Entry>);

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Entry {
    blank_line: Padding,
    /// Kind of the statement before the blank line.
    prev: OneOrMany,
    /// Kind of the statement after the blank line.
    next: OneOrMany,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Padding {
    /// Ignores the statement pair.
    Any,
    /// Disallows blank lines.
    Never,
    /// Requires one or more blank lines.
    Always,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(untagged)]
enum OneOrMany {
    One(StatementType),
    Many(Vec<StatementType>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
enum StatementType {
    #[serde(rename = "*")]
    Any,
    BlockLike,
    CjsExport,
    CjsImport,
    Directive,
    Expression,
    Iife,
    MultilineBlockLike,
    MultilineExpression,
    MultilineConst,
    MultilineLet,
    MultilineVar,
    SinglelineConst,
    SinglelineLet,
    SinglelineVar,
    Block,
    Empty,
    Function,
    Break,
    Case,
    Class,
    Const,
    Continue,
    Debugger,
    Default,
    Do,
    Export,
    For,
    If,
    Import,
    Let,
    Return,
    Switch,
    Throw,
    Try,
    Var,
    While,
    With,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires or disallows blank lines between two given kinds of statements.
    ///
    /// ### Why is this bad?
    ///
    /// Blank lines separate the steps of a function. The rule keeps them in the same places
    /// everywhere, for example before each `return`. It does nothing without options.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule with the
    /// `{ "blankLine": "always", "prev": "*", "next": "return" }` option:
    /// ```js
    /// function foo() {
    ///   bar();
    ///   return;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule with the
    /// `{ "blankLine": "always", "prev": "*", "next": "return" }` option:
    /// ```js
    /// function foo() {
    ///   bar();
    ///
    ///   return;
    /// }
    /// ```
    PaddingLineBetweenStatements,
    eslint,
    style,
    tokens,
    fix = conditional_fix,
    config = Config,
    version = "1.100.0",
    short_description = "Require or disallow padding lines between statements.",
);

/// Everything that can follow another entry in a list of statements.
#[derive(Clone, Copy)]
enum Item<'a, 'b> {
    Directive(Span),
    Statement(&'b Statement<'a>),
    Case(&'b SwitchCase<'a>),
}

impl GetSpan for Item<'_, '_> {
    fn span(&self) -> Span {
        match self {
            Self::Directive(span) => *span,
            Self::Statement(statement) => statement.span(),
            Self::Case(case) => case.span,
        }
    }
}

impl Rule for PaddingLineBetweenStatements {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        if value.is_null() {
            return Ok(Self::default());
        }
        serde_json::from_value(value).map(|config| Self(Box::new(config)))
    }

    fn run_once(&self, ctx: &LintContext) {
        if self.0.0.is_empty() {
            return;
        }
        let source_code = ctx.source_code();
        let checker = Checker {
            entries: &self.0.0,
            source_code: &source_code,
            ctx,
            block_ends: OnceCell::new(),
        };
        for node in ctx.nodes().iter() {
            // `TSModuleBlock` is missing, because the original does not know it
            match node.kind() {
                AstKind::Program(program) => {
                    checker.check_list(
                        directives(&program.directives).chain(statements(&program.body)),
                    );
                }
                AstKind::FunctionBody(body) => {
                    checker.check_list(
                        directives(&body.directives).chain(statements(&body.statements)),
                    );
                }
                AstKind::BlockStatement(block) => checker.check_list(statements(&block.body)),
                AstKind::StaticBlock(block) => {
                    let is_typescript = ctx.source_type().is_typescript();
                    checker.check_list(static_block_items(&block.body, is_typescript));
                }
                AstKind::SwitchCase(case) => checker.check_list(statements(&case.consequent)),
                AstKind::SwitchStatement(statement) => {
                    checker.check_list(statement.cases.iter().map(Item::Case));
                }
                _ => {}
            }
        }
    }
}

fn directives<'a, 'b>(list: &'b [Directive<'a>]) -> impl Iterator<Item = Item<'a, 'b>> {
    list.iter().map(|directive| Item::Directive(directive.span))
}

/// Takes strings at the start of a static block for directives, as typescript-eslint does.
fn static_block_items<'a, 'b>(
    list: &'b [Statement<'a>],
    is_typescript: bool,
) -> impl Iterator<Item = Item<'a, 'b>> {
    let count = list
        .iter()
        .take_while(|statement| {
            is_typescript
                && matches!(statement, Statement::ExpressionStatement(statement)
                    if matches!(statement.expression, Expression::StringLiteral(_)))
        })
        .count();
    let (directives, rest) = list.split_at(count);
    directives.iter().map(|statement| Item::Directive(statement.span())).chain(statements(rest))
}

/// Leaves out node types whose ESTree name ends in neither `Statement` nor `Declaration`.
fn statements<'a, 'b>(list: &'b [Statement<'a>]) -> impl Iterator<Item = Item<'a, 'b>> {
    list.iter()
        .filter(|statement| match statement {
            Statement::TSExportAssignment(_) => false,
            Statement::FunctionDeclaration(function) => {
                function.r#type == FunctionType::FunctionDeclaration
            }
            _ => true,
        })
        .map(Item::Statement)
}

struct Checker<'a, 'c> {
    pub entries: &'c [Entry],
    pub source_code: &'c SourceCode<'c>,
    pub ctx: &'c LintContext<'a>,
    /// Ends of all blocks and `switch` statements.
    block_ends: OnceCell<FxHashSet<u32>>,
}

impl<'a> Checker<'a, '_> {
    fn check_list<'b>(&self, items: impl Iterator<Item = Item<'a, 'b>>)
    where
        'a: 'b,
    {
        let mut previous: Option<Item> = None;
        for item in items {
            if let Some(previous) = previous.replace(item) {
                self.check_pair(previous, item);
            }
        }
    }

    fn check_pair(&self, previous: Item, next: Item) {
        let entry = self
            .entries
            .iter()
            .rfind(|entry| self.matches(previous, &entry.prev) && self.matches(next, &entry.next));
        let padding = entry.map_or(Padding::Any, |entry| entry.blank_line);
        if padding == Padding::Any {
            return;
        }
        let Some(last_token) = self.actual_last_token(previous.span()) else { return };
        let gaps = self.blank_gaps(last_token.span(), next.span().start);
        match padding {
            Padding::Never if !gaps.is_empty() => {
                let diagnostic =
                    OxcDiagnostic::warn("Unexpected blank line before this statement.")
                        .with_label(next.span());
                // With several gaps the original reports without a fix
                if let [gap] = gaps[..] {
                    self.ctx.diagnostic_with_fix(diagnostic, |fixer| {
                        fixer.replace(gap, without_blank_lines(self.source_code.text_of(gap)))
                    });
                } else {
                    self.ctx.diagnostic(diagnostic);
                }
            }
            Padding::Always if gaps.is_empty() => {
                let mut before = last_token.span();
                let mut after = next.span().start;
                // The blank line goes after everything that trails on the same line
                while let Some(token) = self.source_code.token_or_comment_after(before.end) {
                    if token.start >= next.span().start {
                        break;
                    }
                    if !self.source_code.is_same_line(before.end, token.start) {
                        after = token.start;
                        break;
                    }
                    before = token;
                }
                let is_same_line = self.source_code.is_same_line(before.end, after);
                self.ctx.diagnostic_with_fix(
                    OxcDiagnostic::warn("Expected blank line before this statement.")
                        .with_label(next.span()),
                    |fixer| {
                        fixer.insert_text_after_range(
                            before,
                            if is_same_line { "\n\n" } else { "\n" },
                        )
                    },
                );
            }
            _ => {}
        }
    }

    /// Last token of a statement, without a `;` that opens the next line.
    ///
    /// Code without semicolons puts one in front of a line that starts with `(` or `[`.
    fn actual_last_token(&self, span: Span) -> Option<&Token> {
        let last = self.source_code.last_token(span)?;
        let (previous, next) =
            (self.source_code.token_before(last.start()), self.source_code.token_after(last.end()));
        if let (Some(previous), Some(next)) = (previous, next)
            && previous.start() >= span.start
            && last.kind() == Kind::Semicolon
            && !self.source_code.is_same_line(last.start(), previous.end())
            && self.source_code.is_same_line(last.end(), next.start())
        {
            return Some(previous);
        }
        Some(last)
    }

    /// Spans between two neighboring tokens or comments that hold a blank line.
    fn blank_gaps(&self, last_token: Span, next_start: u32) -> Vec<Span> {
        let line_of = |offset| self.source_code.line_of(offset);
        let mut gaps = vec![];
        if line_of(next_start) < line_of(last_token.end) + 2 {
            return gaps;
        }
        let mut previous = last_token;
        while previous.start < next_start
            && let Some(token) = self.source_code.token_or_comment_after(previous.end)
        {
            if line_of(token.start) >= line_of(previous.end) + 2 {
                gaps.push(Span::new(previous.end, token.start));
            }
            previous = token;
        }
        gaps
    }

    fn matches(&self, item: Item, types: &OneOrMany) -> bool {
        let mut item = item;
        while let Item::Statement(Statement::LabeledStatement(labeled)) = item {
            item = Item::Statement(&labeled.body);
        }
        match types {
            OneOrMany::One(one) => self.is_type(item, *one),
            OneOrMany::Many(many) => many.iter().any(|one| self.is_type(item, *one)),
        }
    }

    fn is_type(&self, item: Item, wanted: StatementType) -> bool {
        let span = item.span();
        let is_multiline = || !self.source_code.is_same_line(span.start, span.end);
        let starts_with = |keyword: &str| {
            self.source_code
                .first_token(span)
                .is_some_and(|token| self.source_code.value(token) == keyword)
        };
        let is_expression = matches!(item, Item::Statement(Statement::ExpressionStatement(_)));
        match wanted {
            StatementType::Any => true,
            StatementType::BlockLike => self.is_block_like(item),
            StatementType::CjsExport => {
                matches!(item, Item::Statement(Statement::ExpressionStatement(statement))
                    if matches!(statement.expression.without_parentheses(), Expression::AssignmentExpression(assignment)
                        if CJS_EXPORT.is_match(self.source_code.text_of(assignment.left.span()))))
            }
            StatementType::CjsImport => {
                matches!(item, Item::Statement(Statement::VariableDeclaration(declaration))
                if declaration.declarations.first().and_then(|first| first.init.as_ref()).is_some_and(|init| {
                    self.source_code.text_of(init.without_parentheses().span()).starts_with("require(")
                }))
            }
            StatementType::Directive => matches!(item, Item::Directive(_)),
            StatementType::Expression => is_expression,
            StatementType::Iife => is_iife(item),
            StatementType::MultilineBlockLike => is_multiline() && self.is_block_like(item),
            StatementType::MultilineExpression => is_expression && is_multiline(),
            StatementType::MultilineConst => is_multiline() && starts_with("const"),
            StatementType::MultilineLet => is_multiline() && starts_with("let"),
            StatementType::MultilineVar => is_multiline() && starts_with("var"),
            StatementType::SinglelineConst => !is_multiline() && starts_with("const"),
            StatementType::SinglelineLet => !is_multiline() && starts_with("let"),
            StatementType::SinglelineVar => !is_multiline() && starts_with("var"),
            StatementType::Block => matches!(item, Item::Statement(Statement::BlockStatement(_))),
            StatementType::Empty => matches!(item, Item::Statement(Statement::EmptyStatement(_))),
            StatementType::Function => {
                matches!(item, Item::Statement(Statement::FunctionDeclaration(function))
                    if function.r#type == FunctionType::FunctionDeclaration)
            }
            StatementType::Break => starts_with("break"),
            StatementType::Case => starts_with("case"),
            StatementType::Class => starts_with("class"),
            StatementType::Const => starts_with("const"),
            StatementType::Continue => starts_with("continue"),
            StatementType::Debugger => starts_with("debugger"),
            StatementType::Default => starts_with("default"),
            StatementType::Do => starts_with("do"),
            StatementType::Export => starts_with("export"),
            StatementType::For => starts_with("for"),
            StatementType::If => starts_with("if"),
            StatementType::Import => starts_with("import"),
            StatementType::Let => starts_with("let"),
            StatementType::Return => starts_with("return"),
            StatementType::Switch => starts_with("switch"),
            StatementType::Throw => starts_with("throw"),
            StatementType::Try => starts_with("try"),
            StatementType::Var => starts_with("var"),
            StatementType::While => starts_with("while"),
            StatementType::With => starts_with("with"),
        }
    }

    /// Whether the statement ends with the `}` of a block or a `switch`.
    fn is_block_like(&self, item: Item) -> bool {
        if let Item::Statement(Statement::DoWhileStatement(statement)) = item
            && matches!(statement.body, Statement::BlockStatement(_))
        {
            return true;
        }
        if is_iife(item) {
            return true;
        }
        let tokens = self.source_code.tokens_in(item.span());
        let last = tokens.iter().rfind(|token| token.kind() != Kind::Semicolon);
        last.is_some_and(|token| {
            token.kind() == Kind::RCurly && self.block_ends().contains(&token.end())
        })
    }

    fn block_ends(&self) -> &FxHashSet<u32> {
        self.block_ends.get_or_init(|| {
            self.ctx
                .nodes()
                .iter()
                .filter(|node| {
                    matches!(
                        node.kind(),
                        AstKind::BlockStatement(_)
                            | AstKind::FunctionBody(_)
                            | AstKind::SwitchStatement(_)
                    )
                })
                .map(|node| node.span().end)
                .collect()
        })
    }
}

/// Whether the statement calls a function right where it is written.
fn is_iife(item: Item) -> bool {
    let Item::Statement(Statement::ExpressionStatement(statement)) = item else { return false };
    let mut expression = statement.expression.without_parentheses();
    if let Expression::UnaryExpression(unary) = expression {
        expression = unary.argument.without_parentheses();
    }
    let callee = match expression {
        Expression::CallExpression(call) => &call.callee,
        Expression::ChainExpression(chain) => match &chain.expression {
            ChainElement::CallExpression(call) => &call.callee,
            _ => return false,
        },
        _ => return false,
    };
    matches!(
        callee.without_parentheses(),
        Expression::FunctionExpression(_) | Expression::ArrowFunctionExpression(_)
    )
}

/// Keeps the text up to the first line break and after the last one.
///
/// The original counts `\r` and `\n` as breaks of their own, so `\r\n` shrinks to `\r`.
fn without_blank_lines(gap: &str) -> String {
    let (Some(first), Some(last)) = (gap.find(LINE_BREAKS), gap.rfind(LINE_BREAKS)) else {
        return gap.to_string();
    };
    let width = |at: usize| gap[at..].chars().next().map_or(0, char::len_utf8);
    format!("{}{}", &gap[..first + width(first)], &gap[last + width(last)..])
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<PaddingLineBetweenStatements>();
}
