//! One face for the two views of an imported module, for rules that both import plugins have.

use std::sync::Arc;

use oxc_ast::ast::StringLiteral;
use oxc_diagnostics::OxcDiagnostic;

use super::{
    import::Original,
    import_export_map::{self, ExportMap},
    import_file::ImportContext,
    import_module::ParseError,
    import_module_info::{self, ModuleInfo},
};

/// A module that another file imports.
#[derive(Clone)]
pub enum Module {
    Import(Arc<ExportMap>),
    ImportX(Arc<ModuleInfo>),
}

/// A name that a module exports.
pub enum Exported {
    Import(import_export_map::Export),
    ImportX(import_module_info::Export),
}

impl ImportContext<'_, '_> {
    /// The module that a specifier in the linted file leads to.
    ///
    /// @returns `None` if it is missing, ignored, or no ES module.
    pub fn module(&self, specifier: &str) -> Option<Module> {
        match self.original {
            Original::Import => self.export_map(specifier).map(Module::Import),
            Original::ImportX => self.module_info(specifier).map(Module::ImportX),
        }
    }

    /// The same, but a module that the parser refuses is reported.
    pub fn module_without_error(&self, source: &StringLiteral) -> Option<Module> {
        let specifier = source.value.as_str()?;
        let module = self.module(specifier)?;
        if let Some(error) = module.error() {
            self.ctx
                .diagnostic(OxcDiagnostic::warn(error.describe(specifier)).with_label(source.span));
            return None;
        }
        Some(module)
    }
}

impl Module {
    pub fn error(&self) -> Option<&ParseError> {
        match self {
            Self::Import(map) => map.error.as_ref(),
            Self::ImportX(info) => info.error.as_ref(),
        }
    }

    /// Whether the file has an `import` or `export` statement, and not only `import()`.
    pub fn is_module(&self) -> bool {
        match self {
            Self::Import(map) => map.is_module,
            Self::ImportX(info) => info.is_module,
        }
    }

    pub fn has_exports(&self, imports: &ImportContext) -> bool {
        match self {
            Self::Import(map) => map.has_exports(imports),
            Self::ImportX(info) => info.has_exports(imports),
        }
    }

    pub fn has(&self, name: &str, imports: &ImportContext) -> bool {
        match self {
            Self::Import(map) => map.has(name, imports),
            Self::ImportX(info) => info.has(name, imports),
        }
    }

    pub fn get(&self, name: &str, imports: &ImportContext) -> Exported {
        match self {
            Self::Import(map) => Exported::Import(map.get(name, imports)),
            Self::ImportX(info) => Exported::ImportX(info.get(name, imports)),
        }
    }

    /// Follows a name to its declaration.
    ///
    /// # Errors
    /// Returns the files on the way if the name is not there.
    pub fn find_deep(&self, name: &str, imports: &ImportContext) -> Result<(), Vec<String>> {
        match self {
            Self::Import(map) => map.find_deep(name, imports),
            Self::ImportX(info) => info.find_deep(name, imports),
        }
    }

    /// What the comment with `@module` says about `@deprecated`.
    pub fn deprecation(&self) -> Option<&str> {
        match self {
            Self::Import(map) => map.deprecation.as_deref(),
            Self::ImportX(info) => info.deprecation.as_deref(),
        }
    }
}

impl Exported {
    pub fn is_missing(&self) -> bool {
        match self {
            Self::Import(export) => export.is_missing(),
            Self::ImportX(export) => export.is_missing(),
        }
    }

    /// Whether the original knows the declaration.
    pub fn is_found(&self) -> bool {
        match self {
            Self::Import(export) => export.own().is_some(),
            Self::ImportX(export) => export.own().is_some(),
        }
    }

    /// The module that the name stands for, if it is a whole module.
    pub fn namespace(&self, imports: &ImportContext) -> Option<Module> {
        match self {
            Self::Import(export) => export.namespace(imports).map(Module::Import),
            Self::ImportX(export) => export.namespace(imports).map(Module::ImportX),
        }
    }

    /// Text of `@deprecated` at the declaration.
    pub fn deprecation(&self) -> Option<&str> {
        match self {
            Self::Import(export) => export.own()?.deprecation.as_deref(),
            Self::ImportX(export) => export.own()?.deprecation.as_deref(),
        }
    }
}
