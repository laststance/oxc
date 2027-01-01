//! Import and export statements as ESTree has them, for rules about their form.

use std::borrow::Cow;

use oxc_ast::{
    AstKind,
    ast::{
        CallExpression, Declaration, ExportSpecifier, Expression, Statement, StringLiteral,
        TSModuleReference, TSNamespaceDeclarationBody,
    },
};
use oxc_semantic::NodeId;
use oxc_span::Span;

use crate::context::LintContext;

use super::{
    import_module_info::{Kind, kind_of},
    js_text::js_text,
};

/// `ExportNamedDeclaration` of ESTree, for which Oxc has three kinds of nodes.
#[derive(Clone, Copy)]
pub struct NamedExport<'n, 'a> {
    pub span: Span,
    /// `exportKind === "type"`, which types and `declare` also have.
    pub is_type: bool,
    pub source: Option<&'n StringLiteral<'a>>,
    pub specifiers: &'n [ExportSpecifier<'a>],
    pub declaration: Option<&'n Declaration<'a>>,
}

impl<'a> NamedExport<'a, 'a> {
    pub fn new(kind: AstKind<'a>) -> Option<Self> {
        Some(match kind {
            AstKind::ExportDeclaration(export) => NamedExport {
                span: export.span,
                is_type: is_type_declaration(&export.declaration),
                source: None,
                specifiers: &[],
                declaration: Some(&export.declaration),
            },
            AstKind::ExportNamedDeclaration(export) => NamedExport {
                span: export.span,
                is_type: export.export_kind.is_type(),
                source: None,
                specifiers: &export.specifiers,
                declaration: None,
            },
            AstKind::ExportFromDeclaration(export) => NamedExport {
                span: export.span,
                is_type: export.export_kind.is_type(),
                source: Some(&export.source),
                specifiers: &export.specifiers,
                declaration: None,
            },
            _ => return None,
        })
    }
}

/// Whether the TypeScript parser gives the export of a declaration the kind `type`.
pub fn is_type_declaration(declaration: &Declaration) -> bool {
    kind_of(declaration) == Kind::Type
        || match declaration {
            Declaration::TSImportEqualsDeclaration(import) => import.import_kind.is_type(),
            declaration => declaration.declare(),
        }
}

/// Whether a statement stands right in a `namespace` or `declare module` block.
pub fn is_in_module_block(node: NodeId, ctx: &LintContext) -> bool {
    matches!(ctx.nodes().parent_kind(node), AstKind::TSModuleBlock(_))
}

/// Whether a statement is an `export` statement of ESTree.
pub fn is_export(statement: &Statement) -> bool {
    matches!(
        statement,
        Statement::ExportDefaultDeclaration(_)
            | Statement::ExportNamedDeclaration(_)
            | Statement::ExportFromDeclaration(_)
            | Statement::ExportDeclaration(_)
            | Statement::ExportAllDeclaration(_)
    )
}

/// Whether a declaration is a namespace or `global {}` with types alone, so that it leaves nothing when the
/// program runs.
pub fn is_type_only_namespace(declaration: &Declaration) -> bool {
    let block = match declaration {
        Declaration::TSNamespaceDeclaration(namespace) => {
            // `namespace A.B {}`
            let mut last = namespace;
            loop {
                match &last.body {
                    TSNamespaceDeclarationBody::TSNamespaceDeclaration(inner) => last = inner,
                    TSNamespaceDeclarationBody::TSModuleBlock(block) => break &**block,
                }
            }
        }
        Declaration::TSGlobalDeclaration(global) => &global.body,
        _ => return false,
    };
    block.body.iter().all(|statement| {
        let (declaration, is_exported) = match statement {
            Statement::ExportDeclaration(export) => (Some(&export.declaration), true),
            statement => (statement.as_declaration(), false),
        };
        match declaration {
            Some(
                Declaration::TSInterfaceDeclaration(_) | Declaration::TSTypeAliasDeclaration(_),
            ) => true,
            Some(Declaration::TSImportEqualsDeclaration(import)) => {
                !is_exported
                    && !matches!(
                        import.module_reference,
                        TSModuleReference::ExternalModuleReference(_)
                    )
            }
            declaration => declaration.is_some_and(is_type_only_namespace),
        }
    })
}

/// Text of `require("a")`, as `isStaticRequire` finds it.
pub fn static_require<'a>(call: &CallExpression<'a>) -> Option<Cow<'a, str>> {
    let is_require = matches!(call.callee.without_parentheses(), Expression::Identifier(name)
        if name.name == "require");
    let [argument] = call.arguments.as_slice() else { return None };
    match argument.as_expression()?.without_parentheses() {
        Expression::StringLiteral(source) if is_require => Some(js_text(source.value)),
        _ => None,
    }
}
