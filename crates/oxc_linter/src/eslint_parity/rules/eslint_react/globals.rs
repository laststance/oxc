use rustc_hash::{FxHashMap, FxHashSet};

use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};
use oxc_syntax::operator::UnaryOperator;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        eslint_react::{
            DEFAULT_COMPONENT_DETECTION_HINT, callee_name, enclosing_function, expression_kind,
            function_components, hooks, identifier_name, is_same_node, member_object, text_of,
            unwrap, unwrap_expression,
        },
        eslint_react_values::{
            find_variable, initializer, is_member, resolve_to_function, written_targets,
        },
        scope_manager::{DefinitionKind, ScopeKind},
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct Globals;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows changes to global variables and module variables while a component or Hook renders.
    /// This includes functions of the file that the component calls.
    ///
    /// ### Why is this bad?
    ///
    /// React may render a component twice, stop halfway, or skip a render. A variable outside of the
    /// component then counts wrong, and other components read it without a new render.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// let renders = 0;
    /// function Counter() {
    ///   renders++;
    ///   return <p>{renders}</p>;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// let renders = 0;
    /// function Counter() {
    ///   useEffect(() => {
    ///     renders++;
    ///   });
    ///   return <p>Hello</p>;
    /// }
    /// ```
    Globals,
    eslint_react,
    correctness,
    alias = "x-globals",
    version = "1.100.0",
    short_description = "Disallow changes to global variables during render.",
);

const MUTATING_ARRAY_METHODS: [&str; 9] =
    ["copyWithin", "fill", "pop", "push", "reverse", "shift", "sort", "splice", "unshift"];

/// A change of a global, as a message and the code that makes it.
type Effect = (String, Span);

/// Whether a name means something outside of every function.
fn is_global_variable<'a>(node: AstKind<'a>, name: &str, ctx: &LintContext<'a>) -> bool {
    find_variable(name, node, ctx).is_none_or(|variable| {
        variable.defs.is_empty()
            || matches!(
                ctx.scope_manager().scopes[variable.scope].kind,
                ScopeKind::Global | ScopeKind::Module
            )
    })
}

/// `resolveGlobalOrigin`: name of the global that a value belongs to, also through `const` aliases.
fn global_origin<'a>(node: AstKind<'a>, ctx: &LintContext<'a>) -> Option<&'a str> {
    let mut seen = FxHashSet::default();
    let mut current = unwrap(node);
    while seen.insert(current.node_id()) {
        if let Some(object) = member_object(current) {
            current = unwrap_expression(object);
            continue;
        }
        let name = identifier_name(current)?;
        if is_global_variable(current, name, ctx) {
            return Some(name);
        }
        let [definition] = find_variable(name, current, ctx)?.defs.as_slice() else { return None };
        let declarator = ctx.nodes().kind(definition.node);
        let is_const = matches!(ctx.nodes().parent_kind(definition.node),
            AstKind::VariableDeclaration(declaration) if declaration.kind.is_const());
        let is_plain = matches!(declarator, AstKind::VariableDeclarator(it)
            if it.id.is_binding_identifier());
        if definition.kind != DefinitionKind::Variable || !is_const || !is_plain {
            return None;
        }
        current = unwrap_expression(initializer(declarator)?);
        if identifier_name(current).is_none() && !is_member(current) {
            return None;
        }
    }
    None
}

/// The change that a write to a name or member makes, if it is a global one.
fn write_effect<'a>(
    node: AstKind<'a>,
    target: AstKind<'a>,
    ctx: &LintContext<'a>,
) -> Option<Effect> {
    let message = if let Some(name) = identifier_name(target) {
        is_global_variable(target, name, ctx).then(|| {
            format!("Do not mutate '{name}' during render. Global variables exist outside React's control and make rendering impure.")
        })?
    } else {
        global_origin(expression_kind(member_object(target)?), ctx)?;
        format!(
            "Do not mutate '{}' during render. Modifying global objects during render makes rendering impure.",
            text_of(target, ctx)
        )
    };
    Some((message, node.span()))
}

/// Finds the changes in one node. Several come from a pattern, as in `[a, b] = pair`.
fn effects_of<'a>(node: AstKind<'a>, ctx: &LintContext<'a>) -> Vec<Effect> {
    let single = match node {
        AstKind::UpdateExpression(update) => {
            let target = unwrap(ctx.nodes().kind(update.argument.node_id()));
            (identifier_name(target).is_some() || is_member(target))
                .then(|| write_effect(node, target, ctx))
        }
        AstKind::UnaryExpression(unary) if unary.operator == UnaryOperator::Delete => {
            let target = unwrap_expression(&unary.argument);
            is_member(target).then(|| write_effect(node, target, ctx))
        }
        AstKind::CallExpression(call) => (|| {
            let receiver = member_object(unwrap_expression(&call.callee))?;
            let method = callee_name(&call.callee)
                .filter(|method| MUTATING_ARRAY_METHODS.contains(method))?;
            let name = global_origin(expression_kind(receiver), ctx)?;
            let message = format!(
                "Do not call '{method}()' on '{name}' during render. Mutating global arrays during render makes rendering impure."
            );
            Some(Some((message, call.span)))
        })(),
        _ => {
            return written_targets(node, ctx)
                .into_iter()
                .filter_map(|target| write_effect(node, target, ctx))
                .collect();
        }
    };
    single.flatten().into_iter().collect()
}

impl Rule for Globals {
    fn run_once(&self, ctx: &LintContext<'_>) {
        let mut effects: FxHashMap<NodeId, Vec<Effect>> = FxHashMap::default();
        for node in ctx.nodes() {
            let found = effects_of(node.kind(), ctx);
            if !found.is_empty()
                && let Some(function) = enclosing_function(node.kind(), ctx)
            {
                effects.entry(function.node_id()).or_default().extend(found);
            }
        }
        // Few files change a global, and only then do components and calls matter
        if effects.is_empty() {
            return;
        }
        let mut pending: Vec<_> = function_components(DEFAULT_COMPONENT_DETECTION_HINT, ctx)
            .iter()
            .map(|component| component.node)
            .chain(hooks(ctx).iter().map(|hook| hook.node))
            .collect();
        let mut visited = FxHashSet::default();
        while let Some(function) = pending.pop() {
            if !visited.insert(function.node_id()) {
                continue;
            }
            for (message, span) in effects.remove(&function.node_id()).unwrap_or_default() {
                ctx.diagnostic(OxcDiagnostic::warn(message).with_label(span));
            }
            // What a function calls also runs during render
            for node in ctx.nodes() {
                if let AstKind::CallExpression(call) = node.kind()
                    && function.span().contains_inclusive(call.span)
                    && enclosing_function(node.kind(), ctx)
                        .is_some_and(|it| is_same_node(it, function))
                {
                    pending.extend(resolve_to_function(expression_kind(&call.callee), ctx));
                }
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<Globals>();
}
