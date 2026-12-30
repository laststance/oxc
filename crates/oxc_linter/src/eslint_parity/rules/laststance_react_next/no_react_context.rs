use rustc_hash::FxHashSet;

use oxc_ast::{
    AstKind,
    ast::{
        BindingPattern, CallExpression, Expression, ImportDeclarationSpecifier, ModuleExportName,
        PropertyKey, TSModuleReference, TSTypeName,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::{ScopeId, SymbolId};
use oxc_span::Span;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::laststance_react_next::{declarations, find_variable},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoReactContext;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `createContext` and `useContext` of React.
    ///
    /// ### Why is this bad?
    ///
    /// Context hides where a value comes from. Props or a store keep the data flow visible.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// import { createContext } from "react";
    /// const Theme = createContext("light");
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// const theme = useAppSelector(selectTheme);
    /// ```
    NoReactContext,
    laststance_react_next,
    restriction,
    version = "1.100.0",
    short_description = "Disallow React `createContext` and `useContext`.",
);

fn is_context_api(name: &str) -> bool {
    matches!(name, "createContext" | "useContext")
}

impl Rule for NoReactContext {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            AstKind::ImportDeclaration(import) if import.source.value == "react" => {
                for specifier in import.specifiers.iter().flatten() {
                    let ImportDeclarationSpecifier::ImportSpecifier(specifier) = specifier else {
                        continue;
                    };
                    // `import { "useContext" as x }` has no name in ESTree
                    if matches!(specifier.imported, ModuleExportName::StringLiteral(_)) {
                        continue;
                    }
                    let name = specifier.imported.name();
                    if is_context_api(&name) {
                        report(&name, specifier.span, ctx);
                    }
                }
            }
            AstKind::StaticMemberExpression(member)
                if is_context_api(&member.property.name)
                    && is_react(&member.object, node.scope_id(), ctx) =>
            {
                report(&member.property.name, member.span, ctx);
            }
            AstKind::ComputedMemberExpression(member) => {
                if let Expression::StringLiteral(property) = member.expression.without_parentheses()
                    && let Some(name) = property.value.as_str().filter(|name| is_context_api(name))
                    && is_react(&member.object, node.scope_id(), ctx)
                {
                    report(name, member.span, ctx);
                }
            }
            // `implements React.useContext` and `extends` of an interface are members in ESTree
            AstKind::TSQualifiedName(name)
                if is_context_api(&name.right.name) && is_heritage(node, ctx) =>
            {
                if let TSTypeName::IdentifierReference(object) = &name.left
                    && is_react_variable(
                        &object.name,
                        node.scope_id(),
                        &mut Default::default(),
                        ctx,
                    )
                {
                    report(&name.right.name, name.span, ctx);
                }
            }
            AstKind::VariableDeclarator(declarator) => {
                let BindingPattern::ObjectPattern(pattern) = &declarator.id else { return };
                let Some(init) = &declarator.init else { return };
                if !is_react(init, node.scope_id(), ctx) {
                    return;
                }
                for property in &pattern.properties {
                    // `{ "useContext": a }` is not matched, `{ ["useContext"]: a }` is
                    let name = match &property.key {
                        PropertyKey::StaticIdentifier(key) => Some(key.name.as_str()),
                        key => match key.as_expression().map(Expression::without_parentheses) {
                            Some(Expression::StringLiteral(key)) => key.value.as_str(),
                            _ => None,
                        },
                    };
                    if let Some(name) = name.filter(|name| is_context_api(name)) {
                        report(name, property.span, ctx);
                    }
                }
            }
            _ => {}
        }
    }
}

/// Whether a qualified name is what a class `implements` or an interface `extends`.
fn is_heritage(node: &AstNode<'_>, ctx: &LintContext<'_>) -> bool {
    ctx.nodes()
        .ancestor_kinds(node.id())
        .find(|kind| !matches!(kind, AstKind::TSQualifiedName(_)))
        .is_some_and(|kind| {
            matches!(kind, AstKind::TSClassImplements(_) | AstKind::TSInterfaceHeritage(_))
        })
}

/// `isReactNamespaceExpression`: `require("react")` or a variable that holds React.
fn is_react<'a>(expression: &Expression<'a>, scope_id: ScopeId, ctx: &LintContext<'a>) -> bool {
    match expression.without_parentheses() {
        Expression::CallExpression(call) => is_require_of_react(call, scope_id, ctx),
        Expression::Identifier(identifier) => {
            is_react_variable(&identifier.name, scope_id, &mut FxHashSet::default(), ctx)
        }
        _ => false,
    }
}

/// `require("react")`, where `require` is not a variable of the file.
fn is_require_of_react(
    call: &CallExpression<'_>,
    scope_id: ScopeId,
    ctx: &LintContext<'_>,
) -> bool {
    matches!(call.callee.without_parentheses(), Expression::Identifier(callee) if callee.name == "require")
        && find_variable("require", scope_id, ctx).is_none()
        && call.arguments.len() == 1
        && matches!(
            call.arguments[0].as_expression().map(Expression::without_parentheses),
            Some(Expression::StringLiteral(source)) if source.value == "react"
        )
}

/// `isReactNamespaceIdentifier`: any declaration of the variable may bind React to it.
///
/// The original also accepts an undeclared global `React`, but its test can never pass: ESLint
/// knows such a global only as a variable, which then has no declaration.
fn is_react_variable(
    name: &str,
    scope_id: ScopeId,
    visited: &mut FxHashSet<SymbolId>,
    ctx: &LintContext<'_>,
) -> bool {
    let Some(symbol_id) = find_variable(name, scope_id, ctx) else { return false };
    if !visited.insert(symbol_id) {
        return false;
    }
    declarations(symbol_id, ctx).into_iter().any(|declaration| {
        let node = ctx.nodes().get_node(declaration);
        match node.kind() {
            AstKind::ImportDefaultSpecifier(_) | AstKind::ImportNamespaceSpecifier(_) => {
                matches!(ctx.nodes().parent_kind(declaration), AstKind::ImportDeclaration(import) if import.source.value == "react")
            }
            AstKind::TSImportEqualsDeclaration(import) => matches!(
                &import.module_reference,
                TSModuleReference::ExternalModuleReference(module) if module.expression.value == "react"
            ),
            AstKind::VariableDeclarator(declarator) => {
                if declarator.id.get_binding_identifier().is_none() {
                    return false;
                }
                match declarator.init.as_ref().map(Expression::without_parentheses) {
                    Some(Expression::CallExpression(call)) => {
                        is_require_of_react(call, node.scope_id(), ctx)
                    }
                    Some(Expression::Identifier(init)) => {
                        is_react_variable(&init.name, node.scope_id(), visited, ctx)
                    }
                    _ => false,
                }
            }
            _ => false,
        }
    })
}

fn report(api: &str, span: Span, ctx: &LintContext<'_>) {
    ctx.diagnostic(
        OxcDiagnostic::warn(format!(
            "Do not use React.{api}. Prefer explicit props, component composition, or an external state store."
        ))
        .with_label(span),
    );
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoReactContext>();
}
