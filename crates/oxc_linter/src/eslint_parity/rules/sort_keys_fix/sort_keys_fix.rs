use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{AstKind, StaticPropertyName, ast::ObjectPropertyKind};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Token;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::object_keys::{KeyOrder, Order, property_name},
    fixer::{RuleFix, RuleFixer},
    rule::{Rule, TupleRuleConfig},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct SortKeysFix(Box<Config>);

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
                && !key_order(order, options).allows(&previous.name, &current.name)
            {
                report(previous, &current, order, options, ctx);
            }
            previous = Some(current);
        }
    }
}

fn key_order(order: Order, options: Options) -> KeyOrder {
    KeyOrder { order, case_sensitive: options.case_sensitive, natural: options.natural }
}

fn report<'a>(
    previous: &Property<'a>,
    current: &Property<'a>,
    order: Order,
    options: Options,
    ctx: &LintContext<'a>,
) {
    let message = key_order(order, options).message(&current.name, &previous.name);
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

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<SortKeysFix>();
}
