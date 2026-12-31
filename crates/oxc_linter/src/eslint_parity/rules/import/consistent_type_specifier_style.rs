use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{
        ImportAttributeKey, ImportDeclaration, ImportDeclarationSpecifier, ImportSpecifier,
        ModuleExportName,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::{Kind, Token};
use oxc_span::{GetSpan, Span};

use crate::{
    context::LintContext,
    eslint_parity::utils::{import::Original, import_edits::Edits, import_module::name_of},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct ConsistentTypeSpecifierStyle(TypeSpecifierRule);

/// The body of the rule. `rules/import_x/consistent_type_specifier_style.rs` runs it too.
#[derive(Debug, Default, Clone)]
pub struct TypeSpecifierRule(Style);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Style {
    /// Require `import type { A }`.
    #[default]
    PreferTopLevel,
    /// Require `import { type A }`.
    PreferInline,
    /// Require `import type { A }` where the import only takes types. Only `import-x` has this.
    PreferTopLevelIfOnlyTypeImports,
    /// Another name of `prefer-top-level`. Only `import-x` has this.
    TopLevel,
    /// Another name of `prefer-inline`. Only `import-x` has this.
    Inline,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires one of the two ways to import a type: `import type { A }` or `import { type A }`.
    ///
    /// ### Why is this bad?
    ///
    /// The two mean almost the same. A project that mixes them is harder to read.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// import { type A } from "a";
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// import type { A } from "a";
    /// ```
    ConsistentTypeSpecifierStyle,
    import,
    style,
    tokens,
    fix,
    config = Style,
    version = "1.100.0",
    short_description = "Require one way to import a type.",
);

impl Rule for ConsistentTypeSpecifierStyle {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        TypeSpecifierRule::new(value).map(Self)
    }

    fn run_once(&self, ctx: &LintContext) {
        self.0.run(ctx, Original::Import);
    }
}

impl TypeSpecifierRule {
    /// # Errors
    /// Returns an error for options of the wrong type.
    pub fn new(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Style>>(value)
            .map(|config| Self(config.into_inner()))
    }

    pub fn run(&self, ctx: &LintContext, original: Original) {
        for node in ctx.nodes().iter() {
            let AstKind::ImportDeclaration(import) = node.kind() else { continue };
            // `import a` and `import * as a` have no other form
            let has_choice = match import.specifiers.as_ref().map(|it| it.as_slice()) {
                None | Some([]) => false,
                Some([only]) => matches!(only, ImportDeclarationSpecifier::ImportSpecifier(_)),
                Some(_) => true,
            };
            if !has_choice {
                continue;
            }
            match self.0 {
                Style::PreferInline | Style::Inline => {
                    if import.import_kind.is_type() {
                        prefer_inline(import, ctx, original);
                    }
                }
                // `import type { A }` has no `type` in front of a name
                style => {
                    let is_only_types = style == Style::PreferTopLevelIfOnlyTypeImports;
                    prefer_top_level(import, is_only_types, ctx, original);
                }
            }
        }
    }
}

/// Reports `import type { A }`.
fn prefer_inline(import: &ImportDeclaration, ctx: &LintContext, original: Original) {
    // This attribute only works in front of all names
    let has_resolution_mode = import.with_clause.iter().flat_map(|it| &it.with_entries).any(|it| {
        matches!(&it.key, ImportAttributeKey::StringLiteral(key) if key.value == "resolution-mode")
    });
    if original == Original::ImportX && has_resolution_mode {
        return;
    }
    let mut edits = Edits::default();
    if let Some(word) = ctx.source_code().tokens_in(import.span).get(1) {
        edits.remove(word.span());
    }
    for specifier in import.specifiers.iter().flatten() {
        edits.insert(specifier.span().start, "type ");
    }
    report(
        "Prefer using inline type specifiers instead of a top-level type-only import.",
        import.span,
        Some(edits),
        ctx,
    );
}

/// Reports `import { type A }`.
fn prefer_top_level(
    import: &ImportDeclaration,
    is_only_types: bool,
    ctx: &LintContext,
    original: Original,
) {
    let source_code = ctx.source_code();
    let mut types: Vec<&ImportSpecifier> = vec![];
    let mut last_value: Option<Span> = None;
    let mut default: Option<Span> = None;
    for specifier in import.specifiers.iter().flatten() {
        match specifier {
            ImportDeclarationSpecifier::ImportSpecifier(it) if it.import_kind.is_type() => {
                types.push(it);
            }
            ImportDeclarationSpecifier::ImportDefaultSpecifier(it) => default = Some(it.span),
            specifier => last_value = Some(specifier.span()),
        }
    }
    let Some(last) = types.last() else { return };
    let is_import_x = original == Original::ImportX;
    let names = types.iter().map(|it| name_in_import(it, ctx, original));
    let new_import = format!(
        "import type {{{}}} from {};",
        names.collect::<Vec<_>>().join(", "),
        source_code.text_of(import.source.span)
    );
    let has_comments =
        |span: Span| is_import_x && source_code.comments_exist_between(span.start, span.end);

    if default.is_none() && last_value.is_none() {
        let mut edits = Edits::default();
        edits.replace(import.span, new_import);
        let message = if is_only_types {
            "Prefer using a top-level type-only import instead of inline type specifiers when there are only type imports."
        } else {
            TOP_LEVEL
        };
        report(message, import.span, (!has_comments(import.span)).then_some(edits), ctx);
        return;
    }
    if is_only_types {
        return;
    }
    let is_comma = |token: &&Token| token.kind() == Kind::Comma;
    let edits = || {
        let mut edits = Edits::default();
        if let Some(last_value) = last_value {
            if types.iter().any(|specifier| has_comments(specifier.span)) {
                return None;
            }
            for specifier in &types {
                edits.remove(specifier.span);
                if let Some(comma) = source_code.token_after(specifier.span.end).filter(is_comma) {
                    edits.remove(comma.span());
                }
            }
            if let Some(comma) = source_code.token_after(last_value.end).filter(is_comma) {
                edits.remove(comma.span());
            }
        } else if let Some(default) = default {
            // The braces only hold types, so they go away
            let comma = source_code.token_after_of(default.end, Kind::Comma)?;
            let brace = source_code.token_after_of(last.span.end, Kind::RCurly)?;
            let braces = Span::new(comma.start(), brace.end());
            if has_comments(braces) {
                return None;
            }
            edits.remove(braces);
        }
        edits.insert(import.span.end, format!("\n{new_import}"));
        Some(edits)
    };
    for specifier in &types {
        report(TOP_LEVEL, specifier.span, edits(), ctx);
    }
}

const TOP_LEVEL: &str =
    "Prefer using a top-level type-only import instead of inline type specifiers.";

fn report(message: &'static str, span: Span, edits: Option<Edits>, ctx: &LintContext) {
    let diagnostic = OxcDiagnostic::warn(message).with_label(span);
    match edits.and_then(|edits| edits.join(ctx.source_text())) {
        Some((span, text)) => {
            ctx.diagnostic_with_fix(diagnostic, |fixer| fixer.replace(span, text));
        }
        None => ctx.diagnostic(diagnostic),
    }
}

/// `A` or `A as B`, without the word `type`.
fn name_in_import(specifier: &ImportSpecifier, ctx: &LintContext, original: Original) -> String {
    let local = specifier.local.name.as_str();
    let imported = name_of(&specifier.imported);
    let is_text = matches!(specifier.imported, ModuleExportName::StringLiteral(_));
    if imported == local && (original == Original::ImportX || !is_text) {
        return imported;
    }
    let imported = match original {
        Original::ImportX => ctx.source_code().text_of(specifier.imported.span()).to_string(),
        // This one cannot read a name in quotes
        Original::Import if is_text => "undefined".to_string(),
        Original::Import => imported,
    };
    format!("{imported} as {local}")
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<ConsistentTypeSpecifierStyle>();
}
