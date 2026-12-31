use oxc_ast::{
    AstKind,
    ast::{Expression, MemberExpression},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Kind;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        ast_utils::{precedence_of, skip_chain_to_member, static_member_name},
        scope_manager::ScopeKind,
    },
    fixer::RuleFixer,
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoPrototypeBuiltins;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows calling `hasOwnProperty`, `isPrototypeOf` or `propertyIsEnumerable` on an object.
    ///
    /// ### Why is this bad?
    ///
    /// The object may have its own property of that name, or no prototype at all.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// foo.hasOwnProperty("bar");
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// Object.prototype.hasOwnProperty.call(foo, "bar");
    /// ```
    NoPrototypeBuiltins,
    eslint,
    pedantic,
    tokens,
    suggestion,
    version = "1.100.0",
    short_description = "Disallow calling some `Object.prototype` methods directly on objects.",
);

/// Whether an optional part comes anywhere before this expression in its chain.
fn is_after_optional(expression: &Expression) -> bool {
    match expression.without_parentheses() {
        Expression::CallExpression(call) => call.optional || is_after_optional(&call.callee),
        expression => expression
            .as_member_expression()
            .is_some_and(|member| member.optional() || is_after_optional(member.object())),
    }
}

/// The text of the call with `Object.prototype.<name>.call`, where the original has a fix.
fn replacement(
    node: &AstNode,
    member: &MemberExpression,
    name: &str,
    ctx: &LintContext,
) -> Option<(Span, String)> {
    let AstKind::CallExpression(call) = node.kind() else { return None };
    if call.optional
        || is_after_optional(&call.callee)
        || matches!(call.callee.without_parentheses(), Expression::ChainExpression(_))
        || matches!(member.object().without_parentheses(), Expression::Super(_))
    {
        return None;
    }
    let scopes = ctx.scope_manager();
    let is_built_in = match scopes.variable_by_name(scopes.scope_of(node.id(), ctx), "Object") {
        Some(object) => {
            let object = &scopes.variables[object];
            scopes.scopes[object.scope].kind == ScopeKind::Global && object.defs.is_empty()
        }
        // The scope manager only holds the globals that the file mentions
        None => scopes.has_undeclared_global("Object", ctx),
    };
    if !is_built_in {
        return None;
    }

    let target = member.object().without_parentheses();
    let mut text = ctx.source_range(target.span()).to_string();
    // A sequence and a TypeScript expression need parentheses as an argument
    if precedence_of(AstKind::from_expression(target)) <= 0 {
        text = format!("({text})");
    }
    if !call.arguments.is_empty() {
        text.push_str(", ");
    }
    let paren = ctx.source_code().token_after_of(member.span().end, Kind::LParen)?;
    let range = Span::new(member.span().start, paren.end());
    let between = ctx.source_range(Span::new(member.span().end, paren.end()));
    Some((range, format!("Object.prototype.{name}.call{between}{text}")))
}

impl Rule for NoPrototypeBuiltins {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::CallExpression(call) = node.kind() else { return };
        let Some(member) = skip_chain_to_member(&call.callee) else { return };
        let Some(name) = static_member_name(member).filter(|name| {
            matches!(name.as_str(), "hasOwnProperty" | "isPrototypeOf" | "propertyIsEnumerable")
        }) else {
            return;
        };
        let property = match member {
            MemberExpression::ComputedMemberExpression(member) => {
                member.expression.without_parentheses().span()
            }
            MemberExpression::StaticMemberExpression(member) => member.property.span,
            MemberExpression::PrivateFieldExpression(member) => member.field.span,
        };
        let diagnostic = OxcDiagnostic::warn(format!(
            "Do not access Object.prototype method '{name}' from target object."
        ))
        .with_label(property);
        let Some((range, text)) = replacement(node, member, &name, ctx) else {
            ctx.diagnostic(diagnostic);
            return;
        };
        let fixer = RuleFixer::new(FixKind::Suggestion, ctx);
        let message = format!("Call Object.prototype.{name} explicitly.");
        ctx.diagnostic_with_suggestions(
            diagnostic,
            [fixer.replace(range, text).with_message(message)],
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoPrototypeBuiltins>();
}
