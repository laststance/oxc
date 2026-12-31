//! What kind of module a specifier names: built in, external, internal, or a path.

use nodejs_built_in_modules::is_nodejs_builtin_module;

use super::{
    import_file::{ImportContext, is_outside},
    import_resolve::Resolved,
    import_settings::ImportSettings,
    node_path,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ImportType {
    Absolute,
    Builtin,
    External,
    Index,
    Internal,
    Parent,
    Sibling,
    Unknown,
}

impl ImportType {
    /// The name that options such as `groups` use.
    pub fn name(self) -> &'static str {
        match self {
            Self::Absolute => "absolute",
            Self::Builtin => "builtin",
            Self::External => "external",
            Self::Index => "index",
            Self::Internal => "internal",
            Self::Parent => "parent",
            Self::Sibling => "sibling",
            Self::Unknown => "unknown",
        }
    }
}

/// `/^\w/`
fn is_module(name: &str) -> bool {
    name.starts_with(|char: char| char.is_ascii_alphanumeric() || char == '_')
}

/// `/^@[^/]+\/?[^/]+/`, so `@/foo` is no scope and `@foo` is one.
pub fn is_scoped(name: &str) -> bool {
    let Some(rest) = name.strip_prefix('@') else { return false };
    let scope = rest.split('/').next().unwrap_or_default();
    // Without a second part, the scope itself has to give one character to each half
    scope.chars().count() > 1
        || (!scope.is_empty() && rest.split('/').nth(1).is_some_and(|name| !name.is_empty()))
}

/// Whether the text has the form of a package name, and not of a path.
pub fn is_external_looking_name(name: &str) -> bool {
    is_module(name) || is_scoped(name)
}

/// The package that a specifier starts with: `@scope/name` for `@scope/name/file`.
pub fn base_module(name: &str) -> String {
    let mut parts = name.split('/');
    let first = parts.next().unwrap_or_default();
    if is_scoped(name) {
        // JavaScript writes a missing part as `undefined`
        return format!("{first}/{}", parts.next().unwrap_or("undefined"));
    }
    first.to_string()
}

/// Whether the package is part of Node.js, or listed in `core-modules`.
pub fn is_built_in(name: &str, settings: &ImportSettings, resolved: &Resolved) -> bool {
    // A resolver can lead the name of a built-in module to a package
    if name.is_empty() || resolved.path().is_some_and(|path| !path.is_empty()) {
        return false;
    }
    let base = base_module(name);
    is_nodejs_builtin_module(&base) || settings.core_modules.contains(&base)
}

impl ImportContext<'_, '_> {
    /// Gives the type of a specifier, which it resolves first.
    pub fn import_type(&self, name: &str) -> ImportType {
        self.type_of(name, &self.resolve(name))
    }

    /// Gives the type of a specifier that a rule resolved already.
    pub fn type_of(&self, name: &str, resolved: &Resolved) -> ImportType {
        if self.settings.internal_regex.as_ref().is_some_and(|regex| regex.is_match(name)) {
            return ImportType::Internal;
        }
        if node_path::is_absolute(name) {
            return ImportType::Absolute;
        }
        if is_built_in(name, self.settings, resolved) {
            return ImportType::Builtin;
        }
        if name == ".." || name.starts_with("../") || name.starts_with("..\\") {
            return ImportType::Parent;
        }
        if matches!(name, "." | "./" | "./index" | "./index.js") {
            return ImportType::Index;
        }
        if name.starts_with("./") || name.starts_with(".\\") {
            return ImportType::Sibling;
        }
        self.type_of_path(resolved).unwrap_or_else(|| {
            if is_external_looking_name(name) { ImportType::External } else { ImportType::Unknown }
        })
    }

    /// Whether the file is in the package or outside of it. Folders such as `node_modules` count as
    /// outside.
    fn type_of_path(&self, resolved: &Resolved) -> Option<ImportType> {
        let path = resolved.path().filter(|path| !path.is_empty())?;
        let package = self.package_path_for(path);
        let relative = node_path::relative(package, path);
        let is_in_external_folder = || {
            self.settings
                .external_module_folders
                .iter()
                .any(|folder| !is_outside(&node_path::resolve(package, folder), path))
        };
        if relative.starts_with("..") || is_in_external_folder() {
            return Some(ImportType::External);
        }
        Some(ImportType::Internal)
    }

    pub fn is_external_module(&self, name: &str, resolved: &Resolved) -> bool {
        is_external_looking_name(name) && self.type_of(name, resolved) == ImportType::External
    }
}

#[cfg(test)]
mod test {
    use super::*;

    #[test]
    fn scope_needs_a_name() {
        assert!(is_scoped("@scope/name/file"));
        assert!(is_scoped("@scope"));
        assert!(is_scoped("@a/b"));
        assert!(!is_scoped("@/components"));
        assert!(!is_scoped("@a"));
        assert_eq!(base_module("@scope/name/file"), "@scope/name");
        assert_eq!(base_module("name/file"), "name");
    }
}
