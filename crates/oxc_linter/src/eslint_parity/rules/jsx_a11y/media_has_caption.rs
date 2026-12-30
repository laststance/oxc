use cow_utils::CowUtils;
use oxc_ast::{AstKind, ast::JSXChild};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use schemars::JsonSchema;
use serde::Deserialize;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::jsx_a11y::{Attributes, Value, element_type},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct MediaHasCaption(Box<Config>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default)]
pub struct Config {
    /// Components to check like `audio`.
    audio: Vec<String>,
    /// Components to check like `video`.
    video: Vec<String>,
    /// Components that count as a `track`.
    track: Vec<String>,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires a `<track kind="captions">` in `<audio>` and `<video>`.
    ///
    /// ### Why is this bad?
    ///
    /// Deaf users cannot follow the sound without captions.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <video />
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <video><track kind="captions" /></video>
    /// ```
    MediaHasCaption,
    jsx_a11y,
    correctness,
    config = Config,
    version = "1.100.0",
    short_description = "Require captions for media.",
);

impl Rule for MediaHasCaption {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXElement(media) = node.kind() else { return };
        let element = &media.opening_element;
        let is_media = element_type(element, ctx).is_some_and(|name| {
            name == "audio"
                || name == "video"
                || self.0.audio.contains(&name)
                || self.0.video.contains(&name)
        });
        if !is_media
            || Attributes::new(&element.attributes, ctx).literal("muted") == Value::Bool(true)
        {
            return;
        }
        let has_captions = media.children.iter().any(|child| {
            let JSXChild::Element(child) = child else { return false };
            let is_track = element_type(&child.opening_element, ctx)
                .is_some_and(|name| name == "track" || self.0.track.contains(&name));
            // The original throws on a truthy value that is no string
            is_track
                && matches!(
                    Attributes::new(&child.opening_element.attributes, ctx).literal("kind"),
                    Value::String(kind) if kind.cow_to_lowercase() == "captions"
                )
        });
        if !has_captions {
            ctx.diagnostic(
                OxcDiagnostic::warn(
                    "Media elements such as <audio> and <video> must have a <track> for captions.",
                )
                .with_label(element.span),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<MediaHasCaption>();
}
