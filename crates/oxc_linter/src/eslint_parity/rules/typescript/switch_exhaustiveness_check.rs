use cow_utils::CowUtils;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use oxc_ast::{AstKind, ast::SwitchStatement};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Kind;
use oxc_span::{GetSpan, Span};
use oxc_type_aware::{
    checker::{Checker, Type, TypeFlags},
    core::P,
};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        collation::locale_compare,
        ecma_regex::{EcmaRegex, deserialize_pattern},
        member_names::requires_quoting,
        ts_api_utils::{intersection_constituents, is_type_flag_set, union_constituents},
        type_utils::{TypeText, escaped_name},
        typescript::{constrained_type_of, unparenthesized},
    },
    fixer::{RuleFix, RuleFixer},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct SwitchExhaustivenessCheck(Box<Config>);

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Config {
    /// Whether a `default` may stand next to a case for each value.
    allow_default_case_for_exhaustive_switch: bool,
    /// Whether a `default` counts as a case for every value that has none.
    consider_default_exhaustive_for_unions: bool,
    /// Pattern of a comment that can stand for a `default`. Without it, the text is `no default`.
    #[serde(deserialize_with = "deserialize_pattern", skip_serializing)]
    #[schemars(with = "Option<String>")]
    default_case_comment_pattern: Option<EcmaRegex>,
    /// Whether a value with a type such as `string` needs a `default`.
    require_default_for_non_union: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            allow_default_case_for_exhaustive_switch: true,
            consider_default_exhaustive_for_unions: false,
            default_case_comment_pattern: None,
            require_default_for_non_union: false,
        }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires a `switch` over a union or an enum to have a case for every value.
    ///
    /// ### Why is this bad?
    ///
    /// A value that somebody adds later goes through the `switch` without any code for it.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// type Day = 'Saturday' | 'Sunday';
    /// declare const day: Day;
    ///
    /// switch (day) {
    ///   case 'Saturday':
    ///     console.log('Shop');
    ///     break;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// type Day = 'Saturday' | 'Sunday';
    /// declare const day: Day;
    ///
    /// switch (day) {
    ///   case 'Saturday':
    ///     console.log('Shop');
    ///     break;
    ///   case 'Sunday':
    ///     console.log('Rest');
    ///     break;
    /// }
    /// ```
    SwitchExhaustivenessCheck,
    typescript,
    pedantic,
    suggestion,
    tokens,
    types,
    config = Config,
    version = "1.100.0",
    short_description = "Require switch-case statements to be exhaustive.",
);

impl Rule for SwitchExhaustivenessCheck {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::error::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn to_configuration(&self) -> Option<Result<serde_json::Value, serde_json::Error>> {
        Some(serde_json::to_value(&self.0))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::SwitchStatement(statement) = node.kind() else { return };
        let types = ctx.types();
        let ty = constrained_type_of(types, &statement.discriminant);
        let case_types: Vec<P<Type>> = statement
            .cases
            .iter()
            .filter_map(|case| case.test.as_ref())
            .map(|test| constrained_type_of(types, test))
            .collect();
        let default_case = self.default_case(statement, ctx);
        let has_other_values = union_constituents(&ty)
            .iter()
            .any(|part| !intersection_constituents(part).iter().any(|part| is_literal_like(*part)));
        let missing = missing_types(&mut types.checker(), ty, &case_types);

        let discriminant = unparenthesized(&statement.discriminant).span();
        if !missing.is_empty()
            && (default_case.is_none() || !self.0.consider_default_exhaustive_for_unions)
        {
            let enum_name = ty.symbol().map(escaped_name).filter(|name| !name.is_empty());
            let names: Vec<&str> = missing.iter().map(|it| it.text.as_str()).collect();
            let cases: Vec<String> =
                missing.iter().map(|it| new_case(it, enum_name.as_deref())).collect();
            let message =
                format!("Switch is not exhaustive. Cases not matched: {}", names.join(" | "));
            ctx.diagnostic_with_suggestion(
                OxcDiagnostic::warn(message).with_label(discriminant),
                |fixer| add_cases(statement, &cases, default_case, fixer, ctx),
            );
        }
        if let Some(span) = default_case
            && missing.is_empty()
            && !has_other_values
            && !self.0.allow_default_case_for_exhaustive_switch
        {
            let message = "The switch statement is exhaustive, so the default case is unnecessary.";
            ctx.diagnostic(OxcDiagnostic::warn(message).with_label(span));
        }
        if default_case.is_none() && has_other_values && self.0.require_default_for_non_union {
            let message = "Switch is not exhaustive. Cases not matched: default";
            ctx.diagnostic_with_suggestion(
                OxcDiagnostic::warn(message).with_label(discriminant),
                |fixer| {
                    let case = "default: { throw new Error('default case') }".to_string();
                    add_cases(statement, &[case], None, fixer, ctx)
                },
            );
        }
    }
}

impl SwitchExhaustivenessCheck {
    /// The `default` or the comment that stands for it.
    fn default_case(&self, statement: &SwitchStatement<'_>, ctx: &LintContext<'_>) -> Option<Span> {
        if let Some(case) = statement.cases.iter().find(|case| case.test.is_none()) {
            return Some(case.span);
        }
        let last_case = statement.cases.last()?;
        let source = ctx.source_code();
        let comment = source.comments_after(last_case.span.end).last()?;
        let text = source.text_of(comment.content_span()).trim();
        let stands_for_default = match &self.0.default_case_comment_pattern {
            Some(pattern) => pattern.is_match(text),
            None => text.eq_ignore_ascii_case("no default"),
        };
        stands_for_default.then_some(comment.span)
    }
}

/// A type with only one value.
fn is_literal_like(ty: P<Type>) -> bool {
    is_type_flag_set(
        ty,
        TypeFlags::Literal | TypeFlags::Undefined | TypeFlags::Null | TypeFlags::UniqueESSymbol,
    )
}

struct MissingType {
    /// Text in the message.
    text: String,
    /// Code of the new case, unless the name needs quotes.
    test: String,
    /// Name of the enum member or symbol.
    name: Option<String>,
}

fn missing_types(checker: &mut Checker, ty: P<Type>, case_types: &[P<Type>]) -> Vec<MissingType> {
    let is_undefined = |ty: P<Type>| is_type_flag_set(ty, TypeFlags::Undefined);
    let mut missing: Vec<(String, P<Type>)> = vec![];
    for part in union_constituents(&ty).iter().flat_map(intersection_constituents) {
        // TypeScript has several types for `undefined`
        let has_case = case_types.contains(part)
            || is_undefined(*part) && case_types.iter().any(|case| is_undefined(*case));
        if !has_case && is_literal_like(*part) {
            missing.push((checker.qualified_type_text(*part), *part));
        }
    }
    missing.sort_by(|(a, _), (b, _)| locale_compare(a, b, "en"));
    missing
        .into_iter()
        .map(|(text, ty)| {
            let name = ty.symbol().map(escaped_name);
            match &name {
                Some(symbol) if is_type_flag_set(ty, TypeFlags::ESSymbolLike) => {
                    MissingType { text: format!("typeof {symbol}"), test: symbol.clone(), name }
                }
                _ => MissingType { test: text.clone(), text, name },
            }
        })
        .collect()
}

fn new_case(missing: &MissingType, enum_name: Option<&str>) -> String {
    let test = match (enum_name, &missing.name) {
        (Some(enum_name), Some(name)) if requires_quoting(name) => {
            let name = name.cow_replace('\'', "\\'");
            let name = name.cow_replace('\n', "\\n");
            let name = name.cow_replace('\r', "\\r");
            format!("{enum_name}['{name}']")
        }
        _ => missing.test.clone(),
    };
    let text = test.cow_replace('\\', "\\\\");
    let text = text.cow_replace('\'', "\\'");
    format!("case {test}: {{ throw new Error('Not implemented yet: {text} case') }}")
}

/// Puts the new cases before the `default`, or at the end.
fn add_cases<'a>(
    statement: &SwitchStatement<'a>,
    cases: &[String],
    default_case: Option<Span>,
    fixer: RuleFixer<'_, 'a>,
    ctx: &LintContext<'a>,
) -> RuleFix {
    let source = ctx.source_code();
    let last_case = statement.cases.last();
    let start = last_case.map_or(statement.span.start, |case| case.span.start);
    let indent = " ".repeat(source.column_of(start));
    let lines: Vec<String> = cases.iter().map(|case| format!("{indent}{case}")).collect();
    let lines = lines.join("\n");
    let fix = match (last_case, default_case) {
        (Some(_), Some(default_case)) => {
            let separator = format!("\n{indent}");
            let code = cases.join(&separator) + &separator;
            fixer.insert_text_before_range(default_case, code)
        }
        (Some(last_case), None) => {
            fixer.insert_text_after_range(last_case.span, format!("\n{lines}"))
        }
        (None, _) => {
            let end = statement.discriminant.span().end;
            let open = source.token_after_of(end, Kind::LCurly);
            let close = source.token_after_of(end, Kind::RCurly);
            let (Some(open), Some(close)) = (open, close) else { return fixer.noop() };
            fixer.replace(Span::new(open.start(), close.end()), format!("{{\n{lines}\n{indent}}}"))
        }
    };
    fix.with_message("Add branches for missing cases.")
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<SwitchExhaustivenessCheck>();
}
