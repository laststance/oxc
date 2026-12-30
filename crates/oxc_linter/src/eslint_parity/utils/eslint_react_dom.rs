//! Calls of `react-dom` and the imports that replace them, for the `dom-no-*` parity rules of
//! `@eslint-react/eslint-plugin`.

use oxc_ast::{
    AstKind,
    ast::{Expression, ImportDeclarationSpecifier, ModuleExportName, Program, Statement},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_span::{GetSpan, Span};

use super::eslint_react::unwrap_expression;
use crate::{context::LintContext, eslint_parity::source_code::is_whitespace};

/// What a local name means to the imports of one module.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Imported<'a> {
    Named(&'a str),
    Default,
    Namespace,
}

/// Finds what `local` was imported as from `source` or one of its subpaths.
///
/// The `react-dom` rules call it through [`is_react_dom_call`]. It matches by name only, so a
/// local variable that shadows the import still counts, as in the original.
fn imported_from<'a>(program: &'a Program<'a>, source: &str, local: &str) -> Option<Imported<'a>> {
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
    match unwrap_expression(callee) {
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

/// How to make `name` importable from `source`.
enum ImportFix {
    /// Insert `text` at `at`.
    Add { at: u32, text: String },
    /// The file already imports it.
    Exists,
    /// The name means something else, so the whole fix must not run.
    Conflict,
}

/// Whether a comment sits on a later line. `import_fix` asks before it moves past it.
fn has_line_break(text: &str) -> bool {
    text.contains(['\n', '\r', '\u{2028}', '\u{2029}'])
}

/// Plans the import that a fix needs, the way the original's `addImportFix` does.
fn import_fix(name: &str, source: &str, ctx: &LintContext) -> ImportFix {
    let program = ctx.nodes().program();
    let text = ctx.source_text();
    let mut last_import = None;
    let mut same_source = None;
    for statement in &program.body {
        let Statement::ImportDeclaration(declaration) = statement else { continue };
        last_import = Some(declaration.span);
        if declaration.import_kind.is_type() {
            continue;
        }
        for specifier in declaration.specifiers.iter().flatten() {
            let imported = match specifier {
                ImportDeclarationSpecifier::ImportSpecifier(specifier) => {
                    if specifier.import_kind.is_type() {
                        continue;
                    }
                    Some(specifier.imported.name())
                }
                _ => None,
            };
            if specifier.local().name != name {
                continue;
            }
            let is_same =
                declaration.source.value == source && imported.is_some_and(|it| it == name);
            return if is_same { ImportFix::Exists } else { ImportFix::Conflict };
        }
        if declaration.source.value == source && same_source.is_none() {
            same_source = Some(declaration);
        }
    }
    // Add to the braces of an import from the same module
    let last_named = same_source.and_then(|declaration| {
        declaration.specifiers.iter().flatten().rev().find_map(|specifier| match specifier {
            ImportDeclarationSpecifier::ImportSpecifier(specifier) => Some(specifier.span),
            _ => None,
        })
    });
    if let Some(span) = last_named {
        return ImportFix::Add { at: span.end, text: format!(", {name}") };
    }
    let import = format!("import {{ {name} }} from \"{source}\";");
    let eol = if text.contains("\r\n") { "\r\n" } else { "\n" };
    if let Some(span) = last_import.or_else(|| program.directives.last().map(|it| it.span)) {
        // A comment on the same line stays with its statement
        let mut end = span.end;
        for comment in ctx.comments() {
            if comment.span.start < end {
                continue;
            }
            let gap = &text[end as usize..comment.span.start as usize];
            if has_line_break(gap) || !gap.chars().all(is_whitespace) {
                break;
            }
            end = comment.span.end;
        }
        return ImportFix::Add { at: end, text: format!("{eol}{import}") };
    }
    // Comments that open the file stay on top
    let first = program.body.first().map_or(u32::MAX, |statement| statement.span().start);
    let last_comment = ctx
        .comments()
        .iter()
        .take_while(|comment| comment.span.end <= first)
        .map(|comment| comment.span.end)
        .last()
        .or_else(|| program.hashbang.as_ref().map(|hashbang| hashbang.span.end));
    match last_comment {
        Some(end) => ImportFix::Add { at: end, text: format!("{eol}{import}") },
        None => {
            // A byte order mark stays first in the file
            let at = if text.starts_with('\u{feff}') { 3 } else { 0 };
            ImportFix::Add { at, text: format!("{import}{eol}") }
        }
    }
}

/// Reports a call that a newer function replaces, with a fix that also imports that function.
///
/// `dom-no-hydrate`, `dom-no-render` and `dom-no-use-form-state` call it. There is no fix if the file
/// uses the name for something else.
///
/// @param name - The new function, imported from `source`.
/// @param span - What `replacement` takes the place of.
pub fn report_replaced(
    diagnostic: OxcDiagnostic,
    (name, source): (&str, &str),
    (span, replacement): (Span, String),
    ctx: &LintContext,
) {
    let import = import_fix(name, source, ctx);
    if matches!(import, ImportFix::Conflict) {
        return ctx.diagnostic(diagnostic);
    }
    ctx.diagnostic_with_fix(diagnostic, |fixer| {
        let fixer = fixer.for_multifix();
        let mut fix = fixer.new_fix_with_capacity(2);
        if let ImportFix::Add { at, text } = import {
            fix.push(fixer.insert_text_before_range(Span::empty(at), text));
        }
        fix.push(fixer.replace(span, replacement));
        fix.with_message(format!("Use `{name}` instead."))
    });
}
