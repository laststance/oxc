use schemars::JsonSchema;
use serde::Deserialize;
use smallvec::SmallVec;

use oxc_ast::{
    AstKind, StaticPropertyName,
    ast::{ObjectExpression, ObjectPropertyKind},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Token;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::object_keys::{KeyOrder, Order, property_name},
    rule::{Rule, TupleRuleConfig},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct SortKeys(Box<Config>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default)]
pub struct Config(Order, Options);

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct Options {
    /// Sort `B` before `a`.
    case_sensitive: bool,
    /// Sort `a2` before `a10`.
    natural: bool,
    /// Leave smaller objects alone.
    min_keys: usize,
    /// A blank line starts a new group.
    allow_line_separated_groups: bool,
    /// Skip `[key]`, and start over behind it.
    ignore_computed_keys: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            case_sensitive: true,
            natural: false,
            min_keys: 2,
            allow_line_separated_groups: false,
            ignore_computed_keys: false,
        }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires the keys of an object literal to be sorted.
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
    SortKeys,
    eslint,
    style,
    tokens,
    config = Config,
    version = "1.100.0",
    short_description = "Require object keys to be sorted.",
);

/// Whether a blank line sits anywhere between two properties.
fn has_blank_line(from: u32, to: u32, ctx: &LintContext) -> bool {
    let source_code = ctx.source_code();
    let gap = Span::new(from, to);
    let mut items = source_code
        .tokens_in(gap)
        .iter()
        .map(Token::span)
        .chain(source_code.comments_in(gap).iter().map(|comment| comment.span))
        .collect::<SmallVec<Span, 8>>();
    items.sort_unstable_by_key(|item| item.start);
    let mut end = from;
    items.into_iter().chain(std::iter::once(Span::empty(to))).any(|item| {
        let is_apart = source_code.line_of(item.start) > source_code.line_of(end) + 1;
        end = item.end;
        is_apart
    })
}

impl SortKeys {
    fn check<'a>(&self, object: &ObjectExpression<'a>, ctx: &LintContext<'a>) {
        let Config(order, options) = *self.0;
        if object.properties.len() < options.min_keys {
            return;
        }
        let key_order =
            KeyOrder { order, case_sensitive: options.case_sensitive, natural: options.natural };
        let mut previous_name: Option<StaticPropertyName<'a>> = None;
        // Where the property before ends
        let mut previous_end = None;
        // A blank line that is still to count, because no name came behind it
        let mut is_after_blank = false;
        for property in &object.properties {
            let (span, key) = match property {
                ObjectPropertyKind::ObjectProperty(property) => (property.span, &property.key),
                ObjectPropertyKind::MethodProperty(method) => (method.span, &method.key),
                // A spread starts a new run of keys
                ObjectPropertyKind::SpreadProperty(_) => {
                    previous_name = None;
                    continue;
                }
            };
            if options.ignore_computed_keys && key.is_computed() {
                previous_name = None;
                continue;
            }
            let name = property_name(key);
            let is_blank = options.allow_line_separated_groups
                && (is_after_blank
                    || previous_end.is_some_and(|end| has_blank_line(end, span.start, ctx)));
            previous_end = Some(span.end);
            // A key without a name is skipped, so its neighbors are compared with each other
            let above = match &name {
                Some(name) => previous_name.replace(name.clone()),
                None => previous_name.clone(),
            };
            if is_blank {
                is_after_blank = name.is_none();
                continue;
            }
            if let (Some(above), Some(name)) = (above, name)
                && !key_order.allows(&above, &name)
            {
                let key_span = key
                    .as_expression()
                    .map_or_else(|| key.span(), |key| key.without_parentheses().span());
                ctx.diagnostic(
                    OxcDiagnostic::warn(key_order.message(&name, &above)).with_label(key_span),
                );
            }
        }
    }
}

impl Rule for SortKeys {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<TupleRuleConfig<Self>>(value).map(TupleRuleConfig::into_inner)
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        if let AstKind::ObjectExpression(object) = node.kind() {
            self.check(object, ctx);
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<SortKeys>();
}
