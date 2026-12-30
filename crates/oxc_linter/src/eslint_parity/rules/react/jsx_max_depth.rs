use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{Expression, JSXChild, JSXElement, JSXFragment},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::GetSpan;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::react_jsx::variable_in_context,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct JsxMaxDepth(Config);

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
struct Config {
    /// The most elements that may be around an element.
    max: u64,
}

impl Default for Config {
    fn default() -> Self {
        Self { max: 2 }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Limits how deep JSX elements nest.
    ///
    /// ### Why is this bad?
    ///
    /// Deep nesting is hard to read and often means a component should be split.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule with `{ "max": 1 }`:
    /// ```jsx
    /// <App><Foo><Bar /></Foo></App>;
    /// ```
    ///
    /// Examples of **correct** code for this rule with `{ "max": 1 }`:
    /// ```jsx
    /// <App><Foo /></App>;
    /// ```
    JsxMaxDepth,
    react,
    style,
    config = Config,
    version = "1.100.0",
    short_description = "Enforce a maximum depth of JSX.",
);

/// Whether a child is JSX, or an expression that is JSX.
fn has_jsx(child: &JSXChild) -> bool {
    match child {
        JSXChild::Element(_) | JSXChild::Fragment(_) => true,
        JSXChild::ExpressionContainer(container) => matches!(
            container.expression.as_expression().map(Expression::without_parentheses),
            Some(Expression::JSXElement(_) | Expression::JSXFragment(_))
        ),
        _ => false,
    }
}

fn children_of<'b, 'a>(child: &'b JSXChild<'a>) -> &'b [JSXChild<'a>] {
    match child {
        JSXChild::Element(element) => &element.children,
        JSXChild::Fragment(fragment) => &fragment.children,
        _ => &[],
    }
}

/// An element or fragment behind an expression.
#[derive(Clone, Copy)]
enum Jsx<'b, 'a> {
    Element(&'b JSXElement<'a>),
    Fragment(&'b JSXFragment<'a>),
}

/// `getDepth`: the elements and fragments around a node, up to the first other ancestor.
fn depth(node: NodeId, ctx: &LintContext) -> u64 {
    let mut count = 0;
    for ancestor in ctx.nodes().ancestors(node) {
        match ancestor.kind() {
            AstKind::JSXElement(_) | AstKind::JSXFragment(_) => count += 1,
            AstKind::JSXExpressionContainer(_) | AstKind::ParenthesizedExpression(_) => {}
            _ => break,
        }
    }
    count
}

/// `findJSXElementOrFragment`: the JSX that the last write to a variable puts there.
fn written_jsx<'c, 'a>(
    node: NodeId,
    mut name: &'c str,
    ctx: &'c LintContext<'a>,
) -> Option<Jsx<'c, 'a>>
where
    'a: 'c,
{
    let scopes = ctx.scope_manager();
    let mut seen = vec![];
    loop {
        let variable = variable_in_context(scopes, node, name, ctx)?;
        if seen.contains(&variable) {
            return None;
        }
        seen.push(variable);
        let write = scopes.variables[variable]
            .references
            .iter()
            .rev()
            .map(|reference| &scopes.references[*reference])
            .find(|reference| reference.is_write)?;
        match ctx.nodes().kind(write.write_expr?) {
            AstKind::JSXElement(element) => return Some(Jsx::Element(element)),
            AstKind::JSXFragment(fragment) => return Some(Jsx::Fragment(fragment)),
            AstKind::IdentifierReference(identifier) => name = identifier.name.as_str(),
            _ => return None,
        }
    }
}

impl JsxMaxDepth {
    fn report(&self, span: oxc_span::Span, found: u64, ctx: &LintContext) {
        let message = format!(
            "Expected the depth of nested jsx elements to be <= {}, but found {found}.",
            self.0.max
        );
        ctx.diagnostic(OxcDiagnostic::warn(message).with_label(span));
    }

    /// `checkDescendant`: checks the JSX children of an element that a variable holds.
    fn check_descendants(&self, base: u64, children: &[JSXChild], ctx: &LintContext) {
        let depth = base + 1;
        for child in children.iter().filter(|child| has_jsx(child)) {
            if depth > self.0.max {
                self.report(child.span(), depth, ctx);
            } else {
                let children = children_of(child);
                if children.iter().any(has_jsx) {
                    self.check_descendants(depth, children, ctx);
                }
            }
        }
    }
}

impl Rule for JsxMaxDepth {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let children = match node.kind() {
            AstKind::JSXElement(element) => &element.children,
            AstKind::JSXFragment(fragment) => &fragment.children,
            AstKind::JSXExpressionContainer(container) => {
                let Some(Expression::Identifier(identifier)) =
                    container.expression.as_expression().map(Expression::without_parentheses)
                else {
                    return;
                };
                match written_jsx(node.id(), &identifier.name, ctx) {
                    Some(Jsx::Element(element)) => {
                        self.check_descendants(depth(node.id(), ctx), &element.children, ctx);
                    }
                    Some(Jsx::Fragment(fragment)) => {
                        self.check_descendants(depth(node.id(), ctx), &fragment.children, ctx);
                    }
                    None => {}
                }
                return;
            }
            _ => return,
        };
        // Only the innermost elements are measured
        if children.iter().any(has_jsx) {
            return;
        }
        let found = depth(node.id(), ctx);
        if found > self.0.max {
            self.report(node.span(), found, ctx);
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<JsxMaxDepth>();
}
