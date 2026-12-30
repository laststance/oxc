use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::minimatch::{GlobOptions, Minimatch},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct JsxPascalCase(Box<Config>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
struct Config {
    /// Also accept `SCREAMING_SNAKE_CASE`.
    allow_all_caps: bool,
    /// Ignore a `_` at the start of a name.
    allow_leading_underscore: bool,
    /// Only check the part before `.` or `:`.
    allow_namespace: bool,
    /// Names or `minimatch` patterns that are not checked.
    ignore: Vec<String>,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires the names of custom components to be in `PascalCase`.
    ///
    /// ### Why is this bad?
    ///
    /// JSX reads a lowercase tag as an HTML element, so other casings mislead the reader.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <Test_component />;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <TestComponent />;
    /// ```
    JsxPascalCase,
    react,
    style,
    config = Config,
    version = "1.100.0",
    short_description = "Enforce PascalCase for user-defined JSX components.",
);

/// One UTF-16 unit, which is what `charAt` gives. Half of a pair has no case.
type Unit = Option<char>;

fn is_digit(unit: Unit) -> bool {
    unit.is_some_and(|char| char.is_ascii_digit())
}

fn is_upper(unit: Unit) -> bool {
    unit.is_some_and(|char| char.to_uppercase().eq([char]) && !char.to_lowercase().eq([char]))
}

fn is_lower(unit: Unit) -> bool {
    unit.is_some_and(|char| char.to_lowercase().eq([char]) && !char.to_uppercase().eq([char]))
}

/// `testPascalCase`: a capital first, then only letters and digits, at least one of them small.
fn is_pascal_case(units: &[Unit]) -> bool {
    let Some((first, rest)) = units.split_first() else { return false };
    is_upper(*first)
        && rest.iter().all(|unit| {
            is_digit(*unit) || unit.is_some_and(|char| !char.to_lowercase().eq(char.to_uppercase()))
        })
        && rest.iter().any(|unit| is_lower(*unit) || is_digit(*unit))
}

/// `testAllCaps`: capitals and digits, with `_` in between.
fn is_all_caps(units: &[Unit]) -> bool {
    let is_capital = |unit: &Unit| is_upper(*unit) || is_digit(*unit);
    units.first().is_some_and(is_capital)
        && units.last().is_some_and(is_capital)
        && units
            .iter()
            .take(units.len() - 1)
            .skip(1)
            .all(|unit| is_capital(unit) || *unit == Some('_'))
}

impl Rule for JsxPascalCase {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXOpeningElement(element) = node.kind() else { return };
        let config = &*self.0;
        let name = element.name.to_string();
        // A lowercase name is an HTML element
        if name.starts_with(|char: char| char.is_ascii_lowercase()) {
            return;
        }
        let separator = if name.contains(':') { ':' } else { '.' };
        for part in name.split(separator) {
            if part.encode_utf16().count() == 1 {
                return;
            }
            let checked = if config.allow_leading_underscore {
                part.strip_prefix('_').unwrap_or(part)
            } else {
                part
            };
            let units: Vec<Unit> =
                checked.encode_utf16().map(|unit| char::from_u32(u32::from(unit))).collect();
            let is_fine = is_pascal_case(&units)
                || (config.allow_all_caps && is_all_caps(&units))
                || config.ignore.iter().any(|entry| {
                    entry == part
                        || Minimatch::version_3(entry, GlobOptions::default()).matches(part)
                });
            if !is_fine {
                let cases = if config.allow_all_caps {
                    "PascalCase or SCREAMING_SNAKE_CASE"
                } else {
                    "PascalCase"
                };
                ctx.diagnostic(
                    OxcDiagnostic::warn(format!(
                        "Imported JSX component {part} must be in {cases}"
                    ))
                    .with_label(element.span),
                );
                return;
            }
            if config.allow_namespace {
                return;
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<JsxPascalCase>();
}
