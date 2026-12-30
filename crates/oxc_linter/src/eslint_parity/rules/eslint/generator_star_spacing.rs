use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{AstKind, ast::FunctionType, ast::ObjectMethodKind};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::{Kind, Token};
use oxc_span::Span;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::eslint_blocks::{Sides, StarPreset},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct GeneratorStarSpacing(Box<Modes>);

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(untagged)]
enum Config {
    /// One style for every generator.
    Preset(StarPreset),
    /// A style per side, with overrides per kind of generator.
    Object(ObjectConfig),
}

impl Default for Config {
    fn default() -> Self {
        Self::Preset(StarPreset::Before)
    }
}

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
struct ObjectConfig {
    before: Option<bool>,
    after: Option<bool>,
    named: Option<Override>,
    anonymous: Option<Override>,
    method: Option<Override>,
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(untagged)]
enum Override {
    Preset(StarPreset),
    Sides(PartialSides),
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct PartialSides {
    before: Option<bool>,
    after: Option<bool>,
}

/// The config after every default is filled in.
#[derive(Debug, Clone, Copy)]
struct Modes {
    named: Sides,
    anonymous: Sides,
    method: Sides,
}

impl From<Config> for Modes {
    fn from(config: Config) -> Self {
        let object = match config {
            Config::Preset(preset) => {
                let sides = preset.sides();
                return Self { named: sides, anonymous: sides, method: sides };
            }
            Config::Object(object) => object,
        };
        let defaults = StarPreset::Before.sides().with(object.before, object.after);
        let resolve = |kind: Option<Override>| match kind {
            None => defaults,
            Some(Override::Preset(preset)) => preset.sides(),
            Some(Override::Sides(sides)) => defaults.with(sides.before, sides.after),
        };
        Self {
            named: resolve(object.named),
            anonymous: resolve(object.anonymous),
            method: resolve(object.method),
        }
    }
}

impl Default for Modes {
    fn default() -> Self {
        Config::default().into()
    }
}

impl<'de> Deserialize<'de> for Modes {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Config::deserialize(deserializer).map(Self::from)
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Enforces spacing around the `*` of generator functions.
    ///
    /// ### Why is this bad?
    ///
    /// Mixed spacing makes generators harder to spot.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// <!-- oxfmt-ignore-start -->
    /// ```js
    /// function* foo() {}
    /// ```
    /// <!-- oxfmt-ignore-end -->
    ///
    /// Examples of **correct** code for this rule:
    /// <!-- oxfmt-ignore-start -->
    /// ```js
    /// function *foo() {}
    /// ```
    /// <!-- oxfmt-ignore-end -->
    GeneratorStarSpacing,
    eslint,
    style,
    tokens,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Enforce consistent spacing around `*` operators in generator functions.",
);

impl Rule for GeneratorStarSpacing {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Modes>>(value)
            .map(|modes| Self(Box::new(modes.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::Function(function) = node.kind() else { return };
        if !function.generator
            || !matches!(
                function.r#type,
                FunctionType::FunctionDeclaration | FunctionType::FunctionExpression
            )
        {
            return;
        }
        // The `*` of a method sits before the function, inside the method
        let method: Option<Span> = match ctx.nodes().parent_kind(node.id()) {
            AstKind::MethodDefinition(method) => Some(method.span),
            AstKind::ObjectMethodProperty(property)
                if property.kind == ObjectMethodKind::Method =>
            {
                Some(property.span)
            }
            _ => None,
        };
        let modes = *self.0;
        let mode = if method.is_some() {
            modes.method
        } else if function.id.is_none() {
            modes.anonymous
        } else {
            modes.named
        };
        let source_code = ctx.source_code();
        let tokens = source_code.tokens_in(method.unwrap_or(function.span));
        let Some(star) = tokens.iter().find(|token| token.kind() == Kind::Star) else { return };
        let (Some(before), Some(after)) =
            (source_code.token_before(star.start()), source_code.token_after(star.end()))
        else {
            return;
        };
        // A method that starts with `*` has nothing of its own before it
        let starts_method =
            method.is_some() && tokens.first().is_some_and(|first| first.start() == star.start());
        if !starts_method {
            let is_spaced = before.end() != star.start();
            if is_spaced != mode.before {
                let message = if mode.before {
                    "Missing space before *."
                } else {
                    "Unexpected space before *."
                };
                report(
                    message,
                    star,
                    mode.before,
                    false,
                    Span::new(before.end(), star.start()),
                    ctx,
                );
            }
        }
        let is_spaced = star.end() != after.start();
        if is_spaced != mode.after {
            let message =
                if mode.after { "Missing space after *." } else { "Unexpected space after *." };
            report(message, star, mode.after, true, Span::new(star.end(), after.start()), ctx);
        }
    }
}

/// Reports one side of the `*`.
///
/// @param required - Whether the option asks for a space, which the fix then inserts.
/// @param is_after - Which side of the `*` to insert it on.
/// @param gap - Text on that side, which the fix removes otherwise.
fn report(
    message: &'static str,
    star: &Token,
    required: bool,
    is_after: bool,
    gap: Span,
    ctx: &LintContext<'_>,
) {
    ctx.diagnostic_with_fix(OxcDiagnostic::warn(message).with_label(star.span()), |fixer| {
        if !required {
            fixer.delete_range(gap)
        } else if is_after {
            fixer.insert_text_after_range(star.span(), " ")
        } else {
            fixer.insert_text_before_range(star.span(), " ")
        }
    });
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<GeneratorStarSpacing>();
}
