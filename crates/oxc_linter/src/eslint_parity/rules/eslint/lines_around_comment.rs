use lazy_regex::{Lazy, Regex};
use rustc_hash::FxHashSet;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{ArrowFunctionBody, Expression, Statement},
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
        source_code::is_whitespace,
        utils::{
            estree::{estree_span, nodes_at},
            js_regex::{deserialize_js_regex, js_regex},
        },
    },
    rule::{DefaultRuleConfig, Rule},
};

/// Comments that tools read, which the rule leaves alone.
static DEFAULT_IGNORE_PATTERN: Lazy<Regex> = Lazy::new(|| {
    js_regex(r"^\s*(?:eslint|jshint\s+|jslint\s+|istanbul\s+|globals?\s+|exported\s+|jscs)").unwrap()
});

#[derive(Debug, Default, Clone)]
pub struct LinesAroundComment(Box<Config>);

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct Config {
    /// Requires an empty line before block comments.
    before_block_comment: bool,
    /// Requires an empty line after block comments.
    after_block_comment: bool,
    /// Requires an empty line before line comments.
    before_line_comment: bool,
    /// Requires an empty line after line comments.
    after_line_comment: bool,
    /// Allows comments at the start of block statements, function bodies, classes, `switch`
    /// statements, and class static blocks.
    allow_block_start: bool,
    /// Allows comments at the end of block statements, function bodies, classes, `switch`
    /// statements, and class static blocks.
    allow_block_end: bool,
    /// Allows comments at the start of classes. `false` wins over `allowBlockStart`.
    allow_class_start: Option<bool>,
    /// Allows comments at the end of classes. `false` wins over `allowBlockEnd`.
    allow_class_end: Option<bool>,
    /// Allows comments at the start of object literals.
    allow_object_start: bool,
    /// Allows comments at the end of object literals.
    allow_object_end: bool,
    /// Allows comments at the start of array literals.
    allow_array_start: bool,
    /// Allows comments at the end of array literals.
    allow_array_end: bool,
    /// Ignores comments that match this regular expression.
    #[serde(deserialize_with = "deserialize_js_regex")]
    #[schemars(with = "Option<String>")]
    ignore_pattern: Option<Regex>,
    /// Ignores comments such as `eslint`, `jshint` and `global`.
    apply_default_ignore_patterns: bool,
    /// Requires an empty line after a hashbang comment.
    after_hashbang_comment: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            before_block_comment: true,
            after_block_comment: false,
            before_line_comment: false,
            after_line_comment: false,
            allow_block_start: false,
            allow_block_end: false,
            allow_class_start: None,
            allow_class_end: None,
            allow_object_start: false,
            allow_object_end: false,
            allow_array_start: false,
            allow_array_end: false,
            ignore_pattern: None,
            apply_default_ignore_patterns: true,
            after_hashbang_comment: false,
        }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires empty lines before or after comments.
    ///
    /// ### Why is this bad?
    ///
    /// Without an empty line it can be unclear which code a comment belongs to.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// var night = "long";
    /// /* what a great and wonderful day */
    /// var day = "great";
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// var night = "long";
    ///
    /// /* what a great and wonderful day */
    /// var day = "great";
    /// ```
    LinesAroundComment,
    eslint,
    style,
    tokens,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Require empty lines around comments.",
);

/// The groups of node types that the options name.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Container {
    ClassBody,
    /// Blocks, `switch` statements and `case` clauses.
    Block,
    Object,
    Array,
}

struct FoundComment<'c> {
    span: Span,
    value: &'c str,
    before: bool,
    after: bool,
}

impl Rule for LinesAroundComment {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run_once(&self, ctx: &LintContext) {
        let config = &*self.0;
        let source_code = ctx.source_code();
        let line_of = |offset| source_code.line_of(offset);
        let comments = self.comments_to_check(&source_code);
        if comments.is_empty() {
            return;
        }
        let comment_lines: FxHashSet<usize> = source_code
            .comment_spans()
            .flat_map(|span| [line_of(span.start), line_of(span.end)])
            .collect();
        let is_comment_or_empty = |line: usize| {
            comment_lines.contains(&line)
                || source_code.text_of(source_code.line_span(line)).chars().all(is_whitespace)
        };
        let nodes = if config.allows_any_place() {
            let starts: Vec<_> = comments.iter().map(|comment| comment.span.start).collect();
            nodes_at(ctx, &starts)
        } else {
            vec![None; comments.len()]
        };

        for (comment, node) in comments.iter().zip(nodes) {
            let span = comment.span;
            let (first_line, last_line) = (line_of(span.start), line_of(span.end));
            // Comments beside code do not count
            let has_code_before = source_code
                .token_before(span.start)
                .is_some_and(|token| line_of(token.end()) == first_line);
            let has_code_after = source_code
                .token_after(span.end)
                .is_some_and(|token| line_of(token.start()) == last_line);
            if has_code_before || has_code_after {
                continue;
            }
            let place = node.map(|node| Place::new(ctx, &source_code, node, span));

            let has_comment_before =
                source_code.comments_before(span.start).last().is_some_and(|previous| {
                    line_of(previous.span.end) == first_line
                });
            if comment.before
                && first_line > 0
                && !is_comment_or_empty(first_line - 1)
                && !has_comment_before
                && !place.as_ref().is_some_and(|place| config.allows_start(place))
            {
                let line_start = source_code.line_span(first_line).start;
                ctx.diagnostic_with_fix(
                    OxcDiagnostic::warn("Expected line before comment.").with_label(span),
                    |fixer| fixer.insert_text_before_range(Span::empty(line_start), "\n"),
                );
            }
            let has_comment_after = source_code
                .token_or_comment_after(span.end)
                .is_some_and(|next| line_of(next.start) == last_line);
            if comment.after
                && last_line + 1 < source_code.line_count()
                && !is_comment_or_empty(last_line + 1)
                && !has_comment_after
                && !place.as_ref().is_some_and(|place| config.allows_end(place))
            {
                ctx.diagnostic_with_fix(
                    OxcDiagnostic::warn("Expected line after comment.").with_label(span),
                    |fixer| fixer.insert_text_after_range(span, "\n"),
                );
            }
        }
    }
}

impl LinesAroundComment {
    /// Leaves out comments that no option covers and comments that a pattern ignores.
    fn comments_to_check<'c>(&self, source_code: &SourceCode<'c>) -> Vec<FoundComment<'c>> {
        let config = &*self.0;
        let hashbang = source_code.hashbang().map(|span| FoundComment {
            span,
            value: source_code.text_of(Span::new(span.start + 2, span.end)),
            before: false,
            after: config.after_hashbang_comment,
        });
        let comments = source_code.comments().iter().map(|comment| {
            let (before, after) = if comment.is_block() {
                (config.before_block_comment, config.after_block_comment)
            } else {
                (config.before_line_comment, config.after_line_comment)
            };
            let value = source_code.text_of(comment.content_span());
            FoundComment { span: comment.span, value, before, after }
        });
        hashbang
            .into_iter()
            .chain(comments)
            .filter(|comment| comment.before || comment.after)
            .filter(|FoundComment { value, .. }| {
                !(config.apply_default_ignore_patterns && DEFAULT_IGNORE_PATTERN.is_match(value))
                    && !config.ignore_pattern.as_ref().is_some_and(|regex| regex.is_match(value))
            })
            .collect()
    }
}

impl Config {
    fn allows_any_place(&self) -> bool {
        self.allow_block_start
            || self.allow_block_end
            || self.allow_class_start == Some(true)
            || self.allow_class_end == Some(true)
            || self.allow_object_start
            || self.allow_object_end
            || self.allow_array_start
            || self.allow_array_end
    }

    fn allows_start(&self, place: &Place) -> bool {
        place.is_at_start
            && ((self.allow_block_start
                && (place.is_in(Container::Block) || place.is_in(Container::ClassBody))
                && !(self.allow_class_start == Some(false) && place.is_in(Container::ClassBody)))
                || (self.allow_class_start == Some(true) && place.is_in(Container::ClassBody))
                || (self.allow_object_start && place.is_in(Container::Object))
                || (self.allow_array_start && place.is_in(Container::Array)))
    }

    fn allows_end(&self, place: &Place) -> bool {
        place.is_at_end
            && ((self.allow_block_end
                && (place.is_in(Container::Block) || place.is_in(Container::ClassBody))
                && !(self.allow_class_end == Some(false) && place.is_in(Container::ClassBody)))
                || (self.allow_class_end == Some(true) && place.is_in(Container::ClassBody))
                || (self.allow_object_end && place.is_in(Container::Object))
                || (self.allow_array_end && place.is_in(Container::Array)))
    }
}

/// Where a comment stands in the node around it.
struct Place {
    /// Type of the node, of its `body` or of its `consequent`. The original checks all three.
    container: Option<Container>,
    /// Whether the comment is on the line after the start of the node.
    is_at_start: bool,
    /// Whether the comment is on the line before the end of the node.
    is_at_end: bool,
}

impl Place {
    fn new<'a>(
        ctx: &LintContext<'a>,
        source_code: &SourceCode,
        node: &AstNode<'a>,
        comment: Span,
    ) -> Self {
        let span = estree_span(ctx, node);
        let mut start = span.start;
        let mut container = container_of(node.kind());
        match node.kind() {
            AstKind::StaticBlock(_) => {
                start = source_code.token_after_of(start, Kind::LCurly).map_or(start, |t| t.start());
                // A comment between `static` and `{` is not inside the block
                if comment.start < start {
                    container = None;
                }
            }
            AstKind::SwitchStatement(statement) => {
                let end = statement.discriminant.without_parentheses().span().end;
                start = source_code.token_after_of(end, Kind::LCurly).map_or(start, |t| t.start());
            }
            _ => {}
        }
        let line_of = |offset| source_code.line_of(offset);
        Self {
            container,
            is_at_start: line_of(comment.start) == line_of(start) + 1,
            is_at_end: line_of(span.end) == line_of(comment.end) + 1,
        }
    }

    fn is_in(&self, container: Container) -> bool {
        self.container == Some(container)
    }
}

fn container_of(kind: AstKind) -> Option<Container> {
    let of_statement = |statement: &Statement| {
        matches!(statement, Statement::BlockStatement(_) | Statement::SwitchStatement(_))
            .then_some(Container::Block)
    };
    let of_expression = |expression: &Expression| match expression.without_parentheses() {
        Expression::ObjectExpression(_) => Some(Container::Object),
        Expression::ArrayExpression(_) => Some(Container::Array),
        _ => None,
    };
    match kind {
        AstKind::ClassBody(_) | AstKind::Class(_) => Some(Container::ClassBody),
        AstKind::BlockStatement(_)
        | AstKind::FunctionBody(_)
        | AstKind::StaticBlock(_)
        | AstKind::SwitchCase(_)
        | AstKind::SwitchStatement(_)
        | AstKind::CatchClause(_) => Some(Container::Block),
        AstKind::ObjectExpression(_)
        | AstKind::ObjectPattern(_)
        | AstKind::ObjectAssignmentTarget(_) => Some(Container::Object),
        AstKind::ArrayExpression(_)
        | AstKind::ArrayPattern(_)
        | AstKind::ArrayAssignmentTarget(_) => Some(Container::Array),
        AstKind::Function(function) => function.body.as_ref().map(|_| Container::Block),
        AstKind::ArrowFunctionExpression(function) => match &function.body {
            ArrowFunctionBody::FunctionBody(_) => Some(Container::Block),
            body => body.as_expression().and_then(of_expression),
        },
        AstKind::ConditionalExpression(expression) => of_expression(&expression.consequent),
        AstKind::IfStatement(statement) => of_statement(&statement.consequent),
        AstKind::ForStatement(statement) => of_statement(&statement.body),
        AstKind::ForInStatement(statement) => of_statement(&statement.body),
        AstKind::ForOfStatement(statement) => of_statement(&statement.body),
        AstKind::WhileStatement(statement) => of_statement(&statement.body),
        AstKind::DoWhileStatement(statement) => of_statement(&statement.body),
        AstKind::WithStatement(statement) => of_statement(&statement.body),
        AstKind::LabeledStatement(statement) => of_statement(&statement.body),
        _ => None,
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<LinesAroundComment>();
}
