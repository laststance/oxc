use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{Expression, JSXAttributeItem, JSXChild, JSXElement, JSXExpression},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        eslint_react_dom::{
            collapse_multiline_text, element_name, es_parent, find_attribute,
            is_empty_expression_container, is_host_element, is_padding_whitespace,
            is_whitespace_text, jsx_config,
        },
        js_text::jsx_child_text,
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct JsxNoUselessFragment {
    /// Allow empty fragments.
    allow_empty_fragment: bool,
    /// Allow fragments with a single expression child.
    allow_expressions: bool,
}

impl Default for JsxNoUselessFragment {
    fn default() -> Self {
        Self { allow_empty_fragment: false, allow_expressions: true }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows fragments that group nothing.
    ///
    /// ### Why is this bad?
    ///
    /// Such a fragment adds noise and one more level of nesting.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <><Title /></>
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <Title />
    /// ```
    JsxNoUselessFragment,
    eslint_react,
    style,
    fix = fix,
    config = JsxNoUselessFragment,
    version = "1.100.0",
    short_description = "Disallow useless fragments.",
);

/// The last part of `React.Fragment`.
fn self_name(name: &str) -> &str {
    name.rsplit('.').next().unwrap_or(name)
}

/// A `key` or `ref`, or a spread that may hold one, makes the fragment do something.
fn has_identity(element: &JSXElement) -> bool {
    element
        .opening_element
        .attributes
        .iter()
        .any(|item| matches!(item, JSXAttributeItem::SpreadAttribute(_)))
        || find_attribute(element, "key").is_some()
        || find_attribute(element, "ref").is_some()
}

/// Whether a child stays when the whitespace between tags is gone.
fn is_content(child: &JSXChild, ctx: &LintContext) -> bool {
    let is_empty_string = matches!(child, JSXChild::ExpressionContainer(container)
        if matches!(&container.expression, JSXExpression::StringLiteral(literal) if literal.value == "")
            || matches!(&container.expression, JSXExpression::ParenthesizedExpression(it)
                if matches!(it.expression.without_parentheses(),
                    Expression::StringLiteral(literal) if literal.value == "")));
    !is_padding_whitespace(child, ctx) && !is_empty_expression_container(child) && !is_empty_string
}

impl JsxNoUselessFragment {
    /// Whether the fragment groups nothing that needs it. `check` asks for each fragment.
    fn is_content_useless(
        &self,
        children: &[JSXChild],
        inside_jsx: bool,
        ctx: &LintContext,
    ) -> bool {
        if children.is_empty() {
            return !self.allow_empty_fragment;
        }
        // A string outside JSX needs the fragment to become an element
        if self.allow_expressions && !inside_jsx && matches!(children, [JSXChild::Text(_)]) {
            return false;
        }
        let mut content = children.iter().filter(|child| is_content(child, ctx));
        match (content.next(), content.next()) {
            (None, _) => true,
            (Some(JSXChild::ExpressionContainer(_)), None) => !self.allow_expressions,
            (Some(_), None) => true,
            (Some(_), Some(_)) => false,
        }
    }

    /// Reports one fragment once per reason. `run` calls it for `<></>` and `<Fragment>`.
    fn check<'a>(&self, node: &AstNode<'a>, children: &[JSXChild<'a>], ctx: &LintContext<'a>) {
        let parent = es_parent(ctx, node.id()).map(AstNode::kind);
        let inside_jsx = matches!(parent, Some(AstKind::JSXElement(_) | AstKind::JSXFragment(_)));
        let in_host =
            matches!(parent, Some(AstKind::JSXElement(element)) if is_host_element(element));
        let reasons = [
            (in_host, "placed inside a host component"),
            (self.is_content_useless(children, inside_jsx, ctx), "contains less than two children"),
        ];
        let span = node.kind().span();
        for (_, reason) in reasons.into_iter().filter(|(applies, _)| *applies) {
            let diagnostic =
                OxcDiagnostic::warn(format!("A fragment {reason} is useless.")).with_label(span);
            // Removing the fragment must leave one valid expression
            let is_safe = if inside_jsx {
                in_host
            } else {
                let is_element = |child: &JSXChild| {
                    matches!(child, JSXChild::Element(_) | JSXChild::Fragment(_))
                };
                children.iter().any(is_element)
                    && children.iter().all(|child| {
                        is_element(child)
                            || matches!(child, JSXChild::Text(text) if is_whitespace_text(text))
                    })
            };
            if is_safe {
                let (range, text) = replacement(ctx, span, children);
                ctx.diagnostic_with_fix(diagnostic, |fixer| {
                    fixer.replace(range, text).with_message("Remove the fragment.")
                });
            } else {
                ctx.diagnostic(diagnostic);
            }
        }
    }
}

/// The range and text that leave only the content of a fragment.
fn replacement(ctx: &LintContext, span: Span, children: &[JSXChild]) -> (Span, String) {
    let mut text = String::new();
    for child in children {
        match child {
            JSXChild::Text(child) => {
                if let Some(value) = collapse_multiline_text(&jsx_child_text(child, ctx)) {
                    text.push_str(&value);
                }
            }
            child => text.push_str(ctx.source_range(child.span())),
        }
    }
    let mut start = span.start;
    // Nothing is left, so the indentation goes too
    if text.is_empty() && !children.is_empty() {
        let before = &ctx.source_text()[..start as usize];
        #[expect(clippy::cast_possible_truncation, reason = "files are under 4 GiB")]
        let line_start = before.rfind(['\n', '\r']).map_or(0, |at| at + 1) as u32;
        if ctx.source_range(Span::new(line_start, start)).chars().all(|c| c == ' ' || c == '\t') {
            start = line_start;
        }
    }
    (Span::new(start, span.end), text)
}

impl Rule for JsxNoUselessFragment {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            AstKind::JSXElement(element) => {
                let name = element_name(&element.opening_element.name);
                if self_name(&name) == self_name(jsx_config(ctx).fragment_factory)
                    && !has_identity(element)
                {
                    self.check(node, &element.children, ctx);
                }
            }
            AstKind::JSXFragment(fragment) => self.check(node, &fragment.children, ctx),
            _ => {}
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<JsxNoUselessFragment>();
}
