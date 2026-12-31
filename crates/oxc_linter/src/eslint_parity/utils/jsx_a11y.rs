//! What the `jsx_a11y` rules share: the parts of the plugin's `util` folder, and the prop readers
//! of `jsx-ast-utils`, which evaluate an expression in their own way.

use std::borrow::Cow;

use cow_utils::CowUtils;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{
        CallExpression, Expression, JSXAttribute, JSXAttributeItem, JSXAttributeName,
        JSXAttributeValue, JSXChild, JSXElement, JSXElementName, JSXFragment, JSXMemberExpression,
        JSXMemberExpressionObject, JSXOpeningElement, MemberExpression, ObjectPropertyKind,
        PropertyKey, TSNonNullExpression,
    },
};
use oxc_ecmascript::StringToNumber;
use oxc_semantic::Semantic;
use oxc_span::{GetSpan, Span};
use oxc_syntax::{
    number::ToJsString,
    operator::{BinaryOperator, LogicalOperator, UnaryOperator},
};

use super::{
    js_text, jsx_a11y_data as data,
    minimatch::{GlobOptions, Minimatch},
    react::compare_utf16,
};
use crate::{AstNode, context::LintContext, eslint_parity::utils::js_text::js_text};

/// Options of a rule whose original takes an object and reads nothing from it.
#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[expect(clippy::empty_structs_with_brackets, reason = "serde reads `{}` only into this form")]
pub struct NoOptions {}

/// A JavaScript value, as far as `jsx-ast-utils` works one out.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Undefined,
    Null,
    Bool(bool),
    Number(f64),
    String(String),
    Array(Vec<Value>),
    Object,
    Function,
    /// A regular expression, as its source with flags.
    RegExp(String),
    /// A global that the library knows by name, such as `Array` or `Math`.
    Builtin(&'static str),
}

impl Value {
    pub fn is_truthy(&self) -> bool {
        match self {
            Self::Undefined | Self::Null => false,
            Self::Bool(value) => *value,
            Self::Number(value) => *value != 0.0 && !value.is_nan(),
            Self::String(value) => !value.is_empty(),
            _ => true,
        }
    }

    fn is_object(&self) -> bool {
        matches!(
            self,
            Self::Array(_) | Self::Object | Self::Function | Self::RegExp(_) | Self::Builtin(_)
        )
    }

    /// The primitive that `+` and `==` turn an object into.
    fn primitive(&self) -> Value {
        match self {
            value if value.is_object() => Self::String(value.text()),
            value => value.clone(),
        }
    }

    /// `String(value)`.
    pub fn text(&self) -> String {
        match self {
            Self::Undefined => "undefined".to_string(),
            Self::Null => "null".to_string(),
            Self::Bool(value) => value.to_string(),
            Self::Number(value) => value.to_js_string(),
            Self::String(value) | Self::RegExp(value) => value.clone(),
            Self::Array(values) => values
                .iter()
                .map(|value| match value {
                    Self::Undefined | Self::Null => String::new(),
                    value => value.text(),
                })
                .collect::<Vec<_>>()
                .join(","),
            Self::Object => "[object Object]".to_string(),
            // The source of the function that `jsx-ast-utils` puts in the place of one
            Self::Function => "function () {\n    return value;\n  }".to_string(),
            Self::Builtin("Math") => "[object Math]".to_string(),
            Self::Builtin(name) => format!("function {name}() {{ [native code] }}"),
        }
    }

    /// `Number(value)`.
    pub fn number(&self) -> f64 {
        match self.primitive() {
            Self::Null => 0.0,
            Self::Bool(value) => f64::from(u8::from(value)),
            Self::Number(value) => value,
            Self::String(value) => value.as_str().string_to_number(),
            _ => f64::NAN,
        }
    }
}

/// The name of an element as written, such as `div`, `a.b` or `a:b`. `elementType`.
fn written_name(name: &JSXElementName<'_>) -> String {
    match name {
        JSXElementName::Identifier(identifier) => identifier.name.to_string(),
        JSXElementName::IdentifierReference(identifier) => identifier.name.to_string(),
        JSXElementName::NamespacedName(name) => {
            format!("{}:{}", name.namespace.name, name.name.name)
        }
        JSXElementName::MemberExpression(member) => member_name(member),
        JSXElementName::ThisExpression(_) => "this".to_string(),
    }
}

fn member_name(member: &JSXMemberExpression<'_>) -> String {
    let object = match &member.object {
        JSXMemberExpressionObject::IdentifierReference(identifier) => identifier.name.to_string(),
        JSXMemberExpressionObject::MemberExpression(member) => member_name(member),
        JSXMemberExpressionObject::ThisExpression(_) => "this".to_string(),
    };
    format!("{object}.{}", member.property.name)
}

/// The element that the plugin takes an opening element for, after `settings['jsx-a11y']`.
/// `None` if that is not a string, so that it equals no element name. Every `jsx_a11y` rule
/// calls it first, to see whether the element is one it checks.
pub fn element_type<'a>(element: &JSXOpeningElement<'a>, ctx: &LintContext<'a>) -> Option<String> {
    let settings = ctx.settings().json.as_ref().and_then(|json| json.get("jsx-a11y"));
    let setting = |key: &str| settings.and_then(|settings| settings.get(key));
    let mut element_type = written_name(&element.name);
    // Such as `as="h3"`
    if let Some(name) = setting("polymorphicPropName").and_then(serde_json::Value::as_str)
        && !name.is_empty()
    {
        let value = get_prop(&element.attributes, name)
            .map_or(Value::Undefined, |prop| literal_prop_value(&prop, ctx));
        let allowed = setting("polymorphicAllowList")
            .and_then(serde_json::Value::as_array)
            .is_none_or(|list| list.iter().any(|item| item.as_str() == Some(&element_type)));
        if value.is_truthy() && allowed {
            let Value::String(value) = value else { return None };
            element_type = value;
        }
    }
    match setting("components").and_then(|components| components.get(&element_type)) {
        Some(component) => component.as_str().map(str::to_string),
        None => Some(element_type),
    }
}

/// `elementType(attribute.parent)` after the settings, for the rules that listen to attributes.
pub fn parent_element_type<'a>(attribute: &AstNode<'a>, ctx: &LintContext<'a>) -> Option<String> {
    let AstKind::JSXOpeningElement(element) = ctx.nodes().parent_kind(attribute.id()) else {
        return None;
    };
    element_type(element, ctx)
}

/// An attribute, or the property of a spread object that stands for one.
pub enum Prop<'a, 'b> {
    Attribute(&'b JSXAttribute<'a>),
    Spread {
        /// The property, where a report on the attribute goes.
        span: Span,
        /// `None` for a method.
        value: Option<&'b Expression<'a>>,
    },
}

impl Prop<'_, '_> {
    /// Where a rule reports when it reports the attribute.
    pub fn span(&self) -> Span {
        match self {
            Self::Attribute(attribute) => attribute.span,
            Self::Spread { span, .. } => *span,
        }
    }
}

/// `propName`, such as `aria-label` or `xlink:href`.
pub fn attribute_name<'a>(name: &JSXAttributeName<'a>) -> Cow<'a, str> {
    match name {
        JSXAttributeName::Identifier(identifier) => Cow::Borrowed(identifier.name.as_str()),
        JSXAttributeName::NamespacedName(name) => {
            Cow::Owned(format!("{}:{}", name.namespace.name, name.name.name))
        }
    }
}

/// `getProp`, which ignores case and looks into `{...{ name: value }}`. The rules call it to
/// find an attribute.
pub fn get_prop<'a, 'b>(
    attributes: &'b [JSXAttributeItem<'a>],
    name: &str,
) -> Option<Prop<'a, 'b>> {
    find_prop(attributes.iter(), name)
}

/// `a.toUpperCase() === b.toUpperCase()`. `find_prop` and `has` ask for every attribute, and ASCII
/// text needs no copy for it.
fn is_same_in_upper_case(a: &str, b: &str) -> bool {
    if a.is_ascii() && b.is_ascii() {
        return a.eq_ignore_ascii_case(b);
    }
    a.cow_to_uppercase() == b.cow_to_uppercase()
}

fn find_prop<'a, 'b>(
    mut attributes: impl Iterator<Item = &'b JSXAttributeItem<'a>>,
    name: &str,
) -> Option<Prop<'a, 'b>> {
    attributes.find_map(|attribute| match attribute {
        JSXAttributeItem::Attribute(attribute) => {
            is_same_in_upper_case(&attribute_name(&attribute.name), name)
                .then_some(Prop::Attribute(attribute))
        }
        JSXAttributeItem::SpreadAttribute(spread) => {
            let Expression::ObjectExpression(object) = spread.argument.without_parentheses() else {
                return None;
            };
            if is_same_in_upper_case(name, "KEY") {
                return None;
            }
            object.properties.iter().find_map(|property| {
                let (key, span, value) = match property {
                    ObjectPropertyKind::ObjectProperty(property) => {
                        (&property.key, property.span, Some(&property.value))
                    }
                    ObjectPropertyKind::MethodProperty(method) => (&method.key, method.span, None),
                    ObjectPropertyKind::SpreadProperty(_) => return None,
                };
                let key = match key {
                    PropertyKey::StaticIdentifier(identifier) => identifier.name,
                    _ => match key.as_expression().map(Expression::without_parentheses) {
                        Some(Expression::Identifier(identifier)) => identifier.name,
                        _ => return None,
                    },
                };
                is_same_in_upper_case(&key, name).then_some(Prop::Spread { span, value })
            })
        }
    })
}

/// `getPropValue`. Called for `htmlFor` and `aria-hidden`, where any expression counts.
pub fn prop_value(prop: &Prop<'_, '_>, semantic: &Semantic<'_>) -> Value {
    match prop {
        Prop::Attribute(attribute) => match &attribute.value {
            // `<div aria-hidden />`
            None => Value::Bool(true),
            Some(JSXAttributeValue::StringLiteral(literal)) => {
                string_value(js_text::jsx_attribute_text(literal, semantic).into_owned())
            }
            Some(JSXAttributeValue::ExpressionContainer(container)) => container
                .expression
                .as_expression()
                // The container is the one wrapper that comes off here
                .map_or(Value::Null, |expression| evaluate_unwrapped(Node::of(expression))),
            Some(JSXAttributeValue::Element(element)) => Value::String(element_text(element)),
            Some(JSXAttributeValue::Fragment(fragment)) => Value::String(fragment_text(fragment)),
        },
        Prop::Spread { value, .. } => match value.map(Expression::without_parentheses) {
            None => Value::Function,
            Some(value) => literal(value).unwrap_or_else(|| evaluate_unwrapped(Node::of(value))),
        },
    }
}

/// `getLiteralPropValue`, which gives up on anything that is not written out. Called for `role`,
/// `type` and the polymorphic prop.
pub fn literal_prop_value(prop: &Prop<'_, '_>, semantic: &Semantic<'_>) -> Value {
    let expression = match prop {
        Prop::Attribute(attribute) => match &attribute.value {
            Some(JSXAttributeValue::ExpressionContainer(container)) => {
                container.expression.as_expression()
            }
            Some(JSXAttributeValue::Element(_)) => return Value::Null,
            _ => return prop_value(prop, semantic),
        },
        Prop::Spread { value, .. } => {
            // A literal property stands for the attribute value itself
            if let Some(value) = value.and_then(|value| literal(value.without_parentheses())) {
                return value;
            }
            *value
        }
    };
    let Some(expression) = expression.map(Expression::without_parentheses) else {
        return Value::Null;
    };
    match expression {
        Expression::NullLiteral(_) => Value::String("null".to_string()),
        Expression::Identifier(identifier) if identifier.name == "undefined" => Value::Undefined,
        Expression::TemplateLiteral(_)
        | Expression::TaggedTemplateExpression(_)
        | Expression::AssignmentExpression(_) => evaluate(Node::Expression(expression)),
        Expression::UnaryExpression(_) | Expression::UpdateExpression(_) => {
            match evaluate(Node::Expression(expression)) {
                Value::Undefined => Value::Null,
                value => value,
            }
        }
        Expression::ArrayExpression(_) => match evaluate(Node::Expression(expression)) {
            Value::Array(values) => {
                Value::Array(values.into_iter().filter(|value| *value != Value::Null).collect())
            }
            value => value,
        },
        _ => literal(expression).unwrap_or(Value::Null),
    }
}

/// How `jsx-ast-utils` writes an element that is a value, `a=<b>c</b>`.
fn element_text(element: &JSXElement<'_>) -> String {
    let tag = match &element.opening_element.name {
        JSXElementName::Identifier(name) => name.name.as_str(),
        JSXElementName::IdentifierReference(name) => name.name.as_str(),
        JSXElementName::ThisExpression(_) => "this",
        // The original takes `name.name`, which is a node here and nothing there
        JSXElementName::NamespacedName(_) => "[object Object]",
        JSXElementName::MemberExpression(_) => "undefined",
    };
    if element.closing_element.is_none() {
        return format!("<{tag} />");
    }
    format!("<{tag}>{}</{tag}>", children_text(&element.children))
}

fn fragment_text(fragment: &JSXFragment<'_>) -> String {
    format!("<>{}</>", children_text(&fragment.children))
}

fn children_text(children: &[JSXChild<'_>]) -> String {
    children
        .iter()
        .map(|child| match child {
            JSXChild::Text(text) => text.raw.map_or_else(String::new, |raw| raw.to_string()),
            JSXChild::Element(element) => element_text(element),
            JSXChild::Fragment(fragment) => fragment_text(fragment),
            // `join` writes nothing for `null` and `undefined`
            JSXChild::ExpressionContainer(container) => {
                match container
                    .expression
                    .as_expression()
                    .map_or(Value::Null, |expression| evaluate_unwrapped(Node::of(expression)))
                {
                    Value::Null | Value::Undefined => String::new(),
                    value => value.text(),
                }
            }
            // The original throws on `{...children}`
            JSXChild::Spread(_) => String::new(),
        })
        .collect()
}

/// The strings `true` and `false` stand for the booleans.
fn string_value(text: String) -> Value {
    match text.cow_to_lowercase().as_ref() {
        "true" => Value::Bool(true),
        "false" => Value::Bool(false),
        _ => Value::String(text),
    }
}

/// The value of what ESTree calls a `Literal`.
fn literal(expression: &Expression<'_>) -> Option<Value> {
    Some(match expression {
        Expression::StringLiteral(literal) => {
            string_value(js_text::js_text(literal.value).into_owned())
        }
        Expression::NumericLiteral(literal) => Value::Number(literal.value),
        Expression::BooleanLiteral(literal) => Value::Bool(literal.value),
        Expression::NullLiteral(_) => Value::Null,
        Expression::BigIntLiteral(literal) => {
            Value::Number(literal.value.parse().unwrap_or(f64::NAN))
        }
        Expression::RegExpLiteral(literal) => Value::RegExp(literal.regex.to_string()),
        _ => return None,
    })
}

/// A node of an expression, as ESTree shapes it: without parentheses, and with the parts of an
/// optional chain as ordinary nodes.
#[derive(Clone, Copy)]
enum Node<'a, 'b> {
    Expression(&'b Expression<'a>),
    Call(&'b CallExpression<'a>),
    Member(&'b MemberExpression<'a>),
    NonNull(&'b TSNonNullExpression<'a>),
}

impl<'a, 'b> Node<'a, 'b> {
    fn of(expression: &'b Expression<'a>) -> Self {
        let expression = expression.without_parentheses();
        if let Some(member) = expression.as_member_expression() {
            return Self::Member(member);
        }
        match expression {
            Expression::CallExpression(call) => Self::Call(call),
            Expression::TSNonNullExpression(wrapper) => Self::NonNull(wrapper),
            expression => Self::Expression(expression),
        }
    }

    /// `node.expression`, for the nodes that have one.
    fn wrapped(self) -> Option<Self> {
        match self {
            Self::NonNull(wrapper) => Some(Self::of(&wrapper.expression)),
            Self::Expression(expression) => match expression {
                Expression::TSAsExpression(wrapper) => Some(Self::of(&wrapper.expression)),
                Expression::TSSatisfiesExpression(wrapper) => Some(Self::of(&wrapper.expression)),
                // A file with JSX cannot hold `<T>x`, so there is no type assertion to unwrap
                Expression::TSInstantiationExpression(wrapper) => {
                    Some(Self::of(&wrapper.expression))
                }
                Expression::ChainExpression(chain) => {
                    let element = &chain.expression;
                    if let Some(member) = element.as_member_expression() {
                        return Some(Self::Member(member));
                    }
                    match element {
                        oxc_ast::ast::ChainElement::CallExpression(call) => Some(Self::Call(call)),
                        oxc_ast::ast::ChainElement::TSNonNullExpression(wrapper) => {
                            Some(Self::NonNull(wrapper))
                        }
                        _ => None,
                    }
                }
                _ => None,
            },
            Self::Call(_) | Self::Member(_) => None,
        }
    }

    fn is_as_expression(self) -> bool {
        matches!(self, Self::Expression(Expression::TSAsExpression(_)))
    }
}

/// `extract` of `values/expressions`, which first takes `node.expression` if the node has one.
fn evaluate(node: Node<'_, '_>) -> Value {
    evaluate_unwrapped(node.wrapped().unwrap_or(node))
}

/// The rest of `extract`, for the expression of a container.
fn evaluate_unwrapped(mut node: Node<'_, '_>) -> Value {
    // `a!.b` is read as a non-null assertion
    if matches!(node, Node::Member(member)
        if matches!(member.object().without_parentheses(), Expression::TSNonNullExpression(_)))
    {
        return non_null(node);
    }
    // The original's loop over `as` takes the type of one node and the value of the next
    let mut typed = node;
    while typed.is_as_expression() {
        typed = node;
        node = node.wrapped().unwrap_or(node);
    }
    match typed {
        Node::NonNull(_) => non_null(node),
        Node::Call(_) => match node {
            Node::Call(call) => Value::String(call_text(call)),
            _ => Value::Null,
        },
        Node::Member(_) => match node {
            Node::Member(member) => Value::String(format!(
                "{}{}{}",
                evaluate(Node::of(member.object())).text(),
                if member.optional() { "?." } else { "." },
                property_value(member).text()
            )),
            _ => Value::Null,
        },
        Node::Expression(Expression::ChainExpression(_)) => {
            evaluate(node.wrapped().unwrap_or(node))
        }
        Node::Expression(expression) => evaluate_expression(expression),
    }
}

fn property_value(member: &MemberExpression<'_>) -> Value {
    match member {
        MemberExpression::StaticMemberExpression(member) => {
            identifier_value(member.property.name.as_str())
        }
        MemberExpression::ComputedMemberExpression(member) => {
            evaluate(Node::of(&member.expression))
        }
        // A private name has no extractor
        MemberExpression::PrivateFieldExpression(_) => Value::Null,
    }
}

fn call_text(call: &CallExpression<'_>) -> String {
    let arguments = call
        .arguments
        .iter()
        .map(|argument| {
            argument.as_expression().map_or(Value::Undefined, |e| evaluate(Node::of(e))).text()
        })
        .collect::<Vec<_>>()
        .join(", ");
    let callee = evaluate(Node::of(&call.callee)).text();
    format!("{callee}{}({arguments})", if call.optional { "?." } else { "" })
}

/// The extractor of `TSNonNullExpression`, which writes the code back as text.
fn non_null(node: Node<'_, '_>) -> Value {
    Value::String(match node {
        Node::NonNull(wrapper) => {
            format!("{}!", non_null(Node::of(&wrapper.expression)).text())
        }
        Node::Call(call) => call_text(call),
        Node::Member(member) => {
            let object = non_null(Node::of(member.object())).text();
            let property = match member {
                MemberExpression::StaticMemberExpression(member) => {
                    member.property.name.to_string()
                }
                MemberExpression::ComputedMemberExpression(member) => {
                    non_null(Node::of(&member.expression)).text()
                }
                MemberExpression::PrivateFieldExpression(_) => String::new(),
            };
            let optional = member.optional();
            if member.is_computed() {
                format!("{object}{}[{property}]", if optional { "?." } else { "" })
            } else {
                format!("{object}{}{property}", if optional { "?." } else { "." })
            }
        }
        Node::Expression(expression) => match expression {
            Expression::Identifier(identifier) => identifier.name.to_string(),
            Expression::ThisExpression(_) => "this".to_string(),
            Expression::TSAsExpression(wrapper) => return non_null(Node::of(&wrapper.expression)),
            expression => {
                if let Some(value) = literal_raw(expression) {
                    return value;
                }
                // The first name found inwards, or nothing
                let mut inner = node.wrapped();
                while let Some(next) = inner {
                    if let Node::Expression(Expression::Identifier(identifier)) = next {
                        return Value::String(identifier.name.to_string());
                    }
                    inner = next.wrapped();
                }
                String::new()
            }
        },
    })
}

/// A literal as it is, without reading `"true"` as a boolean.
fn literal_raw(expression: &Expression<'_>) -> Option<Value> {
    match expression {
        Expression::StringLiteral(text) => Some(Value::String(js_text(text.value).into_owned())),
        expression => literal(expression),
    }
}

fn identifier_value(name: &str) -> Value {
    match name {
        "undefined" => Value::Undefined,
        "Infinity" => Value::Number(f64::INFINITY),
        "Math" => Value::Builtin("Math"),
        "Array" => Value::Builtin("Array"),
        "Date" => Value::Builtin("Date"),
        "Number" => Value::Builtin("Number"),
        "Object" => Value::Builtin("Object"),
        "String" => Value::Builtin("String"),
        name => Value::String(name.to_string()),
    }
}

fn evaluate_expression(expression: &Expression<'_>) -> Value {
    let value_of = |expression| evaluate(Node::of(expression));
    if let Some(value) = literal(expression) {
        return value;
    }
    match expression {
        Expression::Identifier(identifier) => identifier_value(&identifier.name),
        Expression::JSXElement(element) => Value::String(element_text(element)),
        Expression::JSXFragment(fragment) => Value::String(fragment_text(fragment)),
        Expression::TemplateLiteral(template) => Value::String(template_text(template)),
        Expression::TaggedTemplateExpression(tagged) => Value::String(template_text(&tagged.quasi)),
        Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_) => {
            Value::Function
        }
        Expression::LogicalExpression(logical) => {
            let left = value_of(&logical.left);
            let take_left = match logical.operator {
                LogicalOperator::And => !left.is_truthy(),
                LogicalOperator::Or => left.is_truthy(),
                LogicalOperator::Coalesce => !matches!(left, Value::Null | Value::Undefined),
            };
            if take_left { left } else { value_of(&logical.right) }
        }
        Expression::UnaryExpression(unary) => {
            let argument = value_of(&unary.argument);
            match unary.operator {
                UnaryOperator::UnaryNegation => Value::Number(-argument.number()),
                UnaryOperator::UnaryPlus => Value::Number(argument.number()),
                UnaryOperator::LogicalNot => Value::Bool(!argument.is_truthy()),
                UnaryOperator::BitwiseNot => Value::Number(f64::from(!to_int32(argument.number()))),
                UnaryOperator::Delete => Value::Bool(true),
                UnaryOperator::Typeof | UnaryOperator::Void => Value::Undefined,
            }
        }
        // The original adds or takes 1, which changes neither `NaN` nor `Infinity`, the only
        // numbers that an identifier reads as
        Expression::UpdateExpression(update) => Value::Number(
            update
                .argument
                .get_identifier_name()
                .map_or(f64::NAN, |name| identifier_value(name).number()),
        ),
        Expression::ThisExpression(_) => Value::String("this".to_string()),
        Expression::ConditionalExpression(conditional) => {
            if value_of(&conditional.test).is_truthy() {
                value_of(&conditional.consequent)
            } else {
                value_of(&conditional.alternate)
            }
        }
        Expression::BinaryExpression(binary) => {
            binary_value(binary.operator, &value_of(&binary.left), &value_of(&binary.right))
        }
        Expression::ObjectExpression(_) | Expression::NewExpression(_) => Value::Object,
        Expression::ArrayExpression(array) => Value::Array(
            array
                .elements
                .iter()
                .map(|element| element.as_expression().map_or(Value::Undefined, value_of))
                .collect(),
        ),
        Expression::SequenceExpression(sequence) => {
            Value::Array(sequence.expressions.iter().map(value_of).collect())
        }
        Expression::AssignmentExpression(assignment) => Value::String(format!(
            "{} {} {}",
            assignment.left.get_identifier_name().unwrap_or("null"),
            assignment.operator.as_str(),
            value_of(&assignment.right).text()
        )),
        _ => Value::Null,
    }
}

/// The text of a template, with `{name}` for each name and `{Expression}` for other code.
fn template_text(template: &oxc_ast::ast::TemplateLiteral<'_>) -> String {
    let mut parts: Vec<(u32, String)> = template
        .quasis
        .iter()
        .map(|quasi| (quasi.span.start, quasi.value.raw.to_string()))
        .collect();
    parts.extend(template.expressions.iter().map(|expression| {
        let expression = expression.without_parentheses();
        let text = match expression {
            Expression::Identifier(identifier) if identifier.name == "undefined" => {
                "undefined".to_string()
            }
            Expression::Identifier(identifier) => format!("{{{}}}", identifier.name),
            // The type of an ESTree node, if it holds the word `Expression`
            expression => expression_type(expression)
                .map_or_else(String::new, |name| format!("{{{name}Expression}}")),
        };
        (expression.span().start, text)
    }));
    parts.sort_by_key(|(start, _)| *start);
    parts.into_iter().map(|(_, text)| text).collect()
}

/// The ESTree type of an expression without its `Expression`, for the types that have it.
fn expression_type(expression: &Expression<'_>) -> Option<&'static str> {
    Some(match expression {
        Expression::ArrayExpression(_) => "Array",
        Expression::ArrowFunctionExpression(_) => "ArrowFunction",
        Expression::AssignmentExpression(_) => "Assignment",
        Expression::AwaitExpression(_) => "Await",
        Expression::BinaryExpression(_) | Expression::PrivateInExpression(_) => "Binary",
        Expression::CallExpression(_) => "Call",
        Expression::ChainExpression(_) => "Chain",
        Expression::ClassExpression(_) => "Class",
        Expression::ConditionalExpression(_) => "Conditional",
        Expression::FunctionExpression(_) => "Function",
        Expression::ImportExpression(_) => "Import",
        Expression::LogicalExpression(_) => "Logical",
        Expression::NewExpression(_) => "New",
        Expression::ObjectExpression(_) => "Object",
        Expression::SequenceExpression(_) => "Sequence",
        Expression::TaggedTemplateExpression(_) => "TaggedTemplate",
        Expression::ThisExpression(_) => "This",
        Expression::UnaryExpression(_) => "Unary",
        Expression::UpdateExpression(_) => "Update",
        Expression::YieldExpression(_) => "Yield",
        Expression::StaticMemberExpression(_)
        | Expression::ComputedMemberExpression(_)
        | Expression::PrivateFieldExpression(_) => "Member",
        Expression::TSAsExpression(_) => "TSAs",
        Expression::TSSatisfiesExpression(_) => "TSSatisfies",
        Expression::TSNonNullExpression(_) => "TSNonNull",
        Expression::TSInstantiationExpression(_) => "TSInstantiation",
        _ => return None,
    })
}

/// `ToInt32`.
fn to_int32(number: f64) -> i32 {
    if !number.is_finite() {
        return 0;
    }
    #[expect(clippy::cast_possible_truncation, reason = "the remainder fits in 64 bits")]
    let wrapped = (number.trunc() % 4_294_967_296.0) as i64;
    #[expect(clippy::cast_possible_truncation, reason = "`ToInt32` keeps the low 32 bits")]
    let low = wrapped as i32;
    low
}

/// `a == b`.
fn is_loosely_equal(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Null | Value::Undefined, Value::Null | Value::Undefined) => true,
        (Value::Null | Value::Undefined, _) | (_, Value::Null | Value::Undefined) => false,
        (Value::String(a), Value::String(b)) => a == b,
        // Apart from the globals, two objects are never the same one here
        (Value::Builtin(a), Value::Builtin(b)) => a == b,
        (a, b) if a.is_object() && b.is_object() => false,
        (a, b) if a.is_object() || b.is_object() => {
            is_loosely_equal(&a.primitive(), &b.primitive())
        }
        #[expect(clippy::float_cmp, reason = "this is JavaScript `==`")]
        (a, b) => a.number() == b.number(),
    }
}

/// `===`. Only the globals are the same object twice.
fn is_strictly_equal(a: &Value, b: &Value) -> bool {
    (matches!(a, Value::Builtin(_)) || !a.is_object()) && a == b
}

fn binary_value(operator: BinaryOperator, left: &Value, right: &Value) -> Value {
    let numbers = || (left.number(), right.number());
    let integers = || (to_int32(left.number()), to_int32(right.number()));
    // `None` if either side is `NaN`
    let order = || match (left.primitive(), right.primitive()) {
        (Value::String(a), Value::String(b)) => Some(compare_utf16(&a, &b)),
        (a, b) => a.number().partial_cmp(&b.number()),
    };
    let number = Value::Number;
    #[expect(clippy::cast_sign_loss, reason = "`>>>` reads its operands as unsigned")]
    match operator {
        BinaryOperator::Equality => Value::Bool(is_loosely_equal(left, right)),
        BinaryOperator::Inequality => Value::Bool(!is_loosely_equal(left, right)),
        BinaryOperator::StrictEquality => Value::Bool(is_strictly_equal(left, right)),
        BinaryOperator::StrictInequality => Value::Bool(!is_strictly_equal(left, right)),
        BinaryOperator::LessThan => Value::Bool(order().is_some_and(std::cmp::Ordering::is_lt)),
        BinaryOperator::LessEqualThan => {
            Value::Bool(order().is_some_and(std::cmp::Ordering::is_le))
        }
        BinaryOperator::GreaterThan => Value::Bool(order().is_some_and(std::cmp::Ordering::is_gt)),
        BinaryOperator::GreaterEqualThan => {
            Value::Bool(order().is_some_and(std::cmp::Ordering::is_ge))
        }
        BinaryOperator::Addition => match (left.primitive(), right.primitive()) {
            (a @ Value::String(_), b) | (a, b @ Value::String(_)) => {
                Value::String(format!("{}{}", a.text(), b.text()))
            }
            (a, b) => number(a.number() + b.number()),
        },
        BinaryOperator::Subtraction => number(numbers().0 - numbers().1),
        BinaryOperator::Multiplication => number(numbers().0 * numbers().1),
        BinaryOperator::Division => number(numbers().0 / numbers().1),
        BinaryOperator::Remainder => number(numbers().0 % numbers().1),
        BinaryOperator::Exponential => Value::Undefined,
        BinaryOperator::ShiftLeft => {
            number(f64::from(integers().0.wrapping_shl(integers().1 as u32)))
        }
        BinaryOperator::ShiftRight => {
            number(f64::from(integers().0.wrapping_shr(integers().1 as u32)))
        }
        BinaryOperator::ShiftRightZeroFill => {
            number(f64::from((integers().0 as u32).wrapping_shr(integers().1 as u32)))
        }
        BinaryOperator::BitwiseOR => number(f64::from(integers().0 | integers().1)),
        BinaryOperator::BitwiseXOR => number(f64::from(integers().0 ^ integers().1)),
        BinaryOperator::BitwiseAnd => number(f64::from(integers().0 & integers().1)),
        BinaryOperator::In => Value::Bool(match right {
            Value::Array(values) => {
                let key = left.text();
                key == "length" || key.parse::<usize>().is_ok_and(|index| index < values.len())
            }
            _ => false,
        }),
        BinaryOperator::Instanceof => Value::Bool(match right {
            Value::Builtin("Array") => matches!(left, Value::Array(_)),
            Value::Builtin("Object") => left.is_object(),
            _ => false,
        }),
    }
}

/// Whether an element is hidden from a screen reader. `isHiddenFromScreenReader`.
/// `accessible-emoji` and `label-has-for` skip hidden elements with it.
pub fn is_hidden_from_screen_reader<'a>(
    element_type: &str,
    attributes: &[JSXAttributeItem<'a>],
    semantic: &Semantic<'a>,
) -> bool {
    is_hidden_from_screen_reader_in(element_type, Attributes::new(attributes, semantic))
}

pub fn is_hidden_from_screen_reader_in(element_type: &str, attributes: Attributes<'_, '_>) -> bool {
    if element_type.cow_to_uppercase() == "INPUT"
        && let Value::String(input_type) = attributes.literal("type")
        && input_type.cow_to_uppercase() == "HIDDEN"
    {
        return true;
    }
    attributes.value("aria-hidden") == Value::Bool(true)
}

/// The attributes of an element as a rule passes them on: all of them, or without the spreads and
/// without some names, as `no-noninteractive-element-interactions` filters them.
#[derive(Clone, Copy)]
pub struct Attributes<'a, 'b> {
    items: &'b [JSXAttributeItem<'a>],
    without: Option<&'b [&'b str]>,
    /// Says which parser of the original reads the file, for entities in strings.
    semantic: &'b Semantic<'a>,
}

impl<'a, 'b> Attributes<'a, 'b> {
    pub fn new(items: &'b [JSXAttributeItem<'a>], semantic: &'b Semantic<'a>) -> Self {
        Self { items, without: None, semantic }
    }

    /// Without spreads and without the attributes of these names.
    pub fn without(
        items: &'b [JSXAttributeItem<'a>],
        names: &'b [&'b str],
        semantic: &'b Semantic<'a>,
    ) -> Self {
        Self { items, without: Some(names), semantic }
    }

    pub fn iter(self) -> impl Iterator<Item = &'b JSXAttributeItem<'a>> {
        self.items.iter().filter(move |item| {
            self.without.is_none_or(|names| match item {
                JSXAttributeItem::Attribute(attribute) => {
                    !names.contains(&attribute_name(&attribute.name).as_ref())
                }
                JSXAttributeItem::SpreadAttribute(_) => false,
            })
        })
    }

    /// The attributes that are not spreads.
    pub fn written(self) -> impl Iterator<Item = &'b JSXAttribute<'a>> {
        self.iter().filter_map(|item| match item {
            JSXAttributeItem::Attribute(attribute) => Some(&**attribute),
            JSXAttributeItem::SpreadAttribute(_) => None,
        })
    }

    pub fn get(self, name: &str) -> Option<Prop<'a, 'b>> {
        find_prop(self.iter(), name)
    }

    pub fn has(self, name: &str) -> bool {
        self.written()
            .any(|attribute| is_same_in_upper_case(&attribute_name(&attribute.name), name))
    }

    /// `hasAnyProp`.
    pub fn has_any<S: AsRef<str>>(self, names: &[S]) -> bool {
        names.iter().any(|name| self.has(name.as_ref()))
    }

    /// `getPropValue(getProp(attributes, name))`.
    pub fn value(self, name: &str) -> Value {
        self.get(name).map_or(Value::Undefined, |prop| prop_value(&prop, self.semantic))
    }

    /// `getLiteralPropValue(getProp(attributes, name))`.
    pub fn literal(self, name: &str) -> Value {
        self.get(name).map_or(Value::Undefined, |prop| literal_prop_value(&prop, self.semantic))
    }

    /// `getTabIndex(getProp(attributes, 'tabIndex'))`: a whole number, `undefined`, or any value of
    /// an expression.
    pub fn tab_index(self) -> Value {
        let Some(prop) = self.get("tabIndex") else { return Value::Undefined };
        tab_index_of(&prop, self.semantic)
    }
}

/// `getTabIndex`. `no-noninteractive-tabindex` also reports the attribute it read.
pub fn tab_index_of(prop: &Prop<'_, '_>, semantic: &Semantic<'_>) -> Value {
    let literal = literal_prop_value(prop, semantic);
    match &literal {
        Value::String(text) if text.is_empty() => Value::Undefined,
        Value::String(_) | Value::Number(_) => {
            let number = literal.number();
            if number.is_finite() && number.fract() == 0.0 {
                Value::Number(number)
            } else {
                Value::Undefined
            }
        }
        Value::Bool(_) => Value::Undefined,
        _ => prop_value(prop, semantic),
    }
}

/// `aria-query`'s `dom.has(type)`. The plugin does not check elements that are not in HTML.
pub fn is_dom_element(element_type: &str) -> bool {
    data::DOM_ELEMENTS.binary_search_by_key(&element_type, |&(name, _)| name).is_ok()
}

/// Whether the element takes no ARIA roles, states or properties.
pub fn is_reserved_element(element_type: &str) -> bool {
    data::DOM_ELEMENTS
        .binary_search_by_key(&element_type, |&(name, _)| name)
        .is_ok_and(|at| data::DOM_ELEMENTS[at].1)
}

/// `roles.get(name)` of `aria-query`.
pub fn role(name: &str) -> Option<&'static data::Role> {
    data::ROLES.binary_search_by_key(&name, |role| role.name).ok().map(|at| &data::ROLES[at])
}

/// Whether the role is in the list of `isInteractiveRole`.
pub fn is_widget_role(role: &data::Role) -> bool {
    !role.is_abstract && (role.is_widget || role.name == "toolbar")
}

/// The first word of `String(value).toLowerCase()` that is a role.
fn first_role(value: &Value) -> Option<&'static data::Role> {
    value.text().cow_to_lowercase().split(' ').find_map(role)
}

/// `getExplicitRole`: the `role` attribute, if it is one role.
pub fn explicit_role(attributes: Attributes<'_, '_>) -> Option<&'static data::Role> {
    match attributes.literal("role") {
        Value::String(name) => role(&name.cow_to_lowercase()),
        _ => None,
    }
}

/// `getImplicitRole`: the role that the element has without a `role` attribute.
pub fn implicit_role(element_type: &str, attributes: Attributes<'_, '_>) -> Option<&'static str> {
    let has_href = || attributes.get("href").is_some().then_some("link");
    // The original reads `type` with `getLiteralPropValue(type) || ''`
    let type_value = || match attributes.literal("type") {
        Value::String(text) => text.cow_to_uppercase().into_owned(),
        _ => String::new(),
    };
    let found = match element_type {
        "a" | "area" | "link" => has_href()?,
        "article" => "article",
        "aside" => "complementary",
        "body" => "document",
        "button" => "button",
        "datalist" | "select" => "listbox",
        "details" => "group",
        "dialog" => "dialog",
        "form" => "form",
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => "heading",
        "hr" => "separator",
        "img" => {
            if attributes.get("alt").is_some() && attributes.literal("alt") == string("") {
                return None;
            }
            // The original calls `includes` on whatever the value is, and throws on a number
            let is_svg = attributes.get("src").is_some()
                && match attributes.literal("src") {
                    Value::String(source) => source.contains(".svg"),
                    Value::Array(items) => items.contains(&string(".svg")),
                    _ => false,
                };
            if is_svg {
                return None;
            }
            "img"
        }
        "input" => match type_value().as_str() {
            "BUTTON" | "IMAGE" | "RESET" | "SUBMIT" => "button",
            "CHECKBOX" => "checkbox",
            "RADIO" => "radio",
            "RANGE" => "slider",
            _ => "textbox",
        },
        "li" => "listitem",
        "menu" if type_value() == "TOOLBAR" => "toolbar",
        "menuitem" => match type_value().as_str() {
            "COMMAND" => "menuitem",
            "CHECKBOX" => "menuitemcheckbox",
            "RADIO" => "menuitemradio",
            _ => return None,
        },
        "meter" | "progress" => "progressbar",
        "nav" => "navigation",
        "ol" | "ul" => "list",
        "option" => "option",
        "output" => "status",
        "section" => "region",
        "tbody" | "tfoot" | "thead" => "rowgroup",
        "textarea" => "textbox",
        _ => return None,
    };
    role(found).map(|role| role.name)
}

fn string(text: &str) -> Value {
    Value::String(text.to_string())
}

/// `attributesComparator`: whether the element has every attribute of the schema.
///
/// The original also compares values. That changes no answer of the lists below: what a schema with
/// a value matches, they decide the same way without the value.
fn matches_schema(
    schema: &data::Schema,
    element_type: &str,
    attributes: Attributes<'_, '_>,
) -> bool {
    schema.name == element_type
        && schema.attributes.iter().all(|&(name, _)| {
            attributes.written().any(|attribute| attribute_name(&attribute.name) == name)
        })
}

fn matches_any(
    schemas: &[data::Schema],
    element_type: &str,
    attributes: Attributes<'_, '_>,
) -> bool {
    schemas.iter().any(|schema| matches_schema(schema, element_type, attributes))
}

/// `isInteractiveElement`.
pub fn is_interactive_element(element_type: &str, attributes: Attributes<'_, '_>) -> bool {
    is_dom_element(element_type)
        && (matches_any(data::INTERACTIVE_ROLE_SCHEMAS, element_type, attributes)
            || (!matches_any(data::NON_INTERACTIVE_ROLE_SCHEMAS, element_type, attributes)
                && matches_any(data::INTERACTIVE_AX_SCHEMAS, element_type, attributes)))
}

/// `isNonInteractiveElement`.
pub fn is_non_interactive_element(element_type: &str, attributes: Attributes<'_, '_>) -> bool {
    // A `header` only is a banner as a child of `body`, which the plugin cannot see
    if !is_dom_element(element_type) || element_type == "header" {
        return false;
    }
    // TODO of the original: `td` never matches
    let matches = |schemas| element_type != "td" && matches_any(schemas, element_type, attributes);
    matches(data::STRICT_NON_INTERACTIVE_ROLE_SCHEMAS)
        || (!matches(data::STRICT_INTERACTIVE_ROLE_SCHEMAS)
            && matches(data::NON_INTERACTIVE_AX_SCHEMAS))
}

/// `isInteractiveRole`.
pub fn is_interactive_role(attributes: Attributes<'_, '_>) -> bool {
    let value = attributes.literal("role");
    !matches!(value, Value::Undefined | Value::Null)
        && first_role(&value).is_some_and(is_widget_role)
}

/// `isNonInteractiveRole`.
pub fn is_non_interactive_role(element_type: &str, attributes: Attributes<'_, '_>) -> bool {
    // Without a `role` this looks for the role `undefined`, which is none
    is_dom_element(element_type)
        && first_role(&attributes.literal("role"))
            .is_some_and(|role| !role.is_abstract && !role.is_widget)
}

/// `isPresentationRole`.
pub fn is_presentation_role(attributes: Attributes<'_, '_>) -> bool {
    matches!(attributes.literal("role"), Value::String(name)
        if name == "presentation" || name == "none")
}

/// `isAbstractRole`.
pub fn is_abstract_role(element_type: &str, attributes: Attributes<'_, '_>) -> bool {
    is_dom_element(element_type)
        && matches!(attributes.literal("role"), Value::String(name)
            if role(&name).is_some_and(|role| role.is_abstract))
}

/// `isDisabledElement`.
pub fn is_disabled_element(attributes: Attributes<'_, '_>) -> bool {
    (attributes.get("disabled").is_some() && attributes.value("disabled") != Value::Undefined)
        || attributes.literal("aria-disabled") == Value::Bool(true)
}

/// `isFocusable`.
pub fn is_focusable(element_type: &str, attributes: Attributes<'_, '_>) -> bool {
    let tab_index = attributes.tab_index();
    if is_interactive_element(element_type, attributes) {
        tab_index == Value::Undefined || tab_index.number() >= 0.0
    } else {
        tab_index.number() >= 0.0
    }
}

/// `isContentEditable`: `contentEditable="true"`, with double quotes.
pub fn is_content_editable(attributes: Attributes<'_, '_>, source: &str) -> bool {
    let literal = match attributes.get("contentEditable") {
        Some(Prop::Attribute(attribute)) => match &attribute.value {
            Some(JSXAttributeValue::StringLiteral(literal)) => Some(literal.span),
            _ => None,
        },
        Some(Prop::Spread { value: Some(value), .. }) => match value.without_parentheses() {
            Expression::StringLiteral(literal) => Some(literal.span),
            _ => None,
        },
        _ => None,
    };
    literal.is_some_and(|span| span.source_text(source) == "\"true\"")
}

/// `isNonLiteralProperty`: whether the attribute is there and holds more than a literal.
pub fn is_non_literal_property(attributes: Attributes<'_, '_>, name: &str) -> bool {
    let is_undefined = |expression: &Expression<'_>| {
        matches!(expression.without_parentheses(),
        Expression::Identifier(identifier) if identifier.name == "undefined")
    };
    match attributes.get(name) {
        None => false,
        Some(Prop::Attribute(attribute)) => match &attribute.value {
            None | Some(JSXAttributeValue::StringLiteral(_)) => false,
            Some(JSXAttributeValue::ExpressionContainer(container)) => {
                !container.expression.as_expression().is_some_and(is_undefined)
            }
            Some(JSXAttributeValue::Element(_) | JSXAttributeValue::Fragment(_)) => true,
        },
        Some(Prop::Spread { value, .. }) => value.is_none_or(|value| {
            let value = value.without_parentheses();
            literal(value).is_none() && !is_undefined(value)
        }),
    }
}

/// `isSemanticRoleElement`: whether the element already has the role, such as
/// `<input type="checkbox" role="switch" />`.
pub fn is_semantic_role_element(element_type: &str, attributes: Attributes<'_, '_>) -> bool {
    let Value::String(role) = attributes.literal("role") else { return false };
    data::AX_ELEMENT_ROLES.iter().any(|(schema, roles)| {
        schema.name == element_type
            && schema.attributes.iter().all(|&(name, value)| {
                attributes.written().any(|attribute| {
                    attribute_name(&attribute.name) == name
                        && value.is_none_or(|value| {
                            literal_prop_value(&Prop::Attribute(attribute), attributes.semantic)
                                == string(value)
                        })
                })
            })
            && roles.contains(&role.as_str())
    })
}

/// `validateID`: the first attribute for `htmlFor` that is there has a truthy value.
/// `label-has-for` and `label-has-associated-control` call it.
pub fn has_label_id<'a>(element: &JSXOpeningElement<'a>, ctx: &LintContext<'a>) -> bool {
    let names = ctx
        .settings()
        .json
        .as_ref()
        .and_then(|json| json.get("jsx-a11y")?.get("attributes")?.get("for")?.as_array());
    let names: Vec<&str> = match names {
        Some(names) => names.iter().filter_map(serde_json::Value::as_str).collect(),
        None => vec!["htmlFor"],
    };
    let attributes = Attributes::new(&element.attributes, ctx);
    names
        .iter()
        .find(|name| attributes.has(name))
        .is_some_and(|name| attributes.value(name).is_truthy())
}

/// `hasAccessibleChild`: whether something in the element can be read out.
pub fn has_accessible_child<'a>(element: &JSXElement<'a>, ctx: &LintContext<'a>) -> bool {
    let attributes = Attributes::new(&element.opening_element.attributes, ctx);
    element.children.iter().any(|child| match child {
        JSXChild::Text(text) => !text.value.is_empty(),
        JSXChild::Element(child) => {
            let child = &child.opening_element;
            let element_type = element_type(child, ctx).unwrap_or_default();
            !is_hidden_from_screen_reader(&element_type, &child.attributes, ctx)
        }
        // `{}` counts, `{undefined}` does not
        JSXChild::ExpressionContainer(container) => !matches!(
            container.expression.as_expression().map(Expression::without_parentheses),
            Some(Expression::Identifier(identifier)) if identifier.name == "undefined"
        ),
        _ => false,
    }) || attributes.has_any(&["dangerouslySetInnerHTML", "children"])
}

/// `mayContainChildComponent`: whether a child up to `max_depth` levels down has a name that the
/// glob matches. An expression counts, since it can render one.
pub fn may_contain_child_component<'a>(
    element: &JSXElement<'a>,
    pattern: &str,
    max_depth: u64,
    ctx: &LintContext<'a>,
) -> bool {
    fn search<'a>(
        children: &[JSXChild<'a>],
        depth: u64,
        max_depth: u64,
        pattern: &str,
        ctx: &LintContext<'a>,
    ) -> bool {
        if depth > max_depth {
            return false;
        }
        children.iter().any(|child| match child {
            JSXChild::ExpressionContainer(_) => true,
            JSXChild::Element(child) => {
                element_type(&child.opening_element, ctx).is_some_and(|name| {
                    Minimatch::version_3(pattern, GlobOptions::default()).matches(&name)
                }) || search(&child.children, depth + 1, max_depth, pattern, ctx)
            }
            JSXChild::Fragment(fragment) => {
                search(&fragment.children, depth + 1, max_depth, pattern, ctx)
            }
            JSXChild::Text(_) | JSXChild::Spread(_) => false,
        })
    }
    search(&element.children, 1, max_depth, pattern, ctx)
}

/// What `mayHaveAccessibleLabel` needs to know besides the element.
struct LabelSearch<'s> {
    max_depth: u64,
    label_attributes: &'s [String],
    control_components: &'s [String],
}

/// `mayHaveAccessibleLabel`: whether the element or something in it can give it a name.
pub fn may_have_accessible_label<'a>(
    element: &JSXElement<'a>,
    max_depth: u64,
    label_attributes: &[String],
    control_components: &[String],
    ctx: &LintContext<'a>,
) -> bool {
    LabelSearch { max_depth, label_attributes, control_components }.element(element, 0, ctx)
}

impl LabelSearch<'_> {
    /// `depth` is never past the limit, since `child` checks it.
    fn element<'a>(&self, element: &JSXElement<'a>, depth: u64, ctx: &LintContext<'a>) -> bool {
        let opening = &element.opening_element;
        if self.has_labelling_attribute(opening, ctx) {
            return true;
        }
        // A component without children can render its own label
        if element.children.is_empty()
            && let Some(name) = element_type(opening, ctx)
            && is_component_name(&name)
            && !self
                .control_components
                .iter()
                .any(|control| Minimatch::version_3(control, GlobOptions::default()).matches(&name))
        {
            return true;
        }
        element.children.iter().any(|child| self.child(child, depth + 1, ctx))
    }

    fn child<'a>(&self, child: &JSXChild<'a>, depth: u64, ctx: &LintContext<'a>) -> bool {
        if depth > self.max_depth {
            return false;
        }
        match child {
            JSXChild::ExpressionContainer(_) => true,
            JSXChild::Text(text) => {
                !js_text::js_trim(&js_text::jsx_child_text(text, ctx)).is_empty()
            }
            JSXChild::Element(element) => self.element(element, depth, ctx),
            JSXChild::Fragment(fragment) => {
                fragment.children.iter().any(|child| self.child(child, depth + 1, ctx))
            }
            JSXChild::Spread(_) => false,
        }
    }

    /// `hasLabellingProp`, where a spread counts, since it can hold one.
    fn has_labelling_attribute(
        &self,
        element: &JSXOpeningElement<'_>,
        semantic: &Semantic<'_>,
    ) -> bool {
        element.attributes.iter().any(|item| {
            let JSXAttributeItem::Attribute(attribute) = item else { return true };
            let name = attribute_name(&attribute.name);
            let is_labelling = matches!(name.as_ref(), "alt" | "aria-label" | "aria-labelledby")
                || self.label_attributes.iter().any(|one| *one == name);
            is_labelling
                && match prop_value(&Prop::Attribute(attribute), semantic) {
                    Value::String(text) => !js_text::js_trim(&text).is_empty(),
                    value => value.is_truthy(),
                }
        })
    }
}

/// `name[0] === name[0].toUpperCase()`, which `$a` and `_a` pass too.
fn is_component_name(name: &str) -> bool {
    name.chars().next().is_some_and(|first| first.to_uppercase().eq([first]))
}

/// `aria.get(name)` of `aria-query`.
pub fn aria_property(name: &str) -> Option<&'static data::AriaProperty> {
    data::ARIA_PROPERTIES.iter().find(|property| property.name == name)
}

/// `getSuggestion`: up to two states or properties within two edits of the name, nearest first.
pub fn suggest_aria_properties(name: &str) -> Vec<&'static str> {
    let upper = |text: &str| text.cow_to_uppercase().encode_utf16().collect::<Vec<u16>>();
    let name = upper(name);
    let mut found: Vec<(usize, &str)> = data::ARIA_PROPERTIES
        .iter()
        .map(|property| (edit_distance(&name, &upper(property.name)), property.name))
        .filter(|(distance, _)| *distance <= 2)
        .collect();
    found.sort_by_key(|(distance, _)| *distance);
    found.into_iter().take(2).map(|(_, property)| property).collect()
}

/// `damerau-levenshtein`: edits where swapping two neighbours counts as one.
fn edit_distance(a: &[u16], b: &[u16]) -> usize {
    let mut rows = vec![vec![0; b.len() + 1]; a.len() + 1];
    for (i, row) in rows.iter_mut().enumerate() {
        row[0] = i;
    }
    for (j, cell) in rows[0].iter_mut().enumerate() {
        *cell = j;
    }
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            let mut least =
                (rows[i - 1][j] + 1).min(rows[i][j - 1] + 1).min(rows[i - 1][j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                least = least.min(rows[i - 2][j - 2] + cost);
            }
            rows[i][j] = least;
        }
    }
    rows[a.len()][b.len()]
}
