use oxc_ast::AstType;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use std::cmp::Ordering;

use cow_utils::CowUtils;
use oxc_ecmascript::StringToNumber;
use oxc_span::Span;
use rustc_hash::{FxHashMap, FxHashSet};
use schemars::JsonSchema;
use serde::Deserialize;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        collation::locale_compare,
        estree_tree::EstreeId,
        js_text::from_units,
        react::{JsValue, Kind, Node, React, compare_utf16},
        react_presence::may_name,
        react_prop_types::is_prop_wrapper_function,
    },
    rule::{DefaultRuleConfig, Rule},
};

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires `propTypes` in alphabetical order.
    ///
    /// Options can ask for required props first (`requiredFirst`), for callbacks last (`callbacksLast`), ignore case (`ignoreCase`), turn off the alphabetical order (`noSortAlphabetically`), and also check `PropTypes.shape` (`sortShapeProp`) and TypeScript types (`checkTypes`).
    ///
    /// ### Why is this bad?
    ///
    /// A sorted list makes it easier to find a prop and to see that one is missing.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// function Component(props) {
    ///   return <div>{props.a}</div>;
    /// }
    /// Component.propTypes = { b: PropTypes.string, a: PropTypes.number };
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// function Component(props) {
    ///   return <div>{props.a}</div>;
    /// }
    /// Component.propTypes = { a: PropTypes.number, b: PropTypes.string };
    /// ```
    SortPropTypes,
    react,
    style,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Require `propTypes` in alphabetical order.",
);

#[derive(Debug, Default, Clone, Deserialize)]
pub struct SortPropTypes(Box<Config>);

#[expect(clippy::struct_excessive_bools, reason = "the original has these options")]
#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Config {
    /// Whether required props come before all others.
    required_first: bool,
    /// Whether props such as `onClick` come behind all others.
    callbacks_last: bool,
    /// Whether to compare without case.
    ignore_case: bool,
    /// Whether to leave the alphabetical order alone.
    no_sort_alphabetically: bool,
    /// Whether to check the objects in `PropTypes.shape` too.
    sort_shape_prop: bool,
    /// Whether to check the types of props in TypeScript too.
    check_types: bool,
}

impl Rule for SortPropTypes {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        DefaultRuleConfig::<Self>::from_value(value).map(DefaultRuleConfig::into_inner)
    }

    fn run_once(&self, ctx: &LintContext) {
        let config = &*self.0;
        // A field `props` with a type counts as `propTypes`
        let has_place = config.sort_shape_prop
            || config.check_types
            || ctx.nodes().contains(AstType::Class)
            || may_name("propTypes", ctx);
        if !has_place {
            return;
        }
        let react = ctx.react();
        // Types with a name that the walk has seen. Later ones of the same name do not count
        let mut types: FxHashMap<&str, Node> = FxHashMap::default();
        for node in react.nodes_of([
            Kind::CallExpression,
            Kind::PropertyDefinition,
            Kind::MemberExpression,
            Kind::ObjectExpression,
            Kind::TSTypeAliasDeclaration,
            Kind::FunctionDeclaration,
            Kind::ArrowFunctionExpression,
        ]) {
            match node.kind() {
                Kind::CallExpression if config.sort_shape_prop && is_shape(node) => {
                    let shape = node.nodes("arguments").next();
                    let object = shape.and_then(|shape| {
                        if shape.is(Kind::Identifier) {
                            react.variable_value(node, shape.name()?)
                        } else {
                            Some(shape)
                        }
                    });
                    self.check_list(react, object, "properties");
                }
                Kind::PropertyDefinition if node.is_prop_types_declaration() => {
                    self.check_value(react, node.get("value"));
                }
                Kind::MemberExpression if node.is_prop_types_declaration() => {
                    self.check_value(react, node.parent().and_then(|parent| parent.get("right")));
                }
                Kind::ObjectExpression => {
                    for property in node.nodes("properties") {
                        let object =
                            property.get("value").filter(|it| it.is(Kind::ObjectExpression));
                        if property.is_prop_types_declaration() {
                            self.check_list(react, object, "properties");
                        }
                    }
                }
                Kind::TSTypeAliasDeclaration => {
                    let literal =
                        node.get("typeAnnotation").filter(|types| types.is(Kind::TSTypeLiteral));
                    if let Some(literal) = literal
                        && let Some(name) = node.get("id").and_then(Node::name)
                    {
                        types.entry(name).or_insert(literal);
                    }
                }
                Kind::FunctionDeclaration | Kind::ArrowFunctionExpression if config.check_types => {
                    let annotation = node.nodes("params").next().and_then(|parameter| {
                        parameter.get("typeAnnotation")?.get("typeAnnotation")
                    });
                    let literal = annotation.and_then(|annotation| match annotation.kind() {
                        Kind::TSTypeReference => {
                            types.get(annotation.get("typeName")?.name()?).copied()
                        }
                        Kind::TSTypeLiteral => Some(annotation),
                        _ => None,
                    });
                    self.check_list(react, literal, "members");
                }
                _ => {}
            }
        }
    }
}

impl SortPropTypes {
    /// `checkNode`.
    fn check_value<'c, 'a>(&self, react: React<'c, 'a>, node: Option<Node<'c, 'a>>) {
        let mut node = node;
        while let Some(call) = node.filter(|node| node.is(Kind::CallExpression)) {
            let callee = call.get("callee").and_then(Node::name);
            if !is_prop_wrapper_function(react, callee) {
                return;
            }
            node = call.nodes("arguments").next();
        }
        let Some(node) = node else { return };
        let object = match node.kind() {
            Kind::ObjectExpression => Some(node),
            Kind::Identifier => node.name().and_then(|name| react.variable_value(node, name)),
            _ => None,
        };
        self.check_list(react, object, "properties");
    }

    /// `checkSorted`.
    fn check_list<'c, 'a>(&self, react: React<'c, 'a>, owner: Option<Node<'c, 'a>>, field: &str) {
        let Some(owner) = owner else { return };
        let config = &*self.0;
        let declarations: Vec<Node> = owner.nodes(field).collect();
        let mut reported = FxHashSet::default();
        let mut previous: Option<Node> = None;
        for current in &declarations {
            // Each part between two spreads has an order of its own
            if current.is(Kind::SpreadElement) {
                previous = None;
                continue;
            }
            let Some(before) = previous.replace(*current) else { continue };
            let (before_name, name) =
                (declared_name(react, before), declared_name(react, *current));
            if config.required_first {
                let is_required = is_required(*current);
                if is_required != self::is_required(before) {
                    if is_required {
                        self.report(
                            react,
                            *current,
                            "Required prop types must be listed before all other prop types",
                            &declarations,
                        );
                    }
                    continue;
                }
            }
            if config.callbacks_last {
                let is_callback = is_callback(&name.to_text());
                if is_callback != self::is_callback(&before_name.to_text()) {
                    if !is_callback {
                        // The original reports a callback once, however many props follow it
                        if reported.insert(before.id()) {
                            self.report(
                                react,
                                before,
                                "Callback prop types must be listed after all other prop types",
                                &declarations,
                            );
                        }
                        previous = Some(before);
                    }
                    continue;
                }
            }
            if !config.no_sort_alphabetically && self.is_before(&name, &before_name) {
                self.report(
                    react,
                    *current,
                    "Prop types declarations should be sorted alphabetically",
                    &declarations,
                );
                previous = Some(before);
            }
        }
    }

    /// `name < before` of two names, which can also be numbers.
    fn is_before(&self, name: &JsValue, before: &JsValue) -> bool {
        if self.0.ignore_case {
            let (name, before) = (name.to_text(), before.to_text());
            return compare_utf16(&name.cow_to_lowercase(), &before.cow_to_lowercase()).is_lt();
        }
        match (name, before) {
            (JsValue::String(name), JsValue::String(before)) => compare_utf16(name, before).is_lt(),
            _ => to_number(name) < to_number(before),
        }
    }

    fn report(&self, react: React, node: Node, message: &'static str, declarations: &[Node]) {
        let error = OxcDiagnostic::warn(message).with_label(node.span());
        react.context().diagnostic_with_fix(error, |fixer| {
            let (span, text) = Sorter::new(react, &self.0).sort(declarations);
            fixer.replace(span, text)
        });
    }
}

/// `getKey`: the name of a prop as the original compares it.
fn declared_name(react: React, node: Node) -> JsValue {
    let key = node.get("key");
    if let Some(value) = key.map(Node::value).filter(JsValue::is_truthy) {
        return value;
    }
    // The original gets the text of the whole file for a member without a name
    let text = key.map_or_else(|| react.source(), Node::text);
    JsValue::of(Some(text))
}

/// What a comparison with a number makes out of a value.
fn to_number(value: &JsValue) -> f64 {
    match value {
        JsValue::Number(value) => *value,
        value => value.to_text().as_str().string_to_number(),
    }
}

fn is_required(node: Node) -> bool {
    node.is(Kind::Property) && node.get("value").and_then(Node::property_name) == Some("isRequired")
}

/// Whether a name starts like `onClick`.
fn is_callback(name: &str) -> bool {
    name.strip_prefix("on")
        .is_some_and(|rest| rest.starts_with(|first: char| first.is_ascii_uppercase()))
}

/// Whether the node is a call of `PropTypes.shape`.
fn is_shape(node: Node) -> bool {
    node.get("callee").and_then(Node::property_name) == Some("shape")
}

/// `fixPropTypesSort`: writes the declarations in the wanted order.
///
/// It works on UTF-16 like the original, which cuts strings at positions of the old text.
struct Sorter<'c, 'a, 'o> {
    react: React<'c, 'a>,
    config: &'o Config,
    text: Vec<u16>,
    /// Ranges of the declarations with the comments around them.
    ranges: FxHashMap<EstreeId, (usize, usize)>,
}

impl<'c, 'a, 'o> Sorter<'c, 'a, 'o> {
    fn new(react: React<'c, 'a>, config: &'o Config) -> Self {
        let text = react.source().encode_utf16().collect();
        Self { react, config, text, ranges: FxHashMap::default() }
    }

    fn sort(mut self, declarations: &[Node]) -> (Span, String) {
        let sorted = self.sort_in(declarations, self.text.clone());
        let range = |sorter: &Self, node: Option<&Node>| {
            node.map_or(Span::empty(0), |node| sorter.span_with_comments(*node))
        };
        let start = range(&self, declarations.first()).start;
        let end = range(&self, declarations.last()).end;
        let units = slice(&sorted, self.offset(start), self.offset(end));
        (Span::new(start, end), from_units(units.iter().copied()))
    }

    /// Position in UTF-16 of a position in the source text.
    fn offset(&self, position: u32) -> usize {
        let source = self.react.source();
        if self.text.len() == source.len() {
            return position as usize;
        }
        source[..position as usize].encode_utf16().count()
    }

    fn span_with_comments(&self, node: Node) -> Span {
        let start = self.react.comments_before(node).map_or(node.span().start, |(it, _)| it.start);
        let end = self.react.comments_after(node).map_or(node.span().end, |(it, _)| it.end);
        Span::new(start, end)
    }

    /// `sortInSource`.
    ///
    /// @param `source` - Text of the file, in which later parts can already have a new order.
    fn sort_in(&mut self, nodes: &[Node], source: Vec<u16>) -> Vec<u16> {
        for node in nodes {
            let span = self.span_with_comments(*node);
            self.ranges.insert(node.id(), (self.offset(span.start), self.offset(span.end)));
        }
        let original = source.clone();
        let mut source = source;
        for group in nodes.split(|node| node.is(Kind::SpreadElement)) {
            let mut sorted = group.to_vec();
            sorted.sort_by(|one, other| self.compare(*one, *other));
            let mut separator = String::new();
            for (node, replacement) in group.iter().zip(&sorted).rev() {
                let (start, end) = self.ranges[&replacement.id()];
                let mut text = slice(&self.text, start, end).to_vec();
                let last = text.last().copied();
                if separator.is_empty()
                    && let Some(sign) =
                        [";", ","].into_iter().find(|sign| last == sign.encode_utf16().next())
                {
                    separator = sign.to_string();
                }
                let shape = replacement.get("value").filter(|value| is_shape(*value));
                let shape = shape.and_then(|shape| shape.nodes("arguments").next());
                if self.config.sort_shape_prop
                    && let Some(shape) = shape.filter(|shape| shape.has_list("properties"))
                {
                    let properties: Vec<Node> = shape.nodes("properties").collect();
                    let sorted = self.sort_in(&properties, original.clone());
                    let span = replacement.span();
                    text = slice(&sorted, self.offset(span.start), self.offset(span.end)).to_vec();
                }
                let separator: Vec<u16> = separator.encode_utf16().collect();
                if self.config.check_types && !text.ends_with(&separator) {
                    text.extend(separator);
                }
                let (start, end) = self.ranges[&node.id()];
                source =
                    [slice(&source, 0, start), &text, slice(&source, end, usize::MAX)].concat();
            }
        }
        source
    }

    /// `sorter`.
    fn compare(&self, one: Node, other: Node) -> Ordering {
        let (one_name, other_name) = (one.key_value().to_text(), other.key_value().to_text());
        let config = self.config;
        let mut order = Ordering::Equal;
        if config.required_first {
            order = order.then(is_required(other).cmp(&is_required(one)));
        }
        if config.callbacks_last {
            order = order.then(is_callback(&one_name).cmp(&is_callback(&other_name)));
        }
        if config.no_sort_alphabetically {
            return order;
        }
        order.then_with(|| {
            if config.ignore_case {
                locale_compare(&one_name, &other_name, "auto")
            } else {
                compare_utf16(&one_name, &other_name)
            }
        })
    }
}

/// `text.slice(start, end)`, which takes positions behind the end too.
fn slice(text: &[u16], start: usize, end: usize) -> &[u16] {
    let end = end.min(text.len());
    &text[start.min(end)..end]
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<SortPropTypes>();
}
