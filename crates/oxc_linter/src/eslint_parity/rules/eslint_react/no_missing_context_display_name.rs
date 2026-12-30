use oxc_ast::{AstKind, ast::BindingPattern};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::{ContextHost, LintContext},
    eslint_parity::utils::eslint_react::{
        ancestors, display_name_target, is_api_call, is_property_or_method,
        is_same_assignment_target, parent, strip_parentheses,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoMissingContextDisplayName;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires a `displayName` for every context.
    ///
    /// ### Why is this bad?
    ///
    /// React DevTools shows a context without `displayName` as `Context`. With several of them, you
    /// cannot tell which is which.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// import { createContext } from "react";
    ///
    /// const ThemeContext = createContext("light");
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// import { createContext } from "react";
    ///
    /// const ThemeContext = createContext("light");
    /// ThemeContext.displayName = "ThemeContext";
    /// ```
    NoMissingContextDisplayName,
    eslint_react,
    style,
    fix,
    alias = "x-no-missing-context-display-name",
    version = "1.100.0",
    short_description = "Require a `displayName` for contexts.",
);

impl Rule for NoMissingContextDisplayName {
    fn run_once(&self, ctx: &LintContext) {
        let calls: Vec<_> = ctx
            .nodes()
            .iter()
            .map(AstNode::kind)
            .filter(|kind| is_api_call(*kind, "createContext", ctx))
            .collect();
        if calls.is_empty() {
            return;
        }
        let named: Vec<_> =
            ctx.nodes().iter().filter_map(|node| display_name_target(node.kind())).collect();
        for call in calls {
            let message = "Add missing 'displayName' for context.";
            let Some((target, span)) = enclosing_assignment_target(call, ctx) else {
                ctx.diagnostic(OxcDiagnostic::warn(message).with_label(call.span()));
                continue;
            };
            if named.iter().any(|object| is_same_assignment_target(target, *object, ctx)) {
                continue;
            }
            let diagnostic = OxcDiagnostic::warn(message).with_label(span);
            if let Some((name, end)) = insertion_point(call, ctx) {
                ctx.diagnostic_with_fix(diagnostic, |fixer| {
                    fixer.insert_text_after(
                        &Span::empty(end),
                        format!("\n{name}.displayName = \"{name}\";"),
                    )
                });
            } else {
                ctx.diagnostic(diagnostic);
            }
        }
    }

    fn should_run(&self, ctx: &ContextHost) -> bool {
        ctx.source_text().contains("createContext")
    }
}

/// What the value of `node` goes to: a variable, an assignment target, a class property or the
/// default export. Also returns the span to report.
///
/// Same as `resolveEnclosingAssignmentTarget`. The search ends at the closest block.
fn enclosing_assignment_target<'a>(
    node: AstKind<'a>,
    ctx: &LintContext<'a>,
) -> Option<(AstKind<'a>, Span)> {
    let kind_of = |id| strip_parentheses(ctx.nodes().kind(id));
    for kind in ancestors(node, ctx) {
        let target = match kind {
            AstKind::VariableDeclarator(it) => {
                let target = kind_of(it.id.node_id());
                // A type annotation is a part of the name in ESTree
                let end = it.type_annotation.as_ref().map_or(target.span(), |it| it.span);
                return Some((target, target.span().merge(end)));
            }
            AstKind::AssignmentExpression(it) => kind_of(it.left.node_id()),
            AstKind::PropertyDefinition(it) if is_property_or_method(kind) => {
                kind_of(it.key.node_id())
            }
            AstKind::ExportDefaultDeclaration(it) => kind_of(it.declaration.node_id()),
            AstKind::BlockStatement(_) | AstKind::FunctionBody(_) | AstKind::Program(_) => {
                return None;
            }
            _ => continue,
        };
        return Some((target, target.span()));
    }
    None
}

/// Name of the context and the end of its declaration, if a statement can follow there.
fn insertion_point<'a>(call: AstKind<'a>, ctx: &LintContext<'a>) -> Option<(&'a str, u32)> {
    let declarator = parent(call, ctx);
    let AstKind::VariableDeclarator(it) = declarator else { return None };
    let BindingPattern::BindingIdentifier(name) = &it.id else { return None };
    let declaration = parent(declarator, ctx);
    let is_in_statement_list = matches!(
        parent(declaration, ctx),
        AstKind::BlockStatement(_)
            | AstKind::FunctionBody(_)
            | AstKind::ExportDeclaration(_)
            | AstKind::Program(_)
            | AstKind::StaticBlock(_)
            | AstKind::SwitchCase(_)
            | AstKind::TSModuleBlock(_)
    );
    is_in_statement_list.then(|| (name.name.as_str(), declaration.span().end))
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoMissingContextDisplayName>();
}
