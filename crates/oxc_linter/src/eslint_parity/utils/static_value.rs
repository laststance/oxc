//! A port of `getStaticValue` from `@eslint-community/eslint-utils`, which reads the value of an
//! expression through constants, operators and built-in calls, without running the code.
//!
//! `node tasks/eslint_parity/library-ports.mjs static_value` compares it with the original on generated
//! expressions. What it does not know has no value here:
//! - functions that the original does not call itself, as a callback or as `toString`
//! - the digits of a number from 2 ** 53 on in another radix than 10
//! - huge values, such as `2n ** 40000n`, and programs that take 100,000 steps
//!
//! The local time counts as UTC.

use cow_utils::CowUtils;

use std::{borrow::Cow, cell::Cell, cmp::Ordering, fmt::Write as _, sync::LazyLock};

use icu_normalizer::{ComposingNormalizerBorrowed, DecomposingNormalizerBorrowed};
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
use oxc_syntax::number::ToJsString;

use super::{
    ecma_regex::{EcmaRegex, regex_source},
    js_date::{date_from_parts, date_text, now, parse_date, time_clip},
    js_number::{format_number, parse_float, parse_int},
    js_text::{from_units, half_of, js_text, js_trim, units},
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
    /// Half an emoji, which UTF-8 cannot hold, is one of the characters that [`half_of`] knows.
    String(String),
    Symbol(Symbol),
    /// `None` is a hole.
    Array(Vec<Option<Value>>),
    Object(Vec<(Key, Value)>),
    /// Source, flags and the literal, if there is one. The original reads the same object from a literal each time.
    RegExp(String, String, Option<NodeId>),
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

pub type Evaluation<T = Value> = Result<T, Stop>;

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

    /// `===`. Two objects are never equal, since each evaluation makes a new one, except for a literal such as `/a/`.
    pub fn is_strictly_equal(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Undefined, Self::Undefined) | (Self::Null, Self::Null) => true,
            (Self::Boolean(a), Self::Boolean(b)) => a == b,
            #[expect(clippy::float_cmp, reason = "this is JavaScript `===`")]
            (Self::Number(a), Self::Number(b)) => a == b,
            (Self::BigInt(a), Self::BigInt(b)) | (Self::String(a), Self::String(b)) => a == b,
            (Self::Symbol(a), Self::Symbol(b)) => a == b,
            (Self::Builtin(a), Self::Builtin(b)) => a == b,
            (Self::RegExp(.., Some(a)), Self::RegExp(.., Some(b))) => a == b,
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
/// @returns `None` if there is none, and an error for a getter.
fn builtin_property(mut path: &'static str, key: &Key) -> Option<Evaluation> {
    let name = match key {
        Key::String(name) => Cow::Borrowed(name.as_str()),
        Key::Symbol(symbol) if !symbol.is_registered => {
            Cow::Owned(symbol.description.cow_replacen("Symbol.", "@@", 1).into_owned())
        }
        _ => return None,
    };
    while let Some(object) = BUILTINS.get(path) {
        let Some((name, value)) = object.properties.get_key_value(name.as_ref()) else {
            path = object.prototype;
            continue;
        };
        return Some(match value.as_bytes().first() {
            Some(b'!') => Err(Unknown),
            Some(b'#') => Ok(Value::Number(value[1..].parse().unwrap_or(f64::NAN))),
            Some(b'"') => Ok(Value::text(value.trim_matches('"'))),
            Some(b'@') => Ok(Value::Symbol(well_known_symbol(&value[2..]))),
            Some(_) => Ok(Value::Builtin(value)),
            // The function has the path of the property
            None => {
                let path = format!("{path}.{name}");
                let known = BUILTINS.get_key_value(path.as_str());
                known.map(|(path, _)| Value::Builtin(path)).ok_or(Unknown)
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
        let has_getters = match prototype {
            Value::Map(_) | Value::Set(_) => true,
            Value::RegExp(..) => *key != name("lastIndex"),
            _ => false,
        };
        return if prototype.is_nullish() {
            Ok(Value::Undefined)
        } else if has_getters && own_property(prototype, key).is_some() {
            // Such a getter only works on a regular expression, a map or a set itself
            Err(Throws)
        } else {
            property_of(prototype, key)
        };
    }
    let start = if let Value::Builtin(path) = value { path } else { value.prototype() };
    match builtin_property(start, key) {
        None => Ok(Value::Undefined),
        // The original reads each getter of a primitive value
        Some(Err(_)) if !value.is_object() && *key == name("__proto__") => {
            Ok(Value::Builtin(value.prototype()))
        }
        Some(found) => found,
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
        Value::RegExp(source, flags, _) => Some(match name.as_str() {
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

/// Whether an object has the `__proto__` of `Object.prototype`. With the prototype `null`, that is a usual name.
fn has_prototype_setter(entries: &[(Key, Value)]) -> bool {
    match entries.first() {
        Some((Key::Prototype, Value::Null)) => false,
        Some((Key::Prototype, Value::Object(entries))) => has_prototype_setter(entries),
        _ => true,
    }
}

/// Whether an object with this prototype cannot get a property, because the prototype allows no change of it, such as
/// of the `length` of a function.
fn is_read_only(prototype: &Value, key: &Key) -> bool {
    match prototype {
        Value::Null => false,
        Value::Object(entries) => {
            !entries.iter().any(|(own, _)| own == key)
                && matches!(entries.first(), Some((Key::Prototype, next)) if is_read_only(next, key))
        }
        _ => match property_of(prototype, key) {
            Ok(Value::Undefined) => false,
            Ok(Value::Builtin(_)) => {
                *key == name("prototype")
                    || ["hasInstance", "toPrimitive", "unscopables"]
                        .iter()
                        .any(|symbol| *key == Key::Symbol(well_known_symbol(symbol)))
            }
            // Everything in an array can change, and `lastIndex` of a regular expression
            _ => match prototype {
                Value::Array(_) => false,
                Value::RegExp(..) => *key != name("lastIndex"),
                _ => true,
            },
        },
    }
}

/// `object[key] = value` for an object literal.
fn assign(entries: &mut Vec<(Key, Value)>, key: Key, value: Value) -> Evaluation<()> {
    let key = if key == name("__proto__") && has_prototype_setter(entries) {
        // It sets the prototype, or does nothing for a primitive value
        if !value.is_object() && !matches!(value, Value::Null) {
            return Ok(());
        }
        Key::Prototype
    } else {
        key
    };
    if let Some((Key::Prototype, prototype)) = entries.first()
        && key != Key::Prototype
        && is_read_only(prototype, &key)
    {
        return Err(Throws);
    }
    let index_of = |key: &Key| if let Key::String(name) = key { array_index(name) } else { None };
    let at = match index_of(&key) {
        // Indexes come behind the prototype and in front of the names, in order
        Some(index) => entries.partition_point(|(other, _)| {
            *other == Key::Prototype || index_of(other).is_some_and(|other| other < index)
        }),
        None if key == Key::Prototype => 0,
        None => entries.iter().position(|(other, _)| *other == key).unwrap_or(entries.len()),
    };
    match entries.get_mut(at) {
        Some((existing, old)) if *existing == key => *old = value,
        _ => entries.insert(at, (key, value)),
    }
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

/// Whether an array is among the prototypes of an object, as in `{ __proto__: [] }`. Its iterator works for the object.
fn inherits_from_array(value: &Value) -> bool {
    match value {
        Value::Array(_) | Value::Builtin("Array.prototype") => true,
        Value::Object(entries) => {
            let own = |wanted: &Key| entries.iter().find(|(key, _)| key == wanted);
            own(&Key::Symbol(well_known_symbol("iterator"))).is_none()
                && own(&Key::Prototype).is_some_and(|(_, it)| inherits_from_array(it))
        }
        _ => false,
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
        Value::Object(_) if inherits_from_array(value) => (0..length_of(value)?)
            .map(|index| property_of(value, &name(&index.to_string())))
            .collect::<Result<_, _>>()?,
        // An object with an iterator of its own calls a function that is not known here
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
    evaluate(node, true, ctx)
}

/// `getStaticValue(node)` without a scope, which does not know the value of any name.
pub fn static_value_without_names<'a>(
    expression: &'a Expression<'a>,
    ctx: &LintContext<'a>,
) -> Option<Value> {
    evaluate(AstKind::from_expression(expression), false, ctx)
}

fn evaluate<'a>(node: AstKind<'a>, knows_names: bool, ctx: &LintContext<'a>) -> Option<Value> {
    let start = node.node_id();
    let mut evaluator = Evaluator {
        ctx,
        start,
        knows_names,
        variables: SmallVec::new(),
        steps_left: 100_000,
        depth: 0,
    };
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
    /// Whether the original gets a scope to look names up in.
    knows_names: bool,
    /// Variables whose value is being read.
    variables: SmallVec<VariableIndex, 4>,
    steps_left: u32,
    depth: u32,
}

impl<'a> Evaluator<'a, '_> {
    /// Entry of every step, which bounds depth and work.
    fn evaluate_node(&mut self, node: AstKind<'a>) -> Evaluation<Evaluated> {
        self.steps_left = self.steps_left.checked_sub(1).ok_or(Throws)?;
        // At about this depth, the original fills the stack of Node and catches the error
        if self.depth >= 2_000 {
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
            AstKind::StringLiteral(it) => Value::String(js_text(it.value).into_owned()),
            AstKind::NumericLiteral(it) => Value::Number(it.value),
            AstKind::BooleanLiteral(it) => Value::Boolean(it.value),
            AstKind::NullLiteral(_) => Value::Null,
            AstKind::BigIntLiteral(it) => Value::BigInt(it.value.to_string()),
            AstKind::RegExpLiteral(it) => {
                match regexp(&it.regex.pattern.text, &it.regex.flags.to_inline_string())? {
                    Value::RegExp(source, flags, _) => {
                        Value::RegExp(source, flags, Some(it.node_id()))
                    }
                    value => value,
                }
            }
            AstKind::TemplateLiteral(it) => {
                let mut text = Value::String(String::new());
                for (index, quasi) in it.quasis.iter().enumerate() {
                    let cooked =
                        Value::String(js_text(quasi.value.cooked.ok_or(Unknown)?).into_owned());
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
        if !self.knows_names {
            return Err(Unknown);
        }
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
                AstKind::UpdateExpression(_) => return Ok(true),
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
            PropertyKey::StaticStringLiteral(it) => Key::String(js_text(it.value).into_owned()),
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
fn to_primitive(value: &Value, hint: &str) -> Evaluation<Value> {
    Ok(match value {
        Value::Array(values) => join(values, ",")?,
        Value::RegExp(source, flags, _) => Value::String(format!("/{source}/{flags}")),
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
        // An object can have a date as its prototype. The original calls this function for an operator only
        if path == "Date.prototype.@@toPrimitive" {
            return call_conversions(value, if hint == "number" { hint } else { "string" });
        }
        let result = call_builtin(path, value, &[Value::text(hint)])?;
        return if result.is_object() { Err(Throws) } else { Ok(result) };
    }
    call_conversions(value, hint)
}

/// `OrdinaryToPrimitive` of the specification.
fn call_conversions(value: &Value, hint: &str) -> Evaluation {
    let names = if hint == "string" { ["toString", "valueOf"] } else { ["valueOf", "toString"] };
    for method in names {
        if let Value::Builtin(path) = property_of(value, &name(method))?
            && BUILTINS[path].is_function
            // It gives a function, which is no primitive value
            && path != "Function"
        {
            let result = call_builtin(path, value, &[])?;
            if !result.is_object() {
                return Ok(result);
            }
        }
    }
    Err(Throws)
}

/// `Number(value)`, or `None` if it throws or nobody knows the number.
pub fn to_number(value: &Value) -> Option<f64> {
    number_of(value).ok()
}

/// The number that an operator makes of a value.
pub fn number_of(value: &Value) -> Evaluation<f64> {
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
    if right.chars().next().and_then(half_of).is_some() {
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
    if exponent.is_nan() || (matches!(base, 1.0 | -1.0) && exponent.is_infinite()) {
        return f64::NAN;
    }
    base.powf(exponent)
}

fn big_arithmetic(operator: BinaryOperator, a: BigInt, b: BigInt) -> Evaluation {
    use BinaryOperator as Op;
    // Huge results would take long, and nothing reads them
    let small = |value: &BigInt| i16::try_from(value).ok();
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
            match u16::try_from(shift) {
                Ok(left) => a << left,
                Err(_) => a >> shift.unsigned_abs(),
            }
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
pub fn integer_of(value: Option<&Value>, default: i64) -> Evaluation<i64> {
    Ok(match value {
        None | Some(Value::Undefined) => default,
        // `NaN` becomes zero
        Some(value) => number_of(value)?.clamp(-1e15, 1e15) as i64,
    })
}

/// A place in a list, limited to it.
fn clamp(index: i64, length: usize) -> usize {
    usize::try_from(index).unwrap_or(0).min(length)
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
    Ok(Value::RegExp(regex_source(source), flags.into_iter().collect(), None))
}

/// Calls a built-in that the original allows.
fn call_builtin(path: &'static str, this: &Value, arguments: &[Value]) -> Evaluation {
    thread_local! {
        static DEPTH: Cell<u32> = const { Cell::new(0) };
    }
    // `String({ toString: "".trim })` calls itself without end
    if DEPTH.get() >= 40 {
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
        let inner = if let Value::Boxed(value) = this { value } else { this };
        let number = match inner {
            Value::Number(number) => *number,
            Value::Builtin("Number.prototype") => 0.0,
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
        "Object.prototype.valueOf" => match this {
            Value::Undefined | Value::Null => return Err(Throws),
            value if value.is_object() => value.clone(),
            value => Value::Boxed(Box::new(value.clone())),
        },
        "Object.prototype.toString" => Value::String(object_text(this)),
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
                Value::RegExp(source, flags, _) => (source.clone(), flags.clone()),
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
///
/// Only an object shows this text. For other values the original has more words, but there it is only
/// the answer of a callback, which counts as true.
fn object_text(value: &Value) -> String {
    match property_of(value, &Key::Symbol(well_known_symbol("toStringTag"))) {
        Ok(Value::String(tag)) => format!("[object {tag}]"),
        _ => "[object Object]".to_string(),
    }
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
            let target = usize::try_from(integer_of(first, 0)?).unwrap_or(0);
            if target <= length {
                return Ok(Value::String(string));
            }
            let filler = match second {
                None | Some(Value::Undefined) => " ".to_string(),
                Some(value) => text_of(value)?,
            };
            if filler.is_empty() {
                return Ok(Value::String(string));
            }
            // A huge target would only build a huge string
            if target > 1 << 20 {
                return Err(Unknown);
            }
            let missing = target - length;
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
            let normalized = match form.as_str() {
                "NFC" => ComposingNormalizerBorrowed::new_nfc().normalize(&string),
                "NFD" => DecomposingNormalizerBorrowed::new_nfd().normalize(&string),
                "NFKC" => ComposingNormalizerBorrowed::new_nfkc().normalize(&string),
                "NFKD" => DecomposingNormalizerBorrowed::new_nfkd().normalize(&string),
                _ => return Err(Throws),
            };
            Value::text(&normalized)
        }
        "toLowerCase" => Value::String(string.cow_to_lowercase().into_owned()),
        "toUpperCase" => Value::String(string.cow_to_uppercase().into_owned()),
        "trim" => Value::text(js_trim(&string)),
        "trimStart" | "trimLeft" => Value::text(string.trim_start_matches(is_whitespace)),
        "trimEnd" | "trimRight" => Value::text(string.trim_end_matches(is_whitespace)),
        _ => return Err(Unknown),
    })
}

/// The `length` of an object that stands for a list. A very long one counts as not known.
fn length_of(value: &Value) -> Evaluation<u16> {
    let length = integer_of(Some(&property_of(value, &name("length"))?), 0)?;
    u16::try_from(length.max(0)).map_err(|_| Unknown)
}

/// The elements of an array, or of an object that has a `length`.
fn elements_of(value: &Value) -> Evaluation<Vec<Option<Value>>> {
    if let Value::Array(values) = value {
        return Ok(values.clone());
    }
    let length = length_of(value)?;
    let get = |index: u16| property_of(value, &Key::String(index.to_string())).ok();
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
        // These give a new array or symbol, which counts as true
        if matches!(*path, "Array" | "Symbol") {
            return Ok(true);
        }
        let value = values[index].clone().unwrap_or(Value::Undefined);
        let arguments = [value, Value::count(index), this.clone()];
        let this = second.unwrap_or(&Value::Undefined);
        // The original only calls these three as a callback
        match (*path, if let Value::Boxed(value) = this { value } else { this }) {
            ("String.prototype.valueOf", inner @ Value::String(_))
            | ("Number.prototype.valueOf", inner @ Value::Number(_))
            | ("Boolean.prototype.valueOf", inner @ Value::Boolean(_)) => Ok(inner.is_truthy()),
            _ => Ok(call_builtin(path, this, &arguments)?.is_truthy()),
        }
    };
    // The first element with this answer. `every` and `some` leave out holes.
    let find = |answer: bool, with_holes: bool| -> Evaluation<Option<usize>> {
        if needle.type_of() != "function" {
            return Err(Throws);
        }
        for (index, value) in values.iter().enumerate() {
            if (with_holes || value.is_some()) && test(index)? == answer {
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
            Value::Builtin(path) if BUILTINS[path].is_function => call_builtin(path, this, &[])?,
            _ => Value::String(object_text(this)),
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
                None => end,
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
            for (index, value) in values.iter().enumerate() {
                if value.is_some() && test(index)? {
                    result.push(value.clone());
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
                    #[expect(clippy::suboptimal_flops, reason = "V8 rounds after each step")]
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

/// `encodeURI` and `encodeURIComponent`, which differ in what they keep.
fn encode(string: &str, keep: &str) -> Evaluation<String> {
    let mut result = String::new();
    for char in string.chars() {
        if half_of(char).is_some() {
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

// #region Comparison with the original

#[cfg(any(test, feature = "eslint_parity_cases"))]
impl Value {
    /// The text that `describe` in `library-ports/static_value.mjs` makes of the same value.
    pub fn describe(&self) -> String {
        // JSON writes half an emoji as an escape
        let quote = |text: &str| {
            let mut quoted = serde_json::to_string(text).unwrap_or_default();
            for (char, half) in text.chars().filter_map(|char| Some((char, half_of(char)?))) {
                quoted = quoted.cow_replace(char, &format!("\\u{half:x}")).into_owned();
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
fn test() {
    crate::eslint_parity::port_cases::test("static_value");
}

// #endregion
