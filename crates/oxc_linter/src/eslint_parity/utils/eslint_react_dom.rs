//! Helpers shared by the parity rules that port the DOM, JSX, naming, RSC and web API rules of
//! `@eslint-react/eslint-plugin`.
//!
//! The originals read ESTree. Oxc keeps parentheses and some wrappers as nodes of their own, so
//! the helpers here hide them.

use oxc_ast::{
    AstKind,
    ast::{
        ChainElement, Expression, ImportDeclarationSpecifier, ModuleExportName, Program, Statement,
    },
};

/// Strips parentheses, type assertions and optional chain wrappers.
///
/// The rules call it wherever the original calls `Extract.unwrap`.
pub fn unwrap(mut node: AstKind<'_>) -> AstKind<'_> {
    loop {
        node = match node {
            AstKind::ParenthesizedExpression(it) => AstKind::from_expression(&it.expression),
            AstKind::TSAsExpression(it) => AstKind::from_expression(&it.expression),
            AstKind::TSSatisfiesExpression(it) => AstKind::from_expression(&it.expression),
            AstKind::TSNonNullExpression(it) => AstKind::from_expression(&it.expression),
            AstKind::TSTypeAssertion(it) => AstKind::from_expression(&it.expression),
            AstKind::TSInstantiationExpression(it) => AstKind::from_expression(&it.expression),
            AstKind::ChainExpression(it) => match &it.expression {
                ChainElement::CallExpression(it) => AstKind::CallExpression(it),
                ChainElement::TSNonNullExpression(it) => AstKind::TSNonNullExpression(it),
                ChainElement::ComputedMemberExpression(it) => AstKind::ComputedMemberExpression(it),
                ChainElement::StaticMemberExpression(it) => AstKind::StaticMemberExpression(it),
                ChainElement::PrivateFieldExpression(it) => AstKind::PrivateFieldExpression(it),
            },
            _ => return node,
        };
    }
}

/// What a local name means to the imports of one module.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Imported<'a> {
    Named(&'a str),
    Default,
    Namespace,
}

/// Finds what `local` was imported as from `source` or one of its subpaths.
///
/// The `react-dom` rules call it through [`is_react_dom_call`]. It matches by name only, so a
/// local variable that shadows the import still counts, as in the original.
pub fn imported_from<'a>(
    program: &'a Program<'a>,
    source: &str,
    local: &str,
) -> Option<Imported<'a>> {
    let mut found = None;
    for statement in &program.body {
        let Statement::ImportDeclaration(declaration) = statement else { continue };
        let is_from_source = declaration.source.value.as_str().is_some_and(|specifier| {
            specifier
                .strip_prefix(source)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        });
        if declaration.import_kind.is_type() || !is_from_source {
            continue;
        }
        // The last import of a name wins
        for specifier in declaration.specifiers.iter().flatten() {
            if specifier.local().name != local {
                continue;
            }
            match specifier {
                ImportDeclarationSpecifier::ImportSpecifier(specifier) => {
                    let name = match &specifier.imported {
                        ModuleExportName::IdentifierName(name) => name.name.as_str(),
                        ModuleExportName::IdentifierReference(name) => name.name.as_str(),
                        // The original ignores `import { "name" as local }`
                        ModuleExportName::StringLiteral(_) => continue,
                    };
                    if specifier.import_kind.is_type() {
                        continue;
                    }
                    found = Some(if name == "default" {
                        Imported::Default
                    } else {
                        Imported::Named(name)
                    });
                }
                ImportDeclarationSpecifier::ImportDefaultSpecifier(_) => {
                    found = Some(Imported::Default);
                }
                ImportDeclarationSpecifier::ImportNamespaceSpecifier(_) => {
                    found = Some(Imported::Namespace);
                }
            }
        }
    }
    found
}

/// Whether `callee` is the `react-dom` API `api`, imported directly or read from the module.
///
/// The `react-dom` rules call it for every call they see.
///
/// @param `namespaces` - Globals that stand for the module without an import.
/// @param `allow_global` - Whether a bare `api()` counts without an import.
pub fn is_react_dom_call<'a>(
    callee: &'a Expression<'a>,
    program: &'a Program<'a>,
    api: &str,
    namespaces: &[&str],
    allow_global: bool,
) -> bool {
    let binding = |local: &str| {
        imported_from(program, "react-dom", local)
            .or_else(|| namespaces.contains(&local).then_some(Imported::Namespace))
    };
    match unwrap(AstKind::from_expression(callee)) {
        AstKind::IdentifierReference(name) => {
            (allow_global && name.name == api)
                || match binding(&name.name) {
                    Some(Imported::Named(imported)) => imported == api,
                    Some(Imported::Default) => api == "default",
                    _ => false,
                }
        }
        AstKind::StaticMemberExpression(member) => {
            // `(ReactDOM as any).render` does not count, only parentheses do not show
            let Expression::Identifier(object) = member.object.without_parentheses() else {
                return false;
            };
            member.property.name == api
                && matches!(binding(&object.name), Some(Imported::Default | Imported::Namespace))
        }
        _ => false,
    }
}
