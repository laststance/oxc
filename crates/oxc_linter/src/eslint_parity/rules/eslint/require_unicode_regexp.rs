use schemars::JsonSchema;
use serde::Deserialize;

use cow_utils::CowUtils;
use oxc_ast::{
    AstKind,
    ast::{Argument, Expression},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        js_text::units,
        reference_tracker::{TraceMap, global_references},
        regexpp::{LATEST_ECMA_VERSION, Mode, parse_pattern},
        scope_manager::ecma_version,
        static_value::{static_value, to_string},
    },
    fixer::{RuleFix, RuleFixer},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct RequireUnicodeRegexp(Config);

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Config {
    /// Require this flag. Without the option, `u` and `v` both do.
    require_flag: Option<Flag>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Flag {
    U,
    V,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires the `u` or `v` flag on regular expressions.
    ///
    /// ### Why is this bad?
    ///
    /// Without it a pattern sees UTF-16 units instead of characters, and accepts many mistakes as
    /// literal text.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// const a = /aaa/;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const a = /aaa/u;
    /// ```
    RequireUnicodeRegexp,
    eslint,
    pedantic,
    tokens,
    suggestion,
    config = Config,
    version = "1.100.0",
    short_description = "Enforce the use of `u` or `v` flag on regular expressions.",
);

impl Config {
    fn flag(self) -> &'static str {
        if self.require_flag == Some(Flag::V) { "v" } else { "u" }
    }

    fn is_missing(self, flags: &str) -> bool {
        match self.require_flag {
            Some(_) => !flags.contains(self.flag()),
            None => !flags.contains('u') && !flags.contains('v'),
        }
    }

    fn diagnostic(self, span: Span) -> OxcDiagnostic {
        OxcDiagnostic::warn(format!("Use the '{}' flag.", self.flag())).with_label(span)
    }

    /// Whether the pattern stays valid with the flag, `isValidWithUnicodeFlag`.
    fn accepts(self, pattern: &str, ctx: &LintContext) -> bool {
        let version = ecma_version(ctx);
        let mode = if self.require_flag == Some(Flag::V) {
            if version <= 2023 {
                return false;
            }
            Mode { unicode: false, unicode_sets: true }
        } else {
            if version <= 5 {
                return false;
            }
            Mode { unicode: true, unicode_sets: false }
        };
        parse_pattern(&units(pattern), mode, version.min(LATEST_ECMA_VERSION)).is_ok()
    }

    /// Gives a suggestion the name that the original has.
    fn suggestion(self, fix: RuleFix) -> RuleFix {
        fix.with_message(format!("Add the '{}' flag.", self.flag()))
    }

    /// Adds the flag to a literal, or turns the other flag into it.
    fn check_literal(self, raw: &str, flags: &str, pattern: &str, span: Span, ctx: &LintContext) {
        if !self.is_missing(flags) {
            return;
        }
        let diagnostic = self.diagnostic(span);
        if !self.accepts(pattern, ctx) {
            ctx.diagnostic(diagnostic);
            return;
        }
        let (body, tail) = raw.split_at(raw.rfind('/').unwrap_or(0));
        let other = if self.require_flag == Some(Flag::U) { 'v' } else { 'u' };
        let fixer = RuleFixer::new(FixKind::Suggestion, ctx);
        let fix = if self.require_flag.is_some() && tail.contains(other) {
            fixer.replace(span, format!("{body}{}", tail.cow_replacen(other, self.flag(), 1)))
        } else {
            fixer.insert_text_after_range(span, self.flag())
        };
        ctx.diagnostic_with_suggestions(diagnostic, [self.suggestion(fix)]);
    }

    /// The fix for a call, which changes the argument with the flags or adds one.
    fn call_fix<'a>(
        self,
        span: Span,
        flags_argument: Option<&Expression<'a>>,
        flags: Option<&str>,
        ctx: &LintContext<'a>,
    ) -> Option<RuleFix> {
        let source_code = ctx.source_code();
        let fixer = RuleFixer::new(FixKind::Suggestion, ctx);
        let flag = self.flag();
        let Some(argument) = flags_argument else {
            let closing = source_code.last_token(span)?;
            let before = source_code.token_before(closing.start())?;
            let text = if source_code.value(before) == "," {
                format!(" \"{flag}\",")
            } else {
                format!(", \"{flag}\"")
            };
            return Some(fixer.insert_text_after_range(before.span(), text));
        };
        // A string can be edited, whatever builds it otherwise cannot
        let is_plain = match argument {
            Expression::StringLiteral(literal) => !ctx.source_range(literal.span).contains('\\'),
            Expression::TemplateLiteral(template) => {
                template.expressions.is_empty()
                    && template.quasis.iter().all(|quasi| !quasi.value.raw.contains('\\'))
            }
            _ => return None,
        };
        let span = argument.span();
        let text = ctx.source_range(span);
        let other = if self.require_flag == Some(Flag::U) { 'v' } else { 'u' };
        if flags?.contains(other) {
            return is_plain
                .then(|| fixer.replace(span, text.cow_replacen(other, flag, 1).into_owned()));
        }
        let (body, quote) = text.split_at(text.len().checked_sub(1)?);
        Some(fixer.replace(span, format!("{body}{flag}{quote}")))
    }

    /// Checks a call of `RegExp`.
    fn check_call<'a>(self, arguments: &'a [Argument<'a>], span: Span, ctx: &LintContext<'a>) {
        if arguments.first().is_some_and(Argument::is_spread) {
            return;
        }
        let value = |index: usize| {
            let argument = arguments.get(index)?.as_expression()?.without_parentheses();
            static_value(argument, ctx).and_then(|value| to_string(&value))
        };
        let flags = value(1);
        let flags_argument = arguments.get(1);
        let is_missing =
            flags.as_deref().map_or(flags_argument.is_none(), |flags| self.is_missing(flags));
        if !is_missing {
            return;
        }
        let diagnostic = self.diagnostic(span);
        let fix = value(0).filter(|pattern| self.accepts(pattern, ctx)).and_then(|_| {
            let argument = match flags_argument {
                Some(argument) => Some(argument.as_expression()?.without_parentheses()),
                None => None,
            };
            self.call_fix(span, argument, flags.as_deref(), ctx)
        });
        match fix {
            Some(fix) => ctx.diagnostic_with_suggestions(diagnostic, [self.suggestion(fix)]),
            None => ctx.diagnostic(diagnostic),
        }
    }
}

const CALL_OR_CONSTRUCT: [(&str, TraceMap); 1] = [("RegExp", TraceMap::CALL_OR_CONSTRUCT)];

impl Rule for RequireUnicodeRegexp {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn run_once(&self, ctx: &LintContext) {
        for node in ctx.nodes() {
            if let AstKind::RegExpLiteral(literal) = node.kind() {
                self.0.check_literal(
                    ctx.source_range(literal.span),
                    &literal.regex.flags.to_string(),
                    literal.regex.pattern.text.as_str(),
                    literal.span,
                    ctx,
                );
            }
        }
        for reference in global_references(ctx, &CALL_OR_CONSTRUCT) {
            match ctx.nodes().kind(reference.node) {
                AstKind::CallExpression(call) => self.0.check_call(&call.arguments, call.span, ctx),
                AstKind::NewExpression(call) => self.0.check_call(&call.arguments, call.span, ctx),
                _ => {}
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<RequireUnicodeRegexp>();
}
