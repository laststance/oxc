use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::estree_nodes::estree_span,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct ArrayBracketNewline(Box<Config>);

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum Config {
    Keyword(Keyword),
    Object(Object),
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Keyword {
    /// Require line breaks inside the brackets.
    Always,
    /// Disallow line breaks inside the brackets.
    Never,
    /// Require both brackets to have a line break, or neither.
    Consistent,
}

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default)]
pub struct Object {
    /// Require line breaks if a line break is inside the brackets.
    multiline: Option<bool>,
    /// Require line breaks from this number of elements on.
    #[serde(rename = "minItems")]
    min_items: Option<u64>,
}

impl Default for Config {
    fn default() -> Self {
        Self::Object(Object { multiline: Some(true), min_items: None })
    }
}

impl Config {
    /// Returns `multiline`, `minItems` and `consistent`.
    fn normalize(&self) -> (bool, u64, bool) {
        match self {
            Self::Keyword(Keyword::Consistent) => (false, u64::MAX, true),
            Self::Keyword(Keyword::Always) => (false, 0, false),
            Self::Keyword(Keyword::Never) => (false, u64::MAX, false),
            Self::Object(object) if object.min_items == Some(0) => (false, 0, false),
            Self::Object(object) => {
                (object.multiline.unwrap_or(false), object.min_items.unwrap_or(u64::MAX), false)
            }
        }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Enforces line breaks after `[` and before `]` of arrays.
    ///
    /// ### Why is this bad?
    ///
    /// Brackets that open and close in different ways are harder to scan.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// <!-- oxfmt-ignore-start -->
    /// ```js
    /// const list = [1
    /// ];
    /// ```
    /// <!-- oxfmt-ignore-end -->
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const list = [1];
    /// ```
    ArrayBracketNewline,
    eslint,
    style,
    tokens,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Enforce linebreaks after opening and before closing array brackets.",
);

impl Rule for ArrayBracketNewline {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let mut span = node.kind().span();
        let count = match node.kind() {
            AstKind::ArrayExpression(array) => array.elements.len(),
            AstKind::ArrayPattern(pattern) => {
                // The last token of an annotated pattern is the one of its type
                span.end = estree_span(ctx, node).end;
                pattern.elements.len() + usize::from(pattern.rest.is_some())
            }
            AstKind::ArrayAssignmentTarget(target) => {
                target.elements.len() + usize::from(target.rest.is_some())
            }
            _ => return,
        };
        self.check(span, count, ctx);
    }
}

impl ArrayBracketNewline {
    fn check(&self, span: Span, count: usize, ctx: &LintContext) {
        let (multiline, min_items, consistent) = self.0.normalize();
        let source_code = ctx.source_code();
        let (Some(open), Some(close)) =
            (source_code.first_token(span), source_code.last_token(span))
        else {
            return;
        };
        let (Some(first_or_comment), Some(last_or_comment), Some(first), Some(last)) = (
            source_code.token_or_comment_after(open.end()),
            source_code.token_or_comment_before(close.start()),
            source_code.token_after(open.end()),
            source_code.token_before(close.start()),
        ) else {
            return;
        };
        let spans_lines = !source_code.is_same_line(first_or_comment.start, last_or_comment.end);
        let is_comment = |span: Span| {
            let text = source_code.text_of(span);
            text.starts_with("//") || text.starts_with("/*")
        };
        let needs_breaks = count as u64 >= min_items
            || (multiline && count > 0 && spans_lines)
            // A single block comment of several lines
            || (count == 0
                && source_code.text_of(first_or_comment).starts_with("/*")
                && spans_lines
                && first_or_comment == last_or_comment)
            || (consistent && !source_code.is_same_line(open.end(), first.start()));
        let break_after_open = !source_code.is_same_line(open.end(), first.start());
        let break_before_close = !source_code.is_same_line(last.end(), close.start());

        let report = |message: &'static str, at: Span, fix: Option<(Span, &'static str)>| {
            let diagnostic = OxcDiagnostic::warn(message).with_label(at);
            match fix {
                Some((range, text)) => {
                    ctx.diagnostic_with_fix(diagnostic, |fixer| fixer.replace(range, text));
                }
                None => ctx.diagnostic(diagnostic),
            }
        };

        if needs_breaks {
            if !break_after_open {
                let fix = Some((Span::empty(open.end()), "\n"));
                report("A linebreak is required after '['.", open.span(), fix);
            }
            if !break_before_close {
                let fix = Some((Span::empty(close.start()), "\n"));
                report("A linebreak is required before ']'.", close.span(), fix);
            }
        } else {
            // A fix would remove a comment, so there is none then
            if break_after_open {
                let fix = (!is_comment(first_or_comment))
                    .then(|| (Span::new(open.end(), first_or_comment.start), ""));
                report("There should be no linebreak after '['.", open.span(), fix);
            }
            if break_before_close {
                let fix = (!is_comment(last_or_comment))
                    .then(|| (Span::new(last_or_comment.end, close.start()), ""));
                report("There should be no linebreak before ']'.", close.span(), fix);
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<ArrayBracketNewline>();
}
