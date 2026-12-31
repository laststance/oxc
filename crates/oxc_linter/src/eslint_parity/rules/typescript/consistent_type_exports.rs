use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use oxc_ast::{
    AstKind,
    ast::{ExportSpecifier, ImportOrExportKind, ModuleExportName, StringLiteral},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Kind;
use oxc_span::{GetSpan, Span};
use oxc_type_aware::{
    ast::{
        Kind as TsKind, Symbol, SymbolFlags, is_external_module,
        is_type_only_import_or_export_declaration,
    },
    checker::Checker,
    core::P,
};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        js_text::js_text, ts_api_utils::is_symbol_flag_set, typescript::format_word_list,
    },
    fixer::{RuleFix, RuleFixer},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct ConsistentTypeExports(Config);

#[derive(Debug, Default, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Config {
    /// Whether the fix writes `export { type A, b }` instead of two statements.
    fix_mixed_exports_with_inline_type_specifier: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires `export type` for names that only stand for types.
    ///
    /// ### Why is this bad?
    ///
    /// A tool that compiles one file at a time cannot see that a name is a type. It then exports a
    /// value that is not there.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// interface User {}
    ///
    /// export { User };
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// interface User {}
    ///
    /// export type { User };
    /// ```
    ConsistentTypeExports,
    typescript,
    style,
    fix,
    tokens,
    types,
    config = Config,
    version = "1.100.0",
    short_description = "Enforce consistent usage of type exports.",
);

impl Rule for ConsistentTypeExports {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::error::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            AstKind::ExportAllDeclaration(it) if it.export_kind == ImportOrExportKind::Value => {
                if exports_only_types(&it.source, ctx) {
                    ctx.diagnostic_with_fix(all_are_types(it.span), |fixer| {
                        let source = ctx.source_code();
                        match source.token_after_of(it.span.start, Kind::Star) {
                            Some(star) => {
                                fixer.insert_text_before_range(Span::empty(star.start()), "type ")
                            }
                            None => fixer.noop(),
                        }
                    });
                }
            }
            AstKind::ExportNamedDeclaration(it) if it.export_kind == ImportOrExportKind::Value => {
                self.check_specifiers(it.span, &it.specifiers, None, ctx);
            }
            AstKind::ExportFromDeclaration(it) if it.export_kind == ImportOrExportKind::Value => {
                self.check_specifiers(it.span, &it.specifiers, Some(&it.source), ctx);
            }
            _ => {}
        }
    }
}

fn all_are_types(span: Span) -> OxcDiagnostic {
    OxcDiagnostic::warn("All exports in the declaration are only used as types. Use `export type`.")
        .with_label(span)
}

/// Specifiers of one statement, apart from names that TypeScript does not find.
#[derive(Default)]
struct Specifiers<'a> {
    /// Types without a `type` in front of them.
    types: Vec<&'a ExportSpecifier<'a>>,
    inline_types: Vec<&'a ExportSpecifier<'a>>,
    values: Vec<&'a ExportSpecifier<'a>>,
}

impl ConsistentTypeExports {
    fn check_specifiers<'a>(
        &self,
        span: Span,
        all: &'a [ExportSpecifier<'a>],
        source: Option<&StringLiteral<'a>>,
        ctx: &LintContext<'a>,
    ) {
        let types = ctx.types();
        let mut specifiers = Specifiers::default();
        for specifier in all {
            if specifier.export_kind == ImportOrExportKind::Type {
                specifiers.inline_types.push(specifier);
                continue;
            }
            let name = types.ts_node(AstKind::ExportSpecifier(specifier)).name();
            let mut checker = types.checker();
            let symbol = name.and_then(|name| checker.get_symbol_at_location_exported(name));
            match is_type(&mut checker, symbol) {
                Some(true) => specifiers.types.push(specifier),
                Some(false) => specifiers.values.push(specifier),
                None => {}
            }
        }
        if specifiers.types.is_empty() {
            return;
        }
        if specifiers.values.is_empty() {
            ctx.diagnostic_with_fix(all_are_types(span), |fixer| {
                insert_type(span, all, fixer, ctx)
            });
            return;
        }
        let names: Vec<String> = specifiers
            .types
            .iter()
            .map(|specifier| match &specifier.local {
                ModuleExportName::StringLiteral(it) => js_text(it.value).into_owned(),
                name => name_text(name, ctx),
            })
            .collect();
        let message = if let [name] = names.as_slice() {
            format!("Type export {name} is not a value and should be exported using `export type`.")
        } else {
            let names = format_word_list(&names);
            format!(
                "Type exports {names} are not values and should be exported using `export type`."
            )
        };
        ctx.diagnostic_with_fix(OxcDiagnostic::warn(message).with_label(span), |fixer| {
            if self.0.fix_mixed_exports_with_inline_type_specifier {
                let fixer = fixer.for_multifix();
                let mut fix = fixer.new_fix_with_capacity(specifiers.types.len());
                for specifier in specifiers.types {
                    fix.push(fixer.insert_text_before_range(specifier.span, "type "));
                }
                return fix.with_message("Add `type` to each type.");
            }
            separate_types(span, &specifiers, source, fixer, ctx)
        });
    }
}

/// Whether the name stands for a type, or `None` if TypeScript does not find it.
fn is_type(checker: &mut Checker, symbol: Option<P<Symbol>>) -> Option<bool> {
    let (mut symbol, mut seen) = (symbol, vec![]);
    loop {
        let current = symbol.filter(|symbol| !checker.is_unknown_symbol(*symbol))?;
        // Files can export a name from each other in a circle. The original ends the run with a
        // `RangeError` then.
        if seen.contains(&current) {
            return None;
        }
        seen.push(current);
        let mut declarations = current.declarations().iter();
        if declarations.any(|it| is_type_only_import_or_export_declaration(*it)) {
            return Some(true);
        }
        if is_symbol_flag_set(current, SymbolFlags::Value) {
            return Some(false);
        }
        if !is_symbol_flag_set(current, SymbolFlags::Alias) {
            return Some(true);
        }
        symbol = checker.get_immediate_aliased_symbol(current);
    }
}

/// Whether `export * from 'module'` gives no value.
fn exports_only_types(source: &StringLiteral<'_>, ctx: &LintContext<'_>) -> bool {
    let types = ctx.types();
    let node = types.ts_node(AstKind::StringLiteral(source));
    let mut checker = types.checker();
    let Some(module) = checker.get_symbol_at_location_exported(node) else { return false };
    // The original looks for a file with `import` or `export` in it. That is neither
    // `declare module 'name'` nor a JSON file
    let is_file = module.value_declaration().is_some_and(|it| {
        it.kind() == TsKind::SourceFile && is_external_module(it.as_source_file_p())
    });
    if !is_file {
        return false;
    }
    let ty = checker.get_type_of_symbol(module);
    // The properties have every value, but `export type *` hides them from a lookup by name
    let properties = checker.get_properties_of_type(ty);
    !properties.iter().any(|it| checker.get_property_of_type(ty, it.name()).is_some())
}

fn name_text(name: &ModuleExportName<'_>, ctx: &LintContext<'_>) -> String {
    ctx.source_range(name.span()).to_string()
}

fn specifier_text(specifier: &ExportSpecifier<'_>, ctx: &LintContext<'_>) -> String {
    let (local, exported) = (name_text(&specifier.local, ctx), name_text(&specifier.exported, ctx));
    if local == exported { local } else { format!("{local} as {exported}") }
}

fn specifiers_text<'a>(
    specifiers: impl IntoIterator<Item = &'a &'a ExportSpecifier<'a>>,
    ctx: &LintContext<'_>,
) -> String {
    let texts: Vec<String> =
        specifiers.into_iter().map(|specifier| specifier_text(specifier, ctx)).collect();
    texts.join(", ")
}

/// `export { A, type B }` becomes `export type { A, B }`.
fn insert_type<'a>(
    span: Span,
    specifiers: &[ExportSpecifier<'a>],
    fixer: RuleFixer<'_, 'a>,
    ctx: &LintContext<'a>,
) -> RuleFix {
    let source = ctx.source_code();
    let fixer = fixer.for_multifix();
    let mut fix = fixer.new_fix_with_capacity(specifiers.len());
    if let Some(export) = source.first_token(span) {
        fix.push(fixer.insert_text_after_range(Span::new(export.start(), export.end()), " type"));
    }
    for specifier in specifiers.iter().filter(|it| it.export_kind == ImportOrExportKind::Type) {
        let Some(keyword) = source.first_token(specifier.span) else { continue };
        let Some(next) = source.token_or_comment_after(keyword.end()) else { continue };
        fix.push(fixer.delete_range(Span::new(keyword.start(), next.start)));
    }
    fix.with_message("Use `export type`.")
}

/// Puts the types into a statement of their own.
fn separate_types<'a>(
    span: Span,
    specifiers: &Specifiers<'a>,
    source: Option<&StringLiteral<'a>>,
    fixer: RuleFixer<'_, 'a>,
    ctx: &LintContext<'a>,
) -> RuleFix {
    let code = ctx.source_code();
    let tokens = code.tokens_in(span);
    let open = tokens.iter().find(|token| token.kind() == Kind::LCurly);
    let close = tokens.iter().rev().find(|token| token.kind() == Kind::RCurly);
    let (Some(open), Some(close)) = (open, close) else { return fixer.noop() };
    let types = specifiers_text(specifiers.types.iter().chain(&specifiers.inline_types), ctx);
    let values = specifiers_text(&specifiers.values, ctx);
    let from = source.map_or_else(String::new, |it| format!(" from '{}'", js_text(it.value)));
    let fixer = fixer.for_multifix();
    let mut fix = fixer.new_fix_with_capacity(2);
    fix.push(fixer.insert_text_before_range(span, format!("export type {{ {types} }}{from};\n")));
    fix.push(fixer.replace(Span::new(open.end(), close.start()), format!(" {values} ")));
    fix.with_message("Export the types in their own statement.")
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<ConsistentTypeExports>();
}
