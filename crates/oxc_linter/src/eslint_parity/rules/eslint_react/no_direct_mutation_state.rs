use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::{ContextHost, LintContext},
    eslint_parity::utils::eslint_react::{
        ancestors, expression_kind, identifier_name, is_class_component, is_function_or_class,
        is_property_or_method, is_same_node, parent, strip_parentheses, unwrap, unwrap_expression,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoDirectMutationState;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows assignments to `this.state` outside of the constructor.
    ///
    /// ### Why is this bad?
    ///
    /// React does not notice such a change, so the component does not render again. The next `setState`
    /// call can also overwrite it.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// class Greeting extends React.Component {
    ///   rename() {
    ///     this.state.name = "Ada";
    ///   }
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// class Greeting extends React.Component {
    ///   constructor(props) {
    ///     super(props);
    ///     this.state = { name: "" };
    ///   }
    ///   rename() {
    ///     this.setState({ name: "Ada" });
    ///   }
    /// }
    /// ```
    NoDirectMutationState,
    eslint_react,
    correctness,
    alias = "x-no-direct-mutation-state",
    version = "1.100.0",
    short_description = "Disallow direct mutation of `this.state`.",
);

impl Rule for NoDirectMutationState {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::AssignmentExpression(assignment) = node.kind() else { return };
        let target = strip_parentheses(ctx.nodes().kind(assignment.left.node_id()));
        if !is_member_of_state(target) {
            return;
        }
        let class = ancestors(node.kind(), ctx).find(|kind| matches!(kind, AstKind::Class(_)));
        if !matches!(class, Some(AstKind::Class(class)) if is_class_component(class)) {
            return;
        }
        // A callback in the constructor runs later, so only the constructor itself is fine
        let constructor = ancestors(node.kind(), ctx).find(|kind| is_constructor(*kind, ctx));
        let enclosing = ancestors(node.kind(), ctx).find(|kind| is_function_or_class(*kind));
        if let (Some(constructor), Some(enclosing)) = (constructor, enclosing)
            && is_same_node(constructor, enclosing)
        {
            return;
        }
        ctx.diagnostic(
            OxcDiagnostic::warn("Do not mutate state directly. Use 'setState()' instead.")
                .with_label(assignment.span),
        );
    }

    fn should_run(&self, ctx: &ContextHost) -> bool {
        ctx.source_text().contains("Component")
    }
}

/// Whether a node is `this.state` or a member of it, such as `this.state.user.name`.
fn is_member_of_state(target: AstKind<'_>) -> bool {
    let mut current = unwrap(target);
    loop {
        let (object, property) = match current {
            AstKind::StaticMemberExpression(it) => (&it.object, Some(it.property.name.as_str())),
            // The original also accepts the variable in `this[state]`
            AstKind::ComputedMemberExpression(it) => {
                (&it.object, identifier_name(expression_kind(&it.expression)))
            }
            AstKind::PrivateFieldExpression(it) => (&it.object, None),
            _ => return false,
        };
        current = unwrap_expression(object);
        if property == Some("state") && matches!(current, AstKind::ThisExpression(_)) {
            return true;
        }
    }
}

fn is_constructor<'a>(node: AstKind<'a>, ctx: &LintContext<'a>) -> bool {
    if !matches!(node, AstKind::Function(_)) {
        return false;
    }
    let member = parent(node, ctx);
    let key = match member {
        AstKind::MethodDefinition(it) => &it.key,
        AstKind::PropertyDefinition(it) => &it.key,
        _ => return false,
    };
    is_property_or_method(member)
        && identifier_name(strip_parentheses(ctx.nodes().kind(key.node_id())))
            == Some("constructor")
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoDirectMutationState>();
}
