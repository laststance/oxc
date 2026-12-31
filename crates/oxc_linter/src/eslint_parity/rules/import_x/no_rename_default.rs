use cow_utils::CowUtils;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{
        BindingPattern, Expression, ImportDeclarationSpecifier, StringLiteral, VariableDeclarator,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        import::{Original, key_identifier},
        import_exported::Module,
        import_file::ImportContext,
        import_module::name_of,
        node_path::{basename, is_absolute},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct NoRenameDefault(Box<Config>);

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
pub struct Config {
    /// Check `const a = require("b")` as well.
    commonjs: bool,
    /// Also report a default export that is a variable, and not a function or class of that name.
    prevent_renaming_bindings: bool,
    /// Specifiers to leave alone.
    whitelist: Vec<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self { commonjs: false, prevent_renaming_bindings: true, whitelist: vec![] }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports a default import whose name differs from the one that the other file uses.
    ///
    /// ### Why is this bad?
    ///
    /// The same thing then has several names in a project. A search for one of them misses the other
    /// places.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// // get-users.js: export default function getUsers() {}
    /// import findUsers from "./get-users";
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// // get-users.js: export default function getUsers() {}
    /// import getUsers from "./get-users";
    /// ```
    NoRenameDefault,
    import_x,
    style,
    config = Config,
    version = "1.100.0",
    short_description = "Require that a default import keeps the name from its own file.",
);

impl Rule for NoRenameDefault {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn run_once(&self, ctx: &LintContext) {
        let imports = ImportContext::new(ctx, Original::ImportX);
        for node in ctx.nodes().iter() {
            match node.kind() {
                AstKind::ImportDeclaration(import) => {
                    for specifier in import.specifiers.iter().flatten() {
                        self.check_import(specifier, &import.source, &imports);
                    }
                }
                AstKind::VariableDeclarator(declarator) if self.0.commonjs => {
                    self.check_require(declarator, &imports);
                }
                _ => {}
            }
        }
    }
}

/// How a report shows the place and the better code.
struct Shown<'t> {
    span: Span,
    name: &'t str,
    verb: &'t str,
    /// The suggestion around the right name.
    before: &'t str,
    after: &'t str,
}

impl NoRenameDefault {
    fn check_import(
        &self,
        specifier: &ImportDeclarationSpecifier,
        source: &StringLiteral,
        imports: &ImportContext,
    ) {
        let (before, after) = match specifier {
            ImportDeclarationSpecifier::ImportDefaultSpecifier(_) => ("import ", " from '"),
            ImportDeclarationSpecifier::ImportSpecifier(specifier) => {
                // The original asks for the module first, and so reports its errors for any name
                if name_of(&specifier.imported) != "default" {
                    if !self.is_listed(source) {
                        imports.module_without_error(source);
                    }
                    return;
                }
                ("import { default as ", " } from '")
            }
            ImportDeclarationSpecifier::ImportNamespaceSpecifier(_) => return,
        };
        let name = specifier.local().name.as_str();
        let shown = Shown { span: specifier.span(), name, verb: "imports", before, after };
        self.check(&shown, "'", source, imports);
    }

    fn is_listed(&self, source: &StringLiteral) -> bool {
        source.value.as_str().is_none_or(|specifier| {
            specifier.is_empty() || self.0.whitelist.iter().any(|name| name == specifier)
        })
    }

    fn check_require(&self, declarator: &VariableDeclarator, imports: &ImportContext) {
        let init = declarator.init.as_ref().map(Expression::without_parentheses);
        let Some(Expression::CallExpression(call)) = init else { return };
        let is_require = matches!(call.callee.without_parentheses(), Expression::Identifier(name)
            if name.name == "require");
        let [argument] = call.arguments.as_slice() else { return };
        let argument = argument.as_expression().map(Expression::without_parentheses);
        let Some(Expression::StringLiteral(source)) = argument.filter(|_| is_require) else {
            return;
        };
        let (name, before, after) = match &declarator.id {
            BindingPattern::BindingIdentifier(id) => (id.name.as_str(), "const ", " = require('"),
            BindingPattern::ObjectPattern(pattern) => {
                let default = pattern.properties.iter().find(|property| {
                    key_identifier(&property.key).is_some_and(|(name, _)| name == "default")
                });
                let Some(default) = default else { return };
                let name = match &default.value {
                    BindingPattern::BindingIdentifier(id) => id.name.as_str(),
                    _ => "",
                };
                (name, "const { default: ", " } = require('")
            }
            _ => return,
        };
        let shown = Shown { span: declarator.span, name, verb: "requires", before, after };
        self.check(&shown, "')", source, imports);
    }

    fn check(&self, shown: &Shown, end: &str, source: &StringLiteral, imports: &ImportContext) {
        if self.is_listed(source) {
            return;
        }
        let Some(Module::ImportX(info)) = imports.module_without_error(source) else { return };
        let specifier = source.value.as_str().unwrap_or_default();
        let default = info.default_name.as_ref();
        let default = default.filter(|it| !it.is_variable || self.0.prevent_renaming_bindings);
        let Some(right) = default.map(|default| default.name.as_str()) else { return };
        let Shown { span, name, verb, before, after } = shown;
        if *name == right || is_module_name(specifier, name) {
            return;
        }
        let file = basename(&info.path);
        imports.ctx.diagnostic(
            OxcDiagnostic::warn(format!(
                "Caution: `{file}` has a default export `{right}`. This {verb} `{right}` as `{name}`. Check if you meant to write `{before}{right}{after}{specifier}{end}` instead."
            ))
            .with_label(*span),
        );
    }
}

/// Splits `getHTMLFile` into `get`, `html` and `file`.
fn words_of(name: &str) -> Vec<String> {
    let chars: Vec<char> = name.chars().collect();
    let mut words = vec![String::new()];
    for (index, &char) in chars.iter().enumerate() {
        let before = index.checked_sub(1).map(|index| chars[index]);
        let is_lower = |char: char| char.is_ascii_digit() || char.is_ascii_lowercase();
        let starts_word = char.is_ascii_uppercase()
            && before.is_some_and(|before| {
                is_lower(before)
                    || (before.is_ascii_uppercase()
                        && chars.get(index + 1).is_some_and(char::is_ascii_lowercase))
            });
        if starts_word || !char.is_ascii_alphanumeric() {
            words.push(String::new());
        }
        if let Some(word) = words.last_mut().filter(|_| char.is_ascii_alphanumeric()) {
            word.push(char.to_ascii_lowercase());
        }
    }
    words.retain(|word| !word.is_empty());
    words
}

/// Removes the extension of a file name.
fn without_extension(name: &str) -> &str {
    let name = [".d.ts", ".d.cts", ".d.mts"]
        .iter()
        .find_map(|extension| name.strip_suffix(extension))
        .unwrap_or(name);
    name.rfind('.').filter(|at| at + 1 < name.len()).map_or(name, |at| &name[..at])
}

/// The name that a package or a file in it has.
fn module_name(specifier: &str) -> Option<&str> {
    let specifier = specifier.split(['?', '#']).next()?;
    if specifier.is_empty() || specifier.starts_with('.') || is_absolute(specifier) {
        return None;
    }
    let parts: Vec<&str> = specifier.split('/').collect();
    let length = if specifier.starts_with('@') { 2 } else { 1 };
    let package = parts.get(length - 1).copied().filter(|package| !package.is_empty())?;
    let Some((last, folders)) = parts[length..].split_last() else { return Some(package) };
    let mut name = without_extension(last);
    if name == "index"
        && let Some(folder) = folders.last()
    {
        name = without_extension(folder);
    }
    Some(if name.is_empty() || name == "index" { package } else { name })
}

/// Whether an import has the name of its module, as in `import lodashGet from "lodash.get"`.
fn is_module_name(specifier: &str, name: &str) -> bool {
    let Some(module) = module_name(specifier) else { return false };
    let words = words_of(module);
    words == words_of(name)
        || (words.len() == 1 && module.cow_to_lowercase() == name.cow_to_lowercase())
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoRenameDefault>();
}
