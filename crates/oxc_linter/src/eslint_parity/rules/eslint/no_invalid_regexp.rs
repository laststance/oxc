use cow_utils::CowUtils;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{Argument, Expression},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        eslint_a::is_global_reference,
        js_text::{half_of, js_text, units},
        regexpp::{LATEST_ECMA_VERSION, Mode, parse_pattern},
    },
    rule::{DefaultRuleConfig, Rule},
};

const FLAGS: &str = "dgimsuvy";

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
#[schemars(rename = "NoInvalidRegexp")]
pub struct Config {
    /// Flags that the `RegExp` of the code knows besides the ones of JavaScript.
    allow_constructor_flags: Vec<String>,
}

#[derive(Debug, Default, Clone)]
pub struct NoInvalidRegexp(Box<Config>);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows an invalid pattern or flags in a `RegExp` call.
    ///
    /// ### Why is this bad?
    ///
    /// The call throws a `SyntaxError` when it runs.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// RegExp("[");
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// RegExp("[a]");
    /// ```
    NoInvalidRegexp,
    eslint,
    correctness,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow invalid regular expression strings in `RegExp` constructors.",
);

/// The text of a string literal, `None` for every other argument.
fn string_of(argument: &Argument) -> Option<String> {
    match argument.as_expression()?.without_parentheses() {
        Expression::StringLiteral(literal) => Some(js_text(literal.value).into_owned()),
        _ => None,
    }
}

fn report(message: &str, span: Span, ctx: &LintContext) {
    // A message can quote half an emoji, which the text of a report cannot hold
    let message = message.cow_replace(|char| half_of(char).is_some(), "\u{fffd}");
    ctx.diagnostic(OxcDiagnostic::warn(format!("{message}.")).with_label(span));
}

impl NoInvalidRegexp {
    /// `validateRegExpFlags`.
    fn flags_error(&self, flags: &str) -> Option<String> {
        let mut all: Vec<char> = FLAGS.chars().collect();
        for flag in self.0.allow_constructor_flags.iter().flat_map(|flags| flags.chars()) {
            if !all.contains(&flag) {
                all.push(flag);
            }
        }
        // One of each known flag is fine
        let mut rest = flags.to_string();
        for flag in &all {
            if let Some(at) = rest.find(*flag) {
                rest.remove(at);
            }
        }
        if flags.contains('u') && flags.contains('v') {
            return Some("Regex 'u' and 'v' flags cannot be used together".to_string());
        }
        let duplicates: String = rest.chars().filter(|flag| all.contains(flag)).collect();
        if !duplicates.is_empty() {
            return Some(format!(
                "Duplicate flags ('{duplicates}') supplied to RegExp constructor"
            ));
        }
        (!rest.is_empty()).then(|| format!("Invalid flags supplied to RegExp constructor '{rest}'"))
    }

    fn check<'a>(
        &self,
        callee: &Expression<'a>,
        arguments: &[Argument<'a>],
        span: Span,
        ctx: &LintContext<'a>,
    ) {
        let Expression::Identifier(callee) = callee.without_parentheses() else { return };
        if callee.name != "RegExp"
            || !is_global_reference(ctx.scope_manager(), "RegExp", callee.node_id())
        {
            return;
        }
        // `None` for flags that only running the code can tell
        let flags = arguments.get(1).map_or_else(|| Some(String::new()), string_of);
        if let Some(message) = flags.as_deref().and_then(|flags| self.flags_error(flags)) {
            report(&message, span, ctx);
            return;
        }
        let Some(pattern) = arguments.first().and_then(string_of) else { return };
        let pattern = units(&pattern);
        let error = |mode| parse_pattern(&pattern, mode, LATEST_ECMA_VERSION).err();
        let message = match flags {
            Some(flags) => error(Mode::of(&flags)),
            // Only a pattern that no flags make valid is reported
            None => error(Mode { unicode: true, unicode_sets: false })
                .and_then(|_| error(Mode { unicode: false, unicode_sets: true }))
                .and_then(|_| error(Mode::default())),
        };
        if let Some(message) = message {
            report(&message, span, ctx);
        }
    }
}

impl Rule for NoInvalidRegexp {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            AstKind::CallExpression(call) => {
                self.check(&call.callee, &call.arguments, call.span, ctx);
            }
            AstKind::NewExpression(call) => {
                self.check(&call.callee, &call.arguments, call.span, ctx);
            }
            _ => {}
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoInvalidRegexp>();
}
