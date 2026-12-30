use rustc_hash::FxHashSet;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{Expression, JSXAttributeName, JSXAttributeValue},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};
use oxc_str::CompactStr;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::react_jsx::attribute_name_data,
    rule::{Rule, TupleRuleConfig},
};

#[derive(Debug, Default, Clone)]
pub struct JsxBooleanValue(Box<Config>);

/// The default notation, and the props that take the other one.
#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default)]
struct Config(Mode, Exceptions);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Mode {
    /// `disabled={true}`
    Always,
    /// `disabled`
    #[default]
    Never,
}

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
struct Exceptions {
    /// Props that are written without a value, after `"always"`.
    never: FxHashSet<CompactStr>,
    /// Props that are written with a value, after `"never"`.
    always: FxHashSet<CompactStr>,
    /// Also omit a prop whose value is `false`.
    assume_undefined_is_false: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Enforces whether a `true` value is written out in JSX.
    ///
    /// ### Why is this bad?
    ///
    /// Two ways to write the same prop are inconsistent.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <Hello personal={true} />;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <Hello personal />;
    /// ```
    JsxBooleanValue,
    react,
    style,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Enforce the notation of boolean attributes in JSX.",
);

impl Rule for JsxBooleanValue {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<TupleRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXAttribute(attribute) = node.kind() else { return };
        let Config(mode, exceptions) = &*self.0;
        let listed = match mode {
            Mode::Always => &exceptions.never,
            Mode::Never => &exceptions.always,
        };
        let is_exception = matches!(
            &attribute.name,
            JSXAttributeName::Identifier(name) if listed.contains(name.name.as_str())
        );
        let wants_value = (*mode == Mode::Always) != is_exception;
        let name = attribute_name_data(&attribute.name);
        let span = attribute.span;
        let report = |message: &str| {
            OxcDiagnostic::warn(format!("{message} attribute `{name}`")).with_label(span)
        };

        let Some(value) = &attribute.value else {
            if wants_value {
                ctx.diagnostic_with_fix(report("Value must be set for boolean"), |fixer| {
                    fixer.insert_text_after_range(span, "={true}")
                });
            }
            return;
        };
        let JSXAttributeValue::ExpressionContainer(container) = value else { return };
        let Some(Expression::BooleanLiteral(literal)) =
            container.expression.as_expression().map(Expression::without_parentheses)
        else {
            return;
        };
        if wants_value {
            return;
        }
        if literal.value {
            let removed = Span::new(attribute.name.span().end, value.span().end);
            ctx.diagnostic_with_fix(report("Value must be omitted for boolean"), |fixer| {
                fixer.delete_range(removed)
            });
        } else if exceptions.assume_undefined_is_false {
            let removed = Span::new(attribute.name.span().start, value.span().end);
            ctx.diagnostic_with_fix(
                OxcDiagnostic::warn(format!(
                    "Value must be omitted for `false` attribute: `{name}`"
                ))
                .with_label(span),
                |fixer| fixer.delete_range(removed),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<JsxBooleanValue>();
}
