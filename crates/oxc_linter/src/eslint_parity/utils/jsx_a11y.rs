//! What the `jsx_a11y` rules share: `getElementType` and `isHiddenFromScreenReader` of the
//! plugin, and the prop readers of `jsx-ast-utils`, which evaluate an expression in their own way.

use cow_utils::CowUtils;

use oxc_allocator::Allocator;
use oxc_ast::ast::{
    CallExpression, Expression, JSXAttribute, JSXAttributeItem, JSXAttributeName,
    JSXAttributeValue, JSXElementName, JSXMemberExpression, JSXMemberExpressionObject,
    JSXOpeningElement, MemberExpression, ObjectPropertyKind, PropertyKey, TSNonNullExpression,
};
use oxc_ecmascript::StringToNumber;
use oxc_span::GetSpan;
use oxc_syntax::{
    number::ToJsString,
    operator::{BinaryOperator, LogicalOperator, UnaryOperator, UpdateOperator},
    xml_entities::decode_entities,
};

use crate::context::LintContext;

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
    /// A global that the library knows by name, such as `Array`.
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
        matches!(self, Self::Array(_) | Self::Object | Self::Function | Self::Builtin(_))
    }

    /// The primitive that `+` and `==` turn an object into.
    fn primitive(&self) -> Value {
        match self {
            value if value.is_object() => Self::String(value.text()),
            value => value.clone(),
        }
    }

    /// `String(value)`.
    fn text(&self) -> String {
        match self {
            Self::Undefined => "undefined".to_string(),
            Self::Null => "null".to_string(),
            Self::Bool(value) => value.to_string(),
            Self::Number(value) => value.to_js_string(),
            Self::String(value) => value.clone(),
            Self::Array(values) => values
                .iter()
                .map(|value| match value {
                    Self::Undefined | Self::Null => String::new(),
                    value => value.text(),
                })
                .collect::<Vec<_>>()
                .join(","),
            Self::Object => "[object Object]".to_string(),
            Self::Function => "function () {}".to_string(),
            Self::Builtin(name) => format!("function {name}() {{ [native code] }}"),
        }
    }

    /// `Number(value)`.
    fn number(&self) -> f64 {
        match self.primitive() {
            Self::Null => 0.0,
            Self::Bool(value) => f64::from(u8::from(value)),
            Self::Number(value) => value,
            Self::String(value) => value.as_str().string_to_number(),
            _ => f64::NAN,
        }
    }
}

/// The text of JSX, or of a JSX attribute, with its entities replaced, since Oxc keeps both as
/// written. The prop readers and `accessible-emoji` call it.
pub fn decode_jsx(raw: &str) -> String {
    let allocator = Allocator::default();
    let mut decoded = None;
    decode_entities(raw, &mut decoded, raw.len(), &allocator);
    decoded.map_or_else(|| raw.to_string(), |text| text.into_js_str().display().to_string())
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
            .map_or(Value::Undefined, |prop| literal_prop_value(&prop));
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

/// An attribute, or the property of a spread object that stands for one.
pub enum Prop<'a, 'b> {
    Attribute(&'b JSXAttribute<'a>),
    /// `None` for a method.
    Spread(Option<&'b Expression<'a>>),
}

fn attribute_name(name: &JSXAttributeName<'_>) -> String {
    match name {
        JSXAttributeName::Identifier(identifier) => identifier.name.to_string(),
        JSXAttributeName::NamespacedName(name) => {
            format!("{}:{}", name.namespace.name, name.name.name)
        }
    }
}

/// `getProp`, which ignores case and looks into `{...{ name: value }}`. The rules call it to
/// find an attribute.
pub fn get_prop<'a, 'b>(
    attributes: &'b [JSXAttributeItem<'a>],
    name: &str,
) -> Option<Prop<'a, 'b>> {
    let wanted = name.cow_to_uppercase();
    attributes.iter().find_map(|attribute| match attribute {
        JSXAttributeItem::Attribute(attribute) => {
            (attribute_name(&attribute.name).cow_to_uppercase() == wanted)
                .then_some(Prop::Attribute(attribute))
        }
        JSXAttributeItem::SpreadAttribute(spread) => {
            let Expression::ObjectExpression(object) = spread.argument.without_parentheses() else {
                return None;
            };
            if wanted == "KEY" {
                return None;
            }
            object.properties.iter().find_map(|property| {
                let (key, value) = match property {
                    ObjectPropertyKind::ObjectProperty(property) => {
                        (&property.key, Some(&property.value))
                    }
                    ObjectPropertyKind::MethodProperty(method) => (&method.key, None),
                    ObjectPropertyKind::SpreadProperty(_) => return None,
                };
                let key = match key {
                    PropertyKey::StaticIdentifier(identifier) => identifier.name,
                    _ => match key.as_expression().map(Expression::without_parentheses) {
                        Some(Expression::Identifier(identifier)) => identifier.name,
                        _ => return None,
                    },
                };
                (key.cow_to_uppercase() == wanted).then_some(Prop::Spread(value))
            })
        }
    })
}

/// `hasProp`, which ignores case and does not look into spreads. `label-has-for` calls it.
pub fn has_prop(attributes: &[JSXAttributeItem<'_>], name: &str) -> bool {
    let wanted = name.cow_to_uppercase();
    attributes.iter().any(|attribute| {
        matches!(attribute, JSXAttributeItem::Attribute(attribute)
            if attribute_name(&attribute.name).cow_to_uppercase() == wanted)
    })
}

/// `getPropValue`. Called for `htmlFor` and `aria-hidden`, where any expression counts.
pub fn prop_value(prop: &Prop<'_, '_>) -> Value {
    match prop {
        Prop::Attribute(attribute) => match &attribute.value {
            // `<div aria-hidden />`
            None => Value::Bool(true),
            Some(JSXAttributeValue::StringLiteral(literal)) => {
                string_value(decode_jsx(literal.value.display().to_string().as_str()))
            }
            Some(JSXAttributeValue::ExpressionContainer(container)) => container
                .expression
                .as_expression()
                // The container is the one wrapper that comes off here
                .map_or(Value::Null, |expression| evaluate_unwrapped(Node::of(expression))),
            Some(JSXAttributeValue::Element(_)) => Value::String("<element />".to_string()),
            Some(JSXAttributeValue::Fragment(_)) => Value::String("<></>".to_string()),
        },
        Prop::Spread(value) => match value.map(Expression::without_parentheses) {
            None => Value::Function,
            Some(value) => literal(value).unwrap_or_else(|| evaluate_unwrapped(Node::of(value))),
        },
    }
}

/// `getLiteralPropValue`, which gives up on anything that is not written out. Called for `role`,
/// `type` and the polymorphic prop.
pub fn literal_prop_value(prop: &Prop<'_, '_>) -> Value {
    let expression = match prop {
        Prop::Attribute(attribute) => match &attribute.value {
            Some(JSXAttributeValue::ExpressionContainer(container)) => {
                container.expression.as_expression()
            }
            Some(JSXAttributeValue::Element(_)) => return Value::Null,
            _ => return prop_value(prop),
        },
        Prop::Spread(value) => {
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
        Expression::StringLiteral(literal) => string_value(literal.value.display().to_string()),
        Expression::NumericLiteral(literal) => Value::Number(literal.value),
        Expression::BooleanLiteral(literal) => Value::Bool(literal.value),
        Expression::NullLiteral(_) => Value::Null,
        Expression::BigIntLiteral(literal) => {
            Value::Number(literal.value.parse().unwrap_or(f64::NAN))
        }
        Expression::RegExpLiteral(_) => Value::Object,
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
                Expression::TSTypeAssertion(wrapper) => Some(Self::of(&wrapper.expression)),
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
        Expression::StringLiteral(text) => Some(Value::String(text.value.display().to_string())),
        expression => literal(expression),
    }
}

fn identifier_value(name: &str) -> Value {
    match name {
        "undefined" => Value::Undefined,
        "Infinity" => Value::Number(f64::INFINITY),
        "Math" => Value::Object,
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
        Expression::JSXElement(_) => Value::String("<element />".to_string()),
        Expression::JSXFragment(_) => Value::String("<></>".to_string()),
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
        Expression::UpdateExpression(update) => {
            let value = update
                .argument
                .get_identifier_name()
                .map_or(f64::NAN, |name| identifier_value(name).number());
            let step = match update.operator {
                UpdateOperator::Increment => 1.0,
                UpdateOperator::Decrement => -1.0,
            };
            Value::Number(if update.prefix { value + step } else { value })
        }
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
            Expression::TemplateLiteral(_)
            | Expression::ImportMeta(_)
            | Expression::NewTarget(_)
            | Expression::Super(_)
            | Expression::JSXElement(_)
            | Expression::JSXFragment(_) => String::new(),
            expression if literal(expression).is_some() => String::new(),
            _ => "{Expression}".to_string(),
        };
        (expression.span().start, text)
    }));
    parts.sort_by_key(|(start, _)| *start);
    parts.into_iter().map(|(_, text)| text).collect()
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
        // Two objects are never the same one here
        (a, b) if a.is_object() && b.is_object() => false,
        (a, b) if a.is_object() || b.is_object() => {
            is_loosely_equal(&a.primitive(), &b.primitive())
        }
        #[expect(clippy::float_cmp, reason = "this is JavaScript `==`")]
        (a, b) => a.number() == b.number(),
    }
}

fn is_strictly_equal(a: &Value, b: &Value) -> bool {
    !a.is_object() && a == b
}

fn binary_value(operator: BinaryOperator, left: &Value, right: &Value) -> Value {
    let numbers = || (left.number(), right.number());
    let integers = || (to_int32(left.number()), to_int32(right.number()));
    // `None` if either side is `NaN`
    let order = || match (left.primitive(), right.primitive()) {
        (Value::String(a), Value::String(b)) => Some(a.encode_utf16().cmp(b.encode_utf16())),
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
pub fn is_hidden_from_screen_reader(
    element_type: &str,
    attributes: &[JSXAttributeItem<'_>],
) -> bool {
    if element_type.cow_to_uppercase() == "INPUT"
        && let Some(Value::String(input_type)) =
            get_prop(attributes, "type").map(|prop| literal_prop_value(&prop))
        && input_type.cow_to_uppercase() == "HIDDEN"
    {
        return true;
    }
    get_prop(attributes, "aria-hidden").is_some_and(|prop| prop_value(&prop) == Value::Bool(true))
}
