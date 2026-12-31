use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{BindingPattern, Declaration},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        import::Original,
        import_module::name_of,
        import_statements::{NamedExport, is_in_module_block, is_type_only_namespace},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct PreferDefaultExport(DefaultExportRule);

/// The body of the rule. `rules/import_x/prefer_default_export.rs` runs it too.
#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default)]
pub struct DefaultExportRule {
    /// Which files need a default export: those with a single export, or any with exports.
    target: Target,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Target {
    #[default]
    Single,
    Any,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires a file with only one export to make it the default export.
    ///
    /// ### Why is this bad?
    ///
    /// A project can agree that a file with one purpose has a default export. A reader then knows
    /// from the import what kind of file it is.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// export const a = 1;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// export default 1;
    /// ```
    PreferDefaultExport,
    import,
    style,
    config = DefaultExportRule,
    version = "1.100.0",
    short_description = "Require a default export in a file with a single export.",
);

impl Rule for PreferDefaultExport {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        DefaultExportRule::new(value).map(Self)
    }

    fn run_once(&self, ctx: &LintContext) {
        self.0.run(ctx, Original::Import);
    }
}

impl DefaultExportRule {
    /// # Errors
    /// Returns an error for options of the wrong type.
    pub fn new(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    pub fn run(&self, ctx: &LintContext, original: Original) {
        let is_import_x = original == Original::ImportX;
        let mut count = 0;
        let mut type_count = 0;
        let mut last: Option<Span> = None;
        for node in ctx.nodes().iter() {
            // One original also counts what a `declare module` block exports
            let is_skipped = || is_import_x && is_in_module_block(node.id(), ctx);
            match node.kind() {
                AstKind::ExportDefaultDeclaration(_) if !is_skipped() => return,
                AstKind::ExportAllDeclaration(export) if !is_skipped() => {
                    let Some(exported) = export.exported.as_ref().filter(|_| is_import_x) else {
                        return;
                    };
                    if name_of(exported) == "default" || export.export_kind.is_type() {
                        return;
                    }
                    count += 1;
                    last = Some(export.span);
                }
                kind => {
                    let Some(export) = NamedExport::new(kind).filter(|_| !is_skipped()) else {
                        continue;
                    };
                    for specifier in export.specifiers {
                        if name_of(&specifier.exported) == "default" {
                            return;
                        }
                        count += 1;
                        let is_type = specifier.export_kind.is_type() || export.is_type;
                        type_count += usize::from(is_type);
                        last = Some(specifier.span);
                    }
                    match export.declaration {
                        None => continue,
                        // A file that exports types has more than one purpose
                        Some(
                            Declaration::TSTypeAliasDeclaration(_)
                            | Declaration::TSInterfaceDeclaration(_),
                        ) => return,
                        Some(Declaration::TSNamespaceDeclaration(namespace))
                            if is_import_x && is_type_only_namespace(namespace) =>
                        {
                            return;
                        }
                        Some(Declaration::VariableDeclaration(declaration)) => {
                            for declarator in &declaration.declarations {
                                count += count_names(&declarator.id, is_import_x);
                            }
                        }
                        Some(_) => count += 1,
                    }
                    last = Some(export.span);
                }
            }
        }
        let message = match self.target {
            Target::Single if count == 1 => "Prefer default export on a file with single export.",
            Target::Any if count > 0 => {
                "Prefer default export to be present on every file that has export."
            }
            _ => return,
        };
        if let Some(last) = last
            && !(is_import_x && count == type_count)
        {
            ctx.diagnostic(OxcDiagnostic::warn(message).with_label(last));
        }
    }
}

/// Counts the names in a pattern. One original takes a default value, a rest element and an empty
/// place for one name each.
fn count_names(pattern: &BindingPattern, is_import_x: bool) -> usize {
    match pattern {
        BindingPattern::BindingIdentifier(_) => 1,
        BindingPattern::ObjectPattern(object) => {
            let rest = object
                .rest
                .as_ref()
                .map_or(0, |rest| if is_import_x { count_names(&rest.argument, true) } else { 1 });
            let names = object.properties.iter().map(|it| count_names(&it.value, is_import_x));
            rest + names.sum::<usize>()
        }
        BindingPattern::ArrayPattern(array) => {
            let rest = array
                .rest
                .as_ref()
                .map_or(0, |rest| if is_import_x { count_names(&rest.argument, true) } else { 1 });
            let names = array.elements.iter().map(|element| {
                element
                    .as_binding_pattern()
                    .map_or(usize::from(!is_import_x), |it| count_names(it, is_import_x))
            });
            rest + names.sum::<usize>()
        }
        BindingPattern::AssignmentPattern(assignment) => {
            if is_import_x {
                count_names(&assignment.left, true)
            } else {
                1
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<PreferDefaultExport>();
}
