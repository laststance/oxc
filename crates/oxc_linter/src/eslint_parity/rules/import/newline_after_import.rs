use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind, Comment,
    ast::{Class, Declaration, ExportDefaultDeclarationKind, Statement},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        import::Original, import_comments::trailing_comments, import_statements::static_require,
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct NewlineAfterImport(Box<NewlineRule>);

/// The body of the rule. `rules/import_x/newline_after_import.rs` runs it too.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
pub struct NewlineRule {
    /// Number of empty lines after the last import.
    count: usize,
    /// Report more empty lines as well.
    exact_count: bool,
    /// Require the empty lines before a comment too.
    consider_comments: bool,
}

impl Default for NewlineRule {
    fn default() -> Self {
        Self { count: 1, exact_count: false, consider_comments: false }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires an empty line after the last import at the top of a file.
    ///
    /// ### Why is this bad?
    ///
    /// Without the line, a reader can miss where the imports end.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// import a from "a";
    /// a();
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// import a from "a";
    ///
    /// a();
    /// ```
    NewlineAfterImport,
    import,
    style,
    tokens,
    fix,
    config = NewlineRule,
    version = "1.100.0",
    short_description = "Require an empty line after the last import.",
);

impl Rule for NewlineAfterImport {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        NewlineRule::new(value).map(|rule| Self(Box::new(rule)))
    }

    fn run_once(&self, ctx: &LintContext) {
        self.0.run(ctx, Original::Import);
    }
}

/// An import or a `require`, and what follows it.
struct Place<'c, 'a> {
    ctx: &'c LintContext<'a>,
    original: Original,
    /// The whole statement.
    span: Span,
    /// Where the statement really ends, see `end_of`.
    end: Span,
    word: &'static str,
}

impl NewlineRule {
    /// # Errors
    /// Returns an error for options of the wrong type.
    pub fn new(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    pub fn run(&self, ctx: &LintContext, original: Original) {
        let program = ctx.nodes().program();
        // `require` calls that run when the file loads
        let mut calls: Vec<Span> = vec![];
        for node in ctx.nodes().iter() {
            match node.kind() {
                AstKind::Program(program) => {
                    self.check_imports(&program.body, true, ctx, original);
                }
                AstKind::TSModuleBlock(block) => {
                    self.check_imports(&block.body, false, ctx, original);
                }
                AstKind::CallExpression(call)
                    if static_require(call).is_some() && !is_nested(node.id(), ctx, original) =>
                {
                    calls.push(call.span);
                }
                _ => {}
            }
        }
        let statements: Vec<Span> = program
            .directives
            .iter()
            .map(|directive| directive.span)
            .chain(program.body.iter().map(GetSpan::span))
            .collect();
        for (index, call) in calls.iter().enumerate() {
            let Some(position) = statements.iter().position(|it| it.contains_inclusive(*call))
            else {
                continue;
            };
            let Some(next) = statements.get(position + 1) else { continue };
            // Only the last call before other code counts
            let is_followed = calls.get(index + 1).is_some_and(|following| {
                statements[position].contains_inclusive(*following)
                    || next.contains_inclusive(*following)
            });
            if is_followed {
                continue;
            }
            let place = Place::new(statements[position], *next, "require", ctx, original);
            let line = match original {
                Original::Import => place.last_line(*call),
                Original::ImportX => place.last_line(*call).max(place.end_line()),
            };
            if let Some(comment) = self.comment_after(&place, line, Some(*next)) {
                self.check(&place, comment.span.start, false);
            } else {
                let statement = program.body.iter().find(|statement| statement.span() == *next);
                self.check(&place, statement.map_or(next.start, start_with_decorators), true);
            }
        }
    }

    fn check_imports(
        &self,
        body: &[Statement],
        is_program: bool,
        ctx: &LintContext,
        original: Original,
    ) {
        for (index, statement) in body.iter().enumerate() {
            let next = body.get(index + 1);
            let is_followed = next.is_some_and(is_import);
            if !is_import(statement) || (is_followed && original == Original::ImportX) {
                continue;
            }
            let after = next.map_or_else(|| Span::empty(u32::MAX), GetSpan::span);
            let place = Place::new(statement.span(), after, "import", ctx, original);
            // The parser gives the comments to the program, and not to other blocks
            let comment = is_program
                .then(|| self.comment_after(&place, place.end_line(), next.map(GetSpan::span)))
                .flatten();
            // One original wants the empty lines before a comment between two imports as well
            if let Some(comment) = comment {
                self.check(&place, comment.span.start, false);
            } else if let Some(next) = next.filter(|_| !is_followed) {
                self.check(&place, start_with_decorators(next), true);
            }
        }
    }

    /// Finds a comment that is too close to the import.
    fn comment_after<'c>(
        &self,
        place: &Place<'c, '_>,
        line: usize,
        next: Option<Span>,
    ) -> Option<&'c Comment> {
        if !self.consider_comments {
            return None;
        }
        let source_code = place.ctx.source_code();
        source_code.comments().iter().find(|comment| {
            let start = source_code.line_of(comment.span.start);
            let is_near = start <= line + self.count + 1;
            is_near
                && match place.original {
                    // This one also finds a comment on the line of the import, or inside of it
                    Original::Import => start >= line,
                    Original::ImportX => {
                        start > line
                            && next.is_none_or(|next| start < source_code.line_of(next.start))
                    }
                }
        })
    }

    /// Reports the import if the number of lines up to `next` is wrong.
    ///
    /// @param `is_code` - Whether a statement comes next, and not a comment.
    fn check(&self, place: &Place, next: u32, is_code: bool) {
        let source_code = place.ctx.source_code();
        // One original also finds a comment above the end of the import, so this can be negative
        let lines = source_code.line_of(next).cast_signed() - place.end_line().cast_signed();
        let missing = (self.count + 1).cast_signed() - lines;
        let is_wrong = missing > 0 || (is_code && self.exact_count && missing != 0);
        if !is_wrong {
            return;
        }
        // The original reports the column of the first line on the last one
        let last_line = place.last_line(place.end);
        let at = if source_code.line_of(place.span.start) == last_line {
            place.span.start
        } else {
            source_code.line_starts()[last_line]
        };
        let plural = if self.count > 1 { "s" } else { "" };
        let (count, word) = (self.count, place.word);
        let diagnostic = OxcDiagnostic::warn(format!(
            "Expected {count} empty line{plural} after {word} statement not followed by another {word}."
        ))
        .with_label(Span::empty(at));
        // A new line after `import a from "a"; /* b */` would move the comment
        let has_comment = place.original == Original::ImportX
            && !trailing_comments(&source_code, place.end).is_empty();
        if missing < 0 || has_comment {
            place.ctx.diagnostic(diagnostic);
            return;
        }
        place.ctx.diagnostic_with_fix(diagnostic, |fixer| {
            fixer.insert_text_after_range(place.end, "\n".repeat(missing.unsigned_abs()))
        });
    }
}

impl<'c, 'a> Place<'c, 'a> {
    fn new(
        span: Span,
        next: Span,
        word: &'static str,
        ctx: &'c LintContext<'a>,
        original: Original,
    ) -> Self {
        let end = if original == Original::ImportX { end_of(span, next, ctx) } else { span };
        Self { ctx, original, span, end, word }
    }

    fn last_line(&self, span: Span) -> usize {
        self.ctx.source_code().line_of(span.end)
    }

    /// The line where the statement ends. One original counts the comments after it.
    fn end_line(&self) -> usize {
        let source_code = self.ctx.source_code();
        let last = (self.original == Original::ImportX)
            .then(|| trailing_comments(&source_code, self.end).last().map(|comment| comment.span))
            .flatten();
        self.last_line(last.unwrap_or(self.end))
    }
}

/// Where a statement really ends.
///
/// In code without semicolons, one at the start of the next line belongs to the statement before.
fn end_of(statement: Span, next: Span, ctx: &LintContext) -> Span {
    let source_code = ctx.source_code();
    let Some(last) = source_code.last_token(statement) else { return statement };
    let line = source_code.line_of(last.start());
    let is_on_next_line = next.start != u32::MAX && line == source_code.line_of(next.start);
    match source_code.token_before(last.start()) {
        Some(before)
            if source_code.value(last) == ";"
                && is_on_next_line
                && source_code.line_of(before.end()) < line =>
        {
            before.span()
        }
        _ => statement,
    }
}

/// `import a from "a"` and `import a = b`.
fn is_import(statement: &Statement) -> bool {
    matches!(statement, Statement::ImportDeclaration(_) | Statement::TSImportEqualsDeclaration(_))
}

/// Whether the call is in a function or a block, which can run later or not at all.
fn is_nested(node: NodeId, ctx: &LintContext, original: Original) -> bool {
    ctx.nodes().ancestor_kinds(node).any(|kind| match kind {
        AstKind::Function(_)
        | AstKind::ArrowFunctionExpression(_)
        | AstKind::FunctionBody(_)
        | AstKind::BlockStatement(_)
        | AstKind::ObjectExpression(_)
        | AstKind::Decorator(_) => true,
        AstKind::ClassBody(_) => original == Original::ImportX,
        _ => false,
    })
}

/// Where a statement starts, or the first decorator of its class.
fn start_with_decorators(statement: &Statement) -> u32 {
    let class: Option<&Class> = match statement {
        Statement::ClassDeclaration(class) => Some(class),
        Statement::ExportDeclaration(export) => match &export.declaration {
            Declaration::ClassDeclaration(class) => Some(class),
            _ => None,
        },
        Statement::ExportDefaultDeclaration(export) => match &export.declaration {
            ExportDefaultDeclarationKind::ClassDeclaration(class) => Some(class),
            _ => None,
        },
        _ => None,
    };
    class
        .and_then(|class| class.decorators.first())
        .map_or(statement.span().start, |decorator| decorator.span.start)
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NewlineAfterImport>();
}
