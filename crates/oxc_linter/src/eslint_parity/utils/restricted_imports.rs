//! The core `no-restricted-imports`, which both versions of the rule and `no-restricted-modules` call.

use crate::{
    context::LintContext,
    eslint_parity::{
        source_code::is_whitespace,
        utils::{ecma_regex::EcmaRegex, node_ignore::NodeIgnore, rule_options::NamePattern},
    },
};
use oxc_ast::ast::{
    ExportAllDeclaration, ExportFromDeclaration, ImportDeclaration, ImportDeclarationSpecifier,
    ImportOrExportKind, StringLiteral,
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_span::{GetSpan, Span};
use rustc_hash::FxHashMap;
use schemars::JsonSchema;
use serde::Deserialize;

/// The restrictions of the core `no-restricted-imports`, read from its options.
#[derive(Debug, Default, Clone)]
pub struct RestrictedImports {
    paths: FxHashMap<String, Vec<RestrictedPath>>,
    patterns: Vec<RestrictedPattern>,
}

/// One entry of `paths`.
#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
pub struct RestrictedPath {
    /// The module.
    name: String,
    /// What to add to the report.
    message: Option<String>,
    /// The only names that may not be imported.
    import_names: Option<Vec<String>>,
    /// The only names that may be imported.
    allow_import_names: Option<Vec<String>>,
    /// Whether an import of types only is allowed.
    allow_type_imports: bool,
}

/// An entry of `paths`, which can be the name alone.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum PathOption {
    Name(String),
    Path(RestrictedPath),
}

/// One entry of `patterns`, as the config writes it.
#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
pub struct PatternOption {
    /// Lines in the style of `.gitignore`.
    group: Option<Vec<String>>,
    /// A regular expression for the module, instead of `group`.
    regex: Option<String>,
    /// What to add to the report.
    message: Option<String>,
    case_sensitive: bool,
    /// The only names that may not be imported.
    import_names: Option<Vec<String>>,
    /// The names that may not be imported.
    import_name_pattern: Option<String>,
    /// The only names that may be imported.
    allow_import_names: Option<Vec<String>>,
    /// The names that may be imported.
    allow_import_name_pattern: Option<String>,
    /// Whether an import of types only is allowed.
    allow_type_imports: bool,
}

impl PatternOption {
    /// What the TypeScript rule asks before it lets types pass: `group` and `regex` on their own.
    pub fn matchers(&self) -> Result<Vec<ModuleMatcher>, String> {
        let mut matchers = vec![];
        if let Some(group) = &self.group {
            let lines = NodeIgnore::with_case(group, !self.case_sensitive)?;
            matchers.push(ModuleMatcher::Lines(lines));
        }
        if let Some(regex) = self.regex.as_ref().filter(|regex| !regex.is_empty()) {
            let flags = if self.case_sensitive { "u" } else { "iu" };
            matchers.push(ModuleMatcher::Regex(EcmaRegex::new(regex, flags)?));
        }
        Ok(matchers)
    }
}

/// The `patterns` option, which can be plain lines of `.gitignore`.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum PatternsOption {
    Lines(Vec<String>),
    Patterns(Vec<PatternOption>),
}

/// The options written as one object.
#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default)]
pub struct PathsAndPatterns {
    paths: Option<Vec<PathOption>>,
    patterns: Option<PatternsOption>,
}

/// All option shapes: a list of paths, or one object.
#[expect(dead_code, reason = "only the config schema reads this type")]
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum RestrictedImportsOptions {
    Paths(Vec<PathOption>),
    Object((PathsAndPatterns,)),
}

#[derive(Debug, Clone)]
struct RestrictedPattern {
    modules: ModuleMatcher,
    message: Option<String>,
    import_names: Option<Vec<String>>,
    import_name_pattern: Option<NamePattern>,
    allow_import_names: Option<Vec<String>>,
    allow_import_name_pattern: Option<NamePattern>,
    allow_type_imports: bool,
}

/// Which modules an entry of `patterns` is about.
#[derive(Debug, Clone)]
pub enum ModuleMatcher {
    Lines(NodeIgnore),
    Regex(EcmaRegex),
}

impl ModuleMatcher {
    pub fn is_match(&self, module: &str) -> bool {
        match self {
            Self::Lines(lines) => lines.ignores(module),
            Self::Regex(regex) => regex.is_match(module),
        }
    }
}

/// A name that a declaration takes from the module.
pub struct ImportedName {
    pub name: String,
    pub span: Span,
    pub is_type_only: bool,
}

/// What a declaration takes from a module.
pub struct ModuleUse {
    /// The module as written, without spaces around it.
    pub module: String,
    pub span: Span,
    pub names: Vec<ImportedName>,
    /// Whether the whole declaration only takes types.
    pub is_type_only: bool,
}

/// The module of a declaration, without spaces around it.
pub fn trimmed_module(source: &StringLiteral) -> String {
    source.value.display().to_string().trim_matches(is_whitespace).to_string()
}

impl ModuleUse {
    pub fn of_import(import: &ImportDeclaration) -> Self {
        let names: Vec<ImportedName> = import
            .specifiers
            .iter()
            .flatten()
            .map(|specifier| {
                let (name, is_type_only) = match specifier {
                    ImportDeclarationSpecifier::ImportDefaultSpecifier(_) => {
                        ("default".to_string(), false)
                    }
                    ImportDeclarationSpecifier::ImportNamespaceSpecifier(_) => {
                        ("*".to_string(), false)
                    }
                    ImportDeclarationSpecifier::ImportSpecifier(it) => {
                        (it.imported.name().to_string(), it.import_kind == ImportOrExportKind::Type)
                    }
                };
                ImportedName { name, span: specifier.span(), is_type_only }
            })
            .collect();
        let is_type_only = import.import_kind == ImportOrExportKind::Type || are_all_types(&names);
        Self { module: trimmed_module(&import.source), span: import.span, names, is_type_only }
    }

    /// `export { a } from "b"`.
    pub fn of_export(export: &ExportFromDeclaration) -> Self {
        let names: Vec<ImportedName> = export
            .specifiers
            .iter()
            .map(|specifier| ImportedName {
                name: specifier.local.name().to_string(),
                span: specifier.span,
                is_type_only: specifier.export_kind == ImportOrExportKind::Type,
            })
            .collect();
        let is_type_only = export.export_kind == ImportOrExportKind::Type || are_all_types(&names);
        Self { module: trimmed_module(&export.source), span: export.span, names, is_type_only }
    }

    /// `export * from "a"`.
    pub fn of_export_all(export: &ExportAllDeclaration, ctx: &LintContext) -> Option<Self> {
        // The original takes the second token for the `*`, also in `export type *`
        let star = ctx.source_code().tokens_in(export.span).get(1)?.span();
        Some(Self {
            module: trimmed_module(&export.source),
            span: export.span,
            names: vec![ImportedName { name: "*".to_string(), span: star, is_type_only: false }],
            is_type_only: export.export_kind == ImportOrExportKind::Type,
        })
    }
}

fn are_all_types(names: &[ImportedName]) -> bool {
    !names.is_empty() && names.iter().all(|name| name.is_type_only)
}

impl RestrictedImports {
    /// @param `options` - The rule's options from the config.
    ///
    /// # Errors
    /// Returns the reason if an option has a wrong shape or an invalid pattern.
    pub fn from_options(options: &[serde_json::Value]) -> Result<Self, String> {
        let is_object = options
            .first()
            .is_some_and(|first| first.get("paths").is_some() || first.get("patterns").is_some());
        let (paths, patterns) = if is_object {
            let object: PathsAndPatterns =
                serde_json::from_value(options[0].clone()).map_err(|error| error.to_string())?;
            (object.paths.unwrap_or_default(), object.patterns)
        } else {
            let paths = options
                .iter()
                // An object without `paths` and `patterns` and without `name` restricts nothing
                .filter(|option| !option.as_object().is_some_and(serde_json::Map::is_empty))
                .map(|option| serde_json::from_value(option.clone()))
                .collect::<Result<_, _>>()
                .map_err(|error| error.to_string())?;
            (paths, None)
        };
        let mut restricted = Self::default();
        for path in paths {
            let path = match path {
                PathOption::Name(name) => RestrictedPath { name, ..RestrictedPath::default() },
                PathOption::Path(path) => path,
            };
            restricted.paths.entry(path.name.clone()).or_default().push(path);
        }
        let patterns = match patterns {
            Some(PatternsOption::Lines(lines)) if !lines.is_empty() => {
                vec![PatternOption { group: Some(lines), ..PatternOption::default() }]
            }
            Some(PatternsOption::Patterns(patterns)) => patterns,
            _ => vec![],
        };
        for pattern in patterns {
            let modules = match &pattern.regex {
                Some(regex) => ModuleMatcher::Regex(EcmaRegex::new(
                    regex,
                    if pattern.case_sensitive { "u" } else { "iu" },
                )?),
                None => ModuleMatcher::Lines(NodeIgnore::with_case(
                    pattern.group.as_deref().unwrap_or_default(),
                    !pattern.case_sensitive,
                )?),
            };
            restricted.patterns.push(RestrictedPattern {
                modules,
                message: pattern.message,
                import_names: pattern.import_names,
                import_name_pattern: NamePattern::new(pattern.import_name_pattern.as_ref())?,
                allow_import_names: pattern.allow_import_names,
                allow_import_name_pattern: NamePattern::new(
                    pattern.allow_import_name_pattern.as_ref(),
                )?,
                allow_type_imports: pattern.allow_type_imports,
            });
        }
        Ok(restricted)
    }

    pub fn is_empty(&self) -> bool {
        self.paths.is_empty() && self.patterns.is_empty()
    }

    /// Reports everything that the options restrict about one declaration.
    pub fn check(&self, used: &ModuleUse, ctx: &LintContext) {
        // Every place that takes a name, in the order the names first appear
        let mut names: Vec<(&str, Vec<&ImportedName>)> = vec![];
        for imported in &used.names {
            match names.iter_mut().find(|(name, _)| *name == imported.name) {
                Some((_, places)) => places.push(imported),
                None => names.push((&imported.name, vec![imported])),
            }
        }
        for path in self.paths.get(&used.module).into_iter().flatten() {
            check_path(path, used, &names, ctx);
        }
        for pattern in &self.patterns {
            if pattern.modules.is_match(&used.module) {
                check_pattern(pattern, used, &names, ctx);
            }
        }
    }
}

/// `'a', 'b', and 'c'`, as `Intl.ListFormat` writes a list.
fn list_of_names(names: &[String]) -> String {
    let names: Vec<String> = names.iter().map(|name| format!("'{name}'")).collect();
    match names.as_slice() {
        [] => String::new(),
        [only] => only.clone(),
        [first, second] => format!("{first} and {second}"),
        [others @ .., last] => format!("{}, and {last}", others.join(", ")),
    }
}

fn is_or_are(names: &[String]) -> &'static str {
    if names.len() == 1 { "is" } else { "are" }
}

fn report_import(ctx: &LintContext, mut message: String, custom: Option<&str>, span: Span) {
    if let Some(custom) = custom.filter(|custom| !custom.is_empty()) {
        message.push(' ');
        message.push_str(custom);
    }
    ctx.diagnostic(OxcDiagnostic::warn(message).with_label(span));
}

fn check_path(
    path: &RestrictedPath,
    used: &ModuleUse,
    names: &[(&str, Vec<&ImportedName>)],
    ctx: &LintContext,
) {
    if path.allow_type_imports && used.is_type_only {
        return;
    }
    let module = &used.module;
    let custom = path.message.as_deref();
    let (restricted, allowed) = (&path.import_names, &path.allow_import_names);
    if restricted.is_none() && allowed.is_none() {
        let message = format!("'{module}' import is restricted from being used.");
        return report_import(ctx, message, custom, used.span);
    }
    for (name, places) in names {
        if *name == "*" {
            let span = places[0].span;
            if let Some(restricted) = restricted {
                let message = format!(
                    "* import is invalid because {} from '{module}' {} restricted.",
                    list_of_names(restricted),
                    is_or_are(restricted)
                );
                report_import(ctx, message, custom, span);
            } else if let Some(allowed) = allowed {
                let message = format!(
                    "* import is invalid because only {} from '{module}' {} allowed.",
                    list_of_names(allowed),
                    is_or_are(allowed)
                );
                report_import(ctx, message, custom, span);
            }
            continue;
        }
        let wanted = places.iter().filter(|place| !(path.allow_type_imports && place.is_type_only));
        if restricted.as_ref().is_some_and(|list| list.iter().any(|it| it == name)) {
            for place in wanted.clone() {
                let message = format!("'{name}' import from '{module}' is restricted.");
                report_import(ctx, message, custom, place.span);
            }
        }
        if let Some(allowed) = allowed
            && !allowed.iter().any(|it| it == name)
        {
            for place in wanted {
                let message = format!(
                    "'{name}' import from '{module}' is restricted because only {} {} allowed.",
                    list_of_names(allowed),
                    is_or_are(allowed)
                );
                report_import(ctx, message, custom, place.span);
            }
        }
    }
}

fn check_pattern(
    pattern: &RestrictedPattern,
    used: &ModuleUse,
    names: &[(&str, Vec<&ImportedName>)],
    ctx: &LintContext,
) {
    if pattern.allow_type_imports && used.is_type_only {
        return;
    }
    let module = &used.module;
    let custom = pattern.message.as_deref();
    let restricted = &pattern.import_names;
    let restricted_pattern = &pattern.import_name_pattern;
    let allowed = &pattern.allow_import_names;
    let allowed_pattern = &pattern.allow_import_name_pattern;
    if restricted.is_none()
        && allowed.is_none()
        && restricted_pattern.is_none()
        && allowed_pattern.is_none()
    {
        let message = format!("'{module}' import is restricted from being used by a pattern.");
        return report_import(ctx, message, custom, used.span);
    }
    for (name, places) in names {
        if *name == "*" {
            let message = if let Some(restricted) = restricted {
                format!(
                    "* import is invalid because {} from '{module}' {} restricted from being used by a pattern.",
                    list_of_names(restricted),
                    is_or_are(restricted)
                )
            } else if let Some(allowed) = allowed {
                format!(
                    "* import is invalid because only {} from '{module}' {} allowed.",
                    list_of_names(allowed),
                    is_or_are(allowed)
                )
            } else if let Some(allowed_pattern) = allowed_pattern {
                format!(
                    "* import is invalid because only imports that match the pattern '{}' from '{module}' are allowed.",
                    allowed_pattern.text
                )
            } else {
                let text = restricted_pattern.as_ref().map_or("", |it| &it.text);
                format!(
                    "* import is invalid because import name matching '{text}' pattern from '{module}' is restricted from being used."
                )
            };
            report_import(ctx, message, custom, places[0].span);
            continue;
        }
        let wanted =
            places.iter().filter(|place| !(pattern.allow_type_imports && place.is_type_only));
        if restricted.as_ref().is_some_and(|list| list.iter().any(|it| it == name))
            || restricted_pattern.as_ref().is_some_and(|it| it.regex.is_match(name))
        {
            for place in wanted.clone() {
                let message = format!(
                    "'{name}' import from '{module}' is restricted from being used by a pattern."
                );
                report_import(ctx, message, custom, place.span);
            }
        }
        if let Some(allowed) = allowed
            && !allowed.iter().any(|it| it == name)
        {
            for place in wanted {
                let message = format!(
                    "'{name}' import from '{module}' is restricted because only {} {} allowed.",
                    list_of_names(allowed),
                    is_or_are(allowed)
                );
                report_import(ctx, message, custom, place.span);
            }
        } else if let Some(allowed_pattern) = allowed_pattern
            && !allowed_pattern.regex.is_match(name)
        {
            for place in wanted {
                let message = format!(
                    "'{name}' import from '{module}' is restricted because only imports that match the pattern '{}' are allowed from '{module}'.",
                    allowed_pattern.text
                );
                report_import(ctx, message, custom, place.span);
            }
        }
    }
}
