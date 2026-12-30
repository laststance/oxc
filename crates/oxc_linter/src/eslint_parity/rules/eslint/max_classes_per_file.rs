use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{
    context::LintContext,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct MaxClassesPerFile(Box<Config>);

/// Either the limit, or an object that holds it.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(untagged)]
enum Config {
    /// Most classes a file may hold.
    Max(u64),
    Options(Options),
}

impl Default for Config {
    fn default() -> Self {
        Self::Max(1)
    }
}

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct Options {
    /// Leaves class expressions out of the count.
    ignore_expressions: bool,
    /// Most classes a file may hold. Defaults to 1.
    max: Option<u64>,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Limits the number of classes in one file.
    ///
    /// ### Why is this bad?
    ///
    /// A file with many classes usually mixes several concerns, and is harder to find things in.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule with the default limit of 1:
    /// ```js
    /// class Foo {}
    /// class Bar {}
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// class Foo {}
    /// ```
    MaxClassesPerFile,
    eslint,
    pedantic,
    config = Config,
    version = "1.100.0",
    short_description = "Enforce a maximum number of classes per file.",
);

impl Rule for MaxClassesPerFile {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run_once(&self, ctx: &LintContext) {
        let (ignore_expressions, max) = match &*self.0 {
            Config::Max(max) => (false, *max),
            Config::Options(options) => {
                (options.ignore_expressions, options.max.filter(|max| *max > 0).unwrap_or(1))
            }
        };
        let count = ctx
            .nodes()
            .iter()
            .filter(|node| match node.kind() {
                AstKind::Class(class) => class.is_declaration() || !ignore_expressions,
                _ => false,
            })
            .count() as u64;
        if count <= max {
            return;
        }
        // ESTree keeps directives in the body, Oxc keeps them apart
        let program = ctx.nodes().program();
        let start = program
            .directives
            .first()
            .map(GetSpan::span)
            .or_else(|| program.body.first().map(GetSpan::span));
        let end = program
            .body
            .last()
            .map(GetSpan::span)
            .or_else(|| program.directives.last().map(GetSpan::span));
        let (Some(start), Some(end)) = (start, end) else { return };
        ctx.diagnostic(
            OxcDiagnostic::warn(format!(
                "File has too many classes ({count}). Maximum allowed is {max}."
            ))
            .with_label(Span::new(start.start, end.end)),
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<MaxClassesPerFile>();
}
