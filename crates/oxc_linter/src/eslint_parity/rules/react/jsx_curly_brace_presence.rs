use cow_utils::CowUtils;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{Expression, JSXAttributeValue, JSXChild, JSXExpressionContainer},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::{
        source_code::{is_line_break, is_whitespace},
        utils::{
            js_text::js_text,
            react_jsx::{expression_span, is_blank},
        },
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct JsxCurlyBracePresence(Settings);

#[derive(Debug, Clone, Copy)]
struct Settings {
    props: Presence,
    children: Presence,
    prop_element_values: Presence,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            props: Presence::Never,
            children: Presence::Never,
            prop_element_values: Presence::Ignore,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Presence {
    /// Require curly braces.
    Always,
    /// Disallow curly braces that are not needed.
    Never,
    Ignore,
}

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
struct Options {
    /// For string values of props, `"never"` by default.
    props: Option<Presence>,
    /// For strings between tags, `"never"` by default.
    children: Option<Presence>,
    /// For elements as values of props, `"ignore"` by default.
    prop_element_values: Option<Presence>,
}

/// One mode for props and children, or an object.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(untagged)]
enum Config {
    Presence(Presence),
    Options(Options),
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires or disallows curly braces around strings in JSX.
    ///
    /// ### Why is this bad?
    ///
    /// Two ways to write the same string are inconsistent.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <App prop={"foo"}>{"bar"}</App>;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <App prop="foo">bar</App>;
    /// ```
    JsxCurlyBracePresence,
    react,
    style,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow unnecessary JSX expressions, or require them.",
);

const UNNECESSARY: &str = "Curly braces are unnecessary here.";
const MISSING: &str = "Need to wrap this literal in a JSX expression.";

/// The length of an HTML entity at the start of a text. `/&[A-Za-z\d#]+;/`
fn entity_length(text: &str) -> Option<usize> {
    let name = text.strip_prefix('&')?;
    let length = name.find(|char: char| !char.is_ascii_alphanumeric() && char != '#')?;
    (length > 0 && name[length..].starts_with(';')).then_some(length + 2)
}

/// The text split at its entities: the plain parts, and each entity between them.
fn split_entities(text: &str) -> (Vec<&str>, Vec<&str>) {
    let (mut parts, mut entities) = (vec![], vec![]);
    let mut start = 0;
    let mut from = 0;
    while let Some(found) = text[from..].find('&') {
        let at = from + found;
        if let Some(length) = entity_length(&text[at..]) {
            parts.push(&text[start..at]);
            entities.push(&text[at..at + length]);
            start = at + length;
            from = start;
        } else {
            from = at + 1;
        }
    }
    parts.push(&text[start..]);
    (parts, entities)
}

fn has_entity(text: &str) -> bool {
    !split_entities(text).1.is_empty()
}

fn is_only_entities(raw: &str) -> bool {
    split_entities(raw).0.iter().all(|part| is_blank(part))
}

/// Whether JSX would read a text as something else than a string literal does.
fn needs_escape(raw: &str, in_attribute: bool) -> bool {
    raw.contains('\\') || has_entity(raw) || (!in_attribute && raw.contains(['{', '<', '>', '}']))
}

fn has_edge_space(value: &str) -> bool {
    value.starts_with(is_whitespace) || value.ends_with(is_whitespace)
}

/// `JSON.stringify` of a string.
fn quoted(text: &str) -> String {
    serde_json::to_string(text).unwrap_or_default()
}

/// `wrapWithCurlyBraces`: each line of a text between tags as a string in braces.
fn wrap_in_braces(raw: &str) -> String {
    if !raw.contains(is_line_break) {
        return format!("{{{}}}", quoted(raw));
    }
    let lines = raw.split('\n').map(|line| {
        if is_blank(line) {
            return line.to_string();
        }
        let text = line.trim_start_matches(is_whitespace);
        let indent = &line[..line.len() - text.len()];
        // Entities stay outside of the strings
        let (parts, entities) = split_entities(text);
        let mut wrapped = indent.to_string();
        for (index, part) in parts.iter().enumerate() {
            if !part.is_empty() {
                wrapped.push('{');
                wrapped.push_str(&quoted(part));
                wrapped.push('}');
            }
            wrapped.push_str(entities.get(index).copied().unwrap_or_default());
        }
        wrapped
    });
    lines.collect::<Vec<_>>().join("\n")
}

/// `containsWhitespaceExpression`: `{" "}`.
fn is_space_expression(child: &JSXChild) -> bool {
    matches!(
        child,
        JSXChild::ExpressionContainer(container) if matches!(
            container.expression.as_expression().map(Expression::without_parentheses),
            Some(Expression::StringLiteral(literal))
                if literal.value.as_str().is_some_and(|value| !value.is_empty() && is_blank(value))
        )
    )
}

impl JsxCurlyBracePresence {
    /// Reports a container whose braces can go, with the fix that removes them.
    fn report_unnecessary<'a>(
        container: &JSXExpressionContainer<'a>,
        in_attribute: bool,
        ctx: &LintContext<'a>,
    ) {
        let span = expression_span(&container.expression);
        let raw = ctx.source_range(span);
        let text = match container.expression.as_expression().map(Expression::without_parentheses) {
            Some(Expression::JSXElement(_) | Expression::JSXFragment(_)) => raw.to_string(),
            Some(Expression::StringLiteral(literal)) if in_attribute => {
                let inside = &raw[1..raw.len() - 1];
                // Single quotes stay around a double quote
                if inside.contains('"') { raw.to_string() } else { format!("\"{inside}\"") }
            }
            Some(Expression::StringLiteral(literal)) => js_text(literal.value).into_owned(),
            Some(Expression::TemplateLiteral(template)) => {
                let Some(quasi) = template.quasis.first() else { return };
                if in_attribute {
                    format!("\"{}\"", quasi.value.raw)
                } else {
                    quasi
                        .value
                        .cooked
                        .map_or_else(String::new, |cooked| js_text(cooked).into_owned())
                }
            }
            _ => return,
        };
        ctx.diagnostic_with_fix(
            OxcDiagnostic::warn(UNNECESSARY).with_label(container.span),
            |fixer| fixer.replace(container.span, text),
        );
    }

    /// `shouldCheckForUnnecessaryCurly` and `lintUnnecessaryCurly`.
    fn check_container<'a>(
        &self,
        node: &AstNode<'a>,
        container: &JSXExpressionContainer<'a>,
        ctx: &LintContext<'a>,
    ) {
        let parent = ctx.nodes().parent_kind(node.id());
        let in_attribute = matches!(parent, AstKind::JSXAttribute(_));
        let expression = container.expression.as_expression().map(Expression::without_parentheses);
        let wanted = if in_attribute {
            // Only a literal in an attribute can lose its braces
            if !expression.is_some_and(|expression| {
                expression.is_literal() || matches!(expression, Expression::TemplateLiteral(_))
            }) {
                return;
            }
            self.0.props == Presence::Never
        } else {
            let children = match parent {
                AstKind::JSXElement(element) => &element.children,
                AstKind::JSXFragment(fragment) => &fragment.children,
                _ => return,
            };
            let at = children.iter().position(|child| child.span() == container.span);
            let Some(at) = at else { return };
            let before = at.checked_sub(1).map(|at| &children[at]);
            let after = children.get(at + 1);
            let is_container = |child: &JSXChild| matches!(child, JSXChild::ExpressionContainer(_));
            if before.into_iter().chain(after).any(is_container) {
                return;
            }
            let is_space = children.get(at).is_some_and(is_space_expression);
            if is_space
                && (children.len() == 1
                    || before
                        .into_iter()
                        .chain(after)
                        .any(|child| matches!(child, JSXChild::Element(_))))
            {
                return;
            }
            self.0.children == Presence::Never
        };
        // Braces around a comment are needed
        if !wanted || ctx.semantic().has_comments_between(container.span) {
            return;
        }
        let raw = ctx.source_range(expression_span(&container.expression));
        let is_unnecessary = match expression {
            Some(Expression::StringLiteral(literal)) => {
                let value = &*js_text(literal.value);
                let is_space = !value.is_empty() && is_blank(value);
                ((in_attribute && !is_space) || value.is_empty() || !has_edge_space(value))
                    && !value.contains("/*")
                    && !needs_escape(raw, in_attribute)
            }
            Some(Expression::TemplateLiteral(template)) => {
                template.expressions.is_empty()
                    && template.quasis.first().is_some_and(|quasi| {
                        let text = quasi.value.raw.as_str();
                        !text.contains('\n')
                            && !has_edge_space(text)
                            && !needs_escape(text, in_attribute)
                            && !quasi
                                .value
                                .cooked
                                .is_some_and(|cooked| js_text(cooked).contains(['\'', '"']))
                    })
            }
            Some(Expression::JSXElement(_) | Expression::JSXFragment(_)) => true,
            _ => false,
        };
        if is_unnecessary {
            Self::report_unnecessary(container, in_attribute, ctx);
        }
    }

    /// `reportMissingCurly` for the string value of a prop.
    fn check_attribute_string(&self, span: Span, ctx: &LintContext) {
        if self.0.props != Presence::Always {
            return;
        }
        let raw = ctx.source_range(span);
        if raw.contains(is_line_break) && is_blank(raw) || is_only_entities(raw) {
            return;
        }
        let diagnostic = OxcDiagnostic::warn(MISSING).with_label(span);
        if raw.contains(is_line_break) {
            ctx.diagnostic(diagnostic);
            return;
        }
        // In this order `\"` ends up as two backslashes and a quote, as in the original
        let escaped = raw[1..raw.len() - 1]
            .cow_replace('\\', "\\\\")
            .cow_replace("\\\"", "\"")
            .cow_replace('"', "\\\"")
            .into_owned();
        ctx.diagnostic_with_fix(diagnostic, |fixer| {
            fixer.replace(span, format!("{{\"{escaped}\"}}"))
        });
    }
}

impl Rule for JsxCurlyBracePresence {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        let Some(option) = value.get(0) else { return Ok(Self::default()) };
        let mut settings = Settings::default();
        match serde_json::from_value(option.clone())? {
            Config::Presence(presence) => {
                settings.props = presence;
                settings.children = presence;
            }
            Config::Options(options) => {
                settings.props = options.props.unwrap_or(settings.props);
                settings.children = options.children.unwrap_or(settings.children);
                settings.prop_element_values =
                    options.prop_element_values.unwrap_or(settings.prop_element_values);
            }
        }
        Ok(Self(settings))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            AstKind::JSXExpressionContainer(container) => {
                self.check_container(node, container, ctx);
            }
            AstKind::JSXAttribute(attribute) => match &attribute.value {
                Some(JSXAttributeValue::StringLiteral(literal)) => {
                    self.check_attribute_string(literal.span, ctx);
                }
                // Both `never` and `always` ask for braces here, and `never` for none
                Some(JSXAttributeValue::Element(element)) => {
                    if self.0.prop_element_values != Presence::Ignore {
                        let span = element.span;
                        ctx.diagnostic_with_fix(
                            OxcDiagnostic::warn(MISSING).with_label(span),
                            |fixer| fixer.replace(span, format!("{{{}}}", ctx.source_range(span))),
                        );
                    }
                }
                Some(JSXAttributeValue::ExpressionContainer(container))
                    if self.0.prop_element_values == Presence::Never
                        && matches!(
                            container
                                .expression
                                .as_expression()
                                .map(Expression::without_parentheses),
                            Some(Expression::JSXElement(_))
                        ) =>
                {
                    Self::report_unnecessary(container, true, ctx);
                }
                _ => {}
            },
            AstKind::JSXText(text) => {
                if self.0.children != Presence::Always {
                    return;
                }
                let raw = ctx.source_range(text.span);
                if raw.contains(is_line_break) && is_blank(raw) || is_only_entities(raw) {
                    return;
                }
                let children = match ctx.nodes().parent_kind(node.id()) {
                    AstKind::JSXElement(element) => &element.children,
                    AstKind::JSXFragment(fragment) => &fragment.children,
                    _ => return,
                };
                if children.len() == 1 && children.first().is_some_and(is_space_expression) {
                    return;
                }
                let span = text.span;
                ctx.diagnostic_with_fix(OxcDiagnostic::warn(MISSING).with_label(span), |fixer| {
                    fixer.replace(span, wrap_in_braces(ctx.source_range(span)))
                });
            }
            _ => {}
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<JsxCurlyBracePresence>();
}
