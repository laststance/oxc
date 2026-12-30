use cow_utils::CowUtils;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_allocator::Allocator;
use oxc_ast::{AstKind, ast::JSXChild};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;
use oxc_syntax::xml_entities::decode_entities;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::{
        source_code::is_whitespace,
        utils::laststance_react_next::{estree_parent, find_jsx_attribute},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct JsxNoUselessFragment(Config);

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct Config {
    /// Allow a fragment without children.
    allow_empty_fragment: bool,
    /// Allow a fragment whose only child is an expression.
    allow_expressions: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self { allow_empty_fragment: false, allow_expressions: true }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows a fragment that changes nothing.
    ///
    /// ### Why is this bad?
    ///
    /// A fragment around one child, or inside an element such as `div`, is noise.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <div><><Item /></></div>
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <div><Item /></div>
    /// ```
    JsxNoUselessFragment,
    laststance_react_next,
    style,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow useless fragments.",
);

impl Rule for JsxNoUselessFragment {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(config.into_inner()))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            AstKind::JSXElement(element) => {
                let opening = &element.opening_element;
                let name = opening.name.to_string();
                if !matches!(name.as_str(), "Fragment" | "React.Fragment") {
                    return;
                }
                if ["key", "ref"].iter().any(|attribute| {
                    find_jsx_attribute(opening, attribute, node.scope_id(), ctx).is_some()
                }) {
                    return;
                }
                // Without a closing tag there is nothing between the two
                let inner = element
                    .closing_element
                    .as_ref()
                    .map(|closing| Span::new(opening.span.end, closing.span.start));
                self.check(node, element.span, &element.children, inner, ctx);
            }
            AstKind::JSXFragment(fragment) => {
                let inner = Span::new(
                    fragment.opening_fragment.span.end,
                    fragment.closing_fragment.span.start,
                );
                self.check(node, fragment.span, &fragment.children, Some(inner), ctx);
            }
            _ => {}
        }
    }
}

impl JsxNoUselessFragment {
    /// `checkNode`, for a fragment written as `<>` or as `<Fragment>`.
    ///
    /// @param `inner` - Source between the tags, `None` for `<Fragment />`.
    fn check<'a>(
        &self,
        node: &AstNode<'a>,
        span: Span,
        children: &[JSXChild<'a>],
        inner: Option<Span>,
        ctx: &LintContext<'a>,
    ) {
        let (parent_id, _) = estree_parent(node.id(), ctx);
        let parent = ctx.nodes().kind(parent_id);
        let in_jsx = matches!(parent, AstKind::JSXElement(_) | AstKind::JSXFragment(_));
        let in_host = matches!(parent, AstKind::JSXElement(element) if {
            let name = element.opening_element.name.to_string();
            name == name.cow_to_lowercase()
        });
        let Config { allow_empty_fragment, allow_expressions } = self.0;
        let reason = if in_host {
            "placed inside a host component"
        } else {
            let useless = if children.is_empty() {
                !allow_empty_fragment
            } else if !allow_expressions && (in_jsx || children.len() == 1) {
                true
            } else {
                let mut others = children.iter().filter(|child| !is_padding(child));
                match (others.next(), others.next()) {
                    (None, _) => true,
                    (Some(only), None) => !matches!(only, JSXChild::ExpressionContainer(_)),
                    _ => false,
                }
            };
            if !useless {
                return;
            }
            "contains less than two children"
        };
        let diagnostic = OxcDiagnostic::warn(format!("A fragment {reason} is useless."))
            .with_label(span);

        // Unwrapping is only safe where the children can stand on their own
        let can_fix = if in_jsx {
            in_host
        } else {
            !children.is_empty()
                && !children.iter().any(|child| match child {
                    JSXChild::ExpressionContainer(_) => true,
                    JSXChild::Text(text) => !is_blank(&decode(&text.value)),
                    _ => false,
                })
        };
        if can_fix {
            ctx.diagnostic_with_fix(diagnostic, |fixer| {
                let text = inner.map_or("", |inner| ctx.source_range(inner));
                fixer.replace(span, trim_like_react(text).to_string())
            });
        } else {
            ctx.diagnostic(diagnostic);
        }
    }
}

/// The value that ESTree gives a JSX text, with `&nbsp;` and friends decoded.
fn decode(text: &str) -> String {
    let allocator = Allocator::default();
    let mut decoded = None;
    decode_entities(text, &mut decoded, text.len(), &allocator);
    decoded.map_or_else(|| text.to_string(), |it| it.into_js_str().display().to_string())
}

fn is_blank(text: &str) -> bool {
    text.chars().all(is_whitespace)
}

/// Blank text with a line break, which React drops.
fn is_padding(child: &JSXChild<'_>) -> bool {
    let JSXChild::Text(text) = child else { return false };
    let value = decode(&text.value);
    is_blank(&value) && value.contains('\n')
}

/// Cuts leading and trailing blanks, but only those that hold a line break.
fn trim_like_react(text: &str) -> &str {
    let start = text.len() - text.trim_start_matches(is_whitespace).len();
    let start = if text[..start].contains('\n') { start } else { 0 };
    let end = text.trim_end_matches(is_whitespace).len();
    let end = if text[end..].contains('\n') { end } else { text.len() };
    text.get(start..end).unwrap_or_default()
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<JsxNoUselessFragment>();
}
