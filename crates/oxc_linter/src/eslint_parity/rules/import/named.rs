use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{
        BindingPattern, Expression, ImportDeclarationSpecifier, ModuleExportName,
        VariableDeclarator,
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
        node_path::{dirname, relative},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct Named(NamedRule);

/// The body of the rule. `rules/import_x/named.rs` runs it too.
#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default)]
pub struct NamedRule {
    /// Check `const { a } = require("b")` as well.
    commonjs: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports a name in an import that the module does not export.
    ///
    /// ### Why is this bad?
    ///
    /// The import is `undefined`, or the program does not start at all.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// // a.js: export const value = 1;
    /// import { valeu } from "./a";
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// // a.js: export const value = 1;
    /// import { value } from "./a";
    /// ```
    Named,
    import,
    correctness,
    config = NamedRule,
    version = "1.100.0",
    short_description = "Require that every imported name has an export behind it.",
);

impl Rule for Named {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        NamedRule::new(value).map(Self)
    }

    fn run_once(&self, ctx: &LintContext) {
        self.0.run(ctx, Original::Import);
    }
}

impl NamedRule {
    /// # Errors
    /// Returns an error for options of the wrong type.
    pub fn new(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    pub fn run(&self, ctx: &LintContext, original: Original) {
        let imports = ImportContext::new(ctx, original);
        for node in ctx.nodes().iter() {
            let (source, names): (_, Vec<&ModuleExportName>) = match node.kind() {
                AstKind::ImportDeclaration(import) if !import.import_kind.is_type() => {
                    let names =
                        import.specifiers.iter().flatten().filter_map(
                            |specifier| match specifier {
                                ImportDeclarationSpecifier::ImportSpecifier(specifier)
                                    if !specifier.import_kind.is_type() =>
                                {
                                    Some(&specifier.imported)
                                }
                                _ => None,
                            },
                        );
                    let has_names = import.specifiers.iter().flatten().any(|specifier| {
                        matches!(specifier, ImportDeclarationSpecifier::ImportSpecifier(_))
                    });
                    if !has_names {
                        continue;
                    }
                    (&import.source, names.collect())
                }
                // The original only looks at `type` in front of the braces here
                AstKind::ExportFromDeclaration(export) if !export.export_kind.is_type() => {
                    if export.specifiers.is_empty() {
                        continue;
                    }
                    let names = export.specifiers.iter().map(|specifier| &specifier.local);
                    (&export.source, names.collect())
                }
                AstKind::VariableDeclarator(declarator) if self.commonjs => {
                    check_require(declarator, &imports);
                    continue;
                }
                _ => continue,
            };
            let Some(specifier) = source.value.as_str() else { continue };
            if !imports.module(specifier).is_some_and(|module| module.is_module()) {
                continue;
            }
            let Some(module) = imports.module_without_error(source) else { continue };
            for name in names {
                check_name(&name_of(name), name.span(), specifier, &module, &imports);
            }
        }
    }
}

/// Checks `const { a } = require("b")`.
fn check_require(declarator: &VariableDeclarator, imports: &ImportContext) {
    let BindingPattern::ObjectPattern(pattern) = &declarator.id else { return };
    let init = declarator.init.as_ref().map(Expression::without_parentheses);
    let Some(Expression::CallExpression(call)) = init else { return };
    let is_require = matches!(call.callee.without_parentheses(), Expression::Identifier(name)
        if name.name == "require");
    let [argument] = call.arguments.as_slice() else { return };
    let argument = argument.as_expression().map(Expression::without_parentheses);
    let Some(Expression::StringLiteral(source)) = argument.filter(|_| is_require) else { return };
    let Some(specifier) = source.value.as_str() else { return };
    // A module that the parser refuses says nothing here
    let Some(module) = imports.module(specifier).filter(Module::is_module) else { return };
    for property in &pattern.properties {
        if let Some((name, span)) = key_identifier(&property.key) {
            check_name(name, span, specifier, &module, imports);
        }
    }
}

fn check_name(name: &str, span: Span, specifier: &str, module: &Module, imports: &ImportContext) {
    let Err(paths) = module.find_deep(name, imports) else { return };
    let message = if paths.len() > 1 {
        let folder = dirname(imports.path());
        let paths: Vec<String> = paths.iter().map(|path| relative(folder, path)).collect();
        format!("{name} not found via {}", paths.join(" -> "))
    } else {
        format!("{name} not found in '{specifier}'")
    };
    imports.ctx.diagnostic(OxcDiagnostic::warn(message).with_label(span));
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<Named>();
}
