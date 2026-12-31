use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{
        Expression, JSXAttributeItem, JSXAttributeName, JSXChild, JSXElementName,
        JSXMemberExpressionObject,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::{
        source_code::is_whitespace,
        utils::{
            react::{fragment_name, pragma},
            react_jsx::is_blank,
        },
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct JsxNoUselessFragment(Config);

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(default, rename_all = "camelCase")]
struct Config {
    /// Accept a fragment around a single expression.
    allow_expressions: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows a fragment that groups nothing.
    ///
    /// ### Why is this bad?
    ///
    /// A fragment around one child, or inside an HTML element, adds nothing.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <p><>foo</></p>;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <p>foo</p>;
    /// ```
    JsxNoUselessFragment,
    react,
    style,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow unnecessary fragments.",
);

/// `jsxUtil.isFragment`: `<Fragment>` or `<React.Fragment>`, with the names of the settings.
fn is_fragment(name: &JSXElementName, pragma: &str, fragment: &str) -> bool {
    match name {
        JSXElementName::Identifier(name) => name.name == fragment,
        JSXElementName::IdentifierReference(name) => name.name == fragment,
        JSXElementName::MemberExpression(member) => {
            member.property.name == fragment
                && matches!(
                    &member.object,
                    JSXMemberExpressionObject::IdentifierReference(object) if object.name == pragma
                )
        }
        _ => false,
    }
}

/// `trimLikeReact`: drops whitespace at either end if it holds a line break.
fn trim_like_react(text: &str) -> &str {
    let without_start = text.trim_start_matches(is_whitespace);
    let without_end = text.trim_end_matches(is_whitespace);
    let start = text.len() - without_start.len();
    let start = if text[..start].contains('\n') { start } else { 0 };
    let end = if text[without_end.len()..].contains('\n') { without_end.len() } else { text.len() };
    text.get(start..end).unwrap_or_default()
}

/// The fragment that is checked.
struct Fragment<'b, 'a> {
    span: Span,
    children: &'b [JSXChild<'a>],
    /// Between the two tags, `None` for a self-closing element.
    inside: Option<Span>,
}

impl Rule for JsxNoUselessFragment {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let fragment = match node.kind() {
            AstKind::JSXElement(element) => {
                let opening = &element.opening_element;
                if !is_fragment(&opening.name, pragma(ctx), fragment_name(ctx)) {
                    return;
                }
                // A fragment with a key is needed
                if opening.attributes.iter().any(|item| {
                    matches!(
                        item,
                        JSXAttributeItem::Attribute(attribute) if matches!(
                            &attribute.name,
                            JSXAttributeName::Identifier(name) if name.name == "key"
                        )
                    )
                }) {
                    return;
                }
                let inside = element
                    .closing_element
                    .as_ref()
                    .map(|closing| Span::new(opening.span.end, closing.span.start));
                Fragment { span: element.span, children: &element.children, inside }
            }
            AstKind::JSXFragment(fragment) => Fragment {
                span: fragment.span,
                children: &fragment.children,
                inside: Some(Span::new(
                    fragment.opening_fragment.span.end,
                    fragment.closing_fragment.span.start,
                )),
            },
            _ => return,
        };
        self.check(&fragment, node, ctx);
    }
}

impl JsxNoUselessFragment {
    /// `checkNode`, for one fragment.
    fn check<'a>(&self, fragment: &Fragment<'_, 'a>, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let raw = |child: &JSXChild| ctx.source_range(child.span());
        // Blank text with a line break only separates tags
        let content: Vec<&JSXChild> = fragment
            .children
            .iter()
            .filter(|child| {
                !matches!(child, JSXChild::Text(_))
                    || !is_blank(raw(child))
                    || !raw(child).contains('\n')
            })
            .collect();
        let has_call = content.first().is_some_and(|child| {
            matches!(
                child,
                JSXChild::ExpressionContainer(container) if matches!(
                    container.expression.as_expression().map(Expression::without_parentheses),
                    Some(Expression::CallExpression(_))
                )
            )
        });
        let parent = ctx.nodes().parent_node(node.id()).kind();
        let in_jsx = matches!(parent, AstKind::JSXElement(_) | AstKind::JSXFragment(_));
        // Text alone may be the value of a prop or a variable
        let only_text = !in_jsx && matches!(fragment.children, [JSXChild::Text(_)]);
        let single_expression = matches!(content.as_slice(), [JSXChild::ExpressionContainer(_)]);
        let too_few = content.len() < 2
            && !has_call
            && !only_text
            && (!self.0.allow_expressions || !single_expression);

        let parent_name = match parent {
            AstKind::JSXElement(parent) => Some(&parent.opening_element.name),
            _ => None,
        };
        let in_html = match parent_name {
            Some(JSXElementName::Identifier(name)) => {
                name.name.bytes().all(|byte| byte.is_ascii_lowercase())
            }
            // `<this>` looks like one too
            Some(JSXElementName::ThisExpression(_)) => true,
            _ => false,
        };
        if !too_few && !in_html {
            return;
        }

        // Removing the fragment must leave one expression where one is needed. Text needs the fragment
        // too, but then the fragment is not reported.
        let needs_fragment = !in_jsx
            && (fragment.children.is_empty()
                || fragment
                    .children
                    .iter()
                    .any(|child| matches!(child, JSXChild::ExpressionContainer(_))));
        // A component may care what its children are
        let in_component = !in_html
            && parent_name.is_some_and(|name| !is_fragment(name, pragma(ctx), fragment_name(ctx)));
        let fix = (!needs_fragment && !in_component).then(|| {
            let inside = fragment.inside.map_or("", |span| ctx.source_range(span));
            trim_like_react(inside)
        });
        let report = |message: &'static str| {
            let diagnostic = OxcDiagnostic::warn(message).with_label(fragment.span);
            match fix {
                Some(text) => ctx.diagnostic_with_fix(diagnostic, |fixer| {
                    fixer.replace(fragment.span, text.to_string())
                }),
                None => ctx.diagnostic(diagnostic),
            }
        };
        if too_few {
            report(
                "Fragments should contain more than one child - otherwise, there’s no need for a Fragment at all.",
            );
        }
        if in_html {
            report("Passing a fragment to an HTML element is useless.");
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<JsxNoUselessFragment>();
}
