//! Elements, attributes and children for the parity rules of `@eslint-react/eslint-plugin`, ported
//! from its package `jsx`.

use cow_utils::CowUtils;

use oxc_ast::{
    AstKind,
    ast::{
        CallExpression, Expression, JSXAttribute, JSXAttributeItem, JSXAttributeValue, JSXChild,
        JSXElement, JSXElementName, JSXExpression, JSXText, ObjectPropertyKind, PropertyKey,
    },
};
use oxc_span::{GetSpan, Span};

use super::{
    eslint_react::{argument, element_name, is_api_call, setting, unwrap_expression},
    js_text::{jsx_attribute_text, jsx_child_text},
    static_value::{Value, static_value},
    tsconfig::tsconfig_of,
};
use crate::{
    context::LintContext,
    eslint_parity::{
        source_code::is_whitespace,
        utils::{estree_nodes::attribute_name, js_text::js_text},
    },
};

/// The name of an element as ESTree's `JSXIdentifier`, or `None` for `a:b` and `a.b`.
pub fn jsx_identifier<'a>(name: &JSXElementName<'a>) -> Option<&'a str> {
    match name {
        JSXElementName::Identifier(name) => Some(name.name.as_str()),
        JSXElementName::IdentifierReference(name) => Some(name.name.as_str()),
        JSXElementName::ThisExpression(_) => Some("this"),
        JSXElementName::NamespacedName(_) | JSXElementName::MemberExpression(_) => None,
    }
}

/// Whether the element is a DOM element by its spelling, like `div` or `svg:path`.
pub fn is_host_element(element: &JSXElement) -> bool {
    let name = &element.opening_element.name;
    let name = match name {
        JSXElementName::NamespacedName(name) => Some(name.name.name.as_str()),
        _ => jsx_identifier(name),
    };
    name.is_some_and(|name| name.starts_with(|char: char| char.is_ascii_lowercase()))
}

/// The attributes of an element that are not spreads.
pub fn attributes<'b, 'a>(
    element: &'b JSXElement<'a>,
) -> impl DoubleEndedIterator<Item = &'b JSXAttribute<'a>> {
    element.opening_element.attributes.iter().filter_map(|item| match item {
        JSXAttributeItem::Attribute(attribute) => Some(&**attribute),
        JSXAttributeItem::SpreadAttribute(_) => None,
    })
}

/// The last attribute with this name. A later spread does not change the answer.
pub fn find_attribute<'b, 'a>(
    element: &'b JSXElement<'a>,
    name: &str,
) -> Option<&'b JSXAttribute<'a>> {
    attributes(element).rev().find(|attribute| attribute_name(&attribute.name) == name)
}

/// The span of an attribute value without the `{}` around it, or of the attribute if it has none.
pub fn attribute_value_span(attribute: &JSXAttribute) -> Span {
    match &attribute.value {
        None => attribute.span,
        Some(JSXAttributeValue::ExpressionContainer(container)) => match &container.expression {
            JSXExpression::EmptyExpression(empty) => empty.span,
            expression => expression.to_expression().without_parentheses().span(),
        },
        Some(value) => value.span(),
    }
}

/// The value of an attribute, if it is known without running the code.
pub fn attribute_static_value<'a>(
    attribute: &'a JSXAttribute<'a>,
    ctx: &LintContext<'a>,
) -> Option<Value> {
    match &attribute.value {
        None => Some(Value::Boolean(true)),
        Some(JSXAttributeValue::StringLiteral(literal)) => {
            Some(Value::String(jsx_attribute_text(literal, ctx).into_owned()))
        }
        Some(JSXAttributeValue::ExpressionContainer(container)) => {
            static_value(container.expression.as_expression()?, ctx)
        }
        Some(JSXAttributeValue::Element(_) | JSXAttributeValue::Fragment(_)) => None,
    }
}

/// The static value of an attribute, if it is a string.
pub fn attribute_string<'a>(
    attribute: &'a JSXAttribute<'a>,
    ctx: &LintContext<'a>,
) -> Option<String> {
    match attribute_static_value(attribute, ctx)? {
        Value::String(string) => Some(string),
        _ => None,
    }
}

/// The DOM element that an element renders.
///
/// A component takes it from its polymorphic prop, so `<Box as="iframe">` is an `iframe`.
pub fn dom_element_type<'a>(element: &'a JSXElement<'a>, ctx: &LintContext<'a>) -> String {
    let name = &element.opening_element.name;
    let full = element_name(&element.opening_element);
    let is_lowercase = jsx_identifier(name).is_some_and(|name| {
        name.chars().next().is_some_and(|first| {
            // The original looks at one UTF-16 unit, and half a character has no lowercase form
            first.len_utf16() == 2 || first.to_lowercase().eq(std::iter::once(first))
        })
    });
    if !is_lowercase
        && let Some(prop) =
            find_attribute(element, setting("polymorphicPropName", ctx).unwrap_or("as"))
        && let Some(value) = attribute_string(prop, ctx)
    {
        return value.cow_to_lowercase().into_owned();
    }
    full.into_owned()
}

/// Text of JSX text as React renders it, or `None` if nothing is left.
pub fn collapse_multiline_text(text: &str) -> Option<String> {
    // `\r\n` is one break
    let text = text.cow_replace("\r\n", "\n");
    let lines: Vec<&str> = text.split(['\n', '\r']).collect();
    let last_non_empty =
        lines.iter().rposition(|line| line.chars().any(|c| c != ' ' && c != '\t')).unwrap_or(0);
    let mut result = String::new();
    for (index, line) in lines.iter().enumerate() {
        let line = line.cow_replace('\t', " ");
        let mut trimmed = line.as_ref();
        if index != 0 {
            trimmed = trimmed.trim_start_matches(' ');
        }
        if index != lines.len() - 1 {
            trimmed = trimmed.trim_end_matches(' ');
        }
        if !trimmed.is_empty() {
            result.push_str(trimmed);
            if index != last_non_empty {
                result.push(' ');
            }
        }
    }
    (!result.is_empty()).then_some(result)
}

/// Whether a child is only the line breaks and indentation between tags.
pub fn is_padding_whitespace(child: &JSXChild, ctx: &LintContext) -> bool {
    let JSXChild::Text(text) = child else { return false };
    let value = jsx_child_text(text, ctx);
    value.contains(['\r', '\n']) && collapse_multiline_text(&value).is_none()
}

/// Whether text is only whitespace in the source.
pub fn is_whitespace_text(text: &JSXText) -> bool {
    text.value.as_str().chars().all(is_whitespace)
}

/// `{}` or `{/* comment */}`.
pub fn is_empty_expression_container(child: &JSXChild) -> bool {
    matches!(
        child,
        JSXChild::ExpressionContainer(container)
            if matches!(container.expression, JSXExpression::EmptyExpression(_))
    )
}

/// Whether a child counts as content that `dangerouslySetInnerHTML` would fight with.
pub fn is_child_content(child: &JSXChild, ctx: &LintContext) -> bool {
    !is_padding_whitespace(child, ctx) && !is_empty_expression_container(child)
}

/// Whether a child renders something. Unlike [`is_child_content`], spaces and `{""}` do not.
pub fn is_meaningful_child(child: &JSXChild) -> bool {
    match child {
        JSXChild::Text(text) => !is_whitespace_text(text),
        JSXChild::ExpressionContainer(container) => match &container.expression {
            JSXExpression::EmptyExpression(_) => false,
            expression => !matches!(
                expression.to_expression().without_parentheses(),
                Expression::StringLiteral(literal) if literal.value.is_empty()
            ),
        },
        _ => true,
    }
}

/// The static name of an object property, like `children` in `{ ["child" + "ren"]: 1 }`.
pub fn static_property_name<'a>(key: &'a PropertyKey<'a>, ctx: &LintContext<'a>) -> Option<String> {
    match key {
        PropertyKey::StaticIdentifier(name) => Some(name.name.to_string()),
        PropertyKey::StaticStringLiteral(literal) => Some(js_text(literal.value).into_owned()),
        // A computed key. Numbers and private names are no expressions here
        _ => match static_value(key.as_expression()?, ctx)? {
            Value::String(name) => Some(name),
            _ => None,
        },
    }
}

/// The last property `name` in the props object of a `createElement` call.
///
/// The `jsx-no-children-prop` rules call it.
///
/// @returns The span of the whole property.
pub fn create_element_prop<'a>(
    call: &'a CallExpression<'a>,
    name: &str,
    ctx: &LintContext<'a>,
) -> Option<Span> {
    if !is_api_call(AstKind::CallExpression(call), "createElement", ctx) {
        return None;
    }
    let AstKind::ObjectExpression(props) = unwrap_expression(argument(call, 1)?) else {
        return None;
    };
    props.properties.iter().rev().find_map(|property| {
        let (key, span) = match property {
            ObjectPropertyKind::ObjectProperty(property) => (&property.key, property.span),
            ObjectPropertyKind::MethodProperty(property) => (&property.key, property.span),
            ObjectPropertyKind::SpreadProperty(_) => return None,
        };
        (static_property_name(key, ctx)? == name).then_some(span)
    })
}

/// What `@jsx` comments at the top of a file say about how JSX compiles.
///
/// The original also reads `jsxFragmentFactory` of `tsconfig.json` under typed linting.
pub struct JsxConfig<'a> {
    /// The word after `@jsxRuntime`
    runtime: Option<&'a str>,
    pub fragment_factory: &'a str,
}

/// The word after `tag`, like `Preact.Fragment` after `@jsxFrag`.
fn annotation<'a>(comment: &'a str, tag: &str) -> Option<&'a str> {
    comment.match_indices(tag).find_map(|(at, _)| {
        let rest = &comment[at + tag.len()..];
        let word = rest.trim_start_matches(is_whitespace);
        if word.len() == rest.len() {
            return None;
        }
        word.split(is_whitespace).next().filter(|word| !word.is_empty())
    })
}

/// Reads the `@jsx` comments of a file. `jsx-no-key-after-spread` and `jsx-no-useless-fragment` call it.
pub fn jsx_config<'a>(ctx: &LintContext<'a>) -> JsxConfig<'a> {
    let mut fragment_factory = None;
    let mut runtime = None;
    if ctx.source_text().contains("@jsx") {
        for comment in ctx.comments() {
            let value = ctx.source_range(comment.content_span());
            // The first factory and the last runtime win
            fragment_factory = fragment_factory.or_else(|| annotation(value, "@jsxFrag"));
            runtime = annotation(value, "@jsxRuntime").or(runtime);
        }
    }
    JsxConfig { runtime, fragment_factory: fragment_factory.unwrap_or("React.Fragment") }
}

/// Whether JSX compiles to calls of `react/jsx-runtime`, which is so unless the project says otherwise.
///
/// `jsx-no-key-after-spread` calls it.
pub fn has_automatic_runtime(ctx: &LintContext) -> bool {
    match jsx_config(ctx).runtime {
        Some("classic") => false,
        Some("automatic") => true,
        _ => tsconfig_of(ctx).and_then(|it| it.compiler_options.jsx.clone()).is_none_or(|jsx| {
            jsx.eq_ignore_ascii_case("react-jsx") || jsx.eq_ignore_ascii_case("react-jsxdev")
        }),
    }
}
