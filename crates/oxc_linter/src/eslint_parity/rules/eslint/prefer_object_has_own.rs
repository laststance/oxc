use oxc_ast::{
    AstKind,
    ast::{CallExpression, Expression, MemberExpression},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Kind;
use oxc_span::GetSpan;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        eslint_a::static_member_name, eslint_blocks::can_tokens_be_adjacent,
        estree_nodes::identifier_name, scope_manager::ScopeManager,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct PreferObjectHasOwn;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires `Object.hasOwn()` instead of `Object.prototype.hasOwnProperty.call()`.
    ///
    /// ### Why is this bad?
    ///
    /// `Object.hasOwn()` says the same in less code.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// Object.prototype.hasOwnProperty.call(obj, "a");
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// Object.hasOwn(obj, "a");
    /// ```
    PreferObjectHasOwn,
    eslint,
    style,
    tokens,
    fix = fix,
    version = "1.100.0",
    short_description = "Prefer `Object.hasOwn()` over `Object.prototype.hasOwnProperty.call()`.",
);

/// The member expression that `call.callee.object` is, as in `a.hasOwnProperty.call`.
fn holder<'c, 'a>(call: &'c CallExpression<'a>) -> Option<&'c MemberExpression<'a>> {
    let callee = call.callee.without_parentheses().as_member_expression()?;
    let holder = callee.object().without_parentheses().as_member_expression()?;
    (static_member_name(callee)? == "call" && static_member_name(holder)? == "hasOwnProperty")
        .then_some(holder)
}

/// Whether the object is `{}`, `Object` or `Object.prototype`.
fn is_object_prototype(object: &Expression) -> bool {
    let object = object.without_parentheses();
    if matches!(object, Expression::ObjectExpression(object) if object.properties.is_empty()) {
        return true;
    }
    let object = object
        .as_member_expression()
        .filter(|member| static_member_name(member).is_some_and(|name| name == "prototype"))
        .map_or(object, |member| member.object());
    identifier_name(object) == Some("Object")
}

impl Rule for PreferObjectHasOwn {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::CallExpression(call) = node.kind() else { return };
        let Some(holder) = holder(call) else { return };
        if !is_object_prototype(holder.object()) {
            return;
        }
        let scopes = ctx.scope_manager();
        let is_global = match scopes.variable_by_name(scopes.scope_of(node.id(), ctx), "Object") {
            Some(variable) => {
                let variable = &scopes.variables[variable];
                variable.scope == ScopeManager::GLOBAL && variable.defs.is_empty()
            }
            // The scopes only hold the globals that the file mentions
            None => scopes.has_undeclared_global("Object", ctx),
        };
        if !is_global {
            return;
        }
        let diagnostic = OxcDiagnostic::warn(
            "Use 'Object.hasOwn()' instead of 'Object.prototype.hasOwnProperty.call()'.",
        )
        .with_label(call.span);
        let callee = call.callee.without_parentheses().span();
        let source_code = ctx.source_code();
        if !source_code.comments_in(callee).is_empty() {
            ctx.diagnostic(diagnostic);
            return;
        }
        ctx.diagnostic_with_fix(diagnostic, |fixer| {
            // `return{}.hasOwnProperty…` would become one word
            let needs_space = source_code.token_before(callee.start).is_some_and(|before| {
                before.end() == callee.start
                    && !can_tokens_be_adjacent(
                        before.kind(),
                        source_code.value(before),
                        Some(Kind::Ident),
                        "Object",
                    )
            });
            let text = if needs_space { " Object.hasOwn" } else { "Object.hasOwn" };
            fixer.replace(callee, text)
        });
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<PreferObjectHasOwn>();
}
