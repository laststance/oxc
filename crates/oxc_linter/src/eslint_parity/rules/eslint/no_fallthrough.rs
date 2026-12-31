use std::sync::LazyLock;

use rustc_hash::FxHashMap;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind, Comment,
    ast::{Statement, SwitchCase},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::{
        SourceCode,
        source_code::{is_line_break, is_whitespace},
        utils::{
            code_path::{CodePathRule, CurrentPath, analyze_code_paths},
            ecma_regex::{EcmaRegex, deserialize_pattern},
        },
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct NoFallthrough(Box<NoFallthroughConfig>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct NoFallthroughConfig {
    /// Allow an empty `case` with blank lines behind it.
    allow_empty_case: bool,
    /// Regular expression for a comment that allows a fallthrough.
    #[serde(deserialize_with = "deserialize_pattern")]
    #[schemars(with = "Option<String>")]
    comment_pattern: Option<EcmaRegex>,
    /// Report such a comment where no fallthrough can happen.
    report_unused_fallthrough_comment: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows a `case` that runs on into the next one without a comment that says so.
    ///
    /// ### Why is this bad?
    ///
    /// A missing `break` is a common mistake.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// switch (foo) {
    ///   case 1:
    ///     doSomething();
    ///   case 2:
    ///     break;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// switch (foo) {
    ///   case 1:
    ///     doSomething();
    ///   // falls through
    ///   case 2:
    ///     break;
    /// }
    /// ```
    NoFallthrough,
    eslint,
    pedantic,
    tokens,
    config = NoFallthroughConfig,
    version = "1.100.0",
    short_description = "Disallow fallthrough of `case` statements.",
);

static DEFAULT_COMMENT: LazyLock<EcmaRegex> =
    LazyLock::new(|| EcmaRegex::new(r"falls?\s?through", "iu").unwrap());

/// `directivesPattern` of ESLint.
static DIRECTIVE: LazyLock<EcmaRegex> = LazyLock::new(|| {
    EcmaRegex::new(
        r"^(eslint(?:-env|-enable|-disable(?:(?:-next)?-line)?)?|exported|globals?)(?:\s|$)",
        "u",
    )
    .unwrap()
});

/// Notes for each `case` whether code can reach its end.
#[derive(Default)]
struct Reachability(FxHashMap<u32, bool>);

impl<'a> CodePathRule<'a> for Reachability {
    fn leave_node(&mut self, node: AstKind<'a>, path: &CurrentPath<'_>) {
        if let AstKind::SwitchCase(case) = node {
            self.0.insert(case.span.start, path.is_reachable());
        }
    }
}

impl NoFallthrough {
    fn is_fallthrough_comment(&self, comment: &Comment, source_code: &SourceCode) -> bool {
        let value = source_code.text_of(comment.content_span());
        let is_match = self.0.comment_pattern.as_ref().unwrap_or(&DEFAULT_COMMENT).is_match(value);
        // A comment that configures ESLint is not one
        let trimmed = value.trim_matches(|c| is_whitespace(c) || is_line_break(c));
        is_match && !DIRECTIVE.is_match(trimmed)
    }

    /// The comment that allows `case` to run on into `next`.
    fn fallthrough_comment<'c>(
        &self,
        case: &SwitchCase,
        next: &SwitchCase,
        source_code: &SourceCode<'c>,
    ) -> Option<&'c Comment> {
        // It can be the last line inside the block of the case
        if let [Statement::BlockStatement(block)] = case.consequent.as_slice()
            && let Some(brace) = source_code.last_token(block.span)
            && let Some(comment) = source_code.comments_before(brace.start()).last()
            && self.is_fallthrough_comment(comment, source_code)
        {
            return Some(comment);
        }
        source_code
            .comments_before(next.span.start)
            .last()
            .filter(|comment| self.is_fallthrough_comment(comment, source_code))
    }
}

impl Rule for NoFallthrough {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<NoFallthroughConfig>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run_once(&self, ctx: &LintContext) {
        let switches = || {
            ctx.nodes().iter().filter_map(|node| match node.kind() {
                AstKind::SwitchStatement(statement) if statement.cases.len() > 1 => Some(statement),
                _ => None,
            })
        };
        // Only a `case` with another behind it can fall through
        if switches().next().is_none() {
            return;
        }
        let mut reachability = Reachability::default();
        analyze_code_paths(ctx.nodes().program(), &mut reachability);

        let source_code = ctx.source_code();
        for statement in switches() {
            for pair in statement.cases.windows(2) {
                let (case, next): (&SwitchCase, &SwitchCase) = (&pair[0], &pair[1]);
                let is_exit_reachable =
                    reachability.0.get(&case.span.start).copied().unwrap_or_default();
                let comment = self.fallthrough_comment(case, next, &source_code);
                // An empty case only counts with a blank line behind it
                let is_fallthrough = is_exit_reachable
                    && (!case.consequent.is_empty()
                        || (!self.0.allow_empty_case
                            && source_code.token_after(case.span.end).is_some_and(|token| {
                                source_code.line_of(token.start())
                                    > source_code.line_of(case.span.end) + 1
                            })));
                match comment {
                    None if is_fallthrough => {
                        let kind = if next.test.is_some() { "case" } else { "default" };
                        ctx.diagnostic(
                            OxcDiagnostic::warn(format!(
                                "Expected a 'break' statement before '{kind}'."
                            ))
                            .with_label(next.span),
                        );
                    }
                    Some(comment)
                        if self.0.report_unused_fallthrough_comment && !is_exit_reachable =>
                    {
                        ctx.diagnostic(
                            OxcDiagnostic::warn(
                                "Found a comment that would permit fallthrough, but case cannot \
                                 fall through.",
                            )
                            .with_label(comment.span),
                        );
                    }
                    _ => {}
                }
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoFallthrough>();
}
