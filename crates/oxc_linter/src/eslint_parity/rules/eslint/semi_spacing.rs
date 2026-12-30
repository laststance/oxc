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
    eslint_parity::{SourceCode, utils::eslint_blocks::is_token_on_same_line},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct SemiSpacing(Config);

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
struct Config {
    /// Require a space before a semicolon.
    before: bool,
    /// Require a space after a semicolon.
    after: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self { before: false, after: true }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Enforces spacing before and after semicolons.
    ///
    /// ### Why is this bad?
    ///
    /// A space before a semicolon, or none after it, makes statements harder to tell apart.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// <!-- oxfmt-ignore-start -->
    /// ```js
    /// var foo = 1 ;var bar = 2;
    /// ```
    /// <!-- oxfmt-ignore-end -->
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// var foo = 1; var bar = 2;
    /// ```
    SemiSpacing,
    eslint,
    style,
    tokens,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Enforce consistent spacing before and after semicolons.",
);

impl Rule for SemiSpacing {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(config.into_inner()))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            AstKind::VariableDeclaration(_)
            | AstKind::ExpressionStatement(_)
            | AstKind::Directive(_)
            | AstKind::BreakStatement(_)
            | AstKind::ContinueStatement(_)
            | AstKind::DebuggerStatement(_)
            | AstKind::DoWhileStatement(_)
            | AstKind::ReturnStatement(_)
            | AstKind::ThrowStatement(_)
            | AstKind::ImportDeclaration(_)
            | AstKind::ExportDeclaration(_)
            | AstKind::ExportNamedDeclaration(_)
            | AstKind::ExportFromDeclaration(_)
            | AstKind::ExportAllDeclaration(_)
            | AstKind::ExportDefaultDeclaration(_) => {
                self.check_last_token(node.kind().span(), ctx);
            }
            // ESTree gives an abstract property its own node type, which the original skips
            AstKind::PropertyDefinition(property)
                if property.r#type == PropertyDefinitionType::PropertyDefinition =>
            {
                self.check_last_token(property.span, ctx);
            }
            AstKind::ForStatement(statement) => {
                let source_code = ctx.source_code();
                // ESTree has no parentheses node, so the token after `(a)` is `)`
                let init = statement.init.as_ref().map(|init| {
                    init.as_expression().map_or_else(
                        || init.span(),
                        |expression| expression.without_parentheses().span(),
                    )
                });
                let test = statement.test.as_ref().map(|test| test.without_parentheses().span());
                for span in [init, test].into_iter().flatten() {
                    if let Some(token) = source_code.token_after(span.end) {
                        self.check(token, &source_code, ctx);
                    }
                }
            }
            _ => {}
        }
    }
}

impl SemiSpacing {
    /// Checks the semicolon that ends a statement, if it has one.
    fn check_last_token(&self, span: Span, ctx: &LintContext<'_>) {
        let source_code = ctx.source_code();
        if let Some(token) = source_code.last_token(span) {
            self.check(token, &source_code, ctx);
        }
    }

    /// Reports the spacing around one semicolon, `checkSemicolonSpacing` in the original.
    fn check(&self, token: &Token, source_code: &SourceCode<'_>, ctx: &LintContext<'_>) {
        if token.kind() != Kind::Semicolon {
            return;
        }
        let before = source_code.token_before(token.start());
        let after = source_code.token_after(token.end());

        let leading = before.filter(|before| {
            is_token_on_same_line(source_code, before.span(), token.span())
                && source_code.is_space_between(before.end(), token.start())
        });
        if let Some(before) = leading {
            if !self.0.before {
                let gap = Span::new(before.end(), token.start());
                ctx.diagnostic_with_fix(
                    OxcDiagnostic::warn("Unexpected whitespace before semicolon.").with_label(gap),
                    |fixer| fixer.delete_range(gap),
                );
            }
        } else if self.0.before {
            ctx.diagnostic_with_fix(
                OxcDiagnostic::warn("Missing whitespace before semicolon.")
                    .with_label(token.span()),
                |fixer| fixer.insert_text_before_range(token.span(), " "),
            );
        }

        let is_first_in_line = before.is_none_or(|before| {
            !is_token_on_same_line(source_code, before.span(), token.span())
        });
        let Some(after) = after else { return };
        // Nothing to check at the end of a line or right before `}` or `)`
        if is_first_in_line
            || !is_token_on_same_line(source_code, token.span(), after.span())
            || matches!(after.kind(), Kind::RCurly | Kind::RParen)
        {
            return;
        }
        if source_code.is_space_between(token.end(), after.start()) {
            if !self.0.after {
                let gap = Span::new(token.end(), after.start());
                ctx.diagnostic_with_fix(
                    OxcDiagnostic::warn("Unexpected whitespace after semicolon.").with_label(gap),
                    |fixer| fixer.delete_range(gap),
                );
            }
        } else if self.0.after {
            ctx.diagnostic_with_fix(
                OxcDiagnostic::warn("Missing whitespace after semicolon.").with_label(token.span()),
                |fixer| fixer.insert_text_after_range(token.span(), " "),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<SemiSpacing>();
}
