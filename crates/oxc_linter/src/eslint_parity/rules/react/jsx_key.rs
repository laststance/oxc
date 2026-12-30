use rustc_hash::FxHashSet;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{
        Argument, ArrayExpressionElement, CallExpression, Expression, JSXAttributeItem,
        JSXAttributeName, JSXChild, JSXElement, Statement,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{
    context::LintContext,
    eslint_parity::utils::react_jsx::{fragment_name, pragma},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct JsxKey(Config);

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
struct Config {
    /// Also report `<></>`, which cannot have a key.
    check_fragment_shorthand: bool,
    /// Require `key` before any spread.
    check_key_must_before_spread: bool,
    /// Report keys that are written the same.
    warn_on_duplicates: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires a `key` prop on elements in an array or an iterator.
    ///
    /// ### Why is this bad?
    ///
    /// Without keys React cannot tell which item changed.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// data.map(x => <Hello>{x}</Hello>);
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// data.map(x => <Hello key={x.id}>{x}</Hello>);
    /// ```
    JsxKey,
    react,
    correctness,
    config = Config,
    version = "1.100.0",
    short_description = "Require `key` props in iterators and array literals.",
);

/// The object and the property name of a member expression. A computed name counts if it is a
/// variable.
fn member<'b, 'a>(expression: &'b Expression<'a>) -> Option<(&'b Expression<'a>, &'b str)> {
    match expression.without_parentheses() {
        Expression::StaticMemberExpression(member) => {
            Some((&member.object, member.property.name.as_str()))
        }
        Expression::PrivateFieldExpression(member) => {
            Some((&member.object, member.field.name.as_str()))
        }
        Expression::ComputedMemberExpression(member) => {
            match member.expression.without_parentheses() {
                Expression::Identifier(identifier) => {
                    Some((&member.object, identifier.name.as_str()))
                }
                _ => None,
            }
        }
        _ => None,
    }
}

fn is_identifier(expression: &Expression, name: &str) -> bool {
    matches!(
        expression.without_parentheses(),
        Expression::Identifier(identifier) if identifier.name == name
    )
}

/// `React.Children.toArray` or `Children.toArray`, which gives its elements keys.
fn is_children_to_array(call: &CallExpression, pragma: &str) -> bool {
    let Some((object, "toArray")) = member(&call.callee) else { return false };
    is_identifier(object, "Children")
        || member(object)
            .is_some_and(|(object, name)| name == "Children" && is_identifier(object, pragma))
}

/// The JSX that an expression is, without parentheses.
fn jsx<'b, 'a>(expression: &'b Expression<'a>) -> Option<&'b Expression<'a>> {
    let expression = expression.without_parentheses();
    matches!(expression, Expression::JSXElement(_) | Expression::JSXFragment(_))
        .then_some(expression)
}

/// Whether an attribute has this name. A spread has none.
fn is_named(item: &JSXAttributeItem, name: &str) -> bool {
    matches!(
        item,
        JSXAttributeItem::Attribute(attribute) if matches!(
            &attribute.name,
            JSXAttributeName::Identifier(identifier) if identifier.name == name
        )
    )
}

fn is_key_after_spread(attributes: &[JSXAttributeItem]) -> bool {
    attributes
        .iter()
        .skip_while(|item| !matches!(item, JSXAttributeItem::SpreadAttribute(_)))
        .any(|item| is_named(item, "key"))
}

/// What the checks of one file share.
struct File<'c, 'a> {
    ctx: &'c LintContext<'a>,
    config: Config,
    pragma: &'c str,
    /// Attributes that were reported as a duplicate.
    seen: FxHashSet<u32>,
}

impl<'a> File<'_, 'a> {
    fn report(&self, message: &'static str, span: Span) {
        self.ctx.diagnostic(OxcDiagnostic::warn(message).with_label(span));
    }

    /// A message that suggests the long form of a fragment.
    fn report_shorthand(&self, start: &str, span: Span) {
        let message = format!(
            "{start}. Shorthand fragment syntax does not support providing keys. Use {}.{} instead",
            self.pragma,
            fragment_name(self.ctx)
        );
        self.ctx.diagnostic(OxcDiagnostic::warn(message).with_label(span));
    }

    fn report_key_before_spread(&self, span: Span) {
        self.report(
            "`key` prop must be placed before any `{...spread}, to avoid conflicting with React’s new JSX transform: https://reactjs.org/blog/2020/09/22/introducing-the-new-jsx-transform.html`",
            span,
        );
    }

    /// `checkIteratorElement`: checks what a callback of `map` or `from` returns.
    fn check_returned(&self, expression: &Expression<'a>) {
        match expression.without_parentheses() {
            Expression::JSXElement(element) => {
                let attributes = &element.opening_element.attributes;
                // `hasProp` of `jsx-ast-utils` ignores case
                let has_key = attributes.iter().any(|item| {
                    matches!(
                        item,
                        JSXAttributeItem::Attribute(attribute) if matches!(
                            &attribute.name,
                            JSXAttributeName::Identifier(name) if name.name.eq_ignore_ascii_case("key")
                        )
                    )
                });
                if !has_key {
                    self.report("Missing \"key\" prop for element in iterator", element.span);
                } else if self.config.check_key_must_before_spread
                    && is_key_after_spread(attributes)
                {
                    self.report_key_before_spread(element.span);
                }
            }
            Expression::JSXFragment(fragment) if self.config.check_fragment_shorthand => {
                self.report_shorthand(
                    "Missing \"key\" prop for element in iterator",
                    fragment.span,
                );
            }
            _ => {}
        }
    }

    /// `getReturnStatements`: the returns of a body that only `if`s lead to.
    fn check_statement(&self, statement: &Statement<'a>) {
        match statement {
            Statement::IfStatement(statement) => {
                self.check_branch(&statement.consequent);
                if let Some(alternate) = &statement.alternate {
                    self.check_branch(alternate);
                }
            }
            Statement::ReturnStatement(statement) => {
                if let Some(argument) = &statement.argument {
                    self.check_returned(argument);
                }
            }
            _ => {}
        }
    }

    fn check_branch(&self, branch: &Statement<'a>) {
        match branch {
            Statement::BlockStatement(block) => {
                for statement in &block.body {
                    self.check_statement(statement);
                }
            }
            statement => self.check_statement(statement),
        }
    }

    /// Checks a callback that makes one element for each item.
    fn check_callback(&self, argument: Option<&Argument<'a>>) {
        let Some(expression) = argument.and_then(|argument| argument.as_expression()) else {
            return;
        };
        match expression.without_parentheses() {
            Expression::ArrowFunctionExpression(arrow) => {
                if let Some(body) = arrow.get_expression() {
                    match body.without_parentheses() {
                        Expression::ConditionalExpression(conditional) => {
                            for branch in [&conditional.consequent, &conditional.alternate] {
                                if let Some(branch) = jsx(branch) {
                                    self.check_returned(branch);
                                }
                            }
                        }
                        Expression::LogicalExpression(logical) => {
                            if let Some(right) = jsx(&logical.right) {
                                self.check_returned(right);
                            }
                        }
                        body => {
                            if let Some(body) = jsx(body) {
                                self.check_returned(body);
                            }
                        }
                    }
                } else {
                    for statement in
                        arrow.body.as_function_body().iter().flat_map(|body| &body.statements)
                    {
                        self.check_statement(statement);
                    }
                }
            }
            Expression::FunctionExpression(function) => {
                for statement in function.body.iter().flat_map(|body| &body.statements) {
                    self.check_statement(statement);
                }
            }
            _ => {}
        }
    }

    /// Checks the elements of one array, or the element children of one element.
    fn check_siblings(&mut self, elements: &[&JSXElement<'a>], array: Option<Span>, at: Span) {
        // Each key as written, with where it is
        let mut keys: Vec<(&str, Vec<Span>)> = vec![];
        for element in elements {
            let attributes = &element.opening_element.attributes;
            let mut has_key = false;
            for item in attributes.iter().filter(|item| is_named(item, "key")) {
                let JSXAttributeItem::Attribute(attribute) = item else { continue };
                has_key = true;
                // Without a value the original takes the text of the whole file
                let value = attribute.value.as_ref().map_or_else(
                    || self.ctx.source_text(),
                    |value| self.ctx.source_range(value.span()),
                );
                match keys.iter_mut().find(|(other, _)| *other == value) {
                    Some((_, spans)) => spans.push(attribute.span),
                    None => keys.push((value, vec![attribute.span])),
                }
                if self.config.check_key_must_before_spread && is_key_after_spread(attributes) {
                    self.report_key_before_spread(array.unwrap_or(at));
                }
            }
            if !has_key && array.is_some() {
                self.report("Missing \"key\" prop for element in array", element.span);
            }
        }
        if !self.config.warn_on_duplicates {
            return;
        }
        for (_, spans) in keys.into_iter().filter(|(_, spans)| spans.len() > 1) {
            for span in spans {
                if self.seen.insert(span.start) {
                    self.report("`key` prop must be unique", span);
                }
            }
        }
    }
}

impl Rule for JsxKey {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn run_once(&self, ctx: &LintContext) {
        let config = self.0;
        let mut file = File { ctx, config, pragma: pragma(ctx), seen: FxHashSet::default() };
        // The original keeps one flag, so the end of an inner `toArray` call also ends the outer
        let mut to_array_ends: Vec<u32> = vec![];
        let mut in_to_array = false;
        for node in ctx.nodes() {
            while to_array_ends.last().is_some_and(|end| node.span().start >= *end) {
                to_array_ends.pop();
                in_to_array = false;
            }
            match node.kind() {
                AstKind::CallExpression(call) => {
                    if is_children_to_array(call, file.pragma) {
                        to_array_ends.push(call.span.end);
                        in_to_array = true;
                    }
                    if in_to_array {
                        continue;
                    }
                    match member(&call.callee) {
                        Some((_, "map")) => file.check_callback(call.arguments.first()),
                        Some((_, "from")) => file.check_callback(call.arguments.get(1)),
                        _ => {}
                    }
                }
                AstKind::ArrayExpression(array) if !in_to_array => {
                    let elements: Vec<&JSXElement> = array
                        .elements
                        .iter()
                        .filter_map(ArrayExpressionElement::as_expression)
                        .filter_map(|element| match element.without_parentheses() {
                            Expression::JSXElement(element) => Some(&**element),
                            _ => None,
                        })
                        .collect();
                    file.check_siblings(&elements, Some(array.span), array.span);
                }
                AstKind::JSXElement(parent) if !in_to_array => {
                    // Without these options, siblings in JSX never lead to a report
                    if !config.warn_on_duplicates && !config.check_key_must_before_spread {
                        continue;
                    }
                    let elements: Vec<&JSXElement> = parent
                        .children
                        .iter()
                        .filter_map(|child| match child {
                            JSXChild::Element(element) => Some(&**element),
                            _ => None,
                        })
                        .collect();
                    // The original checks all siblings once for each of them
                    for _ in 0..elements.len() {
                        file.check_siblings(&elements, None, parent.span);
                    }
                }
                AstKind::JSXFragment(fragment) => {
                    if !config.check_fragment_shorthand || in_to_array {
                        continue;
                    }
                    let mut parent = ctx.nodes().parent_node(node.id());
                    while matches!(parent.kind(), AstKind::ParenthesizedExpression(_)) {
                        parent = ctx.nodes().parent_node(parent.id());
                    }
                    if matches!(parent.kind(), AstKind::ArrayExpression(_)) {
                        file.report_shorthand(
                            "Missing \"key\" prop for element in array",
                            fragment.span,
                        );
                    }
                }
                _ => {}
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<JsxKey>();
}
