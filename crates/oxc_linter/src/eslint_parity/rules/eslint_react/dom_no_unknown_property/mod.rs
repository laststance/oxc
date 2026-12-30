mod names;

use cow_utils::CowUtils;

use std::{borrow::Cow, sync::OnceLock};

use rustc_hash::FxHashMap;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{JSXAttributeItem, JSXElementName},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        eslint_react::compare_react, eslint_react_jsx::jsx_identifier, estree_nodes::attribute_name,
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct Config {
    /// Property names to ignore.
    ignore: Vec<String>,
    /// Require lowercase names for `data-*` attributes.
    require_data_lowercase: bool,
}

#[derive(Debug, Default, Clone)]
pub struct DomNoUnknownProperty(Box<Config>);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows DOM properties that React does not know.
    ///
    /// ### Why is this bad?
    ///
    /// React ignores or warns about them, so the attribute does not do what it seems to.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <div class="box" />
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <div className="box" />
    /// ```
    DomNoUnknownProperty,
    eslint_react,
    correctness,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow unknown DOM properties.",
);

/// The name tables for one range of React versions.
struct Tables {
    /// HTML and SVG spellings that have a React spelling.
    exact: FxHashMap<&'static str, &'static str>,
    /// Known property names by their lowercase form.
    lowercase: FxHashMap<String, Cow<'static, str>>,
    /// The tags that alone may have an attribute.
    tags: FxHashMap<&'static str, &'static [&'static str]>,
}

impl Tables {
    fn new(is_old: bool, is_16_4: bool, is_19: bool, is_19_3: bool) -> Self {
        let mut exact: FxHashMap<_, _> = names::SVG_ATTRIBUTE_NAMES.into_iter().collect();
        if is_19_3 {
            exact.extend(names::REACT_19_3_SVG_ATTRIBUTE_NAMES);
        }
        exact.extend(names::DOM_ATTRIBUTE_NAMES);

        let mut known: Vec<Cow<'static, str>> = names::TWO_WORD_NAMES
            .iter()
            .chain(&names::ONE_WORD_NAMES)
            .map(|name| Cow::Borrowed(*name))
            .collect();
        if is_old {
            known.push(Cow::Borrowed("allowTransparency"));
        } else {
            if is_16_4 {
                known.extend(names::REACT_ON_NAMES.map(Cow::Borrowed));
            }
            if is_19 {
                known.extend(names::REACT_19_NAMES.map(Cow::Borrowed));
            } else {
                // Before React 19 these were only known in lowercase
                known.extend(names::REACT_19_NAMES.map(CowUtils::cow_to_lowercase));
            }
            if is_19_3 {
                known.extend(names::REACT_19_3_NAMES.map(Cow::Borrowed));
            }
        }
        let mut lowercase = FxHashMap::default();
        for name in known {
            // The first of two names that differ only in case wins
            lowercase.entry(name.cow_to_lowercase().into_owned()).or_insert(name);
        }

        let mut tags: FxHashMap<_, _> = names::ATTRIBUTE_TAGS.into_iter().collect();
        if is_19 {
            tags.extend(names::REACT_19_ATTRIBUTE_TAGS);
        }
        if is_19_3 {
            tags.extend(names::REACT_19_3_ATTRIBUTE_TAGS);
        }
        Self { exact, lowercase, tags }
    }

    /// The tables for the configured React version, built on first use.
    ///
    /// @returns `None` for a version setting that the original crashes on.
    fn get(ctx: &LintContext) -> Option<&'static Self> {
        static TABLES: [OnceLock<Tables>; 16] = [const { OnceLock::new() }; 16];
        let flags = [
            compare_react("16.1.0", ctx)?.is_le(),
            compare_react("16.4.0", ctx)?.is_ge(),
            compare_react("19.0.0-rc.0", ctx)?.is_ge(),
            compare_react("19.3.0", ctx)?.is_ge(),
        ];
        let index = flags.iter().fold(0, |index, &flag| index * 2 + usize::from(flag));
        let [is_old, is_16_4, is_19, is_19_3] = flags;
        Some(TABLES[index].get_or_init(|| Self::new(is_old, is_16_4, is_19, is_19_3)))
    }

    /// The React spelling of `name`, if it is a known one.
    fn standard_name(&self, name: &str) -> Option<&str> {
        self.exact
            .get(name)
            .copied()
            .or_else(|| self.lowercase.get(name.cow_to_lowercase().as_ref()).map(AsRef::as_ref))
    }
}

/// A `data-*` name is valid without a lookup. `run` asks before it reads the tables.
fn is_data_attribute(name: &str) -> bool {
    let xml = name.get(..8).is_some_and(|start| start.eq_ignore_ascii_case("data-xml"));
    !xml && name.strip_prefix("data-").is_some_and(|rest| !rest.contains(':'))
}

impl Rule for DomNoUnknownProperty {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXAttribute(attribute) = node.kind() else { return };
        let AstKind::JSXOpeningElement(opening) = ctx.nodes().parent_kind(node.id()) else {
            return;
        };
        let actual = ctx.source_range(attribute.name.span());
        if self.0.ignore.iter().any(|ignored| ignored == actual) {
            return;
        }
        // These names count with any case
        let name = names::CASE_INSENSITIVE_NAMES
            .into_iter()
            .find(|name| name.cow_to_lowercase() == actual.cow_to_lowercase())
            .unwrap_or(actual);
        if matches!(opening.name, JSXElementName::MemberExpression(_)) {
            return;
        }
        let report = |message: String| {
            ctx.diagnostic(OxcDiagnostic::warn(message).with_label(attribute.span));
        };
        if is_data_attribute(name) {
            let lowercase = name.cow_to_lowercase();
            if self.0.require_data_lowercase && lowercase != name {
                let lower = actual.cow_to_lowercase();
                report(format!(
                    "React does not recognize data-* props with uppercase characters on a DOM element. Found '{actual}', use '{lower}' instead"
                ));
            }
            return;
        }
        if names::ARIA_NAMES.contains(&name) {
            return;
        }
        let tag = jsx_identifier(&opening.name);
        if matches!(tag, Some("fbt" | "fbs")) {
            return;
        }
        // Only a DOM tag written in lowercase, without `-` and without `is`
        let is_dom_tag = tag.is_some_and(|tag| {
            tag.starts_with(|char: char| char.is_ascii_lowercase()) && !tag.contains('-')
        }) && !opening.attributes.iter().any(|item| {
            matches!(item, JSXAttributeItem::Attribute(it) if attribute_name(&it.name) == "is")
        });
        let Some(tag) = tag.filter(|_| is_dom_tag) else { return };
        let Some(tables) = Tables::get(ctx) else { return };
        if let Some(&allowed) = tables.tags.get(name) {
            if !allowed.contains(&tag) {
                let allowed = allowed.join(", ");
                report(format!(
                    "Invalid property '{actual}' found on tag '{tag}', but it is only allowed on: {allowed}"
                ));
            }
            return;
        }
        match tables.standard_name(name) {
            None => report(format!("Unknown property '{actual}' found")),
            Some(standard) if standard == name => {}
            Some(standard) => {
                let message =
                    format!("Unknown property '{actual}' found, use '{standard}' instead");
                ctx.diagnostic_with_fix(
                    OxcDiagnostic::warn(message).with_label(attribute.span),
                    |fixer| {
                        fixer
                            .replace(attribute.name.span(), standard)
                            .with_message("Use the React spelling.")
                    },
                );
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<DomNoUnknownProperty>();
}
