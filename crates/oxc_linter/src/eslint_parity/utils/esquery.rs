//! Port of the npm package `esquery`, which matches AST selectors such as `CallExpression > .callee`.
//!
//! ESLint accepts these selectors in options like `ignoredNodes`.

use std::{fmt, str::Chars};

use lazy_regex::Regex;

use oxc_syntax::number::ToJsString;

use super::{
    estree_tree::{EstreeId, EstreeTree, Value, Visit},
    js_regex::js_regex,
};

/// A parsed selector.
#[derive(Debug, Clone)]
pub enum Selector {
    /// `*`
    Wildcard,
    /// `Identifier`, in lower case.
    Type(String),
    /// Start of a relative selector in `:has(> a)`.
    ExactNode,
    /// `.a.b`
    Field(Vec<String>),
    /// `[a.b=1]`
    Attribute(Vec<String>, Test),
    /// `:matches(a, b)`, `:is(a, b)` and `a, b`
    Matches(Vec<Selector>),
    /// `a[b]:not(c)`
    Compound(Vec<Selector>),
    Not(Vec<Selector>),
    Has(Vec<Selector>),
    /// `a > b`, `a b`, `a ~ b` and `a + b`
    Combined(Combinator, Box<Side>, Box<Side>),
    /// `:nth-child(1)`, and `:nth-last-child(1)` with a negative number.
    NthChild(i64),
    /// `:statement`
    Class(Class),
}

/// One side of a combinator. `!` marks the subject, which only `~` and `+` read.
#[derive(Debug, Clone)]
pub struct Side {
    selector: Selector,
    is_subject: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Combinator {
    Child,
    Descendant,
    Sibling,
    Adjacent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Class {
    Statement,
    Declaration,
    Pattern,
    Expression,
    Function,
}

/// What an attribute selector asks about the value.
#[derive(Clone)]
pub enum Test {
    /// `[a]`
    Exists,
    /// `[a=1]`, `[a="b"]` and `[a=b]`
    Equals(String),
    NotEquals(String),
    /// `[a=/b/]`
    Regex(Regex),
    NotRegex(Regex),
    /// `[a=type(string)]`
    TypeOf(String),
    NotTypeOf(String),
    /// `[a<1]` and the like.
    Compare(Order, Literal),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Order {
    Less,
    LessOrEqual,
    Greater,
    GreaterOrEqual,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Literal {
    Number(f64),
    String(String),
}

impl fmt::Debug for Test {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Test")
    }
}

impl Selector {
    /// # Errors
    /// Returns the reason if `esquery` would refuse the selector.
    pub fn parse(source: &str) -> Result<Self, String> {
        let mut parser = Parser { chars: source.chars() };
        parser.skip_spaces();
        let selector = parser.selectors();
        parser.skip_spaces();
        match selector {
            Some(selector) if parser.chars.as_str().is_empty() => Ok(selector),
            _ => {
                let position = source.len() - parser.chars.as_str().len();
                Err(format!("Syntax error in selector \"{source}\" at position {position}"))
            }
        }
    }

    /// Whether the selector matches the node in its tree.
    pub fn matches(&self, tree: &EstreeTree, node: EstreeId) -> bool {
        self.matches_below(tree, node, None)
    }

    /// @param `top` - Node that `:has()` searches in. Its ancestors do not count there.
    fn matches_below(&self, tree: &EstreeTree, node: EstreeId, top: Option<EstreeId>) -> bool {
        let parent = |node: EstreeId| if top == Some(node) { None } else { tree.parent(node) };
        match self {
            Self::Wildcard => true,
            Self::Type(name) => tree.r#type(node).eq_ignore_ascii_case(name),
            Self::ExactNode => parent(node).is_none(),
            Self::Field(path) => {
                let mut ancestor = Some(node);
                for _ in path {
                    ancestor = ancestor.and_then(parent);
                }
                ancestor.is_some_and(|ancestor| {
                    is_in_path(tree, Value::Node(node), Value::Node(ancestor), path)
                })
            }
            Self::Attribute(path, test) => test.accepts(&value_at(tree, node, path)),
            Self::Matches(selectors) => {
                selectors.iter().any(|selector| selector.matches_below(tree, node, top))
            }
            Self::Compound(selectors) => {
                selectors.iter().all(|selector| selector.matches_below(tree, node, top))
            }
            Self::Not(selectors) => {
                !selectors.iter().any(|selector| selector.matches_below(tree, node, top))
            }
            Self::Has(selectors) => {
                let mut stack = vec![node];
                while let Some(inner) = stack.pop() {
                    if selectors.iter().any(|s| s.matches_below(tree, inner, Some(node))) {
                        return true;
                    }
                    stack.extend(tree.children(inner));
                }
                false
            }
            Self::Combined(combinator, left, right) => {
                let is_right = right.selector.matches_below(tree, node, top);
                match combinator {
                    Combinator::Child => {
                        is_right
                            && parent(node)
                                .is_some_and(|p| left.selector.matches_below(tree, p, top))
                    }
                    Combinator::Descendant => {
                        is_right
                            && std::iter::successors(parent(node), |node| parent(*node))
                                .any(|p| left.selector.matches_below(tree, p, top))
                    }
                    Combinator::Sibling | Combinator::Adjacent => {
                        let Some(parent) = parent(node) else { return false };
                        let is_adjacent = *combinator == Combinator::Adjacent;
                        let has = |side: &Side, before: bool| {
                            has_sibling(tree, node, parent, before, is_adjacent, |sibling| {
                                side.selector.matches_below(tree, sibling, top)
                            })
                        };
                        // `esquery` looks for `!` on the left of `~`, and on the right of `+`
                        let is_subject =
                            if is_adjacent { right.is_subject } else { left.is_subject };
                        (is_right && has(left, true))
                            || (is_subject
                                && left.selector.matches_below(tree, node, top)
                                && has(right, false))
                    }
                }
            }
            Self::NthChild(index) => {
                let Some(parent) = parent(node) else { return false };
                tree.fields(parent).iter().any(|(_, value)| {
                    let items = tree.items(*value);
                    let length = i64::try_from(items.len()).unwrap_or(i64::MAX);
                    let at = if *index < 0 { length + index } else { index - 1 };
                    *index != 0
                        && usize::try_from(at)
                            .is_ok_and(|at| items.get(at) == Some(&Value::Node(node)))
                })
            }
            Self::Class(class) => class.matches(tree.r#type(node), || {
                parent(node).is_some_and(|parent| tree.r#type(parent) == "MetaProperty")
            }),
        }
    }
}

impl Selector {
    /// Node types that ESLint tests the selector on, in lower case. `None` stands for all types.
    ///
    /// Only the last part of a selector counts. So `!a ~ b` never matches an `a` in ESLint, although
    /// it does in `esquery` itself.
    fn tested_types(&self) -> Option<Vec<&str>> {
        match self {
            Self::Type(name) => Some(vec![name]),
            Self::Matches(selectors) => {
                let types: Option<Vec<_>> = selectors.iter().map(Self::tested_types).collect();
                Some(types?.concat())
            }
            Self::Compound(selectors) => {
                let mut types = selectors.iter().filter_map(Self::tested_types);
                let mut shared = types.next()?;
                for types in types {
                    shared.retain(|r#type| types.contains(r#type));
                }
                Some(shared)
            }
            Self::Combined(_, _, right) => right.selector.tested_types(),
            // `:function` needs no entry, because it matches no other types anyway
            _ => None,
        }
    }
}

/// Finds all nodes that one of the selectors matches, in the order ESLint visits them.
pub fn select(tree: &EstreeTree, selectors: &[Selector]) -> Vec<EstreeId> {
    let selectors: Vec<_> =
        selectors.iter().map(|selector| (selector, selector.tested_types())).collect();
    let mut found = vec![];
    tree.walk(|event| {
        let Visit::Enter(node) = event else { return };
        let is_match = selectors.iter().any(|(selector, types)| {
            let is_tested = types.as_ref().is_none_or(|types| {
                types.iter().any(|name| name.eq_ignore_ascii_case(tree.r#type(node)))
            });
            is_tested && selector.matches(tree, node)
        });
        if is_match {
            found.push(node);
        }
    });
    found
}

fn has_sibling(
    tree: &EstreeTree,
    node: EstreeId,
    parent: EstreeId,
    before: bool,
    is_adjacent: bool,
    matches: impl Fn(EstreeId) -> bool,
) -> bool {
    tree.fields(parent).iter().any(|(_, value)| {
        let items = tree.items(*value);
        let Some(index) = items.iter().position(|item| *item == Value::Node(node)) else {
            return false;
        };
        let siblings = match (before, is_adjacent) {
            (true, true) => &items[index.saturating_sub(1)..index],
            (true, false) => &items[..index],
            (false, true) => &items[index + 1..items.len().min(index + 2)],
            (false, false) => &items[index + 1..],
        };
        siblings.iter().any(|item| matches!(item, Value::Node(sibling) if matches(*sibling)))
    })
}

fn is_in_path(tree: &EstreeTree, node: Value, from: Value, path: &[String]) -> bool {
    let Some((name, rest)) = path.split_first() else { return node == from };
    let Value::Node(object) = from else { return false };
    match tree.field(object, name) {
        Some(list @ Value::List(..)) => {
            tree.items(list).iter().any(|item| is_in_path(tree, node, *item, rest))
        }
        Some(value) => is_in_path(tree, node, value, rest),
        None => false,
    }
}

/// Result of reading a path such as `callee.name` from a node.
enum Found {
    Undefined,
    Null,
    Boolean(bool),
    Number(f64),
    BigInt(String),
    String(String),
    /// A node, a list or a regular expression, with its text.
    Object(String),
}

fn value_at(tree: &EstreeTree, node: EstreeId, path: &[String]) -> Found {
    let mut value = Value::Node(node);
    for (index, name) in path.iter().enumerate() {
        let next = match value {
            Value::Node(node) => {
                if let Some(found) = position_at(tree, node, &path[index..])
                    .or_else(|| literal_value(tree, node, &path[index..]))
                {
                    return found;
                }
                tree.field(node, name)
            }
            Value::List(..) if name == "length" && index + 1 == path.len() => {
                return Found::Number(to_float(tree.items(value).len()));
            }
            Value::List(..) => {
                name.parse().ok().and_then(|at: usize| tree.items(value).get(at)).copied()
            }
            Value::Primitive(..) => {
                return match describe(tree, value) {
                    // JavaScript strings have a length too
                    Found::String(text) if name == "length" && index + 1 == path.len() => {
                        Found::Number(to_float(text.encode_utf16().count()))
                    }
                    // `esquery` stops at `null` and returns it
                    Found::Null => Found::Null,
                    _ => Found::Undefined,
                };
            }
        };
        let Some(next) = next else { return Found::Undefined };
        value = next;
    }
    describe(tree, value)
}

/// Reads `start`, `end`, `range` and `loc`, which the tree keeps apart from other fields.
fn position_at(tree: &EstreeTree, node: EstreeId, path: &[String]) -> Option<Found> {
    let source_code = tree.source_code();
    let span = tree.span(node);
    let offset = |offset| Found::Number(to_float(source_code.utf16_offset(offset)));
    let path: Vec<&str> = path.iter().map(String::as_str).collect();
    Some(match path[..] {
        // typescript-eslint gives its nodes only a `range`
        ["start" | "end", ..] if tree.is_typescript() => Found::Undefined,
        ["start"] | ["range", "0"] => offset(span.start),
        ["end"] | ["range", "1"] => offset(span.end),
        ["range", "length"] => Found::Number(2.0),
        ["range"] => {
            Found::Object(format!("{},{}", offset(span.start).text(), offset(span.end).text()))
        }
        ["loc"] | ["loc", "start" | "end"] => Found::Object(OBJECT.to_string()),
        ["loc", side @ ("start" | "end"), name] => {
            let at = if side == "start" { span.start } else { span.end };
            match name {
                "line" => Found::Number(to_float(source_code.line_of(at) + 1)),
                "column" => Found::Number(to_float(source_code.column_of(at))),
                _ => Found::Undefined,
            }
        }
        ["start" | "end" | "range" | "loc", ..] => Found::Undefined,
        _ => return None,
    })
}

/// Reads the `value` of a regular expression or a `BigInt`, which JSON cannot hold.
fn literal_value(tree: &EstreeTree, node: EstreeId, path: &[String]) -> Option<Found> {
    if path.first()? != "value" || tree.r#type(node) != "Literal" {
        return None;
    }
    let found = if let Some(regex) = tree.node(node, "regex") {
        let part =
            |name| tree.field(regex, name).map_or_else(String::new, |v| describe(tree, v).text());
        Found::Object(format!("/{}/{}", part("pattern"), part("flags")))
    } else {
        Found::BigInt(describe(tree, tree.field(node, "bigint")?).text())
    };
    Some(if path.len() == 1 { found } else { Found::Undefined })
}

const OBJECT: &str = "[object Object]";

fn describe(tree: &EstreeTree, value: Value) -> Found {
    let json = match value {
        Value::Node(_) => return Found::Object(OBJECT.to_string()),
        Value::List(..) => {
            let texts: Vec<_> = tree
                .items(value)
                .iter()
                .map(|item| match describe(tree, *item) {
                    Found::Null => String::new(),
                    found => found.text(),
                })
                .collect();
            return Found::Object(texts.join(","));
        }
        Value::Primitive(..) => tree.json(value),
    };
    match json {
        "null" => Found::Null,
        "true" => Found::Boolean(true),
        "false" => Found::Boolean(false),
        _ if json.starts_with('"') => {
            Found::String(serde_json::from_str(json).unwrap_or_else(|_| json.to_string()))
        }
        _ => Found::Number(json.parse().unwrap_or(f64::NAN)),
    }
}

impl Found {
    /// What `"" + value` gives in JavaScript.
    fn text(&self) -> String {
        match self {
            Self::Undefined => "undefined".to_string(),
            Self::Null => "null".to_string(),
            Self::Boolean(value) => value.to_string(),
            Self::Number(value) => value.to_js_string(),
            Self::BigInt(text) | Self::String(text) | Self::Object(text) => text.clone(),
        }
    }

    fn type_of(&self) -> &'static str {
        match self {
            Self::Undefined => "undefined",
            Self::Null | Self::Object(_) => "object",
            Self::Boolean(_) => "boolean",
            Self::Number(_) => "number",
            Self::BigInt(_) => "bigint",
            Self::String(_) => "string",
        }
    }

    /// What `Number(value)` gives in JavaScript.
    fn number(&self) -> f64 {
        match self {
            Self::Undefined => f64::NAN,
            Self::Null => 0.0,
            Self::Boolean(value) => f64::from(u8::from(*value)),
            Self::Number(value) => *value,
            Self::BigInt(text) | Self::String(text) | Self::Object(text) => to_number(text),
        }
    }
}

#[expect(clippy::cast_precision_loss, reason = "files are under 4 GiB")]
fn to_float(count: usize) -> f64 {
    count as f64
}

fn to_number(text: &str) -> f64 {
    let text = text.trim();
    if text.is_empty() { 0.0 } else { text.parse().unwrap_or(f64::NAN) }
}

impl Test {
    fn accepts(&self, found: &Found) -> bool {
        match self {
            Self::Exists => !matches!(found, Found::Undefined | Found::Null),
            Self::Equals(text) => found.text() == *text,
            Self::NotEquals(text) => found.text() != *text,
            Self::Regex(regex) => matches!(found, Found::String(text) if regex.is_match(text)),
            Self::NotRegex(regex) => !regex.is_match(&found.text()),
            Self::TypeOf(name) => found.type_of() == name,
            Self::NotTypeOf(name) => found.type_of() != name,
            Self::Compare(order, literal) => {
                let ordering = match (found, literal) {
                    // Two strings compare as text, and an object turns into one first
                    (Found::String(found) | Found::Object(found), Literal::String(text)) => {
                        found.partial_cmp(text)
                    }
                    (_, Literal::String(text)) => found.number().partial_cmp(&to_number(text)),
                    (_, Literal::Number(number)) => found.number().partial_cmp(number),
                };
                ordering.is_some_and(|ordering| match order {
                    Order::Less => ordering.is_lt(),
                    Order::LessOrEqual => ordering.is_le(),
                    Order::Greater => ordering.is_gt(),
                    Order::GreaterOrEqual => ordering.is_ge(),
                })
            }
        }
    }
}

impl Class {
    fn matches(self, r#type: &str, is_in_meta_property: impl Fn() -> bool) -> bool {
        let is_expression = || {
            r#type.ends_with("Expression")
                || r#type.ends_with("Literal")
                || (r#type == "Identifier" && !is_in_meta_property())
                || r#type == "MetaProperty"
        };
        match self {
            Self::Statement => r#type.ends_with("Statement") || r#type.ends_with("Declaration"),
            Self::Declaration => r#type.ends_with("Declaration"),
            Self::Pattern => r#type.ends_with("Pattern") || is_expression(),
            Self::Expression => is_expression(),
            Self::Function => matches!(
                r#type,
                "FunctionDeclaration" | "FunctionExpression" | "ArrowFunctionExpression"
            ),
        }
    }
}

/// Follows the grammar of `esquery`. Each method returns `None` where the grammar has no match.
struct Parser<'s> {
    chars: Chars<'s>,
}

impl Parser<'_> {
    fn eat(&mut self, text: &str) -> bool {
        let Some(rest) = self.chars.as_str().strip_prefix(text) else { return false };
        self.chars = rest.chars();
        true
    }

    fn skip_spaces(&mut self) {
        self.chars = self.chars.as_str().trim_start_matches(' ').chars();
    }

    fn take_while(&mut self, accepts: impl Fn(char) -> bool) -> Option<String> {
        let text = self.chars.as_str();
        let end = text.find(|char| !accepts(char)).unwrap_or(text.len());
        let (taken, rest) = text.split_at(end);
        self.chars = rest.chars();
        (!taken.is_empty()).then(|| taken.to_string())
    }

    fn name(&mut self) -> Option<String> {
        self.take_while(|char| !" [],():#!=><~+.".contains(char))
    }

    /// `a.b.c`
    fn path(&mut self) -> Option<Vec<String>> {
        let mut path = vec![self.name()?];
        while self.eat(".") {
            path.push(self.name()?);
        }
        Some(path)
    }

    /// Selectors with commas between them.
    fn list(
        &mut self,
        mut one: impl FnMut(&mut Self) -> Option<Selector>,
    ) -> Option<Vec<Selector>> {
        let mut list = vec![one(self)?];
        loop {
            let before = self.chars.clone();
            self.skip_spaces();
            if !self.eat(",") {
                self.chars = before;
                return Some(list);
            }
            self.skip_spaces();
            list.push(one(self)?);
        }
    }

    fn selectors(&mut self) -> Option<Selector> {
        let mut list = self.list(Self::selector)?;
        Some(if list.len() == 1 { list.remove(0) } else { Selector::Matches(list) })
    }

    fn combinator(&mut self) -> Option<Combinator> {
        let before = self.chars.clone();
        self.skip_spaces();
        let combinator = if self.eat(">") {
            Combinator::Child
        } else if self.eat("~") {
            Combinator::Sibling
        } else if self.eat("+") {
            Combinator::Adjacent
        } else {
            self.chars = before;
            if !self.eat(" ") {
                return None;
            }
            Combinator::Descendant
        };
        self.skip_spaces();
        Some(combinator)
    }

    fn selector(&mut self) -> Option<Selector> {
        let left = self.sequence()?;
        Some(self.combine(left).selector)
    }

    fn combine(&mut self, first: Side) -> Side {
        let mut left = first;
        loop {
            let before = self.chars.clone();
            let next =
                self.combinator().and_then(|combinator| Some((combinator, self.sequence()?)));
            let Some((combinator, right)) = next else {
                self.chars = before;
                return left;
            };
            let selector = Selector::Combined(combinator, Box::new(left), Box::new(right));
            left = Side { selector, is_subject: false };
        }
    }

    /// A selector in `:has()`, which can start with a combinator.
    fn relative_selector(&mut self) -> Option<Selector> {
        let combinator = self.combinator();
        let selector = self.selector()?;
        Some(match combinator {
            Some(combinator) => {
                let side = |selector| Box::new(Side { selector, is_subject: false });
                Selector::Combined(combinator, side(Selector::ExactNode), side(selector))
            }
            None => selector,
        })
    }

    fn sequence(&mut self) -> Option<Side> {
        let is_subject = self.eat("!");
        let mut atoms = vec![self.atom()?];
        loop {
            let before = self.chars.clone();
            let Some(atom) = self.atom() else {
                self.chars = before;
                break;
            };
            atoms.push(atom);
        }
        let selector = if atoms.len() == 1 { atoms.remove(0) } else { Selector::Compound(atoms) };
        Some(Side { selector, is_subject })
    }

    fn atom(&mut self) -> Option<Selector> {
        if self.eat("*") {
            return Some(Selector::Wildcard);
        }
        if self.eat("[") {
            self.skip_spaces();
            let attribute = self.attribute()?;
            self.skip_spaces();
            return self.eat("]").then_some(attribute);
        }
        if self.eat(".") {
            return self.path().map(Selector::Field);
        }
        if self.eat(":") {
            return self.pseudo();
        }
        self.eat("#");
        self.name().map(|name| Selector::Type(name.to_ascii_lowercase()))
    }

    fn pseudo(&mut self) -> Option<Selector> {
        for (name, wrap) in [
            ("not(", Selector::Not as fn(Vec<Selector>) -> Selector),
            ("matches(", Selector::Matches),
            ("is(", Selector::Matches),
            ("has(", Selector::Has),
        ] {
            if self.eat(name) {
                self.skip_spaces();
                let list = if name == "has(" {
                    self.list(Self::relative_selector)
                } else {
                    self.list(Self::selector)
                }?;
                self.skip_spaces();
                return self.eat(")").then(|| wrap(list));
            }
        }
        for (name, sign) in [("nth-child(", 1), ("nth-last-child(", -1)] {
            if self.eat(name) {
                self.skip_spaces();
                let index: i64 = self.take_while(|char| char.is_ascii_digit())?.parse().ok()?;
                self.skip_spaces();
                return self.eat(")").then_some(Selector::NthChild(sign * index));
            }
        }
        if self.eat("first-child") {
            return Some(Selector::NthChild(1));
        }
        if self.eat("last-child") {
            return Some(Selector::NthChild(-1));
        }
        let class = match self.name()?.to_ascii_lowercase().as_str() {
            "statement" => Class::Statement,
            "declaration" => Class::Declaration,
            "pattern" => Class::Pattern,
            "expression" => Class::Expression,
            "function" => Class::Function,
            _ => return None,
        };
        Some(Selector::Class(class))
    }

    fn attribute(&mut self) -> Option<Selector> {
        let path = self.path()?;
        let after_path = self.chars.clone();
        self.skip_spaces();
        let order = if self.eat("!=") {
            Some(Err(true))
        } else if self.eat("=") {
            Some(Err(false))
        } else if self.eat("<=") {
            Some(Ok(Order::LessOrEqual))
        } else if self.eat(">=") {
            Some(Ok(Order::GreaterOrEqual))
        } else if self.eat("<") {
            Some(Ok(Order::Less))
        } else if self.eat(">") {
            Some(Ok(Order::Greater))
        } else {
            None
        };
        let Some(order) = order else {
            self.chars = after_path;
            return Some(Selector::Attribute(path, Test::Exists));
        };
        self.skip_spaces();
        let test = match order {
            Ok(order) => Test::Compare(order, self.literal()?),
            Err(is_negative) => self.equality(is_negative)?,
        };
        Some(Selector::Attribute(path, test))
    }

    fn equality(&mut self, is_negative: bool) -> Option<Test> {
        if self.eat("type(") {
            self.skip_spaces();
            let name = self.take_while(|char| char != ' ' && char != ')')?;
            self.skip_spaces();
            return self
                .eat(")")
                .then(|| if is_negative { Test::NotTypeOf(name) } else { Test::TypeOf(name) });
        }
        if self.eat("/") {
            let pattern = self.take_while(|char| char != '/')?;
            if !self.eat("/") {
                return None;
            }
            let flags = self.take_while(|char| "imsu".contains(char)).unwrap_or_default();
            // `u` changes nothing that the Rust engine does another way
            let flags: String = flags.chars().filter(|flag| *flag != 'u').collect();
            let regex = js_regex(&pattern).ok()?;
            let regex = if flags.is_empty() {
                regex
            } else {
                Regex::new(&format!("(?{flags}){}", regex.as_str())).ok()?
            };
            return Some(if is_negative { Test::NotRegex(regex) } else { Test::Regex(regex) });
        }
        let text = match self.literal()? {
            Literal::String(text) => text,
            Literal::Number(number) => number.to_js_string(),
        };
        Some(if is_negative { Test::NotEquals(text) } else { Test::Equals(text) })
    }

    fn literal(&mut self) -> Option<Literal> {
        for quote in ['"', '\''] {
            if self.eat(quote.encode_utf8(&mut [0; 4])) {
                return self.quoted(quote).map(Literal::String);
            }
        }
        // A number can also start a name, as in `[a=1b]`, which the grammar then refuses
        let before = self.chars.clone();
        let digits = self.take_while(|char| char.is_ascii_digit()).unwrap_or_default();
        let fraction =
            if self.eat(".") { self.take_while(|char| char.is_ascii_digit()) } else { None };
        match fraction {
            Some(fraction) => {
                return format!("{digits}.{fraction}").parse().ok().map(Literal::Number);
            }
            None if !digits.is_empty() && !before.as_str()[digits.len()..].starts_with('.') => {
                return digits.parse().ok().map(Literal::Number);
            }
            None => self.chars = before,
        }
        self.name().map(Literal::String)
    }

    fn quoted(&mut self, quote: char) -> Option<String> {
        let mut text = String::new();
        loop {
            match self.chars.next()? {
                '\\' => text.push(match self.chars.next()? {
                    'b' => '\u{8}',
                    'f' => '\u{c}',
                    'n' => '\n',
                    'r' => '\r',
                    't' => '\t',
                    'v' => '\u{b}',
                    other => other,
                }),
                char if char == quote => return Some(text),
                char => text.push(char),
            }
        }
    }
}
