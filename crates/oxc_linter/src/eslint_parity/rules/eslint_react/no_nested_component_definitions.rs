use oxc_ast::{AstKind, ast::JSXAttributeValue};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;
use rustc_hash::FxHashSet;

use crate::{
    context::LintContext,
    eslint_parity::utils::eslint_react::{
        DetectionHint, ancestors, class_components, climb_type_expressions, function_components,
        is_api_call, is_component_name, is_inside_create_element_props, is_property,
        is_render_method, is_same_node, parent, unwrap_expression,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoNestedComponentDefinitions;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows component definitions inside other components or in props.
    ///
    /// ### Why is this bad?
    ///
    /// The outer component makes a new inner component on every render. React sees another type each
    /// time, so it throws away the old elements together with their state and their DOM nodes.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// function List({ items }) {
    ///   function Item({ item }) {
    ///     return <li>{item.name}</li>;
    ///   }
    ///   return items.map((item) => <Item key={item.id} item={item} />);
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// function Item({ item }) {
    ///   return <li>{item.name}</li>;
    /// }
    ///
    /// function List({ items }) {
    ///   return items.map((item) => <Item key={item.id} item={item} />);
    /// }
    /// ```
    NoNestedComponentDefinitions,
    eslint_react,
    correctness,
    alias = "x-no-nested-component-definitions",
    version = "1.100.0",
    short_description = "Disallow component definitions inside other components.",
);

impl Rule for NoNestedComponentDefinitions {
    fn run_once(&self, ctx: &LintContext) {
        let functions = function_components(HINT, ctx);
        let classes: Vec<_> = class_components(ctx).map(AstKind::Class).collect();
        let components: FxHashSet<_> = functions
            .iter()
            .map(|component| component.node.node_id())
            .chain(classes.iter().map(oxc_ast::AstKind::node_id))
            .collect();
        let is_in_component =
            |node| ancestors(node, ctx).any(|kind| components.contains(&kind.node_id()));
        // A property can hold the component of another module, which needs other advice
        let advice = |node| {
            if is_property(parent(node, ctx)) { MOVE_OR_PASS_AS_PROP } else { MOVE }
        };

        for component in &functions {
            let node = component.node;
            let has_component_name = component
                .name
                .as_deref()
                .or_else(|| wrapper_call_bound_name(node, ctx))
                .is_some_and(is_component_name);
            if !has_component_name {
                continue;
            }
            let advice =
                if is_in_jsx_attribute(node, ctx) || is_inside_create_element_props(node, ctx) {
                    MOVE_OR_PASS_AS_PROP
                } else if is_in_component(node) {
                    advice(node)
                } else if ancestors(node, ctx).any(|kind| is_render_method(kind, ctx)) {
                    MOVE
                } else {
                    continue;
                };
            report(node, advice, ctx);
        }
        for node in classes {
            if is_in_component(node) {
                report(node, advice(node), ctx);
            }
        }
    }
}

const MOVE: &str = "Move it to the top level.";
const MOVE_OR_PASS_AS_PROP: &str = "Move it to the top level or pass it as a prop.";

const HINT: DetectionHint = DetectionHint::DO_NOT_INCLUDE_JSX_WITH_NUMBER_VALUE
    .union(DetectionHint::DO_NOT_INCLUDE_JSX_WITH_BOOLEAN_VALUE)
    .union(DetectionHint::DO_NOT_INCLUDE_JSX_WITH_NULL_VALUE)
    .union(DetectionHint::DO_NOT_INCLUDE_JSX_WITH_STRING_VALUE)
    .union(DetectionHint::REQUIRE_BOTH_SIDES_OF_LOGICAL_EXPRESSION_TO_BE_JSX)
    .union(DetectionHint::REQUIRE_BOTH_BRANCHES_OF_CONDITIONAL_EXPRESSION_TO_BE_JSX)
    .union(DetectionHint::DO_NOT_INCLUDE_FUNCTION_DEFINED_AS_ARRAY_PATTERN_ELEMENT)
    .union(DetectionHint::DO_NOT_INCLUDE_FUNCTION_DEFINED_AS_ARRAY_EXPRESSION_ELEMENT)
    .union(DetectionHint::DO_NOT_INCLUDE_FUNCTION_DEFINED_AS_ARRAY_MAP_CALLBACK)
    .union(DetectionHint::DO_NOT_INCLUDE_FUNCTION_DEFINED_AS_ARRAY_FLAT_MAP_CALLBACK);

/// Functions of well-known packages that take a component and return one.
const WRAPPERS: [&str; 15] = [
    "connect",
    "createFragmentContainer",
    "createPaginationContainer",
    "createRefetchContainer",
    "forwardRef",
    "graphql",
    "memo",
    "observer",
    "useCallback",
    "withFormik",
    "withHandlers",
    "withLifecycle",
    "withProps",
    "withRouter",
    "withState",
];

fn report(node: AstKind<'_>, advice: &str, ctx: &LintContext<'_>) {
    ctx.diagnostic(
        OxcDiagnostic::warn(format!(
            "Do not nest component definitions inside other components or props. {advice}"
        ))
        .with_label(node.span()),
    );
}

/// `Name` in `const Name = connect(mapState)(() => ...)`.
fn wrapper_call_bound_name<'a>(node: AstKind<'a>, ctx: &LintContext<'a>) -> Option<&'a str> {
    let (mut current, mut outer) = climb_type_expressions(node, ctx);
    while is_wrapper_call(outer, current, ctx) {
        (current, outer) = climb_type_expressions(outer, ctx);
    }
    match outer {
        AstKind::VariableDeclarator(it) => it
            .id
            .get_binding_identifier()
            .filter(|_| it.id.is_binding_identifier())
            .map(|id| id.name.as_str()),
        _ => None,
    }
}

/// Whether `node` is an argument of a call to one of the [`WRAPPERS`].
fn is_wrapper_call<'a>(node: AstKind<'a>, argument: AstKind<'a>, ctx: &LintContext<'a>) -> bool {
    let AstKind::CallExpression(mut call) = node else { return false };
    if is_same_node(unwrap_expression(&call.callee), argument) {
        return false;
    }
    // `connect(...)(Component)` calls the result of the wrapper
    while let AstKind::CallExpression(callee) = unwrap_expression(&call.callee) {
        call = callee;
    }
    WRAPPERS.iter().any(|api| is_api_call(AstKind::CallExpression(call), api, ctx))
}

/// Whether a function is in the value of a JSX attribute.
fn is_in_jsx_attribute<'a>(node: AstKind<'a>, ctx: &LintContext<'a>) -> bool {
    ancestors(node, ctx).any(|kind| {
        matches!(kind, AstKind::JSXAttribute(it)
            if it.value.as_ref().is_some_and(|value| matches!(value, JSXAttributeValue::ExpressionContainer(_))))
    })
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoNestedComponentDefinitions>();
}
