use rustc_hash::FxHashSet;

use oxc_ast::{
    AstKind,
    ast::{
        BindingPattern, Expression, ImportDeclarationSpecifier, ModuleExportName, PropertyKey,
        TSTypeName,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        estree_nodes::is_heritage_member,
        laststance_react_next::{is_react_namespace, is_react_variable},
    },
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
                    && is_react_namespace(&member.object, true, ctx) =>
            {
                report(&member.property.name, member.span, ctx);
            }
            AstKind::ComputedMemberExpression(member) => {
                if let Expression::StringLiteral(property) = member.expression.without_parentheses()
                    && let Some(name) = property.value.as_str().filter(|name| is_context_api(name))
                    && is_react_namespace(&member.object, true, ctx)
                {
                    report(name, member.span, ctx);
                }
            }
            // `implements React.useContext` and `extends` of an interface are members in ESTree
            AstKind::TSQualifiedName(name)
                if is_context_api(&name.right.name) && is_heritage_member(node, ctx) =>
            {
                if let TSTypeName::IdentifierReference(object) = &name.left
                    && is_react_variable(
                        &object.name,
                        node.id(),
                        true,
                        &mut FxHashSet::default(),
                        ctx,
                    )
                {
                    report(&name.right.name, name.span, ctx);
                }
            }
            AstKind::VariableDeclarator(declarator) => {
                let BindingPattern::ObjectPattern(pattern) = &declarator.id else { return };
                let Some(init) = &declarator.init else { return };
                if !is_react_namespace(init, true, ctx) {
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
