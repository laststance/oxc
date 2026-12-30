use std::cmp::Ordering;

use cow_utils::CowUtils;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind, StaticPropertyName,
    ast::{Expression, ObjectPropertyKind, PropertyKey},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Token;
use oxc_span::{GetSpan, Span};
use oxc_syntax::number::ToJsString;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::natural_compare::natural_compare,
    fixer::{RuleFix, RuleFixer},
    rule::{Rule, TupleRuleConfig},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct SortKeysFix(Box<Config>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default)]
pub struct Config(Order, Options);

/// Direction of the sort.
#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Order {
    #[default]
    Asc,
    Desc,
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct Options {
    /// Sort `B` before `a`.
    case_sensitive: bool,
    /// Sort `a2` before `a10`.
    natural: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self { case_sensitive: true, natural: false }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires the keys of an object literal to be sorted, and fixes them by swapping two
    /// neighbors.
    ///
    /// ### Why is this bad?
    ///
    /// Keys in no order take longer to find and cause more merge conflicts.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// const point = { y: 2, x: 1 };
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const point = { x: 1, y: 2 };
    /// ```
    SortKeysFix,
    sort_keys_fix,
    style,
    tokens,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Require object keys to be sorted.",
);

/// One property of an object, with the name the original reads from its key.
struct Property<'a> {
    span: Span,
    key_span: Span,
    name: StaticPropertyName<'a>,
}

impl Rule for SortKeysFix {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<TupleRuleConfig<Self>>(value).map(TupleRuleConfig::into_inner)
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::ObjectExpression(object) = node.kind() else { return };
        let Config(order, options) = *self.0;
        let mut previous: Option<Property<'a>> = None;
        for property in &object.properties {
            let (span, key) = match property {
                ObjectPropertyKind::ObjectProperty(property) => (property.span, &property.key),
                ObjectPropertyKind::MethodProperty(method) => (method.span, &method.key),
                // A spread starts a new run of keys
                ObjectPropertyKind::SpreadProperty(_) => {
                    previous = None;
                    continue;
                }
            };
            // A key without a name is skipped, so its neighbors are compared with each other
            let Some(name) = property_name(key) else { continue };
            let key_span =
                key.as_expression().map_or_else(|| key.span(), |e| e.without_parentheses().span());
            let current = Property { span, key_span, name };
            if let Some(previous) = &previous
                && !is_in_order(&previous.name, &current.name, order, options)
            {
                report(previous, &current, order, options, ctx);
            }
            previous = Some(current);
        }
    }
}

fn report<'a>(
    previous: &Property<'a>,
    current: &Property<'a>,
    order: Order,
    options: Options,
    ctx: &LintContext<'a>,
) {
    let message = format!(
        "Expected object keys to be in {}{}{}ending order. '{}' should be before '{}'.",
        if options.natural { "natural " } else { "" },
        if options.case_sensitive { "" } else { "insensitive " },
        match order {
            Order::Asc => "asc",
            Order::Desc => "desc",
        },
        current.name.as_js_str().display(),
        previous.name.as_js_str().display(),
    );
    ctx.diagnostic_with_fix(OxcDiagnostic::warn(message).with_label(current.key_span), |fixer| {
        let mut fix = fixer.new_fix_with_capacity(2);
        move_property(&mut fix, &fixer, current.span, previous.span, ctx);
        move_property(&mut fix, &fixer, previous.span, current.span, ctx);
        fix.with_message("Swap these two properties.")
    });
}

/// Writes the property at `from` over the one at `to`. Comments before `from` move with it.
fn move_property<'a>(
    fix: &mut RuleFix,
    fixer: &RuleFixer<'_, 'a>,
    from: Span,
    to: Span,
    ctx: &LintContext<'a>,
) {
    let source_code = ctx.source_code();
    let after = source_code.token_before(from.start).map_or(0, Token::end);
    let mut text = String::new();
    for comment in source_code.comments_in(Span::new(after, from.start)) {
        text.push_str(source_code.text_of(comment.span));
        text.push('\n');
        fix.push(fixer.delete_range(comment.span));
    }
    text.push_str(source_code.text_of(from));
    fix.push(fixer.replace(to, text));
}

/// The name of a key, the way the original's `getStaticPropertyName` and `key.name` give it.
fn property_name<'a>(key: &PropertyKey<'a>) -> Option<StaticPropertyName<'a>> {
    let Some(expression) = key.as_expression() else { return key.static_name() };
    match expression.without_parentheses() {
        // `[a]` counts as `a`
        Expression::Identifier(identifier) => Some(identifier.name.into()),
        Expression::StringLiteral(literal) => Some(literal.value.into()),
        Expression::NumericLiteral(literal) => {
            Some(StaticPropertyName::Owned(literal.value.to_js_compact_str()))
        }
        Expression::BigIntLiteral(literal) => Some(literal.value.as_str().into()),
        Expression::BooleanLiteral(literal) => {
            Some(if literal.value { "true" } else { "false" }.into())
        }
        Expression::NullLiteral(_) => Some("null".into()),
        Expression::RegExpLiteral(literal) => {
            Some(StaticPropertyName::Owned(literal.regex.to_string().into()))
        }
        Expression::TemplateLiteral(template) => template.single_quasi().map(Into::into),
        _ => None,
    }
}

/// Whether `first` may stand before `second`.
fn is_in_order(
    first: &StaticPropertyName<'_>,
    second: &StaticPropertyName<'_>,
    order: Order,
    options: Options,
) -> bool {
    let units = |name: &StaticPropertyName<'_>| {
        let name = name.as_js_str();
        match name.as_str() {
            Some(text) if !options.case_sensitive => {
                text.cow_to_lowercase().encode_utf16().collect::<Vec<_>>()
            }
            // A lone surrogate has no lowercase form
            _ => name.encode_utf16().collect(),
        }
    };
    let (mut first, mut second) = (units(first), units(second));
    if matches!(order, Order::Desc) {
        std::mem::swap(&mut first, &mut second);
    }
    // JavaScript compares strings by UTF-16 code units
    let ordering =
        if options.natural { natural_compare(&first, &second) } else { first.cmp(&second) };
    ordering != Ordering::Greater
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<SortKeysFix>();
}
