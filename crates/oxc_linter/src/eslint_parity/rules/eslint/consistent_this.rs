use oxc_ast::{
    AstKind,
    ast::{AssignmentTarget, BindingPattern, Expression},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};
use oxc_syntax::operator::AssignmentOperator;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        estree_nodes::{is_function, is_module, parent},
        scope_manager::{ScopeIndex, ScopeManager},
    },
    rule::Rule,
};

#[derive(Debug, Clone)]
#[expect(clippy::box_collection, reason = "a rule must fit in 16 bytes")]
pub struct ConsistentThis(Box<Vec<String>>);

impl Default for ConsistentThis {
    fn default() -> Self {
        Self(Box::new(vec!["that".to_string()]))
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires one name for the variable that holds `this`, and keeps that name for `this` only.
    ///
    /// ### Why is this bad?
    ///
    /// Code often stores `this` in a variable so that a nested function can use it. With the same
    /// name everywhere, readers know at once what it means.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// var that = 42;
    /// var self = this;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// var that = this;
    /// var self = 42;
    /// ```
    ConsistentThis,
    eslint,
    style,
    config = Vec<String>,
    version = "1.100.0",
    short_description = "Enforce consistent naming when capturing the current execution context.",
);

impl Rule for ConsistentThis {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        // Every option is one more name
        let aliases = serde_json::from_value::<Option<Vec<String>>>(value)?.unwrap_or_default();
        Ok(if aliases.is_empty() { Self::default() } else { Self(Box::new(aliases)) })
    }

    fn run_once(&self, ctx: &LintContext) {
        let mut has_alias = false;
        for node in ctx.nodes() {
            match node.kind() {
                AstKind::BindingIdentifier(id) => has_alias |= self.is_alias(&id.name),
                AstKind::VariableDeclarator(declarator) => {
                    if let BindingPattern::BindingIdentifier(id) = &declarator.id
                        && let Some(init) = &declarator.init
                    {
                        self.check_assignment(&id.name, init, true, declarator.span, ctx);
                    }
                }
                AstKind::AssignmentExpression(assignment) => {
                    if let AssignmentTarget::AssignmentTargetIdentifier(id) = &assignment.left {
                        let is_plain = assignment.operator == AssignmentOperator::Assign;
                        let right = &assignment.right;
                        self.check_assignment(&id.name, right, is_plain, assignment.span, ctx);
                    }
                }
                _ => {}
            }
        }
        // The scopes only matter once a variable has one of the names
        if !has_alias {
            return;
        }
        let scopes = ctx.scope_manager();
        // An arrow function has no `this` to store
        let functions: Vec<_> = ctx
            .nodes()
            .iter()
            .filter(|node| {
                is_function(node.kind())
                    && !matches!(node.kind(), AstKind::ArrowFunctionExpression(_))
            })
            .collect();
        // The original checks a scope when it leaves it. That decides the order of the parameters of a
        // function and its name, which report the same place
        for node in functions.into_iter().rev() {
            self.check_scope(scopes.scope_of(node.id(), ctx), scopes, ctx);
        }
        self.check_scope(ScopeManager::GLOBAL, scopes, ctx);
        if is_module(ctx) {
            self.check_scope(scopes.global_scope().child_scopes[0], scopes, ctx);
        }
    }
}

impl ConsistentThis {
    fn is_alias(&self, name: &str) -> bool {
        self.0.iter().any(|alias| alias == name)
    }

    /// @param `is_plain` - Whether the operator is `=`.
    fn check_assignment(
        &self,
        name: &str,
        value: &Expression,
        is_plain: bool,
        span: Span,
        ctx: &LintContext,
    ) {
        let is_this = matches!(value.without_parentheses(), Expression::ThisExpression(_));
        if self.is_alias(name) {
            if !is_this || !is_plain {
                ctx.diagnostic(not_assigned_to_this(name, span));
            }
        } else if is_this {
            ctx.diagnostic(
                OxcDiagnostic::warn(format!("Unexpected alias '{name}' for 'this'."))
                    .with_label(span),
            );
        }
    }

    /// Reports an alias that the scope declares but never sets to `this`.
    fn check_scope<'a>(&self, scope: ScopeIndex, scopes: &ScopeManager<'a>, ctx: &LintContext<'a>) {
        for alias in &*self.0 {
            let Some(variable) = scopes.variable_in(scope, alias) else { continue };
            let variable = &scopes.variables[variable];
            let has_init = variable.defs.iter().any(|def| {
                matches!(
                    ctx.nodes().kind(def.node),
                    AstKind::VariableDeclarator(declarator) if declarator.init.is_some()
                )
            });
            // An assignment in a nested scope does not count
            let is_assigned = || {
                variable.references.iter().any(|reference| {
                    let reference = &scopes.references[*reference];
                    let Some(write) = reference.write_expr else { return false };
                    reference.from == scope
                        && matches!(ctx.nodes().kind(write), AstKind::ThisExpression(_))
                        && matches!(
                            parent(write, ctx).kind(),
                            AstKind::AssignmentExpression(assignment)
                                if assignment.operator == AssignmentOperator::Assign
                        )
                })
            };
            if !has_init && !is_assigned() {
                for def in &variable.defs {
                    let span = ctx.nodes().get_node(def.node).span();
                    ctx.diagnostic(not_assigned_to_this(alias, span));
                }
            }
        }
    }
}

fn not_assigned_to_this(name: &str, span: Span) -> OxcDiagnostic {
    OxcDiagnostic::warn(format!("Designated alias '{name}' is not assigned to 'this'."))
        .with_label(span)
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<ConsistentThis>();
}
