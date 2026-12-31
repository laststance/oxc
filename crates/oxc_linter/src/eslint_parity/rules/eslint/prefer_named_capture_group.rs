use oxc_ast::{
    AstKind,
    ast::{Argument, Expression},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};
use oxc_syntax::number::ToJsString;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        js_text::{from_units, units},
        reference_tracker::{TraceMap, global_references},
        regexp_groups::unnamed_groups,
        regexpp::{LATEST_ECMA_VERSION, Mode, parse_pattern},
        static_value::{static_value_without_names, to_string},
    },
    fixer::RuleFixer,
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct PreferNamedCaptureGroup;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires every capturing group of a regular expression to have a name, or not to capture.
    ///
    /// ### Why is this bad?
    ///
    /// A number says nothing about what a group holds, and changes when a group is added.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// const year = /([0-9]{4})/;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const year = /(?<year>[0-9]{4})/;
    /// ```
    PreferNamedCaptureGroup,
    eslint,
    style,
    tokens,
    suggestion,
    version = "1.100.0",
    short_description = "Enforce using named capture group in regular expression.",
);

/// The number for the next `temp` name, one above all that the pattern already has.
fn next_temporary(pattern: &str) -> f64 {
    let highest = pattern.match_indices("temp").filter_map(|(at, _)| {
        let digits = pattern[at + 4..].split(|c: char| !c.is_ascii_digit()).next()?;
        digits.parse::<f64>().ok()
    });
    highest.fold(0.0, f64::max) + 1.0
}

/// Where a pattern comes from, which says whether a fix can change it.
enum Source<'c, 'a> {
    Regex,
    Argument(&'c Expression<'a>),
    /// A spread argument.
    Other,
}

/// Whether a group can be found in the source by its place in the pattern.
fn can_fix(source: &Source, pattern: &str, raw: &str) -> bool {
    match source {
        Source::Regex => true,
        Source::Argument(argument) => match argument {
            Expression::StringLiteral(_) => !raw.contains('\\'),
            Expression::TemplateLiteral(template) => {
                template.expressions.is_empty() && raw.get(1..raw.len() - 1) == Some(pattern)
            }
            // A regular expression literal is a `Literal` too, but its value is no string
            argument => argument.is_literal(),
        },
        Source::Other => false,
    }
}

/// Reports each group without a name.
///
/// @param `span` - The literal or the call to report.
/// @param `source` - The node that holds the pattern, at `source_span`.
fn check_pattern(
    pattern: &str,
    flags: Option<&str>,
    span: Span,
    source: &Source,
    source_span: Span,
    ctx: &LintContext,
) {
    let units = units(pattern);
    let mode = Mode::of(flags.unwrap_or_default());
    if parse_pattern(&units, mode, LATEST_ECMA_VERSION).is_err() {
        return;
    }
    for group in unnamed_groups(&units) {
        let text = from_units(units[group.clone()].iter().copied());
        let diagnostic = OxcDiagnostic::warn(format!(
            "Capture group '{text}' should be converted to a named or non-capturing group."
        ))
        .with_label(span);
        if !can_fix(source, pattern, ctx.source_range(source_span)) {
            ctx.diagnostic(diagnostic);
            continue;
        }
        // Past the quote or `/` and past the `(`
        let start = ctx.source_code().offset_after(source_span.start, group.start + 2);
        let at = Span::empty(start);
        let name = format!("?<temp{}>", next_temporary(pattern).to_js_string());
        let fixer = RuleFixer::new(FixKind::Suggestion, ctx);
        ctx.diagnostic_with_suggestions(
            diagnostic,
            [
                fixer.insert_text_before_range(at, name).with_message("Add name to capture group."),
                fixer
                    .insert_text_before_range(at, "?:")
                    .with_message("Convert group to non-capturing."),
            ],
        );
    }
}

const CALL_OR_CONSTRUCT: [(&str, TraceMap); 1] = [("RegExp", TraceMap::CALL_OR_CONSTRUCT)];

/// Checks a call of `RegExp`, with a pattern and flags that are known without running the code.
fn check_call<'a>(arguments: &'a [Argument<'a>], span: Span, ctx: &LintContext<'a>) {
    let value = |index: usize| {
        let argument = arguments.get(index)?.as_expression()?.without_parentheses();
        static_value_without_names(argument, ctx).and_then(|value| to_string(&value))
    };
    let Some(pattern) = value(0).filter(|pattern| !pattern.is_empty()) else { return };
    let Some(first) = arguments.first() else { return };
    let source = first
        .as_expression()
        .map_or(Source::Other, |first| Source::Argument(first.without_parentheses()));
    let source_span = match &source {
        Source::Argument(argument) => argument.span(),
        _ => first.span(),
    };
    check_pattern(&pattern, value(1).as_deref(), span, &source, source_span, ctx);
}

impl Rule for PreferNamedCaptureGroup {
    fn run_once(&self, ctx: &LintContext) {
        for node in ctx.nodes() {
            if let AstKind::RegExpLiteral(literal) = node.kind() {
                check_pattern(
                    literal.regex.pattern.text.as_str(),
                    Some(&literal.regex.flags.to_string()),
                    literal.span,
                    &Source::Regex,
                    literal.span,
                    ctx,
                );
            }
        }
        for reference in global_references(ctx, &CALL_OR_CONSTRUCT) {
            match ctx.nodes().kind(reference.node) {
                AstKind::CallExpression(call) => check_call(&call.arguments, call.span, ctx),
                AstKind::NewExpression(call) => check_call(&call.arguments, call.span, ctx),
                _ => {}
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<PreferNamedCaptureGroup>();
}
