//! Every place where a file names another module, which the originals find with `moduleVisitor`.

use oxc_ast::{
    AstKind,
    ast::{
        CallExpression, Expression, ImportDeclarationSpecifier, StringLiteral, TSModuleReference,
    },
};
use oxc_semantic::NodeId;
use oxc_span::Span;
use schemars::JsonSchema;
use serde::Deserialize;

use crate::context::LintContext;

use super::{ecma_regex::EcmaRegex, import::Original};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestKind {
    /// `import x from "y"`
    Import,
    /// `export { x } from "y"`
    ExportNamed,
    /// `export * from "y"`
    ExportAll,
    /// `import("y")`
    ImportCall,
    /// `import x = require("y")`, which only `eslint-plugin-import-x` looks at.
    ImportEquals,
    /// `require("y")`
    Require,
    /// One item of `require(["y"], …)` or `define(["y"], …)`.
    Amd,
}

/// One specifier in the linted file.
#[derive(Debug, Clone, Copy)]
pub struct Request<'a> {
    pub kind: RequestKind,
    /// `import type` or `export type`.
    pub is_type: bool,
    pub specifier: &'a str,
    /// Range of the text with its quotes.
    pub source: Span,
    /// The whole import, export or call, which the originals call the importer.
    pub importer: Span,
    pub node: NodeId,
}

/// Options that decide which places count.
#[derive(Debug, Clone, Default, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
pub struct ModuleOptions {
    /// Check `require("x")`.
    pub commonjs: bool,
    /// Check `require(["x"], …)` and `define(["x"], …)`.
    pub amd: bool,
    /// Check `import` and `export`. The default is `true`.
    pub esmodule: Option<bool>,
    /// Patterns of specifiers to leave alone.
    pub ignore: Vec<String>,
}

/// `ModuleOptions` with its patterns ready to use.
#[derive(Debug, Clone, Default)]
pub struct RequestFilter {
    pub commonjs: bool,
    pub amd: bool,
    pub esmodule: bool,
    pub ignore: Vec<EcmaRegex>,
}

impl RequestFilter {
    /// # Errors
    /// Returns an error if a pattern in `ignore` is not valid.
    pub fn new(options: &ModuleOptions) -> Result<Self, serde_json::Error> {
        let ignore = options.ignore.iter().map(|pattern| EcmaRegex::new(pattern, ""));
        Ok(Self {
            commonjs: options.commonjs,
            amd: options.amd,
            esmodule: options.esmodule.unwrap_or(true),
            ignore: ignore
                .collect::<Result<_, _>>()
                .map_err(<serde_json::Error as serde::de::Error>::custom)?,
        })
    }

    /// Whether the original would look at this place.
    pub fn includes(&self, request: &Request<'_>, original: Original) -> bool {
        let is_kind = match request.kind {
            RequestKind::Import
            | RequestKind::ExportNamed
            | RequestKind::ExportAll
            | RequestKind::ImportCall => self.esmodule,
            RequestKind::ImportEquals => {
                original == Original::ImportX && (self.esmodule || self.commonjs)
            }
            RequestKind::Require => self.commonjs,
            RequestKind::Amd => self.amd,
        };
        is_kind && !self.ignore.iter().any(|pattern| pattern.is_match(request.specifier))
    }
}

/// Lists all of them once per file. `ImportContext::requests` keeps the result.
pub fn find<'a>(ctx: &LintContext<'a>) -> Vec<Request<'a>> {
    let mut requests = vec![];
    for node in ctx.nodes().iter() {
        let mut push = |kind, is_type, source: &StringLiteral<'a>, importer: Span| {
            // Half of a surrogate pair is no text in Rust, and no module has such a name
            let Some(specifier) = source.value.as_str() else { return };
            requests.push(Request {
                kind,
                is_type,
                specifier,
                source: source.span,
                importer,
                node: node.id(),
            });
        };
        match node.kind() {
            AstKind::ImportDeclaration(import) => {
                push(
                    RequestKind::Import,
                    import.import_kind.is_type(),
                    &import.source,
                    import.span,
                );
            }
            AstKind::ExportFromDeclaration(export) => {
                push(
                    RequestKind::ExportNamed,
                    export.export_kind.is_type(),
                    &export.source,
                    export.span,
                );
            }
            AstKind::ExportAllDeclaration(export) => push(
                RequestKind::ExportAll,
                export.export_kind.is_type(),
                &export.source,
                export.span,
            ),
            AstKind::ImportExpression(import) => {
                if let Expression::StringLiteral(source) = import.source.without_parentheses() {
                    push(RequestKind::ImportCall, false, source, import.span);
                }
            }
            AstKind::TSImportEqualsDeclaration(import) => {
                if let TSModuleReference::ExternalModuleReference(reference) =
                    &import.module_reference
                {
                    push(
                        RequestKind::ImportEquals,
                        import.import_kind.is_type(),
                        &reference.expression,
                        import.span,
                    );
                }
            }
            AstKind::CallExpression(call) => find_in_call(call, &mut push),
            _ => {}
        }
    }
    requests
}

fn find_in_call<'a>(
    call: &CallExpression<'a>,
    push: &mut impl FnMut(RequestKind, bool, &StringLiteral<'a>, Span),
) {
    let Expression::Identifier(callee) = call.callee.without_parentheses() else { return };
    match (callee.name.as_str(), call.arguments.as_slice()) {
        ("require", [path]) => {
            if let Some(Expression::StringLiteral(source)) =
                path.as_expression().map(Expression::without_parentheses)
            {
                push(RequestKind::Require, false, source, call.span);
            }
        }
        ("require" | "define", [modules, _]) => {
            let Some(Expression::ArrayExpression(modules)) =
                modules.as_expression().map(Expression::without_parentheses)
            else {
                return;
            };
            for element in &modules.elements {
                let element = element.as_expression().map(Expression::without_parentheses);
                if let Some(Expression::StringLiteral(source)) = element
                    // The loader itself gives these two
                    && !matches!(source.value.as_str(), Some("require" | "exports"))
                {
                    push(RequestKind::Amd, false, source, source.span);
                }
            }
        }
        _ => {}
    }
}

/// Whether an import or export only has types, as in `import { type A } from "b"`.
///
/// `eslint-plugin-import` looks at inline `type` in imports only.
pub fn is_type_only(request: &Request<'_>, ctx: &LintContext<'_>, original: Original) -> bool {
    if request.is_type {
        return true;
    }
    match ctx.nodes().kind(request.node) {
        AstKind::ImportDeclaration(import) => {
            let specifiers = import.specifiers.as_ref().map_or(&[][..], |it| it.as_slice());
            !specifiers.is_empty()
                && specifiers.iter().all(|specifier| {
                    matches!(specifier, ImportDeclarationSpecifier::ImportSpecifier(specifier)
                        if specifier.import_kind.is_type())
                })
        }
        AstKind::ExportFromDeclaration(export) if original == Original::ImportX => {
            !export.specifiers.is_empty()
                && export.specifiers.iter().all(|specifier| specifier.export_kind.is_type())
        }
        _ => false,
    }
}
