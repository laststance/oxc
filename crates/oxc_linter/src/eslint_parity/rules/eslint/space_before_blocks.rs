use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::{Kind, Token};
use oxc_span::Span;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::{
        SourceCode,
        utils::{
            eslint_tokens::{is_keyword, is_keyword_as_name},
            scope_manager::ecma_version,
        },
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct SpaceBeforeBlocks(Box<Config>);

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(untagged)]
enum Config {
    /// One setting for every block.
    All(Mode),
    /// One setting per kind of block. A kind that is left out is not checked.
    Each(PerKind),
}

impl Default for Config {
    fn default() -> Self {
        Self::All(Mode::Always)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Mode {
    Always,
    Never,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Setting {
    Always,
    Never,
    #[default]
    Off,
}

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
struct PerKind {
    /// Blocks after keywords and conditions.
    keywords: Setting,
    /// Function bodies.
    functions: Setting,
    /// Class bodies.
    classes: Setting,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Enforces spacing before the `{` of a block.
    ///
    /// ### Why is this bad?
    ///
    /// Mixed spacing before blocks makes code look uneven and harder to scan.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// <!-- oxfmt-ignore-start -->
    /// ```js
    /// if (a){
    ///   b();
    /// }
    /// ```
    /// <!-- oxfmt-ignore-end -->
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// if (a) {
    ///   b();
    /// }
    /// ```
    SpaceBeforeBlocks,
    eslint,
    style,
    tokens,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Enforce consistent spacing before blocks.",
);

impl Rule for SpaceBeforeBlocks {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let per_kind = match *self.0 {
            Config::All(mode) => {
                let setting = match mode {
                    Mode::Always => Setting::Always,
                    Mode::Never => Setting::Never,
                };
                PerKind { keywords: setting, functions: setting, classes: setting }
            }
            Config::Each(per_kind) => per_kind,
        };
        match node.kind() {
            AstKind::BlockStatement(block) => {
                check(block.span, node, per_kind.keywords, false, &ctx.source_code(), ctx);
            }
            AstKind::FunctionBody(body) => {
                check(body.span, node, per_kind.functions, true, &ctx.source_code(), ctx);
            }
            AstKind::ClassBody(body) => {
                check(body.span, node, per_kind.classes, false, &ctx.source_code(), ctx);
            }
            // The `{` of the cases is not a node, so the token stands for it
            AstKind::SwitchStatement(switch) => {
                let source_code = ctx.source_code();
                let open = if let Some(case) = switch.cases.first() {
                    source_code.token_before(case.span.start)
                } else {
                    let tokens = source_code.tokens_in(switch.span);
                    tokens.len().checked_sub(2).map(|index| &tokens[index])
                };
                if let Some(open) = open {
                    check(open.span(), node, per_kind.keywords, false, &source_code, ctx);
                }
            }
            _ => {}
        }
    }
}

/// Reports the space before one block, `checkPrecedingSpace` in the original.
///
/// @param block - Span of the block, or of the `{` of a `switch`.
/// @param is_function_body - A keyword before a function body does not hand it to another rule.
fn check<'a>(
    block: Span,
    node: &AstNode<'a>,
    setting: Setting,
    is_function_body: bool,
    source_code: &SourceCode<'_>,
    ctx: &LintContext<'a>,
) {
    let Some(preceding) = source_code.token_before(block.start) else { return };
    // `arrow-spacing`, `keyword-spacing` and `switch-colon-spacing` own these places
    if preceding.kind() == Kind::Arrow
        || (!is_function_body && is_keyword_token(preceding, node, source_code, ctx))
        || (preceding.kind() == Kind::Colon
            && matches!(node.kind(), AstKind::BlockStatement(_))
            // Only the colon of a `case` can stand right before a block that is its statement
            && matches!(ctx.nodes().parent_kind(node.id()), AstKind::SwitchCase(_)))
        || !source_code.is_same_line(preceding.end(), block.start)
    {
        return;
    }
    let has_space = source_code.is_space_between(preceding.end(), block.start);
    if setting == Setting::Always && !has_space {
        ctx.diagnostic_with_fix(
            OxcDiagnostic::warn("Missing space before opening brace.").with_label(block),
            |fixer| fixer.insert_text_before_range(block, " "),
        );
    } else if setting == Setting::Never && has_space {
        let gap = Span::new(preceding.end(), block.start);
        ctx.diagnostic_with_fix(
            OxcDiagnostic::warn("Unexpected space before opening brace.").with_label(block),
            |fixer| fixer.delete_range(gap),
        );
    }
}

/// Mirrors `astUtils.isKeywordToken` for the token in front of a block.
fn is_keyword_token<'a>(
    token: &Token,
    node: &AstNode<'a>,
    source_code: &SourceCode<'_>,
    ctx: &LintContext<'a>,
) -> bool {
    let is_member = || {
        source_code
            .token_before(token.start())
            .is_some_and(|it| matches!(it.kind(), Kind::Dot | Kind::QuestionDot))
    };
    // Only a name can stand in front of a class body, as in `class A extends a.if {`, or one of these two
    let is_name = matches!(node.kind(), AstKind::ClassBody(_))
        && (!matches!(token.kind(), Kind::Class | Kind::This) || is_member());
    let is_type_keyword = if is_name { is_keyword_as_name } else { is_keyword };
    is_type_keyword(token.kind(), ctx.source_type().is_typescript(), ecma_version(ctx))
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<SpaceBeforeBlocks>();
}
