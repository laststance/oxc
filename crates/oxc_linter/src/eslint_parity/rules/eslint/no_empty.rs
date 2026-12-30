use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Kind;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct NoEmpty(NoEmptyConfig);

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct NoEmptyConfig {
    /// Allow an empty `catch` block.
    allow_empty_catch: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows empty blocks and `switch` statements without a comment.
    ///
    /// ### Why is this bad?
    ///
    /// An empty block is often what is left of a refactoring, or code that was never written.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// if (foo) {}
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// if (foo) {
    ///   // nothing to do
    /// }
    /// ```
    NoEmpty,
    eslint,
    restriction,
    tokens,
    suggestion,
    config = NoEmptyConfig,
    version = "1.100.0",
    short_description = "Disallow empty block statements.",
);

/// Reports `span` and offers to put a comment between `inside`.
fn report(kind: &str, span: Span, inside: Span, ctx: &LintContext) {
    ctx.diagnostic_with_suggestion(
        OxcDiagnostic::warn(format!("Empty {kind} statement.")).with_label(span),
        |fixer| {
            fixer
                .replace(inside, " /* empty */ ")
                .with_message(format!("Add comment inside empty {kind} statement."))
        },
    );
}

impl Rule for NoEmpty {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<NoEmptyConfig>>(value)
            .map(|config| Self(config.into_inner()))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            // The body of a function is another node, so an empty function stays fine
            AstKind::BlockStatement(block) => {
                if !block.body.is_empty()
                    || (self.0.allow_empty_catch
                        && matches!(ctx.nodes().parent_kind(node.id()), AstKind::CatchClause(_)))
                    || ctx.source_code().comments_exist_between(block.span.start, block.span.end)
                {
                    return;
                }
                let inside = Span::new(block.span.start + 1, block.span.end - 1);
                report("block", block.span, inside, ctx);
            }
            AstKind::SwitchStatement(statement) if statement.cases.is_empty() => {
                let source_code = ctx.source_code();
                let discriminant = statement.discriminant.span().end;
                let Some(opening) = source_code.token_after_of(discriminant, Kind::LCurly) else {
                    return;
                };
                let inside = Span::new(opening.end(), statement.span.end - 1);
                if source_code.comments_exist_between(inside.start, inside.end) {
                    return;
                }
                report("switch", Span::new(opening.start(), statement.span.end), inside, ctx);
            }
            _ => {}
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoEmpty>();
}
