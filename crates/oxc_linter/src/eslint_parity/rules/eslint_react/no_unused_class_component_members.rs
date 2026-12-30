use std::hash::BuildHasherDefault;

use indexmap::IndexMap;
use rustc_hash::{FxHashSet, FxHasher};

use oxc_ast::{
    AstKind,
    ast::{BindingPattern, Class, Expression, PropertyKey, TSAccessibility},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;
use oxc_syntax::node::NodeId;

use crate::{
    context::{ContextHost, LintContext},
    eslint_parity::utils::eslint_react::{
        ancestors, class_id, expression_kind, is_class_component, is_property_or_method,
        is_pure_component, is_same_node, member_object, parent, unwrap_expression,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoUnusedClassComponentMembers;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Finds methods and properties of a class component that no code uses.
    ///
    /// ### Why is this bad?
    ///
    /// React calls only the lifecycle methods. Any other member that the class itself never reads is
    /// dead code, or a sign of a typo in its name.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// class Greeting extends React.Component {
    ///   handleClick() {}
    ///   render() {
    ///     return <button>Hello</button>;
    ///   }
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// class Greeting extends React.Component {
    ///   handleClick() {}
    ///   render() {
    ///     return <button onClick={this.handleClick}>Hello</button>;
    ///   }
    /// }
    /// ```
    NoUnusedClassComponentMembers,
    eslint_react,
    correctness,
    alias = "x-no-unused-class-component-members",
    version = "1.100.0",
    short_description = "Disallow unused methods and properties in class components.",
);

impl Rule for NoUnusedClassComponentMembers {
    fn run_once(&self, ctx: &LintContext) {
        let mut members: MembersByClass<'_> = IndexMap::default();
        for node in ctx.nodes().iter() {
            let kind = node.kind();
            match kind {
                AstKind::StaticMemberExpression(_)
                | AstKind::ComputedMemberExpression(_)
                | AstKind::PrivateFieldExpression(_) => {
                    record_member_access(kind, &mut members, ctx);
                }
                AstKind::MethodDefinition(it) if is_property_or_method(kind) && !it.r#static => {
                    record_member(kind, &it.key, is_public(it.accessibility), &mut members, ctx);
                }
                AstKind::PropertyDefinition(it) if is_property_or_method(kind) && !it.r#static => {
                    let is_function = it.value.as_ref().map(expression_kind).is_some_and(|value| {
                        matches!(value, AstKind::ArrowFunctionExpression(_) | AstKind::Function(_))
                    });
                    let is_public_method = is_public(it.accessibility) && is_function;
                    record_member(kind, &it.key, is_public_method, &mut members, ctx);
                }
                AstKind::VariableDeclarator(it) => {
                    // `const { foo } = this` uses `foo`
                    if let Some(init) = &it.init
                        && matches!(expression_kind(init), AstKind::ThisExpression(_))
                        && let BindingPattern::ObjectPattern(pattern) = &it.id
                        && let Some(class) = enclosing_component(kind, ctx)
                    {
                        let used = &mut members.entry(class.node_id()).or_default().used;
                        used.extend(
                            pattern.properties.iter().filter_map(|it| static_key_name(&it.key)),
                        );
                    }
                }
                _ => {}
            }
        }
        for (class_node, members) in &members {
            if let AstKind::Class(class) = ctx.nodes().kind(*class_node) {
                report_unused_members(class, members, ctx);
            }
        }
    }

    fn should_run(&self, ctx: &ContextHost) -> bool {
        ctx.source_text().contains("Component")
    }
}

/// Members that React or the platform reads without any code in the class.
const LIFECYCLE_METHODS: [&str; 15] = [
    "componentDidCatch",
    "componentDidMount",
    "componentDidUpdate",
    "componentWillMount",
    "componentWillReceiveProps",
    "componentWillUnmount",
    "componentWillUpdate",
    "constructor",
    "getSnapshotBeforeUpdate",
    "render",
    "shouldComponentUpdate",
    "state",
    "UNSAFE_componentWillMount",
    "UNSAFE_componentWillReceiveProps",
    "UNSAFE_componentWillUpdate",
];

/// Methods that React Native calls through a ref.
const KNOWN_HOST_CONVENTION_METHODS: [&str; 6] =
    ["blur", "focus", "measure", "measureInWindow", "measureLayout", "setNativeProps"];

type FxIndexMap<K, V> = IndexMap<K, V, BuildHasherDefault<FxHasher>>;

type MembersByClass<'a> = FxIndexMap<NodeId, Members<'a>>;

/// What the walk over the file finds out about one class component.
#[derive(Default)]
struct Members<'a> {
    /// Where each member is defined first.
    defined: FxIndexMap<&'a str, Span>,
    public_methods: FxHashSet<&'a str>,
    used: FxHashSet<&'a str>,
}

fn is_public(accessibility: Option<TSAccessibility>) -> bool {
    matches!(accessibility, None | Some(TSAccessibility::Public))
}

/// The closest class around a node, if that is a component and the node is in one of its members.
///
/// Returns `None` in a static member. Like in the original, the closest member can belong to a
/// class further out.
fn enclosing_component<'a>(node: AstKind<'a>, ctx: &LintContext<'a>) -> Option<&'a Class<'a>> {
    let class = enclosing_class(node, ctx)?;
    let member = ancestors(node, ctx).find(|kind| is_property_or_method(*kind))?;
    let is_static = match member {
        AstKind::MethodDefinition(it) => it.r#static,
        AstKind::PropertyDefinition(it) => it.r#static,
        _ => return None,
    };
    (!is_static).then_some(class)
}

/// The closest class around a node, if that is a component.
fn enclosing_class<'a>(node: AstKind<'a>, ctx: &LintContext<'a>) -> Option<&'a Class<'a>> {
    ancestors(node, ctx)
        .find_map(|kind| match kind {
            AstKind::Class(class) => Some(class),
            _ => None,
        })
        .filter(|class| is_class_component(class))
}

/// Name of a key that the file shows, such as `foo`, `"foo"` or `` [`foo`] ``.
fn static_key_name<'a>(key: &'a PropertyKey<'a>) -> Option<&'a str> {
    match key {
        PropertyKey::StaticIdentifier(it) => Some(it.name.as_str()),
        PropertyKey::StaticStringLiteral(it) => it.value.as_str(),
        _ => key.as_expression().and_then(static_text),
    }
}

/// Text of a string, or of a template without `${}`.
fn static_text<'a>(expression: &'a Expression<'a>) -> Option<&'a str> {
    match unwrap_expression(expression) {
        AstKind::StringLiteral(it) => it.value.as_str(),
        AstKind::TemplateLiteral(it) => it.single_quasi()?.as_str(),
        _ => None,
    }
}

fn record_member<'a>(
    member: AstKind<'a>,
    key: &'a PropertyKey<'a>,
    is_public_method: bool,
    members: &mut MembersByClass<'a>,
    ctx: &LintContext<'a>,
) {
    let PropertyKey::StaticIdentifier(name) = key else { return };
    let Some(class) = enclosing_class(member, ctx) else { return };
    let members = members.entry(class.node_id()).or_default();
    members.defined.entry(name.name.as_str()).or_insert(name.span);
    if is_public_method {
        members.public_methods.insert(name.name.as_str());
    }
}

/// Records `this.foo = ...` as a definition of `foo`, and any other `this.foo` as a use.
fn record_member_access<'a>(
    node: AstKind<'a>,
    members: &mut MembersByClass<'a>,
    ctx: &LintContext<'a>,
) {
    let Some(object) = member_object(node) else { return };
    // `(this as any).foo` does not count
    if !matches!(expression_kind(object), AstKind::ThisExpression(_)) {
        return;
    }
    let Some(class) = enclosing_component(node, ctx) else { return };
    let members = members.entry(class.node_id()).or_default();
    let is_assigned = matches!(parent(node, ctx), AstKind::AssignmentExpression(it)
        if !is_same_node(expression_kind(&it.right), node));
    match node {
        AstKind::StaticMemberExpression(it) if is_assigned => {
            members.defined.entry(it.property.name.as_str()).or_insert(it.property.span);
        }
        AstKind::StaticMemberExpression(it) => {
            members.used.insert(it.property.name.as_str());
        }
        AstKind::ComputedMemberExpression(it) if !is_assigned => {
            members.used.extend(static_text(&it.expression));
        }
        _ => {}
    }
}

fn report_unused_members<'a>(class: &'a Class<'a>, members: &Members<'a>, ctx: &LintContext<'a>) {
    let class_name = class_id(class, ctx).map_or("Component", |id| ctx.source_range(id.span));
    let is_exported = match parent(AstKind::Class(class), ctx) {
        AstKind::ExportDefaultDeclaration(_) | AstKind::ExportDeclaration(_) => true,
        // `export const Name = class ...`
        declarator @ AstKind::VariableDeclarator(_) => {
            matches!(parent(parent(declarator, ctx), ctx), AstKind::ExportDeclaration(_))
        }
        _ => false,
    };
    for (name, span) in &members.defined {
        // `PureComponent` never calls `shouldComponentUpdate`
        let is_implicitly_used = LIFECYCLE_METHODS.contains(name)
            && !(*name == "shouldComponentUpdate" && is_pure_component(class));
        if members.used.contains(name)
            || is_implicitly_used
            || KNOWN_HOST_CONVENTION_METHODS.contains(name)
            // Other files can call a public method through a ref
            || (is_exported && members.public_methods.contains(name))
        {
            continue;
        }
        ctx.diagnostic(
            OxcDiagnostic::warn(format!(
                "Unused method or property '{name}' of class '{class_name}'."
            ))
            .with_label(*span),
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUnusedClassComponentMembers>();
}
