//! A port of `getStaticValue` from `@eslint-community/eslint-utils`, which the
//! `@eslint-react/eslint-plugin` originals use to read values through constants, operators and
//! built-in calls.
//!
//! Not ported: methods of `Map`, `Set` and `Date`. Code that needs them has no static value here.

use std::borrow::Cow;

use oxc_ast::{
    AstKind,
    ast::{
        Argument, ArrayExpressionElement, BinaryOperator, BindingPattern, CallExpression,
        ChainElement, Expression, IdentifierReference, LogicalOperator, ObjectPropertyKind,
        PropertyKey, UnaryOperator, VariableDeclarationKind,
    },
};
use oxc_ecmascript::StringToNumber;
use oxc_semantic::{NodeId, ScopeId, SymbolId};
use oxc_span::GetSpan;
use oxc_str::Ident;
use oxc_syntax::number::ToJsString;

use crate::{config::GlobalValue, context::LintContext, eslint_parity::source_code::is_whitespace};

/// A JavaScript value that is known without running the code.
#[derive(Debug, Clone)]
pub enum Value {
    Undefined,
    Null,
    Boolean(bool),
    Number(f64),
    /// Digits in base 10.
    BigInt(String),
    String(String),
    Array(Vec<Value>),
    Object(Vec<(String, Value)>),
    RegExp(String, String),
    /// A built-in object or function, named by its path, like `String.prototype.trim`.
    Builtin(Cow<'static, str>),
    /// An object that no rule can look into, such as a `new Map()`.
    Opaque,
}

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
            (Self::Builtin(a), Self::Builtin(b)) => a == b,
            _ => false,
        }
    }

    /// `value == null`, which stops an optional chain and drives `??`.
    fn is_nullish(&self) -> bool {
        matches!(self, Self::Undefined | Self::Null)
    }

    /// What `typeof value === "object" && value !== null` says.
    fn is_object(&self) -> bool {
        match self {
            Self::Array(_) | Self::Object(_) | Self::RegExp(..) | Self::Opaque => true,
            Self::Builtin(path) => matches!(path.as_ref(), "Math" | "JSON" | "Reflect"),
            _ => false,
        }
    }
}

struct Evaluated {
    value: Value,
    /// An optional chain stopped early.
    optional: bool,
}

/// Wraps a value that no optional chain cut short. The evaluator arms return through it.
fn known(value: Value) -> Option<Evaluated> {
    Some(Evaluated { value, optional: false })
}

const STOPPED_CHAIN: Evaluated = Evaluated { value: Value::Undefined, optional: true };

/// Globals that `getStaticValue` reads.
const BUILTIN_NAMES: [&str; 46] = [
    "Array",
    "ArrayBuffer",
    "BigInt",
    "BigInt64Array",
    "BigUint64Array",
    "Boolean",
    "DataView",
    "Date",
    "decodeURI",
    "decodeURIComponent",
    "encodeURI",
    "encodeURIComponent",
    "escape",
    "Float32Array",
    "Float64Array",
    "Function",
    "Infinity",
    "Int16Array",
    "Int32Array",
    "Int8Array",
    "isFinite",
    "isNaN",
    "isPrototypeOf",
    "JSON",
    "Map",
    "Math",
    "NaN",
    "Number",
    "Object",
    "parseFloat",
    "parseInt",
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
    "undefined",
    "unescape",
    "WeakMap",
    "WeakSet",
];

/// Evaluates one expression the way the original's `getStaticValue` does.
///
/// Rules call it for attribute values, computed keys and listener options.
///
/// @returns `None` if the value is not known.
pub fn static_value<'a>(expression: &'a Expression<'a>, ctx: &LintContext<'a>) -> Option<Value> {
    static_node_value(AstKind::from_expression(expression), ctx)
}

/// [`static_value`] for a node. The web API rules call it for the parts they compare.
pub fn static_node_value<'a>(node: AstKind<'a>, ctx: &LintContext<'a>) -> Option<Value> {
    Evaluator { ctx, steps: 0, depth: 0 }.evaluate_node(node).map(|result| result.value)
}

struct Evaluator<'a, 'c> {
    ctx: &'c LintContext<'a>,
    steps: u32,
    depth: u32,
}

impl<'a> Evaluator<'a, '_> {
    /// [`Self::evaluate_node`] for an expression.
    fn evaluate(&mut self, expression: &'a Expression<'a>) -> Option<Evaluated> {
        self.evaluate_node(AstKind::from_expression(expression))
    }

    /// Entry of every step, which bounds depth and work so that cycles end.
    fn evaluate_node(&mut self, node: AstKind<'a>) -> Option<Evaluated> {
        // `const a = a;` recurses without end. The original catches the stack overflow.
        self.steps += 1;
        if self.steps > 10_000 || self.depth > 64 {
            return None;
        }
        self.depth += 1;
        let result = self.evaluate_inner(node);
        self.depth -= 1;
        result
    }

    /// The value of an expression without the optional chain flag. Most arms call it.
    fn value(&mut self, expression: &'a Expression<'a>) -> Option<Value> {
        self.evaluate(expression).map(|result| result.value)
    }

    /// One arm per node type, like the `operations` table of the original.
    fn evaluate_inner(&mut self, node: AstKind<'a>) -> Option<Evaluated> {
        match node {
            AstKind::ParenthesizedExpression(it) => self.evaluate(&it.expression),
            AstKind::TSAsExpression(it) => self.evaluate(&it.expression),
            AstKind::TSSatisfiesExpression(it) => self.evaluate(&it.expression),
            AstKind::TSTypeAssertion(it) => self.evaluate(&it.expression),
            AstKind::TSNonNullExpression(it) => self.evaluate(&it.expression),
            AstKind::TSInstantiationExpression(it) => self.evaluate(&it.expression),
            AstKind::StringLiteral(it) => known(Value::String(it.value.display().to_string())),
            AstKind::NumericLiteral(it) => known(Value::Number(it.value)),
            AstKind::BooleanLiteral(it) => known(Value::Boolean(it.value)),
            AstKind::NullLiteral(_) => known(Value::Null),
            AstKind::BigIntLiteral(it) => known(Value::BigInt(it.value.to_string())),
            AstKind::RegExpLiteral(it) => known(Value::RegExp(
                it.regex.pattern.text.to_string(),
                it.regex.flags.to_inline_string().to_string(),
            )),
            AstKind::TemplateLiteral(it) => {
                let values =
                    it.expressions.iter().map(|e| self.value(e)).collect::<Option<Vec<_>>>()?;
                let mut text = String::new();
                for (index, quasi) in it.quasis.iter().enumerate() {
                    text.push_str(&quasi.value.cooked?.display().to_string());
                    if let Some(value) = values.get(index) {
                        text.push_str(&to_string(value)?);
                    }
                }
                known(Value::String(text))
            }
            AstKind::TaggedTemplateExpression(it) => {
                let tag = self.value(&it.tag)?;
                let values = it
                    .quasi
                    .expressions
                    .iter()
                    .map(|e| self.value(e))
                    .collect::<Option<Vec<_>>>()?;
                // `String.raw` is the only tag the original runs
                let Value::Builtin(path) = tag else { return None };
                if path != "String.raw" {
                    return None;
                }
                let mut text = String::new();
                for (index, quasi) in it.quasi.quasis.iter().enumerate() {
                    text.push_str(quasi.value.raw.as_str());
                    if let Some(value) = values.get(index) {
                        text.push_str(&to_string(value)?);
                    }
                }
                known(Value::String(text))
            }
            AstKind::IdentifierReference(it) => self.identifier(it).and_then(known),
            AstKind::ArrayExpression(it) => {
                let mut values = Vec::new();
                for element in &it.elements {
                    match element {
                        ArrayExpressionElement::Elision(_) => values.push(Value::Undefined),
                        ArrayExpressionElement::SpreadElement(spread) => {
                            values.extend(iterate(self.value(&spread.argument)?)?);
                        }
                        _ => values.push(self.value(element.to_expression())?),
                    }
                }
                known(Value::Array(values))
            }
            AstKind::ObjectExpression(it) => {
                let mut entries: Vec<(String, Value)> = Vec::new();
                for property in &it.properties {
                    match property {
                        ObjectPropertyKind::ObjectProperty(property) => {
                            let key = self.property_key(&property.key)?;
                            let value = self.value(&property.value)?;
                            assign(&mut entries, key, value);
                        }
                        // A getter or setter has another kind, and a method has no static value
                        ObjectPropertyKind::MethodProperty(_) => return None,
                        ObjectPropertyKind::SpreadProperty(spread) => {
                            match self.value(&spread.argument)? {
                                Value::Object(spread) => {
                                    for (key, value) in spread {
                                        assign(&mut entries, key, value);
                                    }
                                }
                                Value::Array(values) => {
                                    for (index, value) in values.into_iter().enumerate() {
                                        assign(&mut entries, index.to_string(), value);
                                    }
                                }
                                Value::String(string) => {
                                    for (index, char) in string.chars().enumerate() {
                                        let value = Value::String(char.to_string());
                                        assign(&mut entries, index.to_string(), value);
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                }
                known(Value::Object(entries))
            }
            AstKind::AssignmentExpression(it) => {
                if it.operator.is_assign() {
                    self.evaluate(&it.right)
                } else {
                    None
                }
            }
            AstKind::SequenceExpression(it) => self.evaluate(it.expressions.last()?),
            AstKind::ConditionalExpression(it) => {
                let test = self.value(&it.test)?;
                self.evaluate(if test.is_truthy() { &it.consequent } else { &it.alternate })
            }
            AstKind::LogicalExpression(it) => {
                let left = self.evaluate(&it.left)?;
                let stops = match it.operator {
                    LogicalOperator::Or => left.value.is_truthy(),
                    LogicalOperator::And => !left.value.is_truthy(),
                    LogicalOperator::Coalesce => !left.value.is_nullish(),
                };
                if stops { Some(left) } else { self.evaluate(&it.right) }
            }
            AstKind::UnaryExpression(it) => {
                if it.operator == UnaryOperator::Delete {
                    return None;
                }
                if it.operator == UnaryOperator::Void {
                    return known(Value::Undefined);
                }
                let value = self.value(&it.argument)?;
                known(match it.operator {
                    UnaryOperator::UnaryNegation => match value {
                        Value::BigInt(digits) => Value::BigInt(match digits.strip_prefix('-') {
                            Some(digits) => digits.to_string(),
                            None if digits == "0" => digits,
                            None => format!("-{digits}"),
                        }),
                        value => Value::Number(-to_number(&value)?),
                    },
                    UnaryOperator::UnaryPlus => Value::Number(to_number(&value)?),
                    UnaryOperator::LogicalNot => Value::Boolean(!value.is_truthy()),
                    UnaryOperator::BitwiseNot => {
                        Value::Number(f64::from(!to_int32(to_number(&value)?)))
                    }
                    UnaryOperator::Typeof => Value::String(type_of(&value).to_string()),
                    UnaryOperator::Delete | UnaryOperator::Void => return None,
                })
            }
            AstKind::BinaryExpression(it) => {
                if matches!(it.operator, BinaryOperator::In | BinaryOperator::Instanceof) {
                    return None;
                }
                let left = self.value(&it.left)?;
                let right = self.value(&it.right)?;
                binary(it.operator, &left, &right).and_then(known)
            }
            AstKind::ChainExpression(it) => {
                let element = match &it.expression {
                    ChainElement::CallExpression(it) => AstKind::CallExpression(it),
                    ChainElement::TSNonNullExpression(it) => AstKind::TSNonNullExpression(it),
                    ChainElement::ComputedMemberExpression(it) => {
                        AstKind::ComputedMemberExpression(it)
                    }
                    ChainElement::StaticMemberExpression(it) => AstKind::StaticMemberExpression(it),
                    ChainElement::PrivateFieldExpression(it) => AstKind::PrivateFieldExpression(it),
                };
                // Past the chain, a stop is a plain `undefined`
                known(self.evaluate_node(element)?.value)
            }
            AstKind::ComputedMemberExpression(_) | AstKind::StaticMemberExpression(_) => {
                self.member(node)
            }
            AstKind::CallExpression(it) => self.call(it),
            AstKind::NewExpression(it) => {
                let callee = self.value(&it.callee)?;
                let arguments = self.arguments(&it.arguments)?;
                let Value::Builtin(path) = callee else { return None };
                known(match path.as_ref() {
                    "RegExp" => call_builtin("RegExp", None, &arguments)?,
                    "Object" => match arguments.first() {
                        Some(value) if value.is_object() => value.clone(),
                        _ => Value::Opaque,
                    },
                    "String" | "Number" | "Boolean" | "Date" | "Map" | "Set" => Value::Opaque,
                    _ => return None,
                })
            }
            _ => None,
        }
    }

    /// Looks a name up from its own scope. `evaluate_inner` calls it.
    fn identifier(&mut self, identifier: &'a IdentifierReference<'a>) -> Option<Value> {
        let scope = self.ctx.nodes().get_node(identifier.node_id.get()).scope_id();
        self.variable(&identifier.name, scope)
    }

    /// The value of the variable that `name` means in `scope`.
    fn variable(&mut self, name: &str, scope: ScopeId) -> Option<Value> {
        let Some(symbol) = self.ctx.scoping().find_binding(scope, Ident::from(name)) else {
            let is_off = self.ctx.get_global_variable_value(name) == Some(GlobalValue::Off);
            if is_off || !BUILTIN_NAMES.contains(&name) {
                return None;
            }
            return Some(match name {
                "undefined" => Value::Undefined,
                "NaN" => Value::Number(f64::NAN),
                "Infinity" => Value::Number(f64::INFINITY),
                _ => Value::Builtin(Cow::Owned(name.to_string())),
            });
        };
        let scoping = self.ctx.scoping();
        // Only a variable with one definition can be a constant
        if !scoping.symbol_redeclarations(symbol).is_empty() {
            return None;
        }
        let nodes = self.ctx.nodes();
        let node = nodes.get_node(scoping.symbol_declaration(symbol));
        let AstKind::VariableDeclarator(declarator) = node.kind() else { return None };
        let AstKind::VariableDeclaration(declaration) = nodes.parent_kind(node.id()) else {
            return None;
        };
        let is_written =
            || scoping.get_resolved_references(symbol).any(oxc_semantic::Reference::is_write);
        if declaration.kind != VariableDeclarationKind::Const
            && (declarator.init.is_none() || is_written())
        {
            return None;
        }
        let BindingPattern::BindingIdentifier(_) = declarator.id else { return None };
        let value = self.value(declarator.init.as_ref()?)?;
        if value.is_object() && self.has_mutation(symbol) {
            return None;
        }
        Some(value)
    }

    /// Whether some code changes a property of the object that `symbol` holds.
    fn has_mutation(&mut self, symbol: SymbolId) -> bool {
        const MUTATING: [&str; 9] =
            ["copyWithin", "fill", "pop", "push", "reverse", "shift", "sort", "splice", "unshift"];
        let ctx = self.ctx;
        let references: Vec<NodeId> = ctx
            .scoping()
            .get_resolved_references(symbol)
            .map(oxc_semantic::Reference::node_id)
            .collect();
        for reference in references {
            let mut node = ctx.nodes().get_node(reference);
            let parent_of = |id: NodeId| {
                let mut parent = ctx.nodes().parent_node(id);
                while matches!(parent.kind(), AstKind::ParenthesizedExpression(_)) {
                    parent = ctx.nodes().parent_node(parent.id());
                }
                parent
            };
            let mut parent = parent_of(node.id());
            // Walk to the top of `a.b.c`
            while parent.kind().as_member_expression_kind().is_some() {
                node = parent;
                parent = parent_of(node.id());
            }
            let span = node.kind().span();
            match parent.kind() {
                AstKind::AssignmentExpression(it) if it.left.span() == span => return true,
                AstKind::UpdateExpression(it) if it.argument.span() == span => return true,
                AstKind::CallExpression(it)
                    if it.callee.without_parentheses().span() == span
                        && it.callee.without_parentheses().as_member_expression().is_some() =>
                {
                    let member = AstKind::from_expression(it.callee.without_parentheses());
                    let name = self.member_name(member);
                    if name.is_some_and(|name| MUTATING.contains(&name.as_str())) {
                        return true;
                    }
                }
                _ => {}
            }
        }
        false
    }

    /// The key that an object literal writes. The `ObjectExpression` arm calls it.
    fn property_key(&mut self, key: &'a PropertyKey<'a>) -> Option<String> {
        match key {
            PropertyKey::StaticIdentifier(it) => Some(it.name.to_string()),
            PropertyKey::StaticStringLiteral(it) => Some(it.value.display().to_string()),
            PropertyKey::StaticNumericLiteral(it) => Some(it.value.to_js_string()),
            PropertyKey::StaticBigIntLiteral(it) => Some(it.value.to_string()),
            PropertyKey::PrivateIdentifier(_) => None,
            _ => to_string(&self.value(key.as_expression()?)?),
        }
    }

    /// The property that `a.b` or `a[b]` reads. Member access, calls and `has_mutation` call it.
    fn member_name(&mut self, member: AstKind<'a>) -> Option<String> {
        match member {
            AstKind::StaticMemberExpression(it) => Some(it.property.name.to_string()),
            AstKind::ComputedMemberExpression(it) => to_string(&self.value(&it.expression)?),
            _ => None,
        }
    }

    /// The object of `a.b` or `a[b]`, and whether it is `a?.b`. Private fields have no value.
    fn member_object(member: AstKind<'a>) -> Option<(&'a Expression<'a>, bool)> {
        match member {
            AstKind::StaticMemberExpression(it) => Some((&it.object, it.optional)),
            AstKind::ComputedMemberExpression(it) => Some((&it.object, it.optional)),
            _ => None,
        }
    }

    /// Reads a property of a known value. `evaluate_inner` calls it for member access.
    fn member(&mut self, member: AstKind<'a>) -> Option<Evaluated> {
        let (object, optional) = Self::member_object(member)?;
        let object = self.evaluate(object)?;
        if object.value.is_nullish() && (object.optional || optional) {
            return Some(STOPPED_CHAIN);
        }
        let name = self.member_name(member)?;
        property_of(&object.value, &name).and_then(known)
    }

    /// The values of a call, with spreads expanded. Calls and `new` use it.
    fn arguments(&mut self, arguments: &'a [Argument<'a>]) -> Option<Vec<Value>> {
        let mut values = Vec::new();
        for argument in arguments {
            match argument {
                Argument::SpreadElement(spread) => {
                    values.extend(iterate(self.value(&spread.argument)?)?);
                }
                _ => values.push(self.value(argument.to_expression())?),
            }
        }
        Some(values)
    }

    /// Runs a built-in that the original allows. `evaluate_inner` calls it.
    fn call(&mut self, call: &'a CallExpression<'a>) -> Option<Evaluated> {
        let arguments = self.arguments(&call.arguments)?;
        let callee = AstKind::from_expression(call.callee.without_parentheses());
        let is_member = callee.as_member_expression_kind().is_some();
        let (function, this) = if is_member {
            let (object, optional) = Self::member_object(callee)?;
            let object = self.evaluate(object)?;
            if object.value.is_nullish() && (object.optional || call.optional || optional) {
                return Some(STOPPED_CHAIN);
            }
            let name = self.member_name(callee)?;
            (property_of(&object.value, &name)?, Some(object.value))
        } else {
            let function = self.value(&call.callee)?;
            if function.is_nullish() && call.optional {
                return Some(STOPPED_CHAIN);
            }
            (function, None)
        };
        let Value::Builtin(path) = function else { return None };
        // These give their argument back
        if matches!(path.as_ref(), "Object.freeze" | "Object.preventExtensions" | "Object.seal") {
            return known(arguments.into_iter().next().unwrap_or(Value::Undefined));
        }
        call_builtin(&path, this.as_ref(), &arguments).and_then(known)
    }
}

/// Sets a key and keeps its first position, like a JavaScript object. Object literals use it.
fn assign(entries: &mut Vec<(String, Value)>, key: String, value: Value) {
    match entries.iter_mut().find(|(existing, _)| *existing == key) {
        Some(entry) => entry.1 = value,
        None => entries.push((key, value)),
    }
}

/// What `...value` yields. Spreads in arrays and calls use it.
fn iterate(value: Value) -> Option<Vec<Value>> {
    match value {
        Value::Array(values) => Some(values),
        Value::String(string) => {
            Some(string.chars().map(|char| Value::String(char.to_string())).collect())
        }
        _ => None,
    }
}

/// A built-in by its path. `property_of` returns it for methods.
fn builtin(path: String) -> Value {
    Value::Builtin(Cow::Owned(path))
}

/// Reads `value[name]`. Returns `None` where JavaScript throws or the original refuses a getter.
fn property_of(value: &Value, name: &str) -> Option<Value> {
    const OBJECT_METHODS: [&str; 7] = [
        "constructor",
        "hasOwnProperty",
        "isPrototypeOf",
        "propertyIsEnumerable",
        "toLocaleString",
        "toString",
        "valueOf",
    ];
    const STRING_METHODS: [&str; 46] = [
        "anchor",
        "at",
        "big",
        "blink",
        "bold",
        "charAt",
        "charCodeAt",
        "codePointAt",
        "concat",
        "endsWith",
        "fixed",
        "fontcolor",
        "fontsize",
        "includes",
        "indexOf",
        "italics",
        "lastIndexOf",
        "link",
        "localeCompare",
        "match",
        "matchAll",
        "normalize",
        "padEnd",
        "padStart",
        "repeat",
        "replace",
        "replaceAll",
        "search",
        "slice",
        "small",
        "split",
        "startsWith",
        "strike",
        "sub",
        "substr",
        "substring",
        "sup",
        "toLocaleLowerCase",
        "toLocaleUpperCase",
        "toLowerCase",
        "toString",
        "toUpperCase",
        "trim",
        "trimEnd",
        "trimLeft",
        "trimRight",
    ];
    const ARRAY_METHODS: [&str; 24] = [
        "at",
        "concat",
        "entries",
        "every",
        "filter",
        "find",
        "findIndex",
        "flat",
        "flatMap",
        "forEach",
        "includes",
        "indexOf",
        "join",
        "keys",
        "lastIndexOf",
        "map",
        "reduce",
        "some",
        "slice",
        "toString",
        "values",
        "push",
        "pop",
        "sort",
    ];
    let method = |kind: &str| builtin(format!("{kind}.prototype.{name}"));
    let inherited = || {
        if name == "__proto__" {
            None
        } else if OBJECT_METHODS.contains(&name) {
            Some(method("Object"))
        } else {
            Some(Value::Undefined)
        }
    };
    let index = || name.parse::<usize>().ok().filter(|index| index.to_string() == name);
    match value {
        Value::Undefined | Value::Null => None,
        Value::String(string) => {
            if name == "length" {
                return Some(Value::Number(count(string.encode_utf16().count())));
            }
            if let Some(index) = index() {
                return Some(string.encode_utf16().nth(index).map_or(Value::Undefined, |unit| {
                    Value::String(String::from_utf16_lossy(&[unit]))
                }));
            }
            if STRING_METHODS.contains(&name) || name == "trimStart" {
                Some(method("String"))
            } else {
                inherited()
            }
        }
        Value::Array(values) => {
            if name == "length" {
                return Some(Value::Number(count(values.len())));
            }
            if let Some(index) = index() {
                return Some(values.get(index).cloned().unwrap_or(Value::Undefined));
            }
            if ARRAY_METHODS.contains(&name) { Some(method("Array")) } else { inherited() }
        }
        Value::Object(entries) => match entries.iter().find(|(key, _)| key == name) {
            Some((_, value)) => Some(value.clone()),
            None => inherited(),
        },
        Value::Number(_) => {
            if matches!(name, "toExponential" | "toFixed" | "toPrecision" | "toString") {
                Some(method("Number"))
            } else {
                inherited()
            }
        }
        Value::Boolean(_) | Value::BigInt(_) | Value::Opaque => inherited(),
        Value::RegExp(source, flags) => match name {
            "source" => Some(Value::String(source.clone())),
            "flags" => Some(Value::String(flags.clone())),
            "global" => Some(Value::Boolean(flags.contains('g'))),
            "ignoreCase" => Some(Value::Boolean(flags.contains('i'))),
            "multiline" => Some(Value::Boolean(flags.contains('m'))),
            "dotAll" => Some(Value::Boolean(flags.contains('s'))),
            "sticky" => Some(Value::Boolean(flags.contains('y'))),
            "unicode" => Some(Value::Boolean(flags.contains('u'))),
            "hasIndices" => Some(Value::Boolean(flags.contains('d'))),
            "lastIndex" => Some(Value::Number(0.0)),
            "exec" | "test" => Some(method("RegExp")),
            _ => inherited(),
        },
        Value::Builtin(path) => Some(match (path.as_ref(), name) {
            ("Math", "PI") => Value::Number(std::f64::consts::PI),
            ("Math", "E") => Value::Number(std::f64::consts::E),
            ("Number", "MAX_SAFE_INTEGER") => Value::Number(9_007_199_254_740_991.0),
            ("Number", "MIN_SAFE_INTEGER") => Value::Number(-9_007_199_254_740_991.0),
            ("Number", "EPSILON") => Value::Number(f64::EPSILON),
            ("Number", "MAX_VALUE") => Value::Number(f64::MAX),
            ("Number", "NaN") => Value::Number(f64::NAN),
            ("Number", "POSITIVE_INFINITY") => Value::Number(f64::INFINITY),
            ("Number", "NEGATIVE_INFINITY") => Value::Number(f64::NEG_INFINITY),
            _ => builtin(format!("{path}.{name}")),
        }),
    }
}

/// A length as a JavaScript number. The string and array lookups use it.
#[expect(clippy::cast_precision_loss, reason = "files are under 4 GiB")]
fn count(length: usize) -> f64 {
    length as f64
}

/// What `typeof` says. The unary arm calls it.
fn type_of(value: &Value) -> &'static str {
    match value {
        Value::Undefined => "undefined",
        Value::Boolean(_) => "boolean",
        Value::Number(_) => "number",
        Value::BigInt(_) => "bigint",
        Value::String(_) => "string",
        Value::Builtin(_) if !value.is_object() => "function",
        _ => "object",
    }
}

/// `String(value)`. Returns `None` for built-ins, whose text depends on the engine.
fn to_string(value: &Value) -> Option<String> {
    Some(match value {
        Value::Undefined => "undefined".to_string(),
        Value::Null => "null".to_string(),
        Value::Boolean(value) => value.to_string(),
        Value::Number(value) => value.to_js_string(),
        Value::BigInt(digits) => digits.clone(),
        Value::String(string) => string.clone(),
        Value::Array(values) => join(values, ",")?,
        Value::Object(_) => "[object Object]".to_string(),
        Value::RegExp(source, flags) => format!("/{source}/{flags}"),
        Value::Builtin(_) | Value::Opaque => return None,
    })
}

/// `Array.prototype.join`, also how an array turns into a string.
fn join(values: &[Value], separator: &str) -> Option<String> {
    let parts = values
        .iter()
        .map(|value| if value.is_nullish() { Some(String::new()) } else { to_string(value) })
        .collect::<Option<Vec<_>>>()?;
    Some(parts.join(separator))
}

/// `Number(value)` as operators see it, which throws for a `BigInt`.
fn to_number(value: &Value) -> Option<f64> {
    Some(match value {
        Value::Undefined => f64::NAN,
        Value::Null => 0.0,
        Value::Boolean(value) => f64::from(u8::from(*value)),
        Value::Number(value) => *value,
        Value::BigInt(_) => return None,
        Value::String(string) => string.as_str().string_to_number(),
        Value::Array(_) => to_string(value)?.as_str().string_to_number(),
        _ => f64::NAN,
    })
}

/// `ToInt32`, which the bit operators apply first.
fn to_int32(number: f64) -> i32 {
    oxc_ecmascript::ToInt32::to_int_32(&number)
}

/// An object turns into a string before an operator reads it.
fn to_primitive(value: &Value) -> Option<Cow<'_, Value>> {
    Some(match value {
        Value::Array(_) | Value::Object(_) | Value::RegExp(..) => {
            Cow::Owned(Value::String(to_string(value)?))
        }
        Value::Builtin(_) | Value::Opaque => return None,
        _ => Cow::Borrowed(value),
    })
}

/// `==`, for the two equality operators in `binary`.
fn is_loosely_equal(left: &Value, right: &Value) -> Option<bool> {
    Some(match (left, right) {
        (Value::Undefined | Value::Null, Value::Undefined | Value::Null) => true,
        (Value::Undefined | Value::Null, _) | (_, Value::Undefined | Value::Null) => false,
        _ if left.is_object() && right.is_object() => left.is_strictly_equal(right),
        (Value::String(a), Value::String(b)) => a == b,
        _ => {
            let (left, right) = (to_primitive(left)?, to_primitive(right)?);
            match (left.as_ref(), right.as_ref()) {
                (Value::String(a), Value::String(b)) => a == b,
                #[expect(clippy::float_cmp, reason = "this is JavaScript `==`")]
                (a, b) => to_number(a)? == to_number(b)?,
            }
        }
    })
}

/// `<`, or `None` when one side is `NaN` and so every comparison is false.
fn is_less(left: &Value, right: &Value) -> Option<Option<bool>> {
    let (left, right) = (to_primitive(left)?, to_primitive(right)?);
    Some(match (left.as_ref(), right.as_ref()) {
        (Value::String(a), Value::String(b)) => Some(a.encode_utf16().lt(b.encode_utf16())),
        (a, b) => {
            let (a, b) = (to_number(a)?, to_number(b)?);
            a.partial_cmp(&b).map(std::cmp::Ordering::is_lt)
        }
    })
}

/// Applies a binary operator. The `BinaryExpression` arm calls it.
fn binary(operator: BinaryOperator, left: &Value, right: &Value) -> Option<Value> {
    use BinaryOperator as Op;
    let numbers = || Some((to_number(left)?, to_number(right)?));
    let int32 = || numbers().map(|(a, b)| (to_int32(a), to_int32(b)));
    #[expect(clippy::cast_sign_loss, reason = "shift counts are `ToUint32` in JavaScript")]
    let shift = |count: i32| count as u32 & 31;
    Some(match operator {
        Op::Equality => Value::Boolean(is_loosely_equal(left, right)?),
        Op::Inequality => Value::Boolean(!is_loosely_equal(left, right)?),
        Op::StrictEquality => Value::Boolean(left.is_strictly_equal(right)),
        Op::StrictInequality => Value::Boolean(!left.is_strictly_equal(right)),
        Op::LessThan => Value::Boolean(is_less(left, right)? == Some(true)),
        Op::GreaterThan => Value::Boolean(is_less(right, left)? == Some(true)),
        Op::LessEqualThan => Value::Boolean(is_less(right, left)? == Some(false)),
        Op::GreaterEqualThan => Value::Boolean(is_less(left, right)? == Some(false)),
        Op::Addition => {
            let (a, b) = (to_primitive(left)?, to_primitive(right)?);
            if matches!(a.as_ref(), Value::String(_)) || matches!(b.as_ref(), Value::String(_)) {
                Value::String(to_string(&a)? + &to_string(&b)?)
            } else {
                Value::Number(to_number(&a)? + to_number(&b)?)
            }
        }
        Op::Subtraction => numbers().map(|(a, b)| Value::Number(a - b))?,
        Op::Multiplication => numbers().map(|(a, b)| Value::Number(a * b))?,
        Op::Division => numbers().map(|(a, b)| Value::Number(a / b))?,
        Op::Remainder => numbers().map(|(a, b)| Value::Number(a % b))?,
        Op::Exponential => numbers().map(|(a, b)| Value::Number(a.powf(b)))?,
        Op::ShiftLeft => int32().map(|(a, b)| Value::Number(f64::from(a << shift(b))))?,
        Op::ShiftRight => int32().map(|(a, b)| Value::Number(f64::from(a >> shift(b))))?,
        #[expect(clippy::cast_sign_loss, reason = "`>>>` reads the bits as unsigned")]
        Op::ShiftRightZeroFill => {
            int32().map(|(a, b)| Value::Number(f64::from((a as u32) >> shift(b))))?
        }
        Op::BitwiseOR => int32().map(|(a, b)| Value::Number(f64::from(a | b)))?,
        Op::BitwiseXOR => int32().map(|(a, b)| Value::Number(f64::from(a ^ b)))?,
        Op::BitwiseAnd => int32().map(|(a, b)| Value::Number(f64::from(a & b)))?,
        Op::In | Op::Instanceof => return None,
    })
}

/// `ToIntegerOrInfinity`, limited to what an index needs.
#[expect(clippy::cast_possible_truncation, reason = "values are clamped")]
fn to_integer(value: Option<&Value>, default: i64) -> Option<i64> {
    let Some(value) = value else { return Some(default) };
    if matches!(value, Value::Undefined) {
        return Some(default);
    }
    let number = to_number(value)?;
    if number.is_nan() {
        return Some(0);
    }
    Some(number.clamp(-1e15, 1e15).trunc() as i64)
}

/// An index that `slice` reads: negative values count from the end.
#[expect(clippy::cast_possible_wrap, clippy::cast_sign_loss, reason = "clamped to the length")]
fn relative(index: i64, length: usize) -> usize {
    let length = length as i64;
    (if index < 0 { length + index } else { index }).clamp(0, length) as usize
}

/// `indexOf` on UTF-16 units. `string_method` calls it.
fn find(haystack: &[u16], needle: &[u16], from: usize) -> Option<usize> {
    (from..=haystack.len().checked_sub(needle.len())?)
        .find(|&at| haystack[at..at + needle.len()] == *needle)
}

/// `lastIndexOf` on UTF-16 units. `string_method` calls it.
fn rfind(haystack: &[u16], needle: &[u16], until: usize) -> Option<usize> {
    let last = haystack.len().checked_sub(needle.len())?.min(until);
    (0..=last).rev().find(|&at| haystack[at..at + needle.len()] == *needle)
}

/// `toString`, `toFixed`, `toExponential` and `toPrecision` of a number. `call_builtin` uses it.
///
/// Gives `None` where JavaScript throws, and for a fraction in another base than ten.
fn number_method(name: &str, number: f64, arguments: &[Value]) -> Option<String> {
    let digits = match arguments.first() {
        None | Some(Value::Undefined) => None,
        Some(value) => {
            let value = to_number(value)?;
            Some(if value.is_nan() { 0.0 } else { value.trunc() })
        }
    };
    // The count of digits as JavaScript accepts it
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "it is in range")]
    let count = |least: f64| {
        digits.filter(|digits| (least..=100.0).contains(digits)).map(|digits| digits as usize)
    };
    #[expect(clippy::float_cmp, reason = "the base is a whole number")]
    let is_decimal = digits.is_none_or(|digits| digits == 10.0);
    if name == "toString" {
        return if is_decimal { Some(number.to_js_string()) } else { None };
    }
    let fixed_is_too_large = name == "toFixed" && number.abs() >= 1e21;
    if !number.is_finite() || fixed_is_too_large || (name == "toPrecision" && digits.is_none()) {
        return Some(number.to_js_string());
    }
    let sign = if number < 0.0 { "-" } else { "" };
    // Enough places to hold any number exactly, so that rounding up at a half is right
    let exact = format!("{:.1100}", number.abs());
    let point = exact.find('.')?;
    let all: Vec<u8> = exact.bytes().filter(u8::is_ascii_digit).map(|byte| byte - b'0').collect();
    if name == "toFixed" {
        let places = if digits.is_none() { 0 } else { count(0.0)? };
        let mut kept = round_up_at_half(&all, point + places);
        let text_point = kept.len() - places;
        if places > 0 {
            kept.insert(text_point, '.');
        }
        return Some(format!("{sign}{}", kept.into_iter().collect::<String>()));
    }
    let first = all.iter().position(|digit| *digit != 0);
    #[expect(clippy::cast_possible_wrap, reason = "a number has few digits")]
    let mut exponent = first.map_or(0, |first| point as isize - 1 - first as isize);
    let significant = match name {
        "toPrecision" => count(1.0)?,
        // Without a count, as many digits as the number needs
        _ if digits.is_none() => {
            let shortest = format!("{:e}", number.abs());
            shortest.split('e').next()?.bytes().filter(u8::is_ascii_digit).count()
        }
        _ => count(0.0)? + 1,
    };
    let mut kept = round_up_at_half(&all[first.unwrap_or(0)..], significant);
    if kept.len() > significant {
        exponent += 1;
        kept.truncate(significant);
    }
    #[expect(clippy::cast_possible_wrap, reason = "at most 100")]
    let is_exponential =
        name == "toExponential" || exponent < -6 || exponent >= significant as isize;
    let text = if is_exponential {
        if significant > 1 {
            kept.insert(1, '.');
        }
        let mantissa: String = kept.into_iter().collect();
        format!("{mantissa}e{exponent:+}")
    } else if exponent < 0 {
        let zeros = "0".repeat(exponent.unsigned_abs() - 1);
        format!("0.{zeros}{}", kept.into_iter().collect::<String>())
    } else {
        let point = exponent.unsigned_abs() + 1;
        if point < significant {
            kept.insert(point, '.');
        }
        kept.into_iter().collect()
    };
    Some(format!("{sign}{text}"))
}

/// The first `keep` digits, rounded up if the next one is 5 or more. A carry adds a digit.
fn round_up_at_half(digits: &[u8], keep: usize) -> Vec<char> {
    let mut kept: Vec<u8> = (0..keep).map(|at| digits.get(at).copied().unwrap_or(0)).collect();
    let mut carry = digits.get(keep).is_some_and(|next| *next >= 5);
    for digit in kept.iter_mut().rev() {
        if !carry {
            break;
        }
        carry = *digit == 9;
        *digit = if carry { 0 } else { *digit + 1 };
    }
    if carry {
        kept.insert(0, 1);
    }
    kept.into_iter().map(|digit| char::from(b'0' + digit)).collect()
}

/// Calls a built-in that the original allows.
fn call_builtin(path: &str, this: Option<&Value>, arguments: &[Value]) -> Option<Value> {
    let argument = |index: usize| arguments.get(index).cloned().unwrap_or(Value::Undefined);
    if let Some(name) = path.strip_prefix("String.prototype.") {
        let Some(Value::String(string)) = this else { return None };
        return string_method(name, string, arguments);
    }
    if let Some(name) = path.strip_prefix("Array.prototype.") {
        let Some(Value::Array(values)) = this else { return None };
        return array_method(name, values, arguments);
    }
    if let Some(name) = path.strip_prefix("Number.prototype.") {
        let Some(Value::Number(number)) = this else { return None };
        return number_method(name, *number, arguments).map(Value::String);
    }
    if let Some(name) = path.strip_prefix("Math.") {
        return math(name, arguments);
    }
    Some(match path {
        "String" => Value::String(match arguments.first() {
            Some(value) => to_string(value)?,
            None => String::new(),
        }),
        "Number" => Value::Number(match arguments.first() {
            Some(Value::BigInt(digits)) => digits.parse().ok()?,
            Some(value) => to_number(value)?,
            None => 0.0,
        }),
        "Boolean" => Value::Boolean(argument(0).is_truthy()),
        "Object" => {
            let value = argument(0);
            if value.is_object() { value } else { Value::Opaque }
        }
        "Date" => Value::Opaque,
        "BigInt" => match argument(0) {
            #[expect(clippy::float_cmp, reason = "only whole numbers convert")]
            Value::Number(number) if number.trunc() == number && number.is_finite() => {
                Value::BigInt(format!("{number:.0}"))
            }
            Value::BigInt(digits) => Value::BigInt(digits),
            _ => return None,
        },
        "RegExp" => {
            let source = match argument(0) {
                Value::Undefined => "(?:)".to_string(),
                Value::RegExp(source, _) => source,
                value => to_string(&value)?,
            };
            let flags = match argument(1) {
                Value::Undefined => String::new(),
                value => to_string(&value)?,
            };
            Value::RegExp(source, flags)
        }
        "parseInt" | "Number.parseInt" => {
            Value::Number(parse_int(&to_string(&argument(0))?, to_number(&argument(1))?))
        }
        "parseFloat" | "Number.parseFloat" => Value::Number(parse_float(&to_string(&argument(0))?)),
        "isNaN" => Value::Boolean(to_number(&argument(0))?.is_nan()),
        "isFinite" => Value::Boolean(to_number(&argument(0))?.is_finite()),
        "Number.isNaN" => {
            Value::Boolean(matches!(argument(0), Value::Number(number) if number.is_nan()))
        }
        "Number.isFinite" => {
            Value::Boolean(matches!(argument(0), Value::Number(number) if number.is_finite()))
        }
        "Array.isArray" => Value::Boolean(matches!(argument(0), Value::Array(_))),
        "Array.of" => Value::Array(arguments.to_vec()),
        "Object.is" => Value::Boolean(match (argument(0), argument(1)) {
            (Value::Number(a), Value::Number(b)) => a.to_bits() == b.to_bits(),
            (a, b) => a.is_strictly_equal(&b),
        }),
        "Object.keys" | "Object.values" | "Object.entries" => {
            let entries: Vec<(String, Value)> = match argument(0) {
                Value::Object(entries) => entries,
                Value::Array(values) => values
                    .into_iter()
                    .enumerate()
                    .map(|(index, value)| (index.to_string(), value))
                    .collect(),
                _ => return None,
            };
            Value::Array(
                entries
                    .into_iter()
                    .map(|(key, value)| match path {
                        "Object.keys" => Value::String(key),
                        "Object.values" => value,
                        _ => Value::Array(vec![Value::String(key), value]),
                    })
                    .collect(),
            )
        }
        "String.fromCharCode" => {
            let units = arguments
                .iter()
                .map(|value| to_number(value).map(to_int32))
                .collect::<Option<Vec<_>>>()?;
            #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "ToUint16")]
            let units: Vec<u16> = units.into_iter().map(|unit| unit as u16).collect();
            Value::String(String::from_utf16_lossy(&units))
        }
        "String.fromCodePoint" => {
            let mut string = String::new();
            for value in arguments {
                let number = to_number(value)?;
                #[expect(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "checked"
                )]
                let code = number as u32;
                if f64::from(code).to_bits() != number.to_bits() {
                    return None;
                }
                string.push(char::from_u32(code)?);
            }
            Value::String(string)
        }
        "encodeURI" => Value::String(encode(&to_string(&argument(0))?, ";/?:@&=+$,#-_.!~*'()")),
        "encodeURIComponent" => Value::String(encode(&to_string(&argument(0))?, "-_.!~*'()")),
        "decodeURI" => Value::String(decode(&to_string(&argument(0))?, ";/?:@&=+$,#")?),
        "decodeURIComponent" => Value::String(decode(&to_string(&argument(0))?, "")?),
        "escape" => Value::String(escape(&to_string(&argument(0))?)),
        "unescape" => Value::String(unescape(&to_string(&argument(0))?)),
        _ => return None,
    })
}

/// The `String.prototype` methods that the original may call.
fn string_method(name: &str, string: &str, arguments: &[Value]) -> Option<Value> {
    let units: Vec<u16> = string.encode_utf16().collect();
    let text = |units: &[u16]| Value::String(String::from_utf16_lossy(units));
    let first = arguments.first();
    let second = arguments.get(1);
    let length = units.len();
    let search = || match first {
        Some(Value::RegExp(..)) => None,
        Some(value) => to_string(value).map(|string| string.encode_utf16().collect::<Vec<_>>()),
        None => Some("undefined".encode_utf16().collect()),
    };
    let unit_at = |index: i64| usize::try_from(index).ok().and_then(|i| units.get(i).copied());
    #[expect(clippy::cast_possible_wrap, reason = "files are under 4 GiB")]
    let signed_length = length as i64;
    #[expect(clippy::cast_sign_loss, reason = "clamped to the length")]
    let clamp = |index: i64| index.clamp(0, signed_length) as usize;
    Some(match name {
        "at" => {
            let index = to_integer(first, 0)?;
            let index = if index < 0 { signed_length + index } else { index };
            unit_at(index).map_or(Value::Undefined, |unit| text(&[unit]))
        }
        "charAt" => unit_at(to_integer(first, 0)?).map_or_else(|| text(&[]), |unit| text(&[unit])),
        "charCodeAt" => Value::Number(unit_at(to_integer(first, 0)?).map_or(f64::NAN, f64::from)),
        "codePointAt" => {
            let index = usize::try_from(to_integer(first, 0)?).ok();
            index.filter(|&index| index < length).map_or(Value::Undefined, |index| {
                let code = char::decode_utf16(units[index..].iter().copied()).next();
                Value::Number(match code {
                    Some(Ok(char)) => f64::from(u32::from(char)),
                    _ => f64::from(units[index]),
                })
            })
        }
        "concat" => {
            let mut result = string.to_string();
            for value in arguments {
                result.push_str(&to_string(value)?);
            }
            Value::String(result)
        }
        "includes" => {
            Value::Boolean(find(&units, &search()?, clamp(to_integer(second, 0)?)).is_some())
        }
        "startsWith" => {
            let from = clamp(to_integer(second, 0)?);
            Value::Boolean(units[from..].starts_with(&search()?))
        }
        "endsWith" => {
            let end = clamp(to_integer(second, signed_length)?);
            Value::Boolean(units[..end].ends_with(&search()?))
        }
        "indexOf" => Value::Number(
            find(&units, &search()?, clamp(to_integer(second, 0)?)).map_or(-1.0, count),
        ),
        "lastIndexOf" => {
            let until = match second {
                Some(value) if !to_number(value)?.is_nan() => clamp(to_integer(second, 0)?),
                _ => length,
            };
            Value::Number(rfind(&units, &search()?, until).map_or(-1.0, count))
        }
        "slice" => {
            let from = relative(to_integer(first, 0)?, length);
            let to = relative(to_integer(second, signed_length)?, length);
            text(&units[from..to.max(from)])
        }
        "substring" => {
            let a = clamp(to_integer(first, 0)?);
            let b = clamp(to_integer(second, signed_length)?);
            text(&units[a.min(b)..a.max(b)])
        }
        "substr" => {
            let from = relative(to_integer(first, 0)?, length);
            let take = clamp(to_integer(second, signed_length)?);
            text(&units[from..(from + take).min(length)])
        }
        "padStart" | "padEnd" => {
            let target = to_integer(first, 0)?;
            let filler = match second {
                None | Some(Value::Undefined) => " ".to_string(),
                Some(value) => to_string(value)?,
            };
            // A huge target would only build a huge string
            if target > 100_000 {
                return None;
            }
            let missing = usize::try_from(target).unwrap_or(0).saturating_sub(length);
            let padding: Vec<u16> = filler
                .encode_utf16()
                .collect::<Vec<_>>()
                .into_iter()
                .cycle()
                .take(missing)
                .collect();
            let padding = String::from_utf16_lossy(&padding);
            Value::String(if name == "padStart" {
                padding + string
            } else {
                string.to_string() + &padding
            })
        }
        // Only ASCII text is sure to be normalized already
        "normalize" if string.is_ascii() => Value::String(string.to_string()),
        "toString" => Value::String(string.to_string()),
        "toLowerCase" => Value::String(string.to_lowercase()),
        "toUpperCase" => Value::String(string.to_uppercase()),
        "trim" => Value::String(string.trim_matches(is_whitespace).to_string()),
        "trimStart" | "trimLeft" => {
            Value::String(string.trim_start_matches(is_whitespace).to_string())
        }
        "trimEnd" | "trimRight" => {
            Value::String(string.trim_end_matches(is_whitespace).to_string())
        }
        _ => return None,
    })
}

/// The `Array.prototype` methods that the original may call.
fn array_method(name: &str, values: &[Value], arguments: &[Value]) -> Option<Value> {
    let first = arguments.first();
    let length = values.len();
    #[expect(clippy::cast_possible_wrap, reason = "files are under 4 GiB")]
    let signed_length = length as i64;
    // Only a built-in can be a callback here
    let test = |index: usize| -> Option<bool> {
        let Some(Value::Builtin(path)) = first else { return None };
        let arguments =
            [values[index].clone(), Value::Number(count(index)), Value::Array(values.to_vec())];
        Some(call_builtin(path, None, &arguments)?.is_truthy())
    };
    let tests = || (0..length).map(test).collect::<Option<Vec<bool>>>();
    Some(match name {
        "at" => {
            let index = to_integer(first, 0)?;
            let index = if index < 0 { signed_length + index } else { index };
            usize::try_from(index)
                .ok()
                .and_then(|index| values.get(index).cloned())
                .unwrap_or(Value::Undefined)
        }
        "concat" => {
            let mut result = values.to_vec();
            for value in arguments {
                match value {
                    Value::Array(more) => result.extend(more.iter().cloned()),
                    value => result.push(value.clone()),
                }
            }
            Value::Array(result)
        }
        "join" => Value::String(match first {
            None | Some(Value::Undefined) => join(values, ",")?,
            Some(separator) => join(values, &to_string(separator)?)?,
        }),
        "toString" => Value::String(join(values, ",")?),
        "slice" => {
            let from = relative(to_integer(first, 0)?, length);
            let to = relative(to_integer(arguments.get(1), signed_length)?, length);
            Value::Array(values[from..to.max(from)].to_vec())
        }
        "includes" => {
            let needle = first.cloned().unwrap_or(Value::Undefined);
            let from = relative(to_integer(arguments.get(1), 0)?, length);
            Value::Boolean(values[from..].iter().any(|value| {
                value.is_strictly_equal(&needle)
                    || matches!((value, &needle), (Value::Number(a), Value::Number(b))
                        if a.is_nan() && b.is_nan())
            }))
        }
        "indexOf" => {
            let needle = first.cloned().unwrap_or(Value::Undefined);
            let from = relative(to_integer(arguments.get(1), 0)?, length);
            let found = values[from..].iter().position(|value| value.is_strictly_equal(&needle));
            Value::Number(found.map_or(-1.0, |index| count(index + from)))
        }
        "lastIndexOf" => {
            let needle = first.cloned().unwrap_or(Value::Undefined);
            let found = values.iter().rposition(|value| value.is_strictly_equal(&needle));
            Value::Number(found.map_or(-1.0, count))
        }
        "flat" => {
            let depth = to_integer(first, 1)?;
            Value::Array(flatten(values, depth))
        }
        "filter" => Value::Array(
            values
                .iter()
                .zip(tests()?)
                .filter(|(_, keep)| *keep)
                .map(|(value, _)| value.clone())
                .collect(),
        ),
        "every" => Value::Boolean(tests()?.into_iter().all(|passed| passed)),
        "some" => Value::Boolean(tests()?.into_iter().any(|passed| passed)),
        "find" => tests()?
            .into_iter()
            .position(|passed| passed)
            .map_or(Value::Undefined, |index| values[index].clone()),
        "findIndex" => {
            Value::Number(tests()?.into_iter().position(|passed| passed).map_or(-1.0, count))
        }
        // Iterators hold nothing a rule reads
        "entries" | "keys" | "values" => Value::Opaque,
        _ => return None,
    })
}

/// `Array.prototype.flat`, which `array_method` calls.
fn flatten(values: &[Value], depth: i64) -> Vec<Value> {
    let mut result = Vec::new();
    for value in values {
        match value {
            Value::Array(inner) if depth > 0 => result.extend(flatten(inner, depth - 1)),
            value => result.push(value.clone()),
        }
    }
    result
}

/// The `Math` functions, all but `random`.
fn math(name: &str, arguments: &[Value]) -> Option<Value> {
    let numbers = arguments.iter().map(to_number).collect::<Option<Vec<_>>>()?;
    let x = numbers.first().copied().unwrap_or(f64::NAN);
    let y = numbers.get(1).copied().unwrap_or(f64::NAN);
    Some(Value::Number(match name {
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
        "cos" => x.cos(),
        "cosh" => x.cosh(),
        "exp" => x.exp(),
        "expm1" => x.exp_m1(),
        "floor" => x.floor(),
        "log" => x.ln(),
        "log1p" => x.ln_1p(),
        "log10" => x.log10(),
        "log2" => x.log2(),
        "max" => numbers.iter().copied().fold(f64::NEG_INFINITY, |a, b| {
            if a.is_nan() || b.is_nan() { f64::NAN } else { a.max(b) }
        }),
        "min" => numbers
            .iter()
            .copied()
            .fold(f64::INFINITY, |a, b| if a.is_nan() || b.is_nan() { f64::NAN } else { a.min(b) }),
        "pow" => x.powf(y),
        // Halves go up
        "round" => (x + 0.5).floor(),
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
        _ => return None,
    }))
}

/// `parseInt`, which `call_builtin` calls.
fn parse_int(string: &str, radix: f64) -> f64 {
    let string = string.trim_start_matches(is_whitespace);
    let (sign, string) = match string.strip_prefix('-') {
        Some(rest) => (-1.0, rest),
        None => (1.0, string.strip_prefix('+').unwrap_or(string)),
    };
    let mut radix = to_int32(radix);
    let hex = string.strip_prefix("0x").or_else(|| string.strip_prefix("0X"));
    let string = match hex {
        Some(rest) if radix == 0 || radix == 16 => {
            radix = 16;
            rest
        }
        _ => string,
    };
    let radix = if radix == 0 { 10 } else { radix };
    let Ok(radix) = u32::try_from(radix) else { return f64::NAN };
    if !(2..=36).contains(&radix) {
        return f64::NAN;
    }
    let digits: Vec<u32> = string.chars().map_while(|char| char.to_digit(radix)).collect();
    if digits.is_empty() {
        return f64::NAN;
    }
    sign * digits.iter().fold(0.0, |value, &digit| value * f64::from(radix) + f64::from(digit))
}

/// `parseFloat`, which `call_builtin` calls.
fn parse_float(string: &str) -> f64 {
    let string = string.trim_start_matches(is_whitespace);
    if string.starts_with("Infinity") || string.starts_with("+Infinity") {
        return f64::INFINITY;
    }
    if string.starts_with("-Infinity") {
        return f64::NEG_INFINITY;
    }
    // The longest prefix that reads as a decimal number
    let end = string
        .find(|char: char| !(char.is_ascii_digit() || "+-.eE".contains(char)))
        .unwrap_or(string.len());
    (1..=end).rev().find_map(|end| string[..end].parse::<f64>().ok()).unwrap_or(f64::NAN)
}

/// `encodeURI` and `encodeURIComponent`, which differ in what they keep.
fn encode(string: &str, keep: &str) -> String {
    let mut result = String::new();
    for char in string.chars() {
        if char.is_ascii_alphanumeric() || keep.contains(char) {
            result.push(char);
        } else {
            for byte in char.encode_utf8(&mut [0; 4]).bytes() {
                result.push_str(&format!("%{byte:02X}"));
            }
        }
    }
    result
}

/// `decodeURI` and `decodeURIComponent`. A bad escape throws, so it has no value.
fn decode(string: &str, reserved: &str) -> Option<String> {
    let mut bytes = Vec::new();
    let mut rest = string.as_bytes();
    while let Some((&byte, after)) = rest.split_first() {
        if byte != b'%' {
            bytes.push(byte);
            rest = after;
            continue;
        }
        let digits = std::str::from_utf8(after.get(..2)?).ok()?;
        if !digits.bytes().all(|digit| digit.is_ascii_hexdigit()) {
            return None;
        }
        let decoded = u8::from_str_radix(digits, 16).ok()?;
        if decoded.is_ascii() && reserved.as_bytes().contains(&decoded) {
            bytes.extend_from_slice(&rest[..3]);
        } else {
            bytes.push(decoded);
        }
        rest = &after[2..];
    }
    String::from_utf8(bytes).ok()
}

/// The legacy global `escape`, which `call_builtin` calls.
fn escape(string: &str) -> String {
    let mut result = String::new();
    for unit in string.encode_utf16() {
        match u8::try_from(unit) {
            Ok(byte) if byte.is_ascii_alphanumeric() || b"@*_+-./".contains(&byte) => {
                result.push(char::from(byte));
            }
            Ok(byte) => result.push_str(&format!("%{byte:02X}")),
            Err(_) => result.push_str(&format!("%u{unit:04X}")),
        }
    }
    result
}

/// The legacy global `unescape`, which `call_builtin` calls.
fn unescape(string: &str) -> String {
    let units: Vec<u16> = string.encode_utf16().collect();
    let hex = |range: std::ops::Range<usize>| {
        let digits = String::from_utf16(units.get(range)?).ok()?;
        if !digits.bytes().all(|digit| digit.is_ascii_hexdigit()) {
            return None;
        }
        u16::from_str_radix(&digits, 16).ok()
    };
    let mut result = Vec::new();
    let mut at = 0;
    while at < units.len() {
        if units[at] == u16::from(b'%') {
            if units.get(at + 1) == Some(&u16::from(b'u'))
                && let Some(unit) = hex(at + 2..at + 6)
            {
                result.push(unit);
                at += 6;
                continue;
            }
            if let Some(unit) = hex(at + 1..at + 3) {
                result.push(unit);
                at += 3;
                continue;
            }
        }
        result.push(units[at]);
        at += 1;
    }
    String::from_utf16_lossy(&result)
}

#[test]
#[expect(clippy::unreadable_literal, reason = "the numbers as Node prints them")]
fn numbers_format_as_in_javascript() {
    // Arrange: what Node prints
    let cases: &[(f64, &str, Option<f64>, &str)] = &[
        (0.0, "toFixed", None, "0"),
        (0.0, "toExponential", None, "0e+0"),
        (0.0, "toFixed", Some(0.0), "0"),
        (0.0, "toExponential", Some(0.0), "0e+0"),
        (0.0, "toFixed", Some(2.0), "0.00"),
        (0.0, "toExponential", Some(2.0), "0.00e+0"),
        (0.0, "toFixed", Some(5.0), "0.00000"),
        (0.0, "toExponential", Some(5.0), "0.00000e+0"),
        (0.0, "toPrecision", None, "0"),
        (0.0, "toPrecision", Some(1.0), "0"),
        (0.0, "toPrecision", Some(3.0), "0.00"),
        (0.0, "toPrecision", Some(8.0), "0.0000000"),
        (0.0, "toString", None, "0"),
        (-0.0, "toFixed", None, "0"),
        (-0.0, "toExponential", None, "0e+0"),
        (-0.0, "toFixed", Some(0.0), "0"),
        (-0.0, "toExponential", Some(0.0), "0e+0"),
        (-0.0, "toFixed", Some(2.0), "0.00"),
        (-0.0, "toExponential", Some(2.0), "0.00e+0"),
        (-0.0, "toFixed", Some(5.0), "0.00000"),
        (-0.0, "toExponential", Some(5.0), "0.00000e+0"),
        (-0.0, "toPrecision", None, "0"),
        (-0.0, "toPrecision", Some(1.0), "0"),
        (-0.0, "toPrecision", Some(3.0), "0.00"),
        (-0.0, "toPrecision", Some(8.0), "0.0000000"),
        (-0.0, "toString", None, "0"),
        (1.0, "toFixed", None, "1"),
        (1.0, "toExponential", None, "1e+0"),
        (1.0, "toFixed", Some(0.0), "1"),
        (1.0, "toExponential", Some(0.0), "1e+0"),
        (1.0, "toFixed", Some(2.0), "1.00"),
        (1.0, "toExponential", Some(2.0), "1.00e+0"),
        (1.0, "toFixed", Some(5.0), "1.00000"),
        (1.0, "toExponential", Some(5.0), "1.00000e+0"),
        (1.0, "toPrecision", None, "1"),
        (1.0, "toPrecision", Some(1.0), "1"),
        (1.0, "toPrecision", Some(3.0), "1.00"),
        (1.0, "toPrecision", Some(8.0), "1.0000000"),
        (1.0, "toString", None, "1"),
        (-1.5e0, "toFixed", None, "-2"),
        (-1.5e0, "toExponential", None, "-1.5e+0"),
        (-1.5e0, "toFixed", Some(0.0), "-2"),
        (-1.5e0, "toExponential", Some(0.0), "-2e+0"),
        (-1.5e0, "toFixed", Some(2.0), "-1.50"),
        (-1.5e0, "toExponential", Some(2.0), "-1.50e+0"),
        (-1.5e0, "toFixed", Some(5.0), "-1.50000"),
        (-1.5e0, "toExponential", Some(5.0), "-1.50000e+0"),
        (-1.5e0, "toPrecision", None, "-1.5"),
        (-1.5e0, "toPrecision", Some(1.0), "-2"),
        (-1.5e0, "toPrecision", Some(3.0), "-1.50"),
        (-1.5e0, "toPrecision", Some(8.0), "-1.5000000"),
        (-1.5e0, "toString", None, "-1.5"),
        (1.25e-1, "toFixed", None, "0"),
        (1.25e-1, "toExponential", None, "1.25e-1"),
        (1.25e-1, "toFixed", Some(0.0), "0"),
        (1.25e-1, "toExponential", Some(0.0), "1e-1"),
        (1.25e-1, "toFixed", Some(2.0), "0.13"),
        (1.25e-1, "toExponential", Some(2.0), "1.25e-1"),
        (1.25e-1, "toFixed", Some(5.0), "0.12500"),
        (1.25e-1, "toExponential", Some(5.0), "1.25000e-1"),
        (1.25e-1, "toPrecision", None, "0.125"),
        (1.25e-1, "toPrecision", Some(1.0), "0.1"),
        (1.25e-1, "toPrecision", Some(3.0), "0.125"),
        (1.25e-1, "toPrecision", Some(8.0), "0.12500000"),
        (1.25e-1, "toString", None, "0.125"),
        (1.005e0, "toFixed", None, "1"),
        (1.005e0, "toExponential", None, "1.005e+0"),
        (1.005e0, "toFixed", Some(0.0), "1"),
        (1.005e0, "toExponential", Some(0.0), "1e+0"),
        (1.005e0, "toFixed", Some(2.0), "1.00"),
        (1.005e0, "toExponential", Some(2.0), "1.00e+0"),
        (1.005e0, "toFixed", Some(5.0), "1.00500"),
        (1.005e0, "toExponential", Some(5.0), "1.00500e+0"),
        (1.005e0, "toPrecision", None, "1.005"),
        (1.005e0, "toPrecision", Some(1.0), "1"),
        (1.005e0, "toPrecision", Some(3.0), "1.00"),
        (1.005e0, "toPrecision", Some(8.0), "1.0050000"),
        (1.005e0, "toString", None, "1.005"),
        (1.23456e2, "toFixed", None, "123"),
        (1.23456e2, "toExponential", None, "1.23456e+2"),
        (1.23456e2, "toFixed", Some(0.0), "123"),
        (1.23456e2, "toExponential", Some(0.0), "1e+2"),
        (1.23456e2, "toFixed", Some(2.0), "123.46"),
        (1.23456e2, "toExponential", Some(2.0), "1.23e+2"),
        (1.23456e2, "toFixed", Some(5.0), "123.45600"),
        (1.23456e2, "toExponential", Some(5.0), "1.23456e+2"),
        (1.23456e2, "toPrecision", None, "123.456"),
        (1.23456e2, "toPrecision", Some(1.0), "1e+2"),
        (1.23456e2, "toPrecision", Some(3.0), "123"),
        (1.23456e2, "toPrecision", Some(8.0), "123.45600"),
        (1.23456e2, "toString", None, "123.456"),
        (1e21, "toFixed", None, "1e+21"),
        (1e21, "toExponential", None, "1e+21"),
        (1e21, "toFixed", Some(0.0), "1e+21"),
        (1e21, "toExponential", Some(0.0), "1e+21"),
        (1e21, "toFixed", Some(2.0), "1e+21"),
        (1e21, "toExponential", Some(2.0), "1.00e+21"),
        (1e21, "toFixed", Some(5.0), "1e+21"),
        (1e21, "toExponential", Some(5.0), "1.00000e+21"),
        (1e21, "toPrecision", None, "1e+21"),
        (1e21, "toPrecision", Some(1.0), "1e+21"),
        (1e21, "toPrecision", Some(3.0), "1.00e+21"),
        (1e21, "toPrecision", Some(8.0), "1.0000000e+21"),
        (1e21, "toString", None, "1e+21"),
        (1e-7, "toFixed", None, "0"),
        (1e-7, "toExponential", None, "1e-7"),
        (1e-7, "toFixed", Some(0.0), "0"),
        (1e-7, "toExponential", Some(0.0), "1e-7"),
        (1e-7, "toFixed", Some(2.0), "0.00"),
        (1e-7, "toExponential", Some(2.0), "1.00e-7"),
        (1e-7, "toFixed", Some(5.0), "0.00000"),
        (1e-7, "toExponential", Some(5.0), "1.00000e-7"),
        (1e-7, "toPrecision", None, "1e-7"),
        (1e-7, "toPrecision", Some(1.0), "1e-7"),
        (1e-7, "toPrecision", Some(3.0), "1.00e-7"),
        (1e-7, "toPrecision", Some(8.0), "1.0000000e-7"),
        (1e-7, "toString", None, "1e-7"),
        (-1e-7, "toFixed", None, "-0"),
        (-1e-7, "toExponential", None, "-1e-7"),
        (-1e-7, "toFixed", Some(0.0), "-0"),
        (-1e-7, "toExponential", Some(0.0), "-1e-7"),
        (-1e-7, "toFixed", Some(2.0), "-0.00"),
        (-1e-7, "toExponential", Some(2.0), "-1.00e-7"),
        (-1e-7, "toFixed", Some(5.0), "-0.00000"),
        (-1e-7, "toExponential", Some(5.0), "-1.00000e-7"),
        (-1e-7, "toPrecision", None, "-1e-7"),
        (-1e-7, "toPrecision", Some(1.0), "-1e-7"),
        (-1e-7, "toPrecision", Some(3.0), "-1.00e-7"),
        (-1e-7, "toPrecision", Some(8.0), "-1.0000000e-7"),
        (-1e-7, "toString", None, "-1e-7"),
        (9.9995e1, "toFixed", None, "100"),
        (9.9995e1, "toExponential", None, "9.9995e+1"),
        (9.9995e1, "toFixed", Some(0.0), "100"),
        (9.9995e1, "toExponential", Some(0.0), "1e+2"),
        (9.9995e1, "toFixed", Some(2.0), "100.00"),
        (9.9995e1, "toExponential", Some(2.0), "1.00e+2"),
        (9.9995e1, "toFixed", Some(5.0), "99.99500"),
        (9.9995e1, "toExponential", Some(5.0), "9.99950e+1"),
        (9.9995e1, "toPrecision", None, "99.995"),
        (9.9995e1, "toPrecision", Some(1.0), "1e+2"),
        (9.9995e1, "toPrecision", Some(3.0), "100"),
        (9.9995e1, "toPrecision", Some(8.0), "99.995000"),
        (9.9995e1, "toString", None, "99.995"),
        (9.5e0, "toFixed", None, "10"),
        (9.5e0, "toExponential", None, "9.5e+0"),
        (9.5e0, "toFixed", Some(0.0), "10"),
        (9.5e0, "toExponential", Some(0.0), "1e+1"),
        (9.5e0, "toFixed", Some(2.0), "9.50"),
        (9.5e0, "toExponential", Some(2.0), "9.50e+0"),
        (9.5e0, "toFixed", Some(5.0), "9.50000"),
        (9.5e0, "toExponential", Some(5.0), "9.50000e+0"),
        (9.5e0, "toPrecision", None, "9.5"),
        (9.5e0, "toPrecision", Some(1.0), "1e+1"),
        (9.5e0, "toPrecision", Some(3.0), "9.50"),
        (9.5e0, "toPrecision", Some(8.0), "9.5000000"),
        (9.5e0, "toString", None, "9.5"),
        (1.234567891e6, "toFixed", None, "1234568"),
        (1.234567891e6, "toExponential", None, "1.234567891e+6"),
        (1.234567891e6, "toFixed", Some(0.0), "1234568"),
        (1.234567891e6, "toExponential", Some(0.0), "1e+6"),
        (1.234567891e6, "toFixed", Some(2.0), "1234567.89"),
        (1.234567891e6, "toExponential", Some(2.0), "1.23e+6"),
        (1.234567891e6, "toFixed", Some(5.0), "1234567.89100"),
        (1.234567891e6, "toExponential", Some(5.0), "1.23457e+6"),
        (1.234567891e6, "toPrecision", None, "1234567.891"),
        (1.234567891e6, "toPrecision", Some(1.0), "1e+6"),
        (1.234567891e6, "toPrecision", Some(3.0), "1.23e+6"),
        (1.234567891e6, "toPrecision", Some(8.0), "1234567.9"),
        (1.234567891e6, "toString", None, "1234567.891"),
        (5e-324, "toFixed", None, "0"),
        (5e-324, "toExponential", None, "5e-324"),
        (5e-324, "toFixed", Some(0.0), "0"),
        (5e-324, "toExponential", Some(0.0), "5e-324"),
        (5e-324, "toFixed", Some(2.0), "0.00"),
        (5e-324, "toExponential", Some(2.0), "4.94e-324"),
        (5e-324, "toFixed", Some(5.0), "0.00000"),
        (5e-324, "toExponential", Some(5.0), "4.94066e-324"),
        (5e-324, "toPrecision", None, "5e-324"),
        (5e-324, "toPrecision", Some(1.0), "5e-324"),
        (5e-324, "toPrecision", Some(3.0), "4.94e-324"),
        (5e-324, "toPrecision", Some(8.0), "4.9406565e-324"),
        (5e-324, "toString", None, "5e-324"),
        (f64::NAN, "toFixed", None, "NaN"),
        (f64::NAN, "toExponential", None, "NaN"),
        (f64::NAN, "toFixed", Some(0.0), "NaN"),
        (f64::NAN, "toExponential", Some(0.0), "NaN"),
        (f64::NAN, "toFixed", Some(2.0), "NaN"),
        (f64::NAN, "toExponential", Some(2.0), "NaN"),
        (f64::NAN, "toFixed", Some(5.0), "NaN"),
        (f64::NAN, "toExponential", Some(5.0), "NaN"),
        (f64::NAN, "toPrecision", None, "NaN"),
        (f64::NAN, "toPrecision", Some(1.0), "NaN"),
        (f64::NAN, "toPrecision", Some(3.0), "NaN"),
        (f64::NAN, "toPrecision", Some(8.0), "NaN"),
        (f64::NAN, "toString", None, "NaN"),
        (f64::INFINITY, "toFixed", None, "Infinity"),
        (f64::INFINITY, "toExponential", None, "Infinity"),
        (f64::INFINITY, "toFixed", Some(0.0), "Infinity"),
        (f64::INFINITY, "toExponential", Some(0.0), "Infinity"),
        (f64::INFINITY, "toFixed", Some(2.0), "Infinity"),
        (f64::INFINITY, "toExponential", Some(2.0), "Infinity"),
        (f64::INFINITY, "toFixed", Some(5.0), "Infinity"),
        (f64::INFINITY, "toExponential", Some(5.0), "Infinity"),
        (f64::INFINITY, "toPrecision", None, "Infinity"),
        (f64::INFINITY, "toPrecision", Some(1.0), "Infinity"),
        (f64::INFINITY, "toPrecision", Some(3.0), "Infinity"),
        (f64::INFINITY, "toPrecision", Some(8.0), "Infinity"),
        (f64::INFINITY, "toString", None, "Infinity"),
        (f64::NEG_INFINITY, "toFixed", None, "-Infinity"),
        (f64::NEG_INFINITY, "toExponential", None, "-Infinity"),
        (f64::NEG_INFINITY, "toFixed", Some(0.0), "-Infinity"),
        (f64::NEG_INFINITY, "toExponential", Some(0.0), "-Infinity"),
        (f64::NEG_INFINITY, "toFixed", Some(2.0), "-Infinity"),
        (f64::NEG_INFINITY, "toExponential", Some(2.0), "-Infinity"),
        (f64::NEG_INFINITY, "toFixed", Some(5.0), "-Infinity"),
        (f64::NEG_INFINITY, "toExponential", Some(5.0), "-Infinity"),
        (f64::NEG_INFINITY, "toPrecision", None, "-Infinity"),
        (f64::NEG_INFINITY, "toPrecision", Some(1.0), "-Infinity"),
        (f64::NEG_INFINITY, "toPrecision", Some(3.0), "-Infinity"),
        (f64::NEG_INFINITY, "toPrecision", Some(8.0), "-Infinity"),
        (f64::NEG_INFINITY, "toString", None, "-Infinity"),
        (100.0, "toFixed", None, "100"),
        (100.0, "toExponential", None, "1e+2"),
        (100.0, "toFixed", Some(0.0), "100"),
        (100.0, "toExponential", Some(0.0), "1e+2"),
        (100.0, "toFixed", Some(2.0), "100.00"),
        (100.0, "toExponential", Some(2.0), "1.00e+2"),
        (100.0, "toFixed", Some(5.0), "100.00000"),
        (100.0, "toExponential", Some(5.0), "1.00000e+2"),
        (100.0, "toPrecision", None, "100"),
        (100.0, "toPrecision", Some(1.0), "1e+2"),
        (100.0, "toPrecision", Some(3.0), "100"),
        (100.0, "toPrecision", Some(8.0), "100.00000"),
        (100.0, "toString", None, "100"),
        (1.234e-6, "toFixed", None, "0"),
        (1.234e-6, "toExponential", None, "1.234e-6"),
        (1.234e-6, "toFixed", Some(0.0), "0"),
        (1.234e-6, "toExponential", Some(0.0), "1e-6"),
        (1.234e-6, "toFixed", Some(2.0), "0.00"),
        (1.234e-6, "toExponential", Some(2.0), "1.23e-6"),
        (1.234e-6, "toFixed", Some(5.0), "0.00000"),
        (1.234e-6, "toExponential", Some(5.0), "1.23400e-6"),
        (1.234e-6, "toPrecision", None, "0.000001234"),
        (1.234e-6, "toPrecision", Some(1.0), "0.000001"),
        (1.234e-6, "toPrecision", Some(3.0), "0.00000123"),
        (1.234e-6, "toPrecision", Some(8.0), "0.0000012340000"),
        (1.234e-6, "toString", None, "0.000001234"),
    ];
    for (number, method, argument, expected) in cases {
        // Act
        let arguments: Vec<Value> = argument.iter().map(|digits| Value::Number(*digits)).collect();
        let text = number_method(method, *number, &arguments);

        // Assert
        assert_eq!(text.as_deref(), Some(*expected), "{number:e}.{method}({argument:?})");
    }
}
