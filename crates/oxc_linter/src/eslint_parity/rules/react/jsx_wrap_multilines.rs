use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{Expression, JSXAttributeValue},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Kind;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::{SourceCode, utils::eslint_spacing::token_or_comment_value},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct JsxWrapMultilines(Box<Config>);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
enum Mode {
    Ignore,
    /// Require parentheses around JSX over several lines.
    Parens,
    /// Also require the parentheses to be on lines of their own.
    ParensNewLine,
    /// Disallow parentheses.
    Never,
}

/// A mode, or `true` for `"parens"` and `false` for `"ignore"`.
#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(untagged)]
enum Setting {
    Mode(Mode),
    Enabled(bool),
}

impl Setting {
    /// The mode that the setting stands for.
    fn mode(self) -> Mode {
        match self {
            Self::Mode(mode) => mode,
            Self::Enabled(true) => Mode::Parens,
            Self::Enabled(false) => Mode::Ignore,
        }
    }
}

/// What to require for JSX in each position.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
struct Config {
    declaration: Setting,
    assignment: Setting,
    #[serde(rename = "return")]
    returned: Setting,
    arrow: Setting,
    condition: Setting,
    logical: Setting,
    prop: Setting,
}

impl Default for Config {
    fn default() -> Self {
        let parens = Setting::Mode(Mode::Parens);
        let ignore = Setting::Mode(Mode::Ignore);
        Self {
            declaration: parens,
            assignment: parens,
            returned: parens,
            arrow: parens,
            condition: ignore,
            logical: ignore,
            prop: ignore,
        }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires or disallows parentheses around JSX that spans several lines.
    ///
    /// ### Why is this bad?
    ///
    /// Without parentheses the first line of multiline JSX sits far from the rest of it.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// const hello = <div>
    ///   <p>Hello</p>
    /// </div>;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// const hello = (
    ///   <div>
    ///     <p>Hello</p>
    ///   </div>
    /// );
    /// ```
    JsxWrapMultilines,
    react,
    style,
    tokens,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow missing parentheses around multiline JSX.",
);

/// `check`: looks at one expression if it is JSX. Every listener of the original ends here.
fn check(expression: &Expression, setting: Setting, source_code: &SourceCode, ctx: &LintContext) {
    let expression = expression.without_parentheses();
    if !matches!(expression, Expression::JSXElement(_) | Expression::JSXFragment(_)) {
        return;
    }
    let span = expression.span();
    let mode = setting.mode();
    let before = source_code.token_before(span.start);
    let after = source_code.token_after(span.end);
    // Any parenthesis around the node counts, also the one of a call
    let around = before
        .zip(after)
        .filter(|(before, after)| before.kind() == Kind::LParen && after.kind() == Kind::RParen);
    let multiline = !source_code.is_same_line(span.start, span.end);
    let text = ctx.source_range(span);
    let report = |message: &'static str| OxcDiagnostic::warn(message).with_label(span);
    let missing = || report("Missing parentheses around multilines JSX");

    if mode == Mode::Parens && around.is_none() && multiline {
        ctx.diagnostic_with_fix(missing(), |fixer| fixer.replace(span, format!("({text})")));
    }

    if mode == Mode::ParensNewLine && multiline {
        if let Some((before, after)) = around {
            let opening = source_code.is_same_line(before.end(), span.start);
            let closing = source_code.is_same_line(span.end, after.end());
            if opening || closing {
                ctx.diagnostic_with_fix(
                    report("Parentheses around JSX should be on separate lines"),
                    |fixer| {
                        let line_break = |is_needed| if is_needed { "\n" } else { "" };
                        let fixed = [line_break(opening), text, line_break(closing)].concat();
                        fixer.replace(span, fixed)
                    },
                );
            }
        } else {
            let before = source_code.token_or_comment_before(span.start);
            match before.filter(|before| !source_code.is_same_line(before.end, span.start)) {
                Some(before) => {
                    let after = source_code.token_or_comment_after(span.end);
                    ctx.diagnostic_with_fix(missing(), |fixer| {
                        // A comment counts here, with its text as the token
                        let value = token_or_comment_value(source_code, before);
                        let space = if value == "{" || value == "[" { "" } else { " " };
                        let value = value.trim();
                        let end = after
                            .filter(|after| {
                                matches!(token_or_comment_value(source_code, *after), ";" | "}")
                            })
                            .map_or(span.end, |after| after.start);
                        let column = source_code.column_of(span.start);
                        // The original crashes if the column is 1
                        let indent = " ".repeat(column);
                        let outdent = " ".repeat(column.saturating_sub(2));
                        fixer.replace(
                            Span::new(before.start, end),
                            format!("{value}{space}(\n{indent}{text}\n{outdent})"),
                        )
                    });
                }
                None => {
                    ctx.diagnostic_with_fix(missing(), |fixer| {
                        fixer.replace(span, format!("(\n{text}\n)"))
                    });
                }
            }
        }
    }

    if mode == Mode::Never
        && let Some((before, after)) = around
    {
        ctx.diagnostic_with_fix(report("Expected no parentheses around multilines JSX"), |fixer| {
            fixer.replace(Span::new(before.start(), after.end()), text.to_string())
        });
    }
}

impl Rule for JsxWrapMultilines {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let config = &*self.0;
        let is_enabled = |setting: Setting| setting.mode() != Mode::Ignore;
        let checked = |expression: &Expression, setting: Setting| {
            if is_enabled(setting) {
                check(expression, setting, &ctx.source_code(), ctx);
            }
        };
        // Without the `condition` setting, both branches count as what is declared or assigned
        let value_or_branches = |value: &Expression, setting: Setting| {
            if !is_enabled(config.condition)
                && let Expression::ConditionalExpression(conditional) = value.without_parentheses()
            {
                checked(&conditional.consequent, setting);
                checked(&conditional.alternate, setting);
            } else {
                checked(value, setting);
            }
        };
        match node.kind() {
            AstKind::VariableDeclarator(declarator) => {
                if let Some(init) = &declarator.init {
                    value_or_branches(init, config.declaration);
                }
            }
            AstKind::AssignmentExpression(assignment) => {
                value_or_branches(&assignment.right, config.assignment);
            }
            AstKind::ReturnStatement(statement) => {
                if let Some(argument) = &statement.argument {
                    checked(argument, config.returned);
                }
            }
            AstKind::ArrowFunctionExpression(arrow) => {
                if let Some(body) = arrow.get_expression() {
                    checked(body, config.arrow);
                }
            }
            AstKind::ConditionalExpression(conditional) => {
                checked(&conditional.consequent, config.condition);
                checked(&conditional.alternate, config.condition);
            }
            AstKind::LogicalExpression(logical) => checked(&logical.right, config.logical),
            AstKind::JSXAttribute(attribute) => {
                if let Some(JSXAttributeValue::ExpressionContainer(container)) = &attribute.value
                    && let Some(expression) = container.expression.as_expression()
                {
                    checked(expression, config.prop);
                }
            }
            _ => {}
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<JsxWrapMultilines>();
}
