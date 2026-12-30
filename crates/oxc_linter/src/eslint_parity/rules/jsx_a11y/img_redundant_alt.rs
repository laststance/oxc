use cow_utils::CowUtils;
use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use schemars::JsonSchema;
use serde::Deserialize;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::{
        source_code::is_whitespace,
        utils::jsx_a11y::{Attributes, Value, element_type, is_hidden_from_screen_reader},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct ImgRedundantAlt(Box<Config>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default)]
pub struct Config {
    /// Components to check like `img`.
    components: Vec<String>,
    /// Words to report besides `image`, `photo` and `picture`.
    words: Vec<String>,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows words such as "image" in the `alt` text of an image.
    ///
    /// ### Why is this bad?
    ///
    /// Screen readers already say that it is an image.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <img src="a.png" alt="Photo of a dog" />
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <img src="a.png" alt="A dog" />
    /// ```
    ImgRedundantAlt,
    jsx_a11y,
    correctness,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow redundant words in `alt` text.",
);

impl Rule for ImgRedundantAlt {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXOpeningElement(element) = node.kind() else { return };
        let Some(element_type) = element_type(element, ctx) else { return };
        if element_type != "img" && !self.0.components.contains(&element_type) {
            return;
        }
        let Value::String(alt) = Attributes::new(&element.attributes, ctx).literal("alt") else {
            return;
        };
        if is_hidden_from_screen_reader(&element_type, &element.attributes, ctx)
            || !self.holds_redundant_word(&alt)
        {
            return;
        }
        ctx.diagnostic(
            OxcDiagnostic::warn(
                "Redundant alt attribute. Screen-readers already announce `img` tags as an image. You don’t need to use the words `image`, `photo,` or `picture` (or any specified custom words) in the alt prop.",
            )
            .with_label(element.span),
        );
    }
}

impl ImgRedundantAlt {
    /// `containsRedundantWord`: whole words in a text with any ASCII character, else any part.
    fn holds_redundant_word(&self, text: &str) -> bool {
        let words = ["image", "photo", "picture"]
            .into_iter()
            .chain(self.0.words.iter().map(String::as_str))
            .map(CowUtils::cow_to_lowercase);
        if text.bytes().any(|byte| (0x20..=0x7F).contains(&byte)) {
            let words: Vec<_> = words.collect();
            text.split(is_whitespace).any(|part| {
                // A run of spaces makes one break, so only the ends can give an empty word
                let part = part.cow_to_lowercase();
                (!part.is_empty()
                    || text.starts_with(is_whitespace)
                    || text.ends_with(is_whitespace))
                    && words.contains(&part)
            })
        } else {
            let text = text.cow_to_lowercase();
            words.into_iter().any(|word| text.contains(word.as_ref()))
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<ImgRedundantAlt>();
}
