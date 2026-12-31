use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::utils::react::{Kind, Node, RuleComponents},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct RequireRenderReturn;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires a `return` in the `render` method of a class component.
    ///
    /// ### Why is this bad?
    ///
    /// A `render` without a `return` gives `undefined`. React 17 and older throw an error for that, and later versions show nothing.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// class Hello extends React.Component {
    ///   render() {
    ///     <div>Hello</div>;
    ///   }
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// class Hello extends React.Component {
    ///   render() {
    ///     return <div>Hello</div>;
    ///   }
    /// }
    /// ```
    RequireRenderReturn,
    react,
    correctness,
    version = "1.100.0",
    short_description = "Require a `return` in `render`.",
);

/// Set once the rule found a `return` in the `render` method of a component.
#[derive(Default)]
struct HasReturn(bool);

impl Rule for RequireRenderReturn {
    fn run_once(&self, ctx: &LintContext) {
        if !ctx.may_have_components() {
            return;
        }
        let react = ctx.react();
        if !react.has_class_component() {
            return;
        }
        let mut components = RuleComponents::<HasReturn>::new(react);
        for node in react.nodes_of([Kind::ReturnStatement, Kind::ArrowFunctionExpression]) {
            let is_render_return = match node.kind() {
                Kind::ReturnStatement => is_return_of_render(node),
                Kind::ArrowFunctionExpression => {
                    node.is_true("expression")
                        && node.parent().is_some_and(|parent| parent.key_name() == Some("render"))
                }
                _ => false,
            };
            if is_render_return && let Some(has_return) = components.set(node, node.enter()) {
                has_return.0 = true;
            }
        }
        for component in react.components() {
            let component = react.node(component.node);
            let render = component
                .component_properties()
                .filter(|member| member.key_name() == Some("render"))
                .find(|member| {
                    member.get("value").is_some_and(|it| it.kind().is_function_like_expression())
                });
            if let Some(render) = render
                && !components.data(component).is_some_and(|has_return| has_return.0)
                && (react.is_es5_component(component) || react.is_es6_component(component))
            {
                ctx.diagnostic(
                    OxcDiagnostic::warn("Your render method should have a return statement")
                        .with_label(render.span()),
                );
            }
        }
    }
}

/// Whether a `return` belongs to a `render` method and to no function inside of it.
fn is_return_of_render(node: Node) -> bool {
    let mut depth = 0;
    node.ancestors().any(|ancestor| {
        depth += u32::from(ancestor.kind().is_function());
        depth <= 1
            && matches!(
                ancestor.kind(),
                Kind::MethodDefinition
                    | Kind::Property
                    | Kind::PropertyDefinition
                    | Kind::AccessorProperty
            )
            && ancestor.key_name() == Some("render")
    })
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<RequireRenderReturn>();
}
