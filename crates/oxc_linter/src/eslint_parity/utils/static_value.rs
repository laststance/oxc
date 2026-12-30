//! A port of `getStaticValue` from `@eslint-community/eslint-utils`, which reads the value of an
//! expression through constants, operators and built-in calls, without running the code.
//!
//! `node tasks/eslint_parity/static-value.mjs` compares it with the original on generated
//! expressions. What it does not know has no value here:
//! - `normalize` of text that is not certain to be in that form already
//! - functions that the original does not call itself, as a callback or as `toString`
//! - the digits of a number from 2 ** 53 on in another radix than 10
//!
//! The local time counts as UTC.

use std::{borrow::Cow, cell::Cell, cmp::Ordering, fmt::Write as _, sync::LazyLock};

use num_bigint::BigInt;
use rustc_hash::FxHashMap;
use smallvec::SmallVec;

use oxc_ast::{
    AstKind,
    ast::{
        Argument, ArrayExpressionElement, BinaryOperator, BindingPattern, CallExpression,
        ChainElement, Expression, LogicalOperator, ObjectPropertyKind, PropertyKey, UnaryOperator,
        VariableDeclarationKind,
    },
};
use oxc_ecmascript::{StringToBigInt, StringToNumber, ToInt32};
use oxc_semantic::NodeId;
use oxc_str::JSStr;
use oxc_syntax::number::ToJsString;

use super::{
    ecma_regex::EcmaRegex,
    scope_manager::{DefinitionKind, VariableIndex},
};
use crate::{context::LintContext, eslint_parity::source_code::is_whitespace};

/// A JavaScript value that is known without running the code.
#[derive(Debug, Clone)]
pub enum Value {
    Undefined,
    Null,
    Boolean(bool),
    Number(f64),
    /// Digits in base 10, after a `-` for a negative number.
    BigInt(String),
    /// Half an emoji, which UTF-8 cannot hold, is a character from [`HALVES`] on.
    String(String),
    Symbol(Symbol),
    /// `None` is a hole.
    Array(Vec<Option<Value>>),
    Object(Vec<(Key, Value)>),
    RegExp(String, String),
    Map(Vec<(Value, Value)>),
    Set(Vec<Value>),
    /// Milliseconds since 1970, or `NaN`.
    Date(f64),
    /// An object around another value, such as `new String("a")`.
    Boxed(Box<Value>),
    /// The name of its class, such as `MapIterator`, and what it yields.
    Iterator(&'static str, Vec<Value>),
    /// A built-in object or function, named by its path, like `String.prototype.trim`.
    Builtin(&'static str),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Symbol {
    description: String,
    /// `Symbol.for` made it.
    is_registered: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Key {
    String(String),
    Symbol(Symbol),
    /// Holds the prototype that `{ __proto__: value }` sets. It is not a property.
    Prototype,
}

/// Why an expression has no static value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stop {
    /// The original has none for this node.
    Unknown,
    /// JavaScript throws, which ends the whole evaluation.
    Throws,
}
use Stop::{Throws, Unknown};

type Evaluation<T = Value> = Result<T, Stop>;

impl Value {
    /// `Boolean(value)`. The operators and the listener options call it.
    pub fn is_truthy(&self) -> bool {
        match self {
            Self::Undefined | Self::Null => false,
            Self::Boolean(value) => *value,
            Self::Number(value) => *value != 0.0 && !value.is_nan(),
            Self::BigInt(digits) => digits != "0",
            Self::String(string) => !string.is_empty(),
            _ => true,
        }
    }

    /// `===`. Two objects are never equal, since each evaluation makes a new one.
    pub fn is_strictly_equal(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Undefined, Self::Undefined) | (Self::Null, Self::Null) => true,
            (Self::Boolean(a), Self::Boolean(b)) => a == b,
            #[expect(clippy::float_cmp, reason = "this is JavaScript `===`")]
            (Self::Number(a), Self::Number(b)) => a == b,
            (Self::BigInt(a), Self::BigInt(b)) | (Self::String(a), Self::String(b)) => a == b,
            (Self::Symbol(a), Self::Symbol(b)) => a == b,
            (Self::Builtin(a), Self::Builtin(b)) => a == b,
            _ => false,
        }
    }

    /// How `Map`, `Set` and `includes` compare: like `===`, but `NaN` equals itself.
    fn is_same(&self, other: &Self) -> bool {
        self.is_strictly_equal(other)
            || matches!((self, other), (Self::Number(a), Self::Number(b)) if a.is_nan() && b.is_nan())
    }

    /// `value == null`, which stops an optional chain and drives `??`.
    fn is_nullish(&self) -> bool {
        matches!(self, Self::Undefined | Self::Null)
    }

    /// Whether it is no primitive value.
    fn is_object(&self) -> bool {
        matches!(self.type_of(), "object" | "function") && !matches!(self, Self::Null)
    }

    fn type_of(&self) -> &'static str {
        match self {
            Self::Undefined => "undefined",
            Self::Boolean(_) => "boolean",
            Self::Number(_) => "number",
            Self::BigInt(_) => "bigint",
            Self::String(_) => "string",
            Self::Symbol(_) => "symbol",
            Self::Builtin(path) if BUILTINS[path].is_function => "function",
            _ => "object",
        }
    }

    /// The built-in object that it inherits from.
    fn prototype(&self) -> &'static str {
        match self {
            Self::Undefined | Self::Null => "",
            Self::Boolean(_) => "Boolean.prototype",
            Self::Number(_) => "Number.prototype",
            Self::BigInt(_) => "BigInt.prototype",
            Self::String(_) => "String.prototype",
            Self::Symbol(_) => "Symbol.prototype",
            Self::Array(_) => "Array.prototype",
            Self::Object(_) => "Object.prototype",
            Self::RegExp(..) => "RegExp.prototype",
            Self::Map(_) => "Map.prototype",
            Self::Set(_) => "Set.prototype",
            Self::Date(_) => "Date.prototype",
            Self::Boxed(value) => value.prototype(),
            Self::Iterator("ArrayIterator", _) => "ArrayIterator.prototype",
            Self::Iterator("MapIterator", _) => "MapIterator.prototype",
            Self::Iterator(..) => "SetIterator.prototype",
            Self::Builtin(path) => BUILTINS[path].prototype,
        }
    }

    fn text(text: &str) -> Self {
        Self::String(text.to_string())
    }

    /// A length or an index.
    #[expect(clippy::cast_precision_loss, reason = "files are under 4 GiB")]
    fn count(count: usize) -> Self {
        Self::Number(count as f64)
    }

    fn array(values: Vec<Self>) -> Self {
        Self::Array(values.into_iter().map(Some).collect())
    }
}

impl From<BigInt> for Value {
    fn from(value: BigInt) -> Self {
        Self::BigInt(value.to_string())
    }
}

// #region Built-in objects

struct Builtin {
    is_function: bool,
    /// Empty for `Object.prototype`.
    prototype: &'static str,
    /// Values in the form that `builtins.mjs` writes.
    properties: FxHashMap<&'static str, &'static str>,
}

/// The built-in objects of Node. `tasks/eslint_parity/builtins.mjs` writes the file.
static BUILTINS: LazyLock<FxHashMap<&str, Builtin>> = LazyLock::new(|| {
    include_str!("../static_value/builtins.txt")
        .lines()
        .map(|line| {
            let mut cells = line.split('\t');
            let mut next = || cells.next().unwrap_or_default();
            let (path, kind, prototype) = (next(), next(), next());
            let properties = cells.map(|cell| cell.split_once('=').unwrap_or((cell, ""))).collect();
            (path, Builtin { is_function: kind == "function", prototype, properties })
        })
        .collect()
});

/// Globals that the original reads.
const GLOBALS: [&str; 46] = [
    "Array",
    "ArrayBuffer",
    "BigInt",
    "BigInt64Array",
    "BigUint64Array",
    "Boolean",
    "DataView",
    "Date",
    "Float32Array",
    "Float64Array",
    "Function",
    "Infinity",
    "Int16Array",
    "Int32Array",
    "Int8Array",
    "JSON",
    "Map",
    "Math",
    "NaN",
    "Number",
    "Object",
    "Promise",
    "Proxy",
    "Reflect",
    "RegExp",
    "Set",
    "String",
    "Symbol",
    "Uint16Array",
    "Uint32Array",
    "Uint8Array",
    "Uint8ClampedArray",
    "WeakMap",
    "WeakSet",
    "decodeURI",
    "decodeURIComponent",
    "encodeURI",
    "encodeURIComponent",
    "escape",
    "isFinite",
    "isNaN",
    "isPrototypeOf",
    "parseFloat",
    "parseInt",
    "undefined",
    "unescape",
];

fn global(name: &str) -> Option<Value> {
    let name = GLOBALS[GLOBALS.binary_search(&name).ok()?];
    Some(match name {
        "undefined" => Value::Undefined,
        "NaN" => Value::Number(f64::NAN),
        "Infinity" => Value::Number(f64::INFINITY),
        _ => Value::Builtin(name),
    })
}

/// Reads a property from a built-in object or what it inherits from.
///
/// @returns `None` if there is none, `Some(None)` for a getter.
fn builtin_property(mut path: &'static str, key: &Key) -> Option<Option<Value>> {
    let name = match key {
        Key::String(name) => Cow::Borrowed(name.as_str()),
        Key::Symbol(symbol) if !symbol.is_registered => {
            Cow::Owned(symbol.description.replacen("Symbol.", "@@", 1))
        }
        _ => return None,
    };
    while let Some(object) = BUILTINS.get(path) {
        let Some((name, value)) = object.properties.get_key_value(name.as_ref()) else {
            path = object.prototype;
            continue;
        };
        return Some(match value.as_bytes().first() {
            Some(b'!') => None,
            Some(b'#') => Some(Value::Number(value[1..].parse().unwrap_or(f64::NAN))),
            Some(b'"') => Some(Value::text(value.trim_matches('"'))),
            Some(b'@') => Some(Value::Symbol(well_known_symbol(&value[2..]))),
            Some(_) => Some(Value::Builtin(value)),
            // The function has the path of the property
            None => {
                let path = format!("{path}.{name}");
                BUILTINS.get_key_value(path.as_str()).map(|(path, _)| Value::Builtin(path))
            }
        });
    }
    None
}

fn well_known_symbol(name: &str) -> Symbol {
    Symbol { description: format!("Symbol.{name}"), is_registered: false }
}

/// `value[key]`, as far as the original reads it.
fn property_of(value: &Value, key: &Key) -> Evaluation {
    if value.is_nullish() {
        return Err(Throws);
    }
    if let Some(own) = own_property(value, key) {
        return Ok(own);
    }
    if let Value::Object(entries) = value
        && let Some((_, prototype)) = entries.iter().find(|(key, _)| *key == Key::Prototype)
    {
        return if prototype.is_nullish() {
            Ok(Value::Undefined)
        } else {
            property_of(prototype, key)
        };
    }
    let start = if let Value::Builtin(path) = value { path } else { value.prototype() };
    match builtin_property(start, key) {
        None => Ok(Value::Undefined),
        Some(Some(value)) => Ok(value),
        // The original reads each getter of a primitive value
        Some(None) if !value.is_object() && *key == name("__proto__") => {
            Ok(Value::Builtin(value.prototype()))
        }
        Some(None) => Err(Unknown),
    }
}

/// A property of the value itself, or one of the getters that the original reads.
fn own_property(value: &Value, key: &Key) -> Option<Value> {
    if let Value::Object(entries) = value {
        return entries.iter().find(|(own, _)| own == key).map(|(_, value)| value.clone());
    }
    let Key::String(name) = key else { return None };
    match value {
        Value::Boxed(value) if matches!(**value, Value::String(_)) => own_property(value, key),
        Value::String(string) => {
            let units = units(string);
            if name == "length" {
                return Some(Value::count(units.len()));
            }
            units.get(array_index(name)?).map(|unit| Value::String(from_units([*unit])))
        }
        Value::Array(values) if name == "length" => Some(Value::count(values.len())),
        Value::Array(values) => values.get(array_index(name)?)?.clone(),
        Value::Symbol(symbol) if name == "description" => Some(Value::text(&symbol.description)),
        Value::Map(entries) if name == "size" => Some(Value::count(entries.len())),
        Value::Set(values) if name == "size" => Some(Value::count(values.len())),
        Value::RegExp(source, flags) => Some(match name.as_str() {
            "source" => Value::text(source),
            "flags" => Value::text(flags),
            "global" => Value::Boolean(flags.contains('g')),
            "ignoreCase" => Value::Boolean(flags.contains('i')),
            "multiline" => Value::Boolean(flags.contains('m')),
            "dotAll" => Value::Boolean(flags.contains('s')),
            "sticky" => Value::Boolean(flags.contains('y')),
            "unicode" => Value::Boolean(flags.contains('u')),
            "hasIndices" => Value::Boolean(flags.contains('d')),
            "lastIndex" => Value::Number(0.0),
            _ => return None,
        }),
        _ => None,
    }
}

fn name(name: &str) -> Key {
    Key::String(name.to_string())
}

/// The index that a key stands for. A larger number is a usual key.
fn array_index(name: &str) -> Option<usize> {
    name.parse().ok().filter(|index: &usize| *index < 4_294_967_295 && index.to_string() == name)
}

/// `object[key] = value` for an object literal.
fn assign(entries: &mut Vec<(Key, Value)>, key: Key, value: Value) -> Evaluation<()> {
    let key = if key == name("__proto__") {
        // It sets the prototype, or does nothing for a primitive value
        if !value.is_object() && !matches!(value, Value::Null) {
            return Ok(());
        }
        Key::Prototype
    } else {
        key
    };
    // A property that the prototype allows no change of, such as `length` of a function, throws
    if let Some((_, prototype)) = entries.iter().find(|(key, _)| *key == Key::Prototype)
        && !matches!(prototype, Value::Null | Value::Object(_) | Value::Array(_))
        && !matches!(property_of(prototype, &key), Ok(Value::Undefined | Value::Builtin(_)))
    {
        return Err(Throws);
    }
    if let Some(entry) = entries.iter_mut().find(|(existing, _)| *existing == key) {
        entry.1 = value;
        return Ok(());
    }
    let index_of = |key: &Key| if let Key::String(name) = key { array_index(name) } else { None };
    // Indexes come first, in order
    let at = index_of(&key).map(|index| {
        entries
            .iter()
            .position(|(other, _)| index_of(other).is_none_or(|other| other > index))
            .unwrap_or(entries.len())
    });
    entries.insert(at.unwrap_or(entries.len()), (key, value));
    Ok(())
}

/// Properties that a loop over the object sees, for `Object.entries` and spreads.
fn own_entries(value: &Value) -> Vec<(Key, Value)> {
    match value {
        Value::Object(entries) => {
            entries.iter().filter(|(key, _)| *key != Key::Prototype).cloned().collect()
        }
        Value::Array(values) => values
            .iter()
            .enumerate()
            .filter_map(|(index, value)| Some((Key::String(index.to_string()), value.clone()?)))
            .collect(),
        Value::String(string) => units(string)
            .into_iter()
            .enumerate()
            .map(|(index, unit)| {
                (Key::String(index.to_string()), Value::String(from_units([unit])))
            })
            .collect(),
        Value::Boxed(value) => own_entries(value),
        _ => vec![],
    }
}

/// What `...value` yields.
fn iterate(value: &Value) -> Evaluation<Vec<Value>> {
    Ok(match value {
        Value::Array(values) => {
            values.iter().map(|value| value.clone().unwrap_or(Value::Undefined)).collect()
        }
        Value::String(string) => {
            string.chars().map(|char| Value::String(char.to_string())).collect()
        }
        Value::Boxed(value) => iterate(value)?,
        Value::Map(entries) => entries
            .iter()
            .map(|(key, value)| Value::array(vec![key.clone(), value.clone()]))
            .collect(),
        Value::Set(values) | Value::Iterator(_, values) => values.clone(),
        Value::Builtin("Array.prototype" | "String.prototype") => vec![],
        Value::Object(_)
            if !property_of(value, &Key::Symbol(well_known_symbol("iterator")))?.is_nullish() =>
        {
            return Err(Unknown);
        }
        _ => return Err(Throws),
    })
}

// #endregion

// #region Evaluation of nodes

/// Evaluates one expression the way `getStaticValue(node, sourceCode.getScope(node))` does.
///
/// Rules call it for attribute values, computed keys and listener options.
///
/// @returns `None` if the value is not known.
pub fn static_value<'a>(expression: &'a Expression<'a>, ctx: &LintContext<'a>) -> Option<Value> {
    static_node_value(AstKind::from_expression(expression), ctx)
}

/// [`static_value`] for a node. The web API rules call it for the parts they compare.
pub fn static_node_value<'a>(node: AstKind<'a>, ctx: &LintContext<'a>) -> Option<Value> {
    let start = node.node_id();
    let mut evaluator = Evaluator { ctx, start, variables: SmallVec::new(), steps: 0, depth: 0 };
    evaluator.evaluate_node(node).ok().map(|result| result.value)
}

struct Evaluated {
    value: Value,
    /// An optional chain stopped early.
    is_stopped_chain: bool,
}

impl From<Value> for Evaluated {
    fn from(value: Value) -> Self {
        Self { value, is_stopped_chain: false }
    }
}

const STOPPED_CHAIN: Evaluated = Evaluated { value: Value::Undefined, is_stopped_chain: true };

struct Evaluator<'a, 'c> {
    ctx: &'c LintContext<'a>,
    /// The original looks up names from the scope of this node. For a name outside of that scope
    /// this differs from where the name is written.
    start: NodeId,
    /// Variables whose value is being read.
    variables: SmallVec<VariableIndex, 4>,
    steps: u32,
    depth: u32,
}

impl<'a> Evaluator<'a, '_> {
    /// Entry of every step, which bounds depth and work.
    fn evaluate_node(&mut self, node: AstKind<'a>) -> Evaluation<Evaluated> {
        self.steps += 1;
        if self.steps > 100_000 || self.depth > 100 {
            return Err(Throws);
        }
        self.depth += 1;
        let result = self.evaluate_inner(node);
        self.depth -= 1;
        result
    }

    /// The value of an expression without the optional chain flag. Most arms call it.
    fn value(&mut self, expression: &'a Expression<'a>) -> Evaluation {
        self.evaluate_node(AstKind::from_expression(expression)).map(|result| result.value)
    }

    /// One arm per node type, like the `operations` table of the original.
    fn evaluate_inner(&mut self, node: AstKind<'a>) -> Evaluation<Evaluated> {
        let expression = |expression| Ok(AstKind::from_expression(expression));
        // Nodes that stand for a part of them
        let inner = match node {
            AstKind::ParenthesizedExpression(it) => expression(&it.expression),
            AstKind::ExpressionStatement(it) => expression(&it.expression),
            AstKind::TSAsExpression(it) => expression(&it.expression),
            AstKind::TSSatisfiesExpression(it) => expression(&it.expression),
            AstKind::TSTypeAssertion(it) => expression(&it.expression),
            AstKind::TSNonNullExpression(it) => expression(&it.expression),
            AstKind::TSInstantiationExpression(it) => expression(&it.expression),
            AstKind::AssignmentExpression(it) if it.operator.is_assign() => expression(&it.right),
            AstKind::SequenceExpression(it) => expression(it.expressions.last().ok_or(Unknown)?),
            AstKind::ConditionalExpression(it) => {
                let test = self.value(&it.test)?;
                expression(if test.is_truthy() { &it.consequent } else { &it.alternate })
            }
            AstKind::LogicalExpression(it) => {
                let left = self.evaluate_node(AstKind::from_expression(&it.left))?;
                let stops = match it.operator {
                    LogicalOperator::Or => left.value.is_truthy(),
                    LogicalOperator::And => !left.value.is_truthy(),
                    LogicalOperator::Coalesce => !left.value.is_nullish(),
                };
                if stops { Err(left) } else { expression(&it.right) }
            }
            AstKind::ComputedMemberExpression(_) | AstKind::StaticMemberExpression(_) => {
                Err(self.member(node)?)
            }
            AstKind::CallExpression(it) => Err(self.call(it)?),
            _ => Err(self.plain_value(node)?.into()),
        };
        match inner {
            Ok(inner) => self.evaluate_node(inner),
            Err(evaluated) => Ok(evaluated),
        }
    }

    /// The arms that never pass on whether an optional chain stopped.
    fn plain_value(&mut self, node: AstKind<'a>) -> Evaluation {
        Ok(match node {
            AstKind::StringLiteral(it) => Value::String(js_text(it.value)),
            AstKind::NumericLiteral(it) => Value::Number(it.value),
            AstKind::BooleanLiteral(it) => Value::Boolean(it.value),
            AstKind::NullLiteral(_) => Value::Null,
            AstKind::BigIntLiteral(it) => Value::BigInt(it.value.to_string()),
            AstKind::RegExpLiteral(it) => {
                regexp(&it.regex.pattern.text, &it.regex.flags.to_inline_string())?
            }
            AstKind::TemplateLiteral(it) => {
                let mut text = Value::String(String::new());
                for (index, quasi) in it.quasis.iter().enumerate() {
                    let cooked = Value::String(js_text(quasi.value.cooked.ok_or(Unknown)?));
                    text = add(&text, &cooked)?;
                    if let Some(expression) = it.expressions.get(index) {
                        text = add(&text, &self.value(expression)?)?;
                    }
                }
                text
            }
            AstKind::TaggedTemplateExpression(it) => {
                let Value::Builtin("String.raw") = self.value(&it.tag)? else {
                    return Err(Unknown);
                };
                let raw = it.quasi.quasis.iter().map(|quasi| Value::text(&quasi.value.raw));
                let raw = Value::array(raw.collect());
                let mut arguments = vec![Value::Object(vec![(name("raw"), raw)])];
                for expression in &it.quasi.expressions {
                    arguments.push(self.value(expression)?);
                }
                call_builtin("String.raw", &Value::Undefined, &arguments)?
            }
            AstKind::IdentifierReference(it) => self.identifier(&it.name, node.node_id())?,
            AstKind::ArrayExpression(it) => {
                let mut values = Vec::new();
                for (index, element) in it.elements.iter().enumerate() {
                    match element {
                        // The original sets the length, which can also cut off values of a spread
                        ArrayExpressionElement::Elision(_) => values.resize(index + 1, None),
                        ArrayExpressionElement::SpreadElement(spread) => values
                            .extend(iterate(&self.value(&spread.argument)?)?.into_iter().map(Some)),
                        _ => values.push(Some(self.value(element.to_expression())?)),
                    }
                }
                Value::Array(values)
            }
            AstKind::ObjectExpression(it) => {
                let mut entries = Vec::new();
                for property in &it.properties {
                    match property {
                        ObjectPropertyKind::ObjectProperty(property) => {
                            let key = self.property_key(&property.key)?;
                            assign(&mut entries, key, self.value(&property.value)?)?;
                        }
                        ObjectPropertyKind::SpreadProperty(spread) => {
                            for (key, value) in own_entries(&self.value(&spread.argument)?) {
                                assign(&mut entries, key, value)?;
                            }
                        }
                        // A function has no static value
                        ObjectPropertyKind::MethodProperty(_) => return Err(Unknown),
                    }
                }
                Value::Object(entries)
            }
            AstKind::UnaryExpression(it) => match it.operator {
                UnaryOperator::Delete => return Err(Unknown),
                UnaryOperator::Void => Value::Undefined,
                operator => unary(operator, &self.value(&it.argument)?)?,
            },
            AstKind::BinaryExpression(it) => {
                // Text of many parts nests on the left, so this goes down without recursion
                let mut rest = vec![it];
                let mut first = it.left.without_parentheses();
                while let Expression::BinaryExpression(inner) = first {
                    rest.push(inner);
                    first = inner.left.without_parentheses();
                }
                let mut value = self.value(first)?;
                for outer in rest.into_iter().rev() {
                    value = binary(outer.operator, &value, &self.value(&outer.right)?)?;
                }
                value
            }
            AstKind::ChainExpression(it) => {
                let element = match &it.expression {
                    ChainElement::CallExpression(it) => AstKind::CallExpression(it),
                    ChainElement::TSNonNullExpression(it) => AstKind::TSNonNullExpression(it),
                    ChainElement::ComputedMemberExpression(it) => {
                        AstKind::ComputedMemberExpression(it)
                    }
                    ChainElement::StaticMemberExpression(it) => AstKind::StaticMemberExpression(it),
                    ChainElement::PrivateFieldExpression(_) => return Err(Unknown),
                };
                self.evaluate_node(element)?.value
            }
            AstKind::NewExpression(it) => {
                let callee = self.value(&it.callee)?;
                let arguments = self.arguments(&it.arguments)?;
                let Value::Builtin(path) = callee else { return Err(Unknown) };
                construct(path, &arguments)?
            }
            _ => return Err(Unknown),
        })
    }

    /// The value of the variable that a name means.
    fn identifier(&mut self, name: &str, node: NodeId) -> Evaluation {
        let scopes = self.ctx.scope_manager();
        let own = scopes.scope_of(node, self.ctx);
        let start = scopes.scope_of(self.start, self.ctx);
        let is_inside = std::iter::successors(Some(own), |scope| scopes.scopes[*scope].upper)
            .any(|scope| scope == start);
        let index =
            scopes.variable_by_name(if is_inside { own } else { start }, name).ok_or(Unknown)?;
        let variable = &scopes.variables[index];
        // Only a variable with one definition can be a constant
        let [definition] = variable.defs[..] else {
            return if variable.defs.is_empty() {
                global(name).ok_or(Unknown)
            } else {
                Err(Unknown)
            };
        };
        let nodes = self.ctx.nodes();
        let AstKind::VariableDeclarator(declarator) = nodes.kind(definition.node) else {
            return Err(Unknown);
        };
        let AstKind::VariableDeclaration(declaration) = nodes.parent_kind(definition.node) else {
            return Err(Unknown);
        };
        let references = || variable.references.iter().map(|index| &scopes.references[*index]);
        let is_constant = definition.kind == DefinitionKind::Variable
            && (declaration.kind == VariableDeclarationKind::Const
                || (references().filter(|reference| reference.is_init).count() == 1
                    && references().all(|reference| reference.is_init || !reference.is_write)));
        let (true, BindingPattern::BindingIdentifier(_), Some(init)) =
            (is_constant, &declarator.id, &declarator.init)
        else {
            return Err(Unknown);
        };
        // `const a = a;` never ends. The original catches the stack overflow.
        if self.variables.contains(&index) {
            return Err(Throws);
        }
        self.variables.push(index);
        let value = self.value(init)?;
        if value.type_of() == "object" && !value.is_nullish() && self.has_mutation(index)? {
            return Err(Unknown);
        }
        self.variables.pop();
        Ok(value)
    }

    /// Whether some code changes a property of the object in a variable, `hasMutationInProperty`.
    fn has_mutation(&mut self, variable: VariableIndex) -> Evaluation<bool> {
        const MUTATING: [&str; 9] =
            ["copyWithin", "fill", "pop", "push", "reverse", "shift", "sort", "splice", "unshift"];
        let (nodes, scopes) = (self.ctx.nodes(), self.ctx.scope_manager());
        let parent_of = |node: NodeId| {
            nodes
                .ancestors(node)
                .find(|parent| !matches!(parent.kind(), AstKind::ParenthesizedExpression(_)))
                .expect("a reference is inside of a program")
        };
        for reference in &scopes.variables[variable].references {
            let mut node = nodes.get_node(scopes.references[*reference].identifier.node);
            let mut parent = parent_of(node.id());
            // Walk to the top of `a.b.c`
            while parent.kind().as_member_expression_kind().is_some() {
                node = parent;
                parent = parent_of(node.id());
            }
            let is_node = |id: NodeId| id == node.id();
            match parent.kind() {
                AstKind::AssignmentExpression(it) if is_node(it.left.node_id()) => return Ok(true),
                AstKind::UpdateExpression(it) if is_node(it.argument.node_id()) => return Ok(true),
                AstKind::CallExpression(it)
                    if is_node(it.callee.without_parentheses().node_id()) =>
                {
                    match self.member_key(node.kind()) {
                        Ok(Key::String(name)) if MUTATING.contains(&name.as_str()) => {
                            return Ok(true);
                        }
                        Err(Throws) => return Err(Throws),
                        _ => {}
                    }
                }
                _ => {}
            }
        }
        Ok(false)
    }

    /// The key that an object literal writes.
    fn property_key(&mut self, key: &'a PropertyKey<'a>) -> Evaluation<Key> {
        Ok(match key {
            PropertyKey::StaticIdentifier(it) => name(&it.name),
            PropertyKey::StaticStringLiteral(it) => Key::String(js_text(it.value)),
            PropertyKey::StaticNumericLiteral(it) => Key::String(it.value.to_js_string()),
            PropertyKey::StaticBigIntLiteral(it) => name(&it.value),
            _ => to_key(&self.value(key.as_expression().ok_or(Unknown)?)?)?,
        })
    }

    /// The property that `a.b` or `a[b]` reads. A private field has none.
    fn member_key(&mut self, member: AstKind<'a>) -> Evaluation<Key> {
        match member {
            AstKind::StaticMemberExpression(it) => Ok(name(&it.property.name)),
            AstKind::ComputedMemberExpression(it) => to_key(&self.value(&it.expression)?),
            _ => Err(Unknown),
        }
    }

    /// The object and the key of `a.b` or `a[b]`.
    ///
    /// @param call - The call `a.b()`, if the member is its function.
    /// @returns `None` if the optional chain stops here.
    fn member_parts(
        &mut self,
        member: AstKind<'a>,
        call: Option<&CallExpression<'a>>,
    ) -> Evaluation<Option<(Value, Key)>> {
        let (object, is_optional) = match member {
            AstKind::StaticMemberExpression(it) => (&it.object, it.optional),
            AstKind::ComputedMemberExpression(it) => (&it.object, it.optional),
            _ => return Err(Unknown),
        };
        // For a call, the original looks at the `?.` of `a.b?.()` instead of the one of `a?.b()`
        let is_optional = call.map_or(is_optional, |call| call.optional);
        let object = self.evaluate_node(AstKind::from_expression(object))?;
        if object.value.is_nullish() && (object.is_stopped_chain || is_optional) {
            return Ok(None);
        }
        Ok(Some((object.value, self.member_key(member)?)))
    }

    fn member(&mut self, member: AstKind<'a>) -> Evaluation<Evaluated> {
        match self.member_parts(member, None)? {
            Some((object, key)) => property_of(&object, &key).map(Evaluated::from),
            None => Ok(STOPPED_CHAIN),
        }
    }

    /// The values of a call, with spreads expanded.
    fn arguments(&mut self, arguments: &'a [Argument<'a>]) -> Evaluation<Vec<Value>> {
        let mut values = Vec::new();
        for argument in arguments {
            match argument {
                Argument::SpreadElement(spread) => {
                    values.extend(iterate(&self.value(&spread.argument)?)?);
                }
                _ => values.push(self.value(argument.to_expression())?),
            }
        }
        Ok(values)
    }

    /// Runs a built-in that the original allows.
    fn call(&mut self, call: &'a CallExpression<'a>) -> Evaluation<Evaluated> {
        // `call_builtin` knows these only because other functions run them
        const NOT_ALLOWED: [&str; 3] = [
            "Object.prototype.toString",
            "Object.prototype.valueOf",
            "Function.prototype.toString",
        ];

        let arguments = self.arguments(&call.arguments)?;
        let callee = AstKind::from_expression(call.callee.without_parentheses());
        let (function, this) = if callee.as_member_expression_kind().is_some() {
            match self.member_parts(callee, Some(call))? {
                Some((object, key)) => (property_of(&object, &key)?, object),
                None => return Ok(STOPPED_CHAIN),
            }
        } else {
            let function = self.value(&call.callee)?;
            if function.is_nullish() && call.optional {
                return Ok(STOPPED_CHAIN);
            }
            (function, Value::Undefined)
        };
        match function {
            Value::Builtin(path) if !NOT_ALLOWED.contains(&path) => {
                call_builtin(path, &this, &arguments).map(Evaluated::from)
            }
            _ => Err(Unknown),
        }
    }
}

// #endregion

// #region Conversions and operators

/// The first of the 2048 characters that stand for half an emoji. Unicode leaves them unassigned.
const HALVES: u32 = 0x0010_F800;

/// The UTF-16 code units of a text.
fn units(text: &str) -> Vec<u16> {
    let mut units = Vec::with_capacity(text.len());
    for char in text.chars() {
        match u32::from(char).checked_sub(HALVES).and_then(|half| u16::try_from(half).ok()) {
            Some(half) => units.push(0xD800 + half),
            None => units.extend_from_slice(char.encode_utf16(&mut [0; 2])),
        }
    }
    units
}

fn from_units(units: impl IntoIterator<Item = u16>) -> String {
    char::decode_utf16(units)
        .map(|char| {
            char.unwrap_or_else(|half| {
                let half = u32::from(half.unpaired_surrogate()) - 0xD800;
                char::from_u32(HALVES + half).unwrap_or(char::REPLACEMENT_CHARACTER)
            })
        })
        .collect()
}

/// The text of a string literal.
fn js_text(value: JSStr<'_>) -> String {
    value.as_str().map_or_else(|| from_units(value.encode_utf16()), str::to_string)
}

/// `String(value)`.
///
/// @returns `None` if it throws, or if the text is not known.
pub fn to_string(value: &Value) -> Option<String> {
    if let Value::Symbol(symbol) = value {
        return Some(format!("Symbol({})", symbol.description));
    }
    text_of(value).ok()
}

/// The text that an operator or a function makes of a value.
fn text_of(value: &Value) -> Evaluation<String> {
    Ok(match value {
        Value::Undefined => "undefined".to_string(),
        Value::Null => "null".to_string(),
        Value::Boolean(value) => value.to_string(),
        Value::Number(value) => value.to_js_string(),
        Value::BigInt(digits) => digits.clone(),
        Value::String(string) => string.clone(),
        Value::Symbol(_) => return Err(Throws),
        _ => text_of(&to_primitive(value, "string")?)?,
    })
}

fn to_key(value: &Value) -> Evaluation<Key> {
    Ok(match to_primitive(value, "string")? {
        Value::Symbol(symbol) => Key::Symbol(symbol),
        value => Key::String(text_of(&value)?),
    })
}

/// `Array.prototype.join`, also how an array turns into a string.
fn join(values: &[Option<Value>], separator: &str) -> Evaluation {
    let mut result = Value::String(String::new());
    for (index, value) in values.iter().enumerate() {
        if index > 0 {
            result = add(&result, &Value::text(separator))?;
        }
        if let Some(value) = value.as_ref().filter(|value| !value.is_nullish()) {
            result = add(&result, &Value::String(text_of(value)?))?;
        }
    }
    Ok(result)
}

/// An object turns into another value before an operator reads it.
///
/// @param hint - What the operator prefers: `string`, `number` or `default`.
fn to_primitive<'v>(value: &'v Value, hint: &str) -> Evaluation<Value> {
    Ok(match value {
        Value::Array(values) => join(values, ",")?,
        Value::RegExp(source, flags) => Value::String(format!("/{source}/{flags}")),
        Value::Date(time) if hint == "number" => Value::Number(*time),
        Value::Date(time) => Value::String(date_text(*time)),
        Value::Boxed(value) => (**value).clone(),
        // These are an array, a string and so on themselves
        Value::Builtin("Array.prototype" | "String.prototype") => Value::String(String::new()),
        Value::Builtin("Number.prototype") => Value::Number(0.0),
        Value::Builtin("Boolean.prototype") => Value::Boolean(false),
        Value::Builtin("RegExp.prototype") => Value::text("/(?:)/"),
        value if value.is_object() => object_to_primitive(value, hint)?,
        value => value.clone(),
    })
}

/// Runs `valueOf` and `toString` of an object.
fn object_to_primitive(value: &Value, hint: &str) -> Evaluation {
    let convert = property_of(value, &Key::Symbol(well_known_symbol("toPrimitive")))?;
    if !convert.is_nullish() {
        let Value::Builtin(path) = convert else { return Err(Throws) };
        let result = call_builtin(path, value, &[Value::text(hint)])?;
        return if result.is_object() { Err(Throws) } else { Ok(result) };
    }
    let names = if hint == "string" { ["toString", "valueOf"] } else { ["valueOf", "toString"] };
    for method in names {
        if let Value::Builtin(path) = property_of(value, &name(method))?
            && BUILTINS[path].is_function
        {
            let result = call_builtin(path, value, &[])?;
            if !result.is_object() {
                return Ok(result);
            }
        }
    }
    Err(Throws)
}

/// The number that an operator makes of a value.
fn number_of(value: &Value) -> Evaluation<f64> {
    match numeric_of(value)? {
        Numeric::Number(number) => Ok(number),
        Numeric::BigInt(_) => Err(Throws),
    }
}

enum Numeric {
    Number(f64),
    BigInt(BigInt),
}

fn numeric_of(value: &Value) -> Evaluation<Numeric> {
    Ok(Numeric::Number(match to_primitive(value, "number")? {
        Value::Undefined => f64::NAN,
        Value::Boolean(value) => f64::from(u8::from(value)),
        Value::Number(value) => value,
        Value::String(string) => string.as_str().string_to_number(),
        Value::BigInt(digits) => return Ok(Numeric::BigInt(big(&digits))),
        Value::Symbol(_) => return Err(Throws),
        // `null`, since the others are no primitive values
        _ => 0.0,
    }))
}

fn big(digits: &str) -> BigInt {
    digits.parse().unwrap_or_default()
}

/// The whole number that is closest to zero, as a `BigInt`.
fn big_from(number: f64) -> BigInt {
    big(&format!("{:.0}", number.trunc()))
}

/// Compares two values for `<`, `>` and the like. `None` means that each comparison is false.
fn compare(left: &Value, right: &Value) -> Evaluation<Option<Ordering>> {
    let (left, right) = (to_primitive(left, "number")?, to_primitive(right, "number")?);
    Ok(match (&left, &right) {
        (Value::String(a), Value::String(b)) => Some(units(a).cmp(&units(b))),
        (Value::BigInt(a), Value::String(b)) => {
            b.as_str().string_to_big_int().map(|b| big(a).cmp(&b))
        }
        (Value::String(a), Value::BigInt(b)) => {
            a.as_str().string_to_big_int().map(|a| a.cmp(&big(b)))
        }
        _ => match (numeric_of(&left)?, numeric_of(&right)?) {
            (Numeric::Number(a), Numeric::Number(b)) => a.partial_cmp(&b),
            (Numeric::BigInt(a), Numeric::BigInt(b)) => Some(a.cmp(&b)),
            (Numeric::BigInt(a), Numeric::Number(b)) => compare_with_number(&a, b),
            (Numeric::Number(a), Numeric::BigInt(b)) => {
                compare_with_number(&b, a).map(Ordering::reverse)
            }
        },
    })
}

fn compare_with_number(big: &BigInt, number: f64) -> Option<Ordering> {
    if !number.is_finite() {
        return 0.0.partial_cmp(&number);
    }
    // The part after the point decides between equal whole numbers
    Some(big.cmp(&big_from(number)).then(0.0.partial_cmp(&number.fract())?))
}

/// `==`.
fn is_loosely_equal(left: &Value, right: &Value) -> Evaluation<bool> {
    Ok(match (left, right) {
        _ if left.is_nullish() || right.is_nullish() => left.is_nullish() && right.is_nullish(),
        _ if left.is_object() && right.is_object() => left.is_strictly_equal(right),
        _ if left.is_object() => is_loosely_equal(&to_primitive(left, "default")?, right)?,
        _ if right.is_object() => is_loosely_equal(left, &to_primitive(right, "default")?)?,
        (Value::String(_), Value::String(_)) | (Value::Symbol(_), _) | (_, Value::Symbol(_)) => {
            left.is_strictly_equal(right)
        }
        _ => compare(left, right)? == Some(Ordering::Equal),
    })
}

/// `+`.
fn add(left: &Value, right: &Value) -> Evaluation {
    let (left, right) = (to_primitive(left, "default")?, to_primitive(right, "default")?);
    if !matches!(left, Value::String(_)) && !matches!(right, Value::String(_)) {
        return arithmetic(BinaryOperator::Addition, &left, &right);
    }
    let (mut left, right) = (text_of(&left)?, text_of(&right)?);
    let is_half = |char: Option<char>| char.is_some_and(|char| u32::from(char) >= HALVES);
    if is_half(left.chars().next_back()) && is_half(right.chars().next()) {
        // Two halves can make an emoji
        return Ok(Value::String(from_units(units(&left).into_iter().chain(units(&right)))));
    }
    left.push_str(&right);
    Ok(Value::String(left))
}

fn unary(operator: UnaryOperator, value: &Value) -> Evaluation {
    Ok(match operator {
        UnaryOperator::UnaryPlus => Value::Number(number_of(value)?),
        UnaryOperator::LogicalNot => Value::Boolean(!value.is_truthy()),
        UnaryOperator::Typeof => Value::text(value.type_of()),
        UnaryOperator::UnaryNegation => match numeric_of(value)? {
            Numeric::Number(number) => Value::Number(-number),
            Numeric::BigInt(big) => (-big).into(),
        },
        UnaryOperator::BitwiseNot => match numeric_of(value)? {
            Numeric::Number(number) => Value::Number(f64::from(!number.to_int_32())),
            Numeric::BigInt(big) => (!big).into(),
        },
        UnaryOperator::Delete | UnaryOperator::Void => return Err(Unknown),
    })
}

/// Applies a binary operator. `in` and `instanceof` have no result here.
pub fn binary(operator: BinaryOperator, left: &Value, right: &Value) -> Evaluation {
    use BinaryOperator as Op;
    Ok(Value::Boolean(match operator {
        Op::Equality => is_loosely_equal(left, right)?,
        Op::Inequality => !is_loosely_equal(left, right)?,
        Op::StrictEquality => left.is_strictly_equal(right),
        Op::StrictInequality => !left.is_strictly_equal(right),
        Op::LessThan => compare(left, right)?.is_some_and(Ordering::is_lt),
        Op::GreaterThan => compare(left, right)?.is_some_and(Ordering::is_gt),
        Op::LessEqualThan => compare(left, right)?.is_some_and(Ordering::is_le),
        Op::GreaterEqualThan => compare(left, right)?.is_some_and(Ordering::is_ge),
        Op::Addition => return add(left, right),
        Op::In | Op::Instanceof => return Err(Unknown),
        _ => return arithmetic(operator, left, right),
    }))
}

fn arithmetic(operator: BinaryOperator, left: &Value, right: &Value) -> Evaluation {
    use BinaryOperator as Op;
    let (a, b) = match (numeric_of(left)?, numeric_of(right)?) {
        (Numeric::Number(a), Numeric::Number(b)) => (a, b),
        (Numeric::BigInt(a), Numeric::BigInt(b)) => return big_arithmetic(operator, a, b),
        _ => return Err(Throws),
    };
    let (left, right) = (a.to_int_32(), b.to_int_32());
    #[expect(clippy::cast_sign_loss, reason = "JavaScript reads these bits as unsigned")]
    let (unsigned, shift) = (left as u32, right as u32 & 31);
    Ok(Value::Number(match operator {
        Op::Addition => a + b,
        Op::Subtraction => a - b,
        Op::Multiplication => a * b,
        Op::Division => a / b,
        Op::Remainder => a % b,
        Op::Exponential => power(a, b),
        Op::ShiftLeft => f64::from(left << shift),
        Op::ShiftRight => f64::from(left >> shift),
        Op::ShiftRightZeroFill => f64::from(unsigned >> shift),
        Op::BitwiseOR => f64::from(left | right),
        Op::BitwiseXOR => f64::from(left ^ right),
        Op::BitwiseAnd => f64::from(left & right),
        _ => return Err(Unknown),
    }))
}

/// `**`, where C and Rust give 1 for `1 ** NaN` and `(-1) ** Infinity`.
fn power(base: f64, exponent: f64) -> f64 {
    if exponent.is_nan() || (base.abs() == 1.0 && exponent.is_infinite()) {
        return f64::NAN;
    }
    base.powf(exponent)
}

fn big_arithmetic(operator: BinaryOperator, a: BigInt, b: BigInt) -> Evaluation {
    use BinaryOperator as Op;
    // Huge results would take long, and nothing reads them
    let small = |value: &BigInt| i64::try_from(value).ok().filter(|value| value.abs() < 10_000);
    let is_zero = b == BigInt::ZERO;
    Ok(match operator {
        Op::Addition => a + b,
        Op::Subtraction => a - b,
        Op::Multiplication => a * b,
        Op::Division | Op::Remainder if is_zero => return Err(Throws),
        Op::Division => a / b,
        Op::Remainder => a % b,
        Op::Exponential if b < BigInt::ZERO => return Err(Throws),
        Op::Exponential => a.pow(small(&b).and_then(|b| u32::try_from(b).ok()).ok_or(Unknown)?),
        Op::ShiftLeft | Op::ShiftRight => {
            let shift = small(&b).ok_or(Unknown)?;
            let shift = if operator == Op::ShiftLeft { shift } else { -shift };
            if shift < 0 { a >> shift.unsigned_abs() } else { a << shift.unsigned_abs() }
        }
        Op::BitwiseOR => a | b,
        Op::BitwiseXOR => a ^ b,
        Op::BitwiseAnd => a & b,
        // `>>>` throws
        _ => return Err(Throws),
    }
    .into())
}

// #endregion

// #region Built-in functions

/// `ToIntegerOrInfinity`, limited to what an index needs.
#[expect(clippy::cast_possible_truncation, reason = "values are clamped")]
fn integer_of(value: Option<&Value>, default: i64) -> Evaluation<i64> {
    Ok(match value {
        None | Some(Value::Undefined) => default,
        // `NaN` becomes zero
        Some(value) => number_of(value)?.clamp(-1e15, 1e15) as i64,
    })
}

/// A place in a list, limited to it.
#[expect(clippy::cast_possible_wrap, clippy::cast_sign_loss, reason = "clamped to the length")]
fn clamp(index: i64, length: usize) -> usize {
    index.clamp(0, length as i64) as usize
}

/// A place in a list, where a negative one counts from the end.
#[expect(clippy::cast_possible_wrap, reason = "lists are short")]
fn relative(index: i64, length: usize) -> i64 {
    if index < 0 { length as i64 + index } else { index }
}

/// `new Function(...arguments)`.
fn construct(path: &'static str, arguments: &[Value]) -> Evaluation {
    let first = arguments.first();
    Ok(match path {
        "String" | "Number" | "Boolean" => {
            // `new String(Symbol.iterator)` throws, `String(Symbol.iterator)` does not
            if path == "String" && matches!(first, Some(Value::Symbol(_))) {
                return Err(Throws);
            }
            Value::Boxed(Box::new(call_builtin(path, &Value::Undefined, arguments)?))
        }
        "Object" | "RegExp" => {
            return call_builtin(
                if path == "RegExp" { "new RegExp" } else { path },
                &Value::Undefined,
                arguments,
            );
        }
        "Map" => {
            let mut entries: Vec<(Value, Value)> = Vec::new();
            for entry in items_of(first)? {
                if !entry.is_object() {
                    return Err(Throws);
                }
                let key = without_negative_zero(property_of(&entry, &name("0"))?);
                let value = property_of(&entry, &name("1"))?;
                match entries.iter_mut().find(|(existing, _)| existing.is_same(&key)) {
                    Some(entry) => entry.1 = value,
                    None => entries.push((key, value)),
                }
            }
            Value::Map(entries)
        }
        "Set" => {
            let mut values: Vec<Value> = Vec::new();
            for value in items_of(first)? {
                if !values.iter().any(|existing| existing.is_same(&value)) {
                    values.push(without_negative_zero(value));
                }
            }
            Value::Set(values)
        }
        "Date" => Value::Date(match arguments {
            [] => now(),
            [Value::Date(time)] => *time,
            [value] => match to_primitive(value, "default")? {
                Value::String(text) => parse_date(&text),
                value => time_clip(number_of(&value)?),
            },
            _ => date_from_parts(arguments)?,
        }),
        _ => return Err(Unknown),
    })
}

/// What a `Map` or `Set` starts with.
fn items_of(value: Option<&Value>) -> Evaluation<Vec<Value>> {
    value.filter(|value| !value.is_nullish()).map_or(Ok(vec![]), iterate)
}

fn without_negative_zero(value: Value) -> Value {
    match value {
        Value::Number(number) => Value::Number(number + 0.0),
        value => value,
    }
}

/// A regular expression with the text that its `source` and `flags` have.
fn regexp(source: &str, flags: &str) -> Evaluation {
    EcmaRegex::new(source, flags).map_err(|_| Throws)?;
    let mut flags: Vec<char> = flags.chars().collect();
    flags.sort_unstable();
    let mut escaped = String::with_capacity(source.len());
    let mut is_in_class = false;
    let mut chars = source.chars();
    while let Some(char) = chars.next() {
        match char {
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            '\u{2028}' => escaped.push_str("\\u2028"),
            '\u{2029}' => escaped.push_str("\\u2029"),
            '/' if !is_in_class => escaped.push_str("\\/"),
            '\\' => {
                // An escaped line break stays one character that is escaped
                let next = chars.next();
                let next = match next {
                    Some('\n') => "n".to_string(),
                    Some('\r') => "r".to_string(),
                    Some('\u{2028}') => "u2028".to_string(),
                    Some('\u{2029}') => "u2029".to_string(),
                    next => next.map(String::from).unwrap_or_default(),
                };
                escaped.push('\\');
                escaped.push_str(&next);
            }
            _ => {
                is_in_class = char != ']' && (is_in_class || char == '[');
                escaped.push(char);
            }
        }
    }
    if escaped.is_empty() {
        escaped.push_str("(?:)");
    }
    Ok(Value::RegExp(escaped, flags.into_iter().collect()))
}

/// Calls a built-in that the original allows.
fn call_builtin(path: &'static str, this: &Value, arguments: &[Value]) -> Evaluation {
    thread_local! {
        static DEPTH: Cell<u32> = const { Cell::new(0) };
    }
    // `String({ toString: "".trim })` calls itself without end
    if DEPTH.get() > 40 {
        return Err(Throws);
    }
    DEPTH.set(DEPTH.get() + 1);
    let result = run_builtin(path, this, arguments);
    DEPTH.set(DEPTH.get() - 1);
    result
}

/// The functions of [`call_builtin`], by their paths.
fn run_builtin(path: &'static str, this: &Value, arguments: &[Value]) -> Evaluation {
    let argument = |index: usize| arguments.get(index).unwrap_or(&Value::Undefined);
    let first = argument(0);
    let first_text = || text_of(first);
    if let Some(name) = path.strip_prefix("String.prototype.") {
        return string_method(name, this, arguments);
    }
    if let Some(name) = path.strip_prefix("Array.prototype.") {
        return array_method(name, this, arguments);
    }
    if let Some(name) = path.strip_prefix("Math.") {
        return math(name, arguments).map(Value::Number);
    }
    if let Some(name) = path.strip_prefix("Number.prototype.") {
        let number = match this {
            Value::Number(number) => *number,
            Value::Builtin("Number.prototype") => 0.0,
            Value::Boxed(value) if let Value::Number(number) = **value => number,
            _ => return Err(Throws),
        };
        return format_number(name, number, first).map(Value::String);
    }
    if let Some((class @ ("Map" | "Set"), name)) = path.split_once(".prototype.") {
        return collection_method(class, name, this, first);
    }
    Ok(match path {
        "String" => match arguments {
            [] => Value::String(String::new()),
            _ => match first {
                Value::Symbol(symbol) => Value::String(format!("Symbol({})", symbol.description)),
                _ => Value::String(first_text()?),
            },
        },
        "Number" => Value::Number(match arguments {
            [] => 0.0,
            _ => match numeric_of(first)? {
                Numeric::Number(number) => number,
                Numeric::BigInt(big) => big.to_string().parse().unwrap_or(f64::NAN),
            },
        }),
        "Boolean" => Value::Boolean(first.is_truthy()),
        "Object" => match first {
            Value::Undefined | Value::Null => Value::Object(vec![]),
            value if value.is_object() => value.clone(),
            value => Value::Boxed(Box::new(value.clone())),
        },
        "Object.freeze" | "Object.preventExtensions" | "Object.seal" => first.clone(),
        "Object.isExtensible" => Value::Boolean(first.is_object()),
        "Object.isFrozen" | "Object.isSealed" => Value::Boolean(!first.is_object()),
        "Object.is" => Value::Boolean(match (first, argument(1)) {
            (Value::Number(a), Value::Number(b)) => {
                a.to_bits() == b.to_bits() || a.is_nan() && b.is_nan()
            }
            (a, b) => a.is_strictly_equal(b),
        }),
        "Object.keys" | "Object.values" | "Object.entries" => {
            if first.is_nullish() {
                return Err(Throws);
            }
            let entries = own_entries(first).into_iter().filter_map(|(key, value)| {
                let Key::String(key) = key else { return None };
                Some(match path {
                    "Object.keys" => Value::String(key),
                    "Object.values" => value,
                    _ => Value::array(vec![Value::String(key), value]),
                })
            });
            Value::array(entries.collect())
        }
        "Object.prototype.valueOf" => this.clone(),
        "Object.prototype.toString" => Value::String(object_text(this)?),
        "Function.prototype.toString" => {
            let Value::Builtin(path) = this else { return Err(Throws) };
            if !BUILTINS[path].is_function {
                return Err(Throws);
            }
            let name = text_of(&property_of(this, &name("name"))?)?;
            Value::String(format!("function {name}() {{ [native code] }}"))
        }
        "isPrototypeOf" => {
            if !first.is_object() {
                return Ok(Value::Boolean(false));
            }
            if this.is_nullish() {
                return Err(Throws);
            }
            let mut prototype = first.prototype();
            // The prototype that `{ __proto__: … }` sets is another object
            if matches!(first, Value::Object(entries) if entries.iter().any(|(key, _)| *key == Key::Prototype))
            {
                return Err(Unknown);
            }
            while !prototype.is_empty()
                && !matches!(this, Value::Builtin(path) if *path == prototype)
            {
                prototype = BUILTINS[prototype].prototype;
            }
            Value::Boolean(!prototype.is_empty())
        }
        "Date" => Value::String(date_text(now())),
        "Date.parse" => Value::Number(parse_date(&first_text()?)),
        "BigInt" => match to_primitive(first, "number")? {
            #[expect(clippy::float_cmp, reason = "only whole numbers convert")]
            Value::Number(number) if number.trunc() == number && number.is_finite() => {
                big_from(number).into()
            }
            Value::BigInt(digits) => Value::BigInt(digits),
            Value::Boolean(value) => BigInt::from(u8::from(value)).into(),
            Value::String(text) => text.as_str().string_to_big_int().ok_or(Throws)?.into(),
            _ => return Err(Throws),
        },
        "RegExp" | "new RegExp" => {
            let (source, own_flags) = match first {
                Value::Undefined => (String::new(), String::new()),
                Value::RegExp(source, flags) => (source.clone(), flags.clone()),
                value => (text_of(value)?, String::new()),
            };
            match argument(1) {
                Value::Undefined => regexp(&source, &own_flags)?,
                flags => regexp(&source, &text_of(flags)?)?,
            }
        }
        "Symbol.for" => Value::Symbol(Symbol { description: first_text()?, is_registered: true }),
        "Symbol.keyFor" => match first {
            Value::Symbol(symbol) if symbol.is_registered => Value::text(&symbol.description),
            Value::Symbol(_) => Value::Undefined,
            _ => return Err(Throws),
        },
        "parseInt" => Value::Number(parse_int(&first_text()?, number_of(argument(1))?.to_int_32())),
        "parseFloat" => Value::Number(parse_float(&first_text()?)),
        "isNaN" => Value::Boolean(number_of(first)?.is_nan()),
        "isFinite" => Value::Boolean(number_of(first)?.is_finite()),
        "Number.isNaN" => Value::Boolean(matches!(first, Value::Number(number) if number.is_nan())),
        "Number.isFinite" => {
            Value::Boolean(matches!(first, Value::Number(number) if number.is_finite()))
        }
        "Array.isArray" => {
            Value::Boolean(matches!(first, Value::Array(_) | Value::Builtin("Array.prototype")))
        }
        "Array.of" => Value::array(arguments.to_vec()),
        "String.fromCharCode" => {
            let mut units = Vec::new();
            for value in arguments {
                #[expect(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "`ToUint16`"
                )]
                units.push(number_of(value)?.to_int_32() as u16);
            }
            Value::String(from_units(units))
        }
        "String.fromCodePoint" => {
            let mut units = Vec::new();
            for value in arguments {
                let number = number_of(value)?;
                #[expect(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "checked"
                )]
                let code = number as u32;
                #[expect(clippy::float_cmp, reason = "only whole numbers have a character")]
                if f64::from(code) != number || code > 0x10_FFFF {
                    return Err(Throws);
                }
                match char::from_u32(code) {
                    Some(char) => units.extend_from_slice(char.encode_utf16(&mut [0; 2])),
                    None => units.extend(u16::try_from(code)),
                }
            }
            Value::String(from_units(units))
        }
        "String.raw" => {
            let raw = property_of(first, &name("raw"))?;
            let quasis = elements_of(&raw)?;
            let mut text = Value::String(String::new());
            for (index, quasi) in quasis.iter().enumerate() {
                let quasi = quasi.as_ref().unwrap_or(&Value::Undefined);
                text = add(&text, &Value::String(text_of(quasi)?))?;
                if index + 1 < quasis.len()
                    && let Some(value) = arguments.get(index + 1)
                {
                    text = add(&text, &Value::String(text_of(value)?))?;
                }
            }
            text
        }
        "encodeURI" => Value::String(encode(&first_text()?, ";/?:@&=+$,#-_.!~*'()")?),
        "encodeURIComponent" => Value::String(encode(&first_text()?, "-_.!~*'()")?),
        "decodeURI" => Value::String(decode(&first_text()?, ";/?:@&=+$,#")?),
        "decodeURIComponent" => Value::String(decode(&first_text()?, "")?),
        "escape" => Value::String(escape(&first_text()?)),
        "unescape" => Value::String(unescape(&first_text()?)),
        _ => return Err(Unknown),
    })
}

/// `[object Object]`, or another word for some classes.
fn object_text(value: &Value) -> Evaluation<String> {
    let tag = match property_of(value, &Key::Symbol(well_known_symbol("toStringTag"))) {
        Ok(Value::String(tag)) => tag,
        _ => match value {
            Value::Array(_) => "Array".to_string(),
            value if value.type_of() == "function" => "Function".to_string(),
            Value::Object(_) | Value::Builtin(_) => "Object".to_string(),
            _ => return Err(Unknown),
        },
    };
    Ok(format!("[object {tag}]"))
}

fn collection_method(class: &str, method: &str, this: &Value, key: &Value) -> Evaluation {
    let entries: Vec<(&Value, &Value)> = match this {
        Value::Map(entries) if class == "Map" => entries.iter().map(|(a, b)| (a, b)).collect(),
        Value::Set(values) if class == "Set" => values.iter().map(|value| (value, value)).collect(),
        _ => return Err(Throws),
    };
    let found = || entries.iter().find(|(existing, _)| existing.is_same(key));
    let iterator = |values| {
        Value::Iterator(if class == "Map" { "MapIterator" } else { "SetIterator" }, values)
    };
    Ok(match method {
        "has" => Value::Boolean(found().is_some()),
        "get" => found().map_or(Value::Undefined, |(_, value)| (*value).clone()),
        "keys" => iterator(entries.into_iter().map(|(key, _)| key.clone()).collect()),
        "values" => iterator(entries.into_iter().map(|(_, value)| value.clone()).collect()),
        "entries" => iterator(
            entries
                .into_iter()
                .map(|(key, value)| Value::array(vec![key.clone(), value.clone()]))
                .collect(),
        ),
        _ => return Err(Unknown),
    })
}

/// The `String.prototype` methods that the original may call.
fn string_method(method: &str, this: &Value, arguments: &[Value]) -> Evaluation {
    if this.is_nullish() {
        return Err(Throws);
    }
    if method == "toString" {
        return match this {
            Value::String(_) => Ok(this.clone()),
            Value::Boxed(value) if matches!(**value, Value::String(_)) => Ok((**value).clone()),
            Value::Builtin("String.prototype") => Ok(Value::text("")),
            _ => Err(Throws),
        };
    }
    let string = text_of(this)?;
    let units = units(&string);
    let text = |units: &[u16]| Value::String(from_units(units.iter().copied()));
    let (first, second) = (arguments.first(), arguments.get(1));
    let length = units.len();
    #[expect(clippy::cast_possible_wrap, reason = "files are under 4 GiB")]
    let end = length as i64;
    // What `includes` and the like look for
    let search = || -> Evaluation<Vec<u16>> {
        if matches!(first, Some(Value::RegExp(..)))
            && matches!(method, "includes" | "startsWith" | "endsWith")
        {
            return Err(Throws);
        }
        Ok(self::units(&text_of(first.unwrap_or(&Value::Undefined))?))
    };
    let position = |needle: &[u16], from: usize| {
        (from..=length.checked_sub(needle.len())?).find(|&at| units[at..].starts_with(needle))
    };
    let unit_at = |index: i64| usize::try_from(index).ok().and_then(|index| units.get(index));
    Ok(match method {
        "at" => unit_at(relative(integer_of(first, 0)?, length))
            .map_or(Value::Undefined, |unit| text(&[*unit])),
        "charAt" => unit_at(integer_of(first, 0)?).map_or(text(&[]), |unit| text(&[*unit])),
        "charCodeAt" => {
            Value::Number(unit_at(integer_of(first, 0)?).map_or(f64::NAN, |unit| f64::from(*unit)))
        }
        "codePointAt" => {
            let index = integer_of(first, 0)?;
            unit_at(index).map_or(Value::Undefined, |unit| {
                let code = char::decode_utf16(units[clamp(index, length)..].iter().copied()).next();
                Value::Number(match code {
                    Some(Ok(char)) => f64::from(u32::from(char)),
                    _ => f64::from(*unit),
                })
            })
        }
        "concat" => {
            let mut result = Value::String(string);
            for value in arguments {
                result = add(&result, &Value::String(text_of(value)?))?;
            }
            result
        }
        "includes" => {
            let needle = search()?;
            Value::Boolean(position(&needle, clamp(integer_of(second, 0)?, length)).is_some())
        }
        "startsWith" => {
            let needle = search()?;
            Value::Boolean(units[clamp(integer_of(second, 0)?, length)..].starts_with(&needle))
        }
        "endsWith" => {
            let needle = search()?;
            Value::Boolean(units[..clamp(integer_of(second, end)?, length)].ends_with(&needle))
        }
        "indexOf" => {
            let needle = search()?;
            position(&needle, clamp(integer_of(second, 0)?, length))
                .map_or(Value::Number(-1.0), Value::count)
        }
        "lastIndexOf" => {
            let needle = search()?;
            let until = match second {
                Some(value) if !number_of(value)?.is_nan() => clamp(integer_of(second, 0)?, length),
                _ => length,
            };
            length
                .checked_sub(needle.len())
                .and_then(|last| {
                    (0..=last.min(until)).rev().find(|&at| units[at..].starts_with(&needle))
                })
                .map_or(Value::Number(-1.0), Value::count)
        }
        "slice" => {
            let from = clamp(relative(integer_of(first, 0)?, length), length);
            let to = clamp(relative(integer_of(second, end)?, length), length);
            text(&units[from..to.max(from)])
        }
        "substring" => {
            let a = clamp(integer_of(first, 0)?, length);
            let b = clamp(integer_of(second, end)?, length);
            text(&units[a.min(b)..a.max(b)])
        }
        "substr" => {
            let from = clamp(relative(integer_of(first, 0)?, length), length);
            let take = clamp(integer_of(second, end)?, length);
            text(&units[from..(from + take).min(length)])
        }
        "padStart" | "padEnd" => {
            let target = integer_of(first, 0)?;
            let filler = match second {
                None | Some(Value::Undefined) => " ".to_string(),
                Some(value) => text_of(value)?,
            };
            // A huge target would only build a huge string
            if target > 100_000 && !filler.is_empty() {
                return Err(Unknown);
            }
            let missing = usize::try_from(target).unwrap_or(0).saturating_sub(length);
            let padding = self::units(&filler);
            let padding = text(&padding.into_iter().cycle().take(missing).collect::<Vec<_>>());
            let string = Value::String(string);
            return if method == "padStart" {
                add(&padding, &string)
            } else {
                add(&string, &padding)
            };
        }
        "normalize" => {
            let form = match first {
                None | Some(Value::Undefined) => "NFC".to_string(),
                Some(value) => text_of(value)?,
            };
            if !matches!(form.as_str(), "NFC" | "NFD" | "NFKC" | "NFKD") {
                return Err(Throws);
            }
            // Letters of these alphabets, kanji and emoji never join with what is in front
            let is_stable = |char: char| match char {
                '\0'..='\x7F' => true,
                '\u{391}'..='\u{3CE}'
                | '\u{400}'..='\u{482}'
                | '\u{3041}'..='\u{3096}'
                | '\u{30A1}'..='\u{30FA}'
                | '\u{4E00}'..='\u{9FFF}'
                | '\u{AC00}'..='\u{D7A3}'
                | '\u{1F000}'..='\u{1FAFF}' => form == "NFC",
                _ => form == "NFC" && char < '\u{300}' || u32::from(char) >= HALVES,
            };
            if !string.chars().all(is_stable) {
                return Err(Unknown);
            }
            Value::String(string)
        }
        "toLowerCase" => Value::String(string.to_lowercase()),
        "toUpperCase" => Value::String(string.to_uppercase()),
        "trim" => Value::text(string.trim_matches(is_whitespace)),
        "trimStart" | "trimLeft" => Value::text(string.trim_start_matches(is_whitespace)),
        "trimEnd" | "trimRight" => Value::text(string.trim_end_matches(is_whitespace)),
        _ => return Err(Unknown),
    })
}

/// The elements of an array, or of an object that has a `length`.
fn elements_of(value: &Value) -> Evaluation<Vec<Option<Value>>> {
    if let Value::Array(values) = value {
        return Ok(values.clone());
    }
    let length = integer_of(Some(&property_of(value, &name("length"))?), 0)?;
    if length > 10_000 {
        return Err(Unknown);
    }
    let get = |index: i64| property_of(value, &Key::String(index.to_string())).ok();
    Ok((0..length).map(|index| get(index).filter(|value| !value.is_nullish())).collect())
}

/// The `Array.prototype` methods that the original may call.
fn array_method(method: &str, this: &Value, arguments: &[Value]) -> Evaluation {
    let values = elements_of(this)?;
    let (first, second) = (arguments.first(), arguments.get(1));
    let needle = first.unwrap_or(&Value::Undefined);
    let length = values.len();
    #[expect(clippy::cast_possible_wrap, reason = "files are under 4 GiB")]
    let end = length as i64;
    // Only a built-in can be a callback here
    let test = |index: usize| -> Evaluation<bool> {
        let Value::Builtin(path) = needle else { return Err(Throws) };
        let value = values[index].clone().unwrap_or(Value::Undefined);
        let arguments = [value, Value::count(index), this.clone()];
        Ok(call_builtin(path, second.unwrap_or(&Value::Undefined), &arguments)?.is_truthy())
    };
    // The first element with this answer. `every` and `some` leave out holes.
    let find = |answer: bool, with_holes: bool| -> Evaluation<Option<usize>> {
        if needle.type_of() != "function" {
            return Err(Throws);
        }
        for index in 0..length {
            if (with_holes || values[index].is_some()) && test(index)? == answer {
                return Ok(Some(index));
            }
        }
        Ok(None)
    };
    let get = |index: usize| values[index].clone().unwrap_or(Value::Undefined);
    let all = || (0..length).map(get);
    Ok(match method {
        "at" => {
            let index = relative(integer_of(first, 0)?, length);
            usize::try_from(index)
                .ok()
                .filter(|index| *index < length)
                .map_or(Value::Undefined, get)
        }
        "concat" => {
            let mut result = Vec::new();
            for value in std::iter::once(this).chain(arguments) {
                match value {
                    Value::Array(more) => result.extend(more.iter().cloned()),
                    Value::Builtin("Array.prototype") => {}
                    value if std::ptr::eq(value, this) => {
                        result.push(Some(call_builtin(
                            "Object",
                            &Value::Undefined,
                            &[value.clone()],
                        )?));
                    }
                    value => result.push(Some(value.clone())),
                }
            }
            Value::Array(result)
        }
        "join" => match first {
            None | Some(Value::Undefined) => join(&values, ",")?,
            Some(separator) => join(&values, &text_of(separator)?)?,
        },
        "toString" => match property_of(this, &name("join"))? {
            Value::Builtin("Array.prototype.join") => join(&values, ",")?,
            Value::Builtin(path) if BUILTINS[path].is_function => call_builtin(path, this, &[])?,
            _ => Value::String(object_text(this)?),
        },
        "slice" => {
            let from = clamp(relative(integer_of(first, 0)?, length), length);
            let to = clamp(relative(integer_of(second, end)?, length), length);
            Value::Array(values[from..to.max(from)].to_vec())
        }
        // An empty array does not look at where to start
        "includes" if length == 0 => Value::Boolean(false),
        "indexOf" | "lastIndexOf" if length == 0 => Value::Number(-1.0),
        "includes" | "indexOf" => {
            let from = clamp(relative(integer_of(second, 0)?, length), length);
            // `indexOf` leaves out holes
            let found = (from..length).find(|&index| {
                if method == "includes" {
                    get(index).is_same(needle)
                } else {
                    values[index].as_ref().is_some_and(|value| value.is_strictly_equal(needle))
                }
            });
            if method == "includes" {
                Value::Boolean(found.is_some())
            } else {
                found.map_or(Value::Number(-1.0), Value::count)
            }
        }
        "lastIndexOf" => {
            // A second argument that is `undefined` means zero here
            let from = match second {
                Some(value) => {
                    relative(integer_of(Some(&Value::Number(number_of(value)?)), 0)?, length)
                }
                None => end - 1,
            };
            (0..length)
                .rev()
                .filter(|&index| i64::try_from(index).is_ok_and(|index| index <= from))
                .find(|&index| {
                    values[index].as_ref().is_some_and(|value| value.is_strictly_equal(needle))
                })
                .map_or(Value::Number(-1.0), Value::count)
        }
        "flat" => {
            let mut result = Vec::new();
            flatten(&values, integer_of(first, 1)?, &mut result);
            Value::Array(result)
        }
        "filter" => {
            // Fails for something that is no function
            find(true, false)?;
            let mut result = Vec::new();
            for index in 0..length {
                if values[index].is_some() && test(index)? {
                    result.push(values[index].clone());
                }
            }
            Value::Array(result)
        }
        "every" => Value::Boolean(find(false, false)?.is_none()),
        "some" => Value::Boolean(find(true, false)?.is_some()),
        "find" => find(true, true)?.map_or(Value::Undefined, get),
        "findIndex" => find(true, true)?.map_or(Value::Number(-1.0), Value::count),
        "keys" => Value::Iterator("ArrayIterator", (0..length).map(Value::count).collect()),
        "values" => Value::Iterator("ArrayIterator", all().collect()),
        "entries" => Value::Iterator(
            "ArrayIterator",
            all()
                .enumerate()
                .map(|(index, value)| Value::array(vec![Value::count(index), value]))
                .collect(),
        ),
        _ => return Err(Unknown),
    })
}

/// `Array.prototype.flat`, which leaves out holes.
fn flatten(values: &[Option<Value>], depth: i64, result: &mut Vec<Option<Value>>) {
    for value in values.iter().flatten() {
        match value {
            Value::Array(inner) if depth > 0 => flatten(inner, depth - 1, result),
            Value::Builtin("Array.prototype") if depth > 0 => {}
            value => result.push(Some(value.clone())),
        }
    }
}

/// The `Math` functions, all but `random`.
fn math(name: &str, arguments: &[Value]) -> Evaluation<f64> {
    // More arguments than a function takes are not read
    let taken = match name {
        "max" | "min" | "hypot" => arguments.len(),
        "atan2" | "imul" | "pow" => 2,
        _ => 1,
    };
    let numbers = arguments.iter().take(taken).map(number_of).collect::<Evaluation<Vec<_>>>()?;
    let x = numbers.first().copied().unwrap_or(f64::NAN);
    let y = numbers.get(1).copied().unwrap_or(f64::NAN);
    // `max` and `min` tell 0 from -0
    let extreme = |start: f64, order: Ordering| {
        numbers.iter().fold(start, |best, number| {
            if best.is_nan() || number.is_nan() {
                f64::NAN
            } else if number.total_cmp(&best) == order {
                *number
            } else {
                best
            }
        })
    };
    Ok(match name {
        "abs" => x.abs(),
        "acos" => x.acos(),
        "acosh" => x.acosh(),
        "asin" => x.asin(),
        "asinh" => x.asinh(),
        "atan" => x.atan(),
        "atanh" => x.atanh(),
        "atan2" => x.atan2(y),
        "cbrt" => x.cbrt(),
        "ceil" => x.ceil(),
        "clz32" => f64::from(x.to_int_32().leading_zeros()),
        "cos" => x.cos(),
        "cosh" => x.cosh(),
        "exp" => x.exp(),
        "expm1" => x.exp_m1(),
        "floor" => x.floor(),
        #[expect(clippy::cast_possible_truncation, reason = "this is what `fround` does")]
        "fround" => f64::from(x as f32),
        "f16round" => {
            if x.abs() >= 65520.0 {
                f64::INFINITY.copysign(x)
            } else {
                // The distance between two such numbers near `x`, which have 11 bits
                let step = x.abs().log2().floor().max(-14.0).exp2() / 1024.0;
                if x == 0.0 { x } else { ((x / step).round_ties_even() * step).copysign(x) }
            }
        }
        "hypot" => {
            let largest =
                numbers.iter().fold(0.0, |largest: f64, number| largest.max(number.abs()));
            if largest.is_infinite() || largest == 0.0 && !numbers.iter().any(|n| n.is_nan()) {
                largest
            } else {
                // Kahan summation, like V8
                let (mut sum, mut compensation) = (0.0, 0.0);
                for number in &numbers {
                    let summand = (number / largest).powi(2) - compensation;
                    let next: f64 = sum + summand;
                    compensation = (next - sum) - summand;
                    sum = next;
                }
                sum.sqrt() * largest
            }
        }
        "imul" => f64::from(x.to_int_32().wrapping_mul(y.to_int_32())),
        "log" => x.ln(),
        "log1p" => x.ln_1p(),
        "log10" => x.log10(),
        "log2" => x.log2(),
        "max" => extreme(f64::NEG_INFINITY, Ordering::Greater),
        "min" => extreme(f64::INFINITY, Ordering::Less),
        "pow" => power(x, y),
        // Halves go up
        "round" => {
            let down = x.floor();
            (if x - down >= 0.5 { x.ceil() } else { down }).copysign(x)
        }
        "sign" => {
            if x == 0.0 || x.is_nan() {
                x
            } else {
                x.signum()
            }
        }
        "sin" => x.sin(),
        "sinh" => x.sinh(),
        "sqrt" => x.sqrt(),
        "tan" => x.tan(),
        "tanh" => x.tanh(),
        "trunc" => x.trunc(),
        _ => return Err(Unknown),
    })
}

/// `parseInt`.
fn parse_int(string: &str, mut radix: i32) -> f64 {
    let string = string.trim_start_matches(is_whitespace);
    let (sign, mut string) = match string.strip_prefix('-') {
        Some(rest) => (-1.0, rest),
        None => (1.0, string.strip_prefix('+').unwrap_or(string)),
    };
    if matches!(radix, 0 | 16)
        && let Some(rest) = string.strip_prefix("0x").or_else(|| string.strip_prefix("0X"))
    {
        (radix, string) = (16, rest);
    }
    let radix = u32::try_from(if radix == 0 { 10 } else { radix }).unwrap_or(0);
    if !(2..=36).contains(&radix) {
        return f64::NAN;
    }
    let end = string.find(|char: char| !char.is_digit(radix)).unwrap_or(string.len());
    if end == 0 {
        return f64::NAN;
    }
    // Through a `BigInt`, because adding up digits rounds more than once
    let number = BigInt::parse_bytes(&string.as_bytes()[..end], radix).unwrap_or_default();
    sign * number.to_string().parse::<f64>().unwrap_or(f64::NAN)
}

/// `parseFloat`.
fn parse_float(string: &str) -> f64 {
    let string = string.trim_start_matches(is_whitespace);
    let unsigned = string.strip_prefix(['+', '-']).unwrap_or(string);
    if unsigned.starts_with("Infinity") {
        return if string.starts_with('-') { f64::NEG_INFINITY } else { f64::INFINITY };
    }
    // The longest start that reads as a decimal number
    let end = string
        .find(|char: char| !(char.is_ascii_digit() || "+-.eE".contains(char)))
        .unwrap_or(string.len());
    (1..=end).rev().find_map(|end| string[..end].parse().ok()).unwrap_or(f64::NAN)
}

/// `encodeURI` and `encodeURIComponent`, which differ in what they keep.
fn encode(string: &str, keep: &str) -> Evaluation<String> {
    let mut result = String::new();
    for char in string.chars() {
        if u32::from(char) >= HALVES {
            return Err(Throws);
        }
        if char.is_ascii_alphanumeric() || keep.contains(char) {
            result.push(char);
        } else {
            for byte in char.encode_utf8(&mut [0; 4]).bytes() {
                let _ = write!(result, "%{byte:02X}");
            }
        }
    }
    Ok(result)
}

/// `decodeURI` and `decodeURIComponent`.
fn decode(string: &str, reserved: &str) -> Evaluation<String> {
    let mut bytes = Vec::new();
    let mut rest = string.as_bytes();
    while let Some((&byte, after)) = rest.split_first() {
        if byte != b'%' {
            bytes.push(byte);
            rest = after;
            continue;
        }
        let digits = after.get(..2).ok_or(Throws)?;
        let hex =
            |digit: u8| char::from(digit).to_digit(16).and_then(|digit| u8::try_from(digit).ok());
        let decoded = hex(digits[0]).ok_or(Throws)? * 16 + hex(digits[1]).ok_or(Throws)?;
        if decoded.is_ascii() && reserved.as_bytes().contains(&decoded) {
            bytes.extend_from_slice(&rest[..3]);
        } else {
            bytes.push(decoded);
        }
        rest = &after[2..];
    }
    String::from_utf8(bytes).map_err(|_| Throws)
}

/// The old global `escape`.
fn escape(string: &str) -> String {
    let mut result = String::new();
    for unit in units(string) {
        let _ = match u8::try_from(unit) {
            Ok(byte) if byte.is_ascii_alphanumeric() || b"@*_+-./".contains(&byte) => {
                result.push(char::from(byte));
                continue;
            }
            Ok(byte) => write!(result, "%{byte:02X}"),
            Err(_) => write!(result, "%u{unit:04X}"),
        };
    }
    result
}

/// The old global `unescape`.
fn unescape(string: &str) -> String {
    let units = units(string);
    let hex = |digits: &[u16]| {
        digits.iter().try_fold(0, |value, digit| {
            Some(value * 16 + char::from_u32(u32::from(*digit))?.to_digit(16)?)
        })
    };
    let mut result = Vec::new();
    let mut at = 0;
    while let Some(&unit) = units.get(at) {
        let (start, length) =
            if units.get(at + 1) == Some(&u16::from(b'u')) { (at + 2, 4) } else { (at + 1, 2) };
        let escaped = units.get(start..start + length).filter(|_| unit == u16::from(b'%'));
        if let Some(value) = escaped.and_then(hex).and_then(|value| u16::try_from(value).ok()) {
            result.push(value);
            at = start + length;
        } else {
            result.push(unit);
            at += 1;
        }
    }
    from_units(result)
}

// #endregion

// #region Text of numbers

/// The `Number.prototype` methods that the original may call.
fn format_number(method: &str, number: f64, argument: &Value) -> Evaluation<String> {
    let is_missing = matches!(argument, Value::Undefined);
    let places = integer_of(Some(argument), 0)?;
    if method == "toString" {
        return match if is_missing { 10 } else { places } {
            10 => Ok(number.to_js_string()),
            // V8 fills up the digits that such a number is not exact enough for in its own way
            2..=36 if (9_007_199_254_740_992.0..f64::INFINITY).contains(&number.abs()) => {
                Err(Unknown)
            }
            radix @ 2..=36 => Ok(in_radix(number, u32::try_from(radix).unwrap_or(10))),
            _ => Err(Throws),
        };
    }
    let check = |minimum: i64| {
        usize::try_from(places).ok().filter(|_| (minimum..=100).contains(&places)).ok_or(Throws)
    };
    let sign = if number < 0.0 { "-" } else { "" };
    let magnitude = number.abs();
    let text = match method {
        "toFixed" => {
            let places = check(0)?;
            if number.is_nan() || magnitude >= 1e21 {
                return Ok(number.to_js_string());
            }
            fixed(magnitude, places)
        }
        "toExponential" | "toPrecision" if !number.is_finite() => return Ok(number.to_js_string()),
        "toExponential" if is_missing => {
            let text = format!("{magnitude:e}");
            if text.contains("e-") { text } else { text.replacen('e', "e+", 1) }
        }
        "toExponential" => {
            let places = check(0)?;
            let (digits, exponent) = rounded_digits(magnitude, |_| places + 1);
            exponential(&digits, exponent)
        }
        "toPrecision" if is_missing => return Ok(number.to_js_string()),
        "toPrecision" => {
            let precision = check(1)?;
            let (digits, exponent) = rounded_digits(magnitude, |_| precision);
            match usize::try_from(exponent) {
                Ok(exponent) if exponent < precision => fixed(magnitude, precision - 1 - exponent),
                Err(_) if exponent >= -6 => {
                    let zeros = usize::try_from(-exponent).unwrap_or(0) - 1;
                    format!("0.{}{digits}", "0".repeat(zeros))
                }
                _ => exponential(&digits, exponent),
            }
        }
        _ => return Err(Unknown),
    };
    Ok(format!("{sign}{text}"))
}

/// The first decimal digits of a number, rounded with halves up, and the exponent of the first.
///
/// @param count - How many digits to keep, from the exponent.
fn rounded_digits(number: f64, count: impl Fn(i32) -> usize) -> (String, i32) {
    // Enough places to be exact
    let exact = format!("{number:.1100e}");
    let (digits, exponent) = exact.split_once('e').unwrap_or((&exact, "0"));
    let digits = digits.replacen('.', "", 1);
    let mut exponent: i32 = exponent.parse().unwrap_or(0);
    let count = count(exponent);
    let mut kept = digits[..count].to_string();
    if digits.as_bytes()[count] >= b'5' {
        // Only the digits before a run of nines stay
        let stay = kept.trim_end_matches('9').len();
        let zeros = "0".repeat(count - stay);
        kept.truncate(stay);
        match kept.pop() {
            Some(last) => kept.push(char::from_u32(u32::from(last) + 1).unwrap_or(last)),
            None => {
                kept.push('1');
                exponent += 1;
            }
        }
        kept.push_str(&zeros);
    }
    // One more digit after `99` became `100`. `toFixed` adds the zero itself.
    kept.truncate(count.max(1));
    (kept, exponent)
}

/// `toFixed` for a number that is not negative.
fn fixed(number: f64, places: usize) -> String {
    if number == 0.0 {
        return if places == 0 { "0".to_string() } else { format!("0.{}", "0".repeat(places)) };
    }
    let wide = i32::try_from(places).unwrap_or(0) + 1;
    let mut is_too_small = false;
    // A number such as 0.001 has no digit before that place
    let (digits, exponent) = if format!("{number:e}")
        .split_once('e')
        .and_then(|(_, exponent)| exponent.parse::<i32>().ok())
        .is_some_and(|exponent| exponent + wide < 0)
    {
        is_too_small = true;
        (String::new(), 0)
    } else {
        rounded_digits(number, |exponent| usize::try_from(exponent + wide).unwrap_or(0))
    };
    let is_zero = is_too_small || (exponent + wide <= 0);
    let mut all = String::new();
    if is_zero {
        all.push('0');
    } else if exponent < 0 {
        all.push_str(&"0".repeat(usize::try_from(-exponent).unwrap_or(0)));
        all.push_str(&digits);
    } else {
        all.push_str(&digits);
    }
    let whole = if is_zero { 1 } else { usize::try_from(exponent.max(0)).unwrap_or(0) + 1 };
    while all.len() < whole + places {
        all.push('0');
    }
    if places > 0 {
        all.insert(whole, '.');
    }
    all
}

/// `1.5e+3` from the digits and the exponent.
fn exponential(digits: &str, exponent: i32) -> String {
    let (first, rest) = digits.split_at(1);
    let point = if rest.is_empty() { "" } else { "." };
    let sign = if exponent < 0 { '-' } else { '+' };
    format!("{first}{point}{rest}e{sign}{}", exponent.abs())
}

/// `toString(radix)`, which follows `DoubleToRadixCString` of V8.
fn in_radix(number: f64, radix: u32) -> String {
    if !number.is_finite() {
        return number.to_js_string();
    }
    let digit = |value: u32| char::from_digit(value, radix).unwrap_or('0');
    let base = f64::from(radix);
    let value = number.abs();
    let mut whole = value.floor();
    let mut fraction = value - whole;
    // Half the distance to the next number
    let mut delta = (0.5 * (value.next_up() - value)).max(0.0_f64.next_up());
    let mut places: Vec<u32> = Vec::new();
    if fraction >= delta {
        loop {
            fraction *= base;
            delta *= base;
            #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "below 36")]
            let place = fraction as u32;
            places.push(place);
            fraction -= f64::from(place);
            #[expect(clippy::float_cmp, reason = "V8 rounds a half to even")]
            let is_up = fraction > 0.5 || (fraction == 0.5 && place % 2 == 1);
            if is_up && fraction + delta > 1.0 {
                // Round up, which can go on to the place before
                while let Some(place) = places.pop() {
                    if place + 1 < radix {
                        places.push(place + 1);
                        break;
                    }
                }
                if places.is_empty() {
                    whole += 1.0;
                }
                break;
            }
            if fraction < delta {
                break;
            }
        }
    }
    let mut reversed = String::new();
    loop {
        let rest = whole % base;
        #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "below 36")]
        reversed.push(digit(rest as u32));
        whole = (whole - rest) / base;
        if whole <= 0.0 {
            break;
        }
    }
    let sign = if number < 0.0 { "-" } else { "" };
    let mut text: String = sign.chars().chain(reversed.chars().rev()).collect();
    if !places.is_empty() {
        text.push('.');
        text.extend(places.into_iter().map(digit));
    }
    text
}

// #endregion

// #region Dates

const DAY: f64 = 86_400_000.0;

#[expect(clippy::cast_precision_loss, reason = "a time in milliseconds is small")]
fn now() -> f64 {
    let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    since.map_or(0.0, |since| since.as_millis() as f64)
}

/// A time that is too far away, or not a number, is no date.
fn time_clip(time: f64) -> f64 {
    if time.abs() <= 8.64e15 { time.trunc() + 0.0 } else { f64::NAN }
}

/// Days from 1970 to the first day of a month. A month can be outside of the year.
fn days_to_month(year: f64, month: f64) -> f64 {
    let (year, month) = (year + (month / 12.0).floor(), month.rem_euclid(12.0));
    // Years that start in March have their extra day at the end
    let (year, month) = if month < 2.0 { (year - 1.0, month + 10.0) } else { (year, month - 2.0) };
    let leap_days = (year / 4.0).floor() - (year / 100.0).floor() + (year / 400.0).floor();
    365.0 * year + leap_days + ((153.0 * month + 2.0) / 5.0).floor() - 719_468.0
}

/// `new Date(year, month, …)`.
fn date_from_parts(arguments: &[Value]) -> Evaluation<f64> {
    let mut parts = [f64::NAN, f64::NAN, 1.0, 0.0, 0.0, 0.0, 0.0];
    for (part, argument) in parts.iter_mut().zip(arguments) {
        *part = number_of(argument)?.trunc();
    }
    let [mut year, month, day, hours, minutes, seconds, milliseconds] = parts;
    if (0.0..=99.0).contains(&year) {
        year += 1900.0;
    }
    let days = days_to_month(year, month) + day - 1.0;
    let time = ((hours * 60.0 + minutes) * 60.0 + seconds) * 1000.0 + milliseconds;
    Ok(time_clip(days * DAY + time))
}

/// A part of a text with a date, as the scanner of V8 cuts it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DateToken {
    Number {
        value: i32,
        length: usize,
    },
    /// One of `:`, `-`, `+`, `.` and `)`.
    Symbol(char),
    Month(i32),
    /// `AM` or `PM`, by the hours to add.
    HalfDay(i32),
    /// Hours from UTC, and whether it is the letter `Z`.
    Zone(i32, bool),
    /// The letter `T`.
    Time,
    Word,
    Space,
    Other,
}

fn date_tokens(text: &str) -> Vec<DateToken> {
    const MONTHS: [&str; 12] =
        ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];
    let mut tokens = Vec::new();
    let mut rest = text;
    while let Some(first) = rest.chars().next() {
        let is_in_word = |char: char| char >= 'A' && !is_whitespace(char);
        let mut depth = 0;
        let length = match first {
            '0'..='9' => rest.find(|char: char| !char.is_ascii_digit()),
            _ if is_whitespace(first) => rest.find(|char| !is_whitespace(char)),
            _ if is_in_word(first) => rest.find(|char| !is_in_word(char)),
            // Text in parentheses is a comment
            '(' => rest
                .find(|char| {
                    depth += i32::from(char == '(') - i32::from(char == ')');
                    depth == 0
                })
                .map(|end| end + 1),
            _ => Some(first.len_utf8()),
        }
        .unwrap_or(rest.len());
        let (part, after) = rest.split_at(length);
        rest = after;
        tokens.push(match first {
            '0'..='9' => {
                // Digits after the ninth do not count
                let digits = part.trim_start_matches('0');
                let value = digits[..digits.len().min(9)].parse().unwrap_or(0);
                DateToken::Number { value, length }
            }
            ':' | '-' | '+' | '.' | ')' => DateToken::Symbol(first),
            _ if is_whitespace(first) => DateToken::Space,
            _ if is_in_word(first) => {
                let word = part.to_ascii_lowercase();
                let month = word
                    .get(..3)
                    .and_then(|start| MONTHS.iter().position(|month| *month == start))
                    .and_then(|month| i32::try_from(month).ok());
                match word.as_str() {
                    _ if month.is_some() => DateToken::Month(month.unwrap_or(0) + 1),
                    "am" => DateToken::HalfDay(0),
                    "pm" => DateToken::HalfDay(12),
                    "z" => DateToken::Zone(0, true),
                    "ut" | "utc" | "gmt" => DateToken::Zone(0, false),
                    "edt" => DateToken::Zone(-4, false),
                    "cdt" | "est" => DateToken::Zone(-5, false),
                    "cst" | "mdt" => DateToken::Zone(-6, false),
                    "mst" | "pdt" => DateToken::Zone(-7, false),
                    "pst" => DateToken::Zone(-8, false),
                    "t" => DateToken::Time,
                    _ => DateToken::Word,
                }
            }
            _ => DateToken::Other,
        });
    }
    tokens
}

/// `DateParser` of V8, which reads ISO 8601 first and then nearly everything else.
#[derive(Default)]
struct DateParser {
    tokens: std::vec::IntoIter<DateToken>,
    /// Up to three numbers for the day, the month and the year.
    day: SmallVec<i32, 3>,
    named_month: Option<i32>,
    is_iso: bool,
    /// Hour, minute, second and millisecond.
    time: SmallVec<i32, 4>,
    half_day: Option<i32>,
    zone_sign: Option<i32>,
    zone_hour: Option<i32>,
    zone_minute: Option<i32>,
}

/// `Date.parse`.
fn parse_date(text: &str) -> f64 {
    let tokens = date_tokens(text).into_iter();
    DateParser { tokens, ..DateParser::default() }.parse().unwrap_or(f64::NAN)
}

impl DateParser {
    fn peek(&self) -> Option<DateToken> {
        self.tokens.as_slice().first().copied()
    }

    fn skip(&mut self, symbol: char) -> bool {
        let is_symbol = self.peek() == Some(DateToken::Symbol(symbol));
        if is_symbol {
            self.tokens.next();
        }
        is_symbol
    }

    /// Takes a number of this many digits that is not over the maximum.
    fn fixed(&mut self, digits: usize, minimum: i32, maximum: i32) -> Option<i32> {
        match self.peek() {
            Some(DateToken::Number { value, length })
                if length == digits && (minimum..=maximum).contains(&value) =>
            {
                self.tokens.next();
                Some(value)
            }
            _ => None,
        }
    }

    fn set_zone(&mut self, sign: i32, hour: i32, minute: Option<i32>) {
        (self.zone_sign, self.zone_hour, self.zone_minute) = (Some(sign), Some(hour), minute);
    }

    /// Reads the format of ISO 8601 from the start.
    ///
    /// @returns `Err` if no parser can read the rest, else the token to go on with.
    fn parse_iso(&mut self) -> Result<Option<DateToken>, ()> {
        let first = self.peek();
        if let Some(sign @ DateToken::Symbol('+' | '-')) = first {
            self.tokens.next();
            let is_negative = sign == DateToken::Symbol('-');
            let Some(DateToken::Number { value, length: 6 }) = self.peek() else {
                return Ok(Some(sign));
            };
            self.tokens.next();
            if is_negative && value == 0 {
                return Ok(Some(sign));
            }
            self.day.push(if is_negative { -value } else { value });
        } else {
            let Some(year) = self.fixed(4, 0, 9999) else { return Ok(self.tokens.next()) };
            self.day.push(year);
        }
        for maximum in [12, 31] {
            if !self.skip('-') {
                break;
            }
            let Some(part) = self.fixed(2, 1, maximum) else { return Ok(self.tokens.next()) };
            self.day.push(part);
        }
        if self.peek() == Some(DateToken::Time) {
            self.tokens.next();
            self.parse_iso_time().ok_or(())?;
        } else if self.peek().is_some() {
            return Ok(self.tokens.next());
        } else {
            self.set_zone(1, 0, Some(0));
        }
        self.is_iso = true;
        Ok(None)
    }

    fn parse_iso_time(&mut self) -> Option<()> {
        let hour = self.fixed(2, 0, 24)?;
        // 24:00 is the only time with this hour
        let maximum = if hour == 24 { 0 } else { 59 };
        self.time.push(hour);
        self.skip(':').then_some(())?;
        let minute = self.fixed(2, 0, maximum)?;
        self.time.push(minute);
        if self.skip(':') {
            let second = self.fixed(2, 0, maximum)?;
            self.time.push(second);
            if self.skip('.') {
                let fraction = milliseconds(self.tokens.next()?)?;
                (hour < 24 || fraction == 0).then_some(())?;
                self.time.push(fraction);
            }
        }
        match self.tokens.next() {
            None => return Some(()),
            Some(DateToken::Zone(_, true)) => self.set_zone(1, 0, Some(0)),
            Some(DateToken::Symbol(sign @ ('+' | '-'))) => {
                let (hour, minute) = if let Some(both) = self.fixed(4, 0, 2359) {
                    (both / 100, both % 100)
                } else {
                    let hour = self.fixed(2, 0, 23)?;
                    self.skip(':').then_some(())?;
                    (hour, self.fixed(2, 0, 59)?)
                };
                (minute < 60).then_some(())?;
                self.set_zone(if sign == '-' { -1 } else { 1 }, hour, Some(minute));
            }
            _ => return None,
        }
        self.peek().is_none().then_some(())
    }

    fn parse(mut self) -> Option<f64> {
        let mut next = self.parse_iso().ok()?;
        let mut has_number = !self.day.is_empty();
        while let Some(token) = next {
            match token {
                DateToken::Number { value, .. } => {
                    has_number = true;
                    self.parse_number(value)?;
                }
                DateToken::HalfDay(hours) if !self.time.is_empty() => self.half_day = Some(hours),
                DateToken::Month(month) => {
                    self.named_month = Some(month);
                    self.skip('-');
                }
                DateToken::Zone(hours, _) if has_number => {
                    self.set_zone(if hours < 0 { -1 } else { 1 }, hours.abs(), Some(0));
                }
                DateToken::HalfDay(_) | DateToken::Zone(..) | DateToken::Time | DateToken::Word => {
                    // Other words only stand in front, and apart from the number
                    if has_number || matches!(self.peek(), Some(DateToken::Number { .. })) {
                        return None;
                    }
                }
                DateToken::Symbol(sign @ ('+' | '-'))
                    if !self.time.is_empty()
                        || (self.zone_hour == Some(0) && self.zone_minute == Some(0)) =>
                {
                    has_number = true;
                    let (value, length) = match self.peek() {
                        Some(DateToken::Number { value, length }) => {
                            self.tokens.next();
                            (value, length)
                        }
                        _ => (0, 0),
                    };
                    let sign = if sign == '-' { -1 } else { 1 };
                    match length {
                        _ if self.peek() == Some(DateToken::Symbol(':')) => {
                            self.set_zone(sign, value, None);
                        }
                        1 | 2 => self.set_zone(sign, value, Some(0)),
                        3 | 4 => self.set_zone(sign, value / 100, Some(value % 100)),
                        _ => return None,
                    }
                }
                DateToken::Symbol('+' | '-' | ')') if has_number => return None,
                _ => {}
            }
            next = self.tokens.next();
        }
        self.finish()
    }

    /// A number outside of the ISO format.
    fn parse_number(&mut self, value: i32) -> Option<()> {
        let is_next_time = match self.time.len() {
            1 | 2 => value < 60,
            3 => value < 1000,
            _ => false,
        };
        if self.skip(':') {
            if self.skip(':') {
                self.time.is_empty().then_some(())?;
                self.time.extend([value, 0]);
            } else {
                (self.time.len() < 4).then_some(())?;
                self.time.push(value);
                self.skip('.');
            }
        } else if is_next_time && self.skip('.') {
            self.time.push(value);
            let fraction = milliseconds(self.tokens.next()?)?;
            if self.time.len() < 4 {
                self.time.push(fraction);
            }
            self.time.resize(4, 0);
        } else if self.zone_hour.is_some() && self.zone_minute.is_none() && value < 60 {
            self.zone_minute = Some(value);
        } else if is_next_time {
            self.time.push(value);
            self.time.resize(4, 0);
            let is_end = matches!(
                self.peek(),
                None | Some(
                    DateToken::Space | DateToken::Zone(_, true) | DateToken::Symbol('+' | '-')
                )
            );
            is_end.then_some(())?;
        } else {
            (self.day.len() < 3).then_some(())?;
            self.day.push(value);
            self.skip('-');
        }
        Some(())
    }

    /// Puts the parts together, if they are in range.
    fn finish(mut self) -> Option<f64> {
        (!self.day.is_empty()).then_some(())?;
        let is_single = self.day.len() == 1;
        self.day.resize(3, 1);
        let is_day = |value: i32| (1..=31).contains(&value);
        let [first, second, third] = self.day[..] else { return None };
        let (mut year, month, day) = match self.named_month {
            None if self.is_iso || !is_day(first) => (first, second, third),
            None => (third, first, second),
            Some(month) if is_single => (second, month, first),
            Some(month) if !is_day(first) => (first, month, second),
            Some(month) => (second, month, first),
        };
        if !self.is_iso {
            year += match year {
                0..=49 => 2000,
                50..=99 => 1900,
                _ => 0,
            };
        }
        self.time.resize(4, 0);
        let [mut hour, minute, second, fraction] = self.time[..] else { return None };
        if let Some(hours) = self.half_day {
            (hour <= 12).then_some(())?;
            hour = hour % 12 + hours;
        }
        let is_in_range = hour < 24 && minute < 60 && second < 60 && fraction < 1000;
        let is_midnight = (hour, minute, second, fraction) == (24, 0, 0, 0);
        ((1..=12).contains(&month) && is_day(day) && (is_in_range || is_midnight)).then_some(())?;
        let offset = self.zone_sign.unwrap_or(1)
            * (self.zone_hour.unwrap_or(0) * 60 + self.zone_minute.unwrap_or(0));
        let days = days_to_month(f64::from(year), f64::from(month - 1)) + f64::from(day - 1);
        let minutes = f64::from(hour * 60 + minute) - f64::from(offset);
        Some(time_clip(
            days * DAY + (minutes * 60.0 + f64::from(second)) * 1000.0 + f64::from(fraction),
        ))
    }
}

/// The digits after the point of a second, as three of them.
fn milliseconds(token: DateToken) -> Option<i32> {
    let DateToken::Number { value, length } = token else { return None };
    let length = u32::try_from(length.min(9)).ok()?;
    Some(if length < 3 { value * 10_i32.pow(3 - length) } else { value / 10_i32.pow(length - 3) })
}

/// `String(date)`.
fn date_text(time: f64) -> String {
    const DAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    const MONTHS: [&str; 12] =
        ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    if time.is_nan() {
        return "Invalid Date".to_string();
    }
    let days = (time / DAY).floor();
    let seconds = (time.rem_euclid(DAY) / 1000.0).floor() + 0.0;
    // Close to the right year, then step to it
    let mut year = 1970.0 + (days / 365.2425).floor();
    while days_to_month(year, 0.0) > days {
        year -= 1.0;
    }
    while days_to_month(year + 1.0, 0.0) <= days {
        year += 1.0;
    }
    let (month, name) = MONTHS
        .iter()
        .enumerate()
        .map(|(month, name)| {
            (days_to_month(year, f64::from(u8::try_from(month).unwrap_or(0))), name)
        })
        .rfind(|(start, _)| *start <= days)
        .unwrap_or((days, &"Jan"));
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "below 7")]
    let weekday = DAYS[days.rem_euclid(7.0) as usize];
    let sign = if year < 0.0 { "-" } else { "" };
    let year = format!("{sign}{:04}", year.abs());
    format!(
        "{weekday} {name} {:02} {year} {:02}:{:02}:{:02} GMT+0000 (Coordinated Universal Time)",
        days - month + 1.0,
        (seconds / 3600.0).floor(),
        (seconds / 60.0).floor() % 60.0,
        seconds % 60.0,
    )
}

// #endregion

// #region Comparison with the original

#[cfg(any(test, feature = "eslint_parity_cases"))]
impl Value {
    /// The text that `describe` in `static-value.mjs` makes of the same value.
    pub fn describe(&self) -> String {
        // JSON writes half an emoji as an escape
        let quote = |text: &str| {
            let mut quoted = serde_json::to_string(text).unwrap_or_default();
            for char in text.chars().filter(|char| u32::from(*char) >= HALVES) {
                let half = 0xD800 + u32::from(char) - HALVES;
                quoted = quoted.replace(char, &format!("\\u{half:x}"));
            }
            quoted
        };
        let all =
            |values: &[Self]| values.iter().map(Self::describe).collect::<Vec<_>>().join(", ");
        match self {
            Self::Number(number) if *number == 0.0 && number.is_sign_negative() => "-0".to_string(),
            Self::BigInt(digits) => format!("{digits}n"),
            Self::RegExp(..) => format!("RegExp({})", quote(&to_string(self).unwrap_or_default())),
            Self::String(text) => quote(text),
            Self::Symbol(symbol) => format!("Symbol({})", quote(&symbol.description)),
            Self::Array(values) => {
                let values: Vec<_> = values
                    .iter()
                    .map(|value| value.as_ref().map_or_else(|| "hole".to_string(), Self::describe))
                    .collect();
                format!("[{}]", values.join(", "))
            }
            Self::Object(entries) => {
                let describe_key = |key: &Key| match key {
                    Key::String(name) => quote(name),
                    Key::Symbol(symbol) => format!("Symbol({})", quote(&symbol.description)),
                    Key::Prototype => "__proto__".to_string(),
                };
                let (mut first, rest): (Vec<_>, Vec<_>) =
                    entries.iter().partition(|(key, _)| *key == Key::Prototype);
                let (symbols, names): (Vec<_>, Vec<_>) =
                    rest.into_iter().partition(|(key, _)| matches!(key, Key::Symbol(_)));
                first.extend(names);
                first.extend(symbols);
                let entries: Vec<_> = first
                    .into_iter()
                    .map(|(key, value)| format!("{}: {}", describe_key(key), value.describe()))
                    .collect();
                format!("{{{}}}", entries.join(", "))
            }
            Self::Map(entries) => {
                let entries: Vec<_> = entries
                    .iter()
                    .map(|(key, value)| format!("{}, {}", key.describe(), value.describe()))
                    .collect();
                format!("Map({})", entries.join("; "))
            }
            Self::Set(values) => format!("Set({})", all(values)),
            Self::Date(time) => format!("Date({})", time.to_js_string()),
            Self::Boxed(value) => format!("Object({})", value.describe()),
            Self::Iterator(class, values) => format!("{class}({})", all(values)),
            Self::Builtin(path) => (*path).to_string(),
            _ => to_string(self).unwrap_or_default(),
        }
    }
}

#[test]
fn values_are_the_ones_of_the_original() {
    #[derive(serde::Deserialize)]
    struct Case {
        code: String,
        value: String,
    }
    for line in include_str!("../static_value/cases.jsonl").lines() {
        let case: Case = serde_json::from_str(line).unwrap();
        let value = crate::eslint_parity::case::describe_static_value(&case.code);
        assert_eq!(value, case.value, "{}", case.code);
    }
}

// #endregion
