use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{AstKind, ast::PropertyDefinitionType};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Token;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::SourceCode,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct SpaceInfixOps(Config);

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
struct Config {
    /// Allow `a|0` without spaces.
    int32_hint: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires spaces around infix operators.
    ///
    /// ### Why is this bad?
    ///
    /// Operators without spaces around them are easy to miss.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// <!-- oxfmt-ignore-start -->
    /// ```js
    /// const c = a+b;
    /// ```
    /// <!-- oxfmt-ignore-end -->
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const c = a + b;
    /// ```
    SpaceInfixOps,
    eslint,
    style,
    tokens,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Require spacing around infix operators.",
);

impl Rule for SpaceInfixOps {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(config.into_inner()))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        // Each operator is the first token with its text after the left side ends
        match node.kind() {
            AstKind::BinaryExpression(expression) => {
                let left = expression.left.span();
                self.check_binary(left, expression.operator.as_str(), expression.span, ctx);
            }
            AstKind::LogicalExpression(expression) => {
                let left = expression.left.span();
                self.check_binary(left, expression.operator.as_str(), expression.span, ctx);
            }
            // ESTree has `#a in b` as a `BinaryExpression`
            AstKind::PrivateInExpression(expression) => {
                self.check_binary(expression.left.span, "in", expression.span, ctx);
            }
            AstKind::AssignmentExpression(expression) => {
                let left = expression.left.span();
                self.check_binary(left, expression.operator.as_str(), expression.span, ctx);
            }
            // The next four are each an `AssignmentPattern` in ESTree
            AstKind::AssignmentPattern(pattern) => {
                self.check_binary(pattern.left.span(), "=", pattern.span, ctx);
            }
            AstKind::AssignmentTargetWithDefault(target) => {
                self.check_binary(target.binding.span(), "=", target.span, ctx);
            }
            AstKind::AssignmentTargetPropertyIdentifier(property) if property.init.is_some() => {
                self.check_binary(property.binding.span, "=", property.span, ctx);
            }
            AstKind::FormalParameter(parameter) if parameter.initializer.is_some() => {
                let left = parameter
                    .type_annotation
                    .as_ref()
                    .map_or_else(|| parameter.pattern.span(), |annotation| annotation.span);
                self.check_binary(left, "=", parameter.span, ctx);
            }
            AstKind::ConditionalExpression(expression) => {
                let source_code = ctx.source_code();
                let operators =
                    [(expression.test.span(), "?"), (expression.consequent.span(), ":")];
                for (left, operator) in operators {
                    if let Some(token) = find_unspaced(left, operator, &source_code) {
                        report(token, &source_code, ctx);
                    }
                }
            }
            AstKind::VariableDeclarator(declarator) if declarator.init.is_some() => {
                let left = declarator
                    .type_annotation
                    .as_ref()
                    .map_or_else(|| declarator.id.span(), |annotation| annotation.span);
                let source_code = ctx.source_code();
                if let Some(token) = find_unspaced(left, "=", &source_code) {
                    report(token, &source_code, ctx);
                }
            }
            AstKind::PropertyDefinition(property)
                if property.r#type == PropertyDefinitionType::PropertyDefinition =>
            {
                let Some(value) = &property.value else { return };
                let source_code = ctx.source_code();
                // Keys and type annotations can hold tokens, so the search goes backwards
                let mut token = source_code.token_before(value.span().start);
                while let Some(found) = token.filter(|token| source_code.value(token) != "=") {
                    token = source_code.token_before(found.start());
                }
                if let Some(token) = token.filter(|token| !is_spaced(token, &source_code)) {
                    report(token, &source_code, ctx);
                }
            }
            _ => {}
        }
    }
}

impl SpaceInfixOps {
    /// Checks one operator of an expression or a default value, `checkBinary` in the original.
    ///
    /// @param left - Span that ends before the operator.
    /// @param span - Whole expression, whose end the `int32Hint` option looks at.
    fn check_binary(&self, left: Span, operator: &str, span: Span, ctx: &LintContext<'_>) {
        let source_code = ctx.source_code();
        if let Some(token) = find_unspaced(left, operator, &source_code)
            && !(self.0.int32_hint && source_code.text_of(span).ends_with("|0"))
        {
            report(token, &source_code, ctx);
        }
    }
}

/// The operator after `left`, if one of its sides has no space.
fn find_unspaced<'c>(
    left: Span,
    operator: &str,
    source_code: &SourceCode<'c>,
) -> Option<&'c Token> {
    let mut token = source_code.token_after(left.end);
    while let Some(found) = token.filter(|token| source_code.value(token) != operator) {
        token = source_code.token_after(found.end());
    }
    token.filter(|token| !is_spaced(token, source_code))
}

/// Whether something separates the operator from both neighbors.
fn is_spaced(token: &Token, source_code: &SourceCode<'_>) -> bool {
    let (Some(before), Some(after)) =
        (source_code.token_before(token.start()), source_code.token_after(token.end()))
    else {
        return true;
    };
    source_code.is_space_between(before.end(), token.start())
        && source_code.is_space_between(token.end(), after.start())
}

/// Reports an operator. The fix adds a space on each side where the operator touches a token.
fn report(token: &Token, source_code: &SourceCode<'_>, ctx: &LintContext<'_>) {
    let operator = source_code.value(token);
    let before = source_code.token_before(token.start());
    let after = source_code.token_after(token.end());
    let mut text = String::new();
    if before.is_some_and(|before| before.end() == token.start()) {
        text.push(' ');
    }
    text.push_str(operator);
    if after.is_some_and(|after| after.start() == token.end()) {
        text.push(' ');
    }
    ctx.diagnostic_with_fix(
        OxcDiagnostic::warn(format!("Operator '{operator}' must be spaced."))
            .with_label(token.span()),
        |fixer| fixer.replace(token.span(), text),
    );
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<SpaceInfixOps>();
}
