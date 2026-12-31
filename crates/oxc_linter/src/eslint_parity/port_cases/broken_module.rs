//! Describes the imports and exports that `utils/broken_module.rs` keeps.

use std::fmt::Write as _;

use oxc_allocator::Allocator;
use oxc_ast::ast::{Declaration, Expression, ImportDeclarationSpecifier, Statement};
use oxc_parser::Source;
use oxc_span::{SourceType, Span};
use rustc_hash::FxHashMap;
use serde_json::Value;

use crate::eslint_parity::utils::{
    broken_module::keep_module_statements,
    import_export_map::name_of_declaration,
    import_module::{for_each_import_call, for_each_name},
};

/// @param `input` - `{"code"}`
pub(super) fn describe(input: &Value) -> String {
    let code = input["code"].as_str().expect("the input has code");
    let Some(kept) = keep_module_statements(code) else { return "refused\n".to_string() };
    let allocator = Allocator::default();
    let parsed = Source::from_str(&kept, SourceType::mjs(), &allocator).parse();
    if parsed.fatal_error {
        return "refused\n".to_string();
    }
    let mut edges: Vec<(Span, &str)> = vec![];
    let mut imports: FxHashMap<String, (Option<String>, Span)> = FxHashMap::default();
    let mut lists = vec![];
    let mut exports = vec![];
    for statement in &parsed.program.body {
        match statement {
            Statement::ImportDeclaration(import) => {
                edges.push((import.source.span, "import"));
                for specifier in import.specifiers.iter().flatten() {
                    let imported = match specifier {
                        ImportDeclarationSpecifier::ImportNamespaceSpecifier(_) => None,
                        ImportDeclarationSpecifier::ImportDefaultSpecifier(_) => {
                            Some("default".to_string())
                        }
                        ImportDeclarationSpecifier::ImportSpecifier(it) => {
                            Some(it.imported.name().to_string())
                        }
                    };
                    let local = specifier.local().name.to_string();
                    imports.entry(local).or_insert((imported, import.source.span));
                }
            }
            Statement::ExportAllDeclaration(export) => match &export.exported {
                None => edges.push((export.source.span, "star")),
                Some(name) => {
                    edges.push((export.source.span, "import"));
                    let from = export.source.span.source_text(code);
                    exports.push(format!("namespace {} from {from}", name.name()));
                }
            },
            Statement::ExportFromDeclaration(export) => {
                edges.push((export.source.span, "import"));
                let from = export.source.span.source_text(code);
                for it in &export.specifiers {
                    let (exported, local) = (it.exported.name(), it.local.name());
                    exports.push(format!("{exported} is {local} from {from}"));
                }
            }
            Statement::ExportNamedDeclaration(export) => {
                lists.extend(export.specifiers.iter());
            }
            Statement::ExportDeclaration(export) => {
                let Declaration::VariableDeclaration(declaration) = &export.declaration else {
                    let name = name_of_declaration(&export.declaration);
                    exports.extend(name.map(|name| format!("own {name}")));
                    continue;
                };
                for declarator in &declaration.declarations {
                    for_each_name(&declarator.id, &mut |name| {
                        exports.push(format!("own {}", name.name));
                    });
                }
            }
            Statement::ExportDefaultDeclaration(_) => exports.push("own default".to_string()),
            _ => {}
        }
    }
    // An import can stand behind the list that exports its name
    for it in lists {
        let exported = it.exported.name();
        exports.push(match imports.get(it.local.name().as_str()) {
            None => format!("own {exported}"),
            Some((None, from)) => format!("namespace {exported} from {}", from.source_text(code)),
            Some((Some(name), from)) => {
                format!("{exported} is {name} from {}", from.source_text(code))
            }
        });
    }
    for_each_import_call(&parsed.program, |import| {
        if let Expression::StringLiteral(source) = &import.source {
            edges.push((source.span, "dynamic"));
        }
    });
    edges.sort_unstable_by_key(|(source, _)| source.start);
    exports.sort_unstable();
    let mut log = String::new();
    for (source, kind) in edges {
        let _ = writeln!(log, "{kind} {} at {}", source.source_text(code), source.start);
    }
    for export in exports {
        let _ = writeln!(log, "{export}");
    }
    log
}
