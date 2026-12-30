use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{ImportDeclaration, ImportDeclarationSpecifier, ImportOrExportKind, ImportPhase},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::{Kind, Token};
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::{
        source_code::SourceCode,
        utils::{
            estree_nodes,
            js_text::js_text,
            scope_manager::{DefinitionKind, Reference, ScopeManager, language_option},
        },
    },
    fixer::{RuleFix, RuleFixer},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct ConsistentTypeImports(Config);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
enum Prefer {
    #[default]
    TypeImports,
    NoTypeImports,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
enum FixStyle {
    #[default]
    SeparateTypeImports,
    InlineTypeImports,
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Config {
    /// Whether to disallow `import()` in type annotations.
    disallow_type_annotations: bool,
    /// Where the fix puts `type`.
    fix_style: FixStyle,
    /// How an import that is only used as a type has to be written.
    prefer: Prefer,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            disallow_type_annotations: true,
            fix_style: FixStyle::default(),
            prefer: Prefer::default(),
        }
    }
}

/// A value import with specifiers that are only used as types.
struct Report<'a, 'c> {
    node: &'c ImportDeclaration<'a>,
    /// Specifiers by their index in the declaration.
    types: Vec<usize>,
    values: usize,
    unused: usize,
}

/// The imports of one module.
struct SourceImports<'a, 'c> {
    source: String,
    reports: Vec<Report<'a, 'c>>,
    type_only_named: Option<&'c ImportDeclaration<'a>>,
    value_import: Option<&'c ImportDeclaration<'a>>,
    value_only_named: Option<&'c ImportDeclaration<'a>>,
}

/// An edit of a fix, which `merge_fixes` puts together with the others.
type Edit = (Span, String);

/// Specifiers of an import, none for `import "a"`.
fn specifiers_of<'a, 'c>(node: &'c ImportDeclaration<'a>) -> &'c [ImportDeclarationSpecifier<'a>] {
    node.specifiers.as_ref().map_or(&[], |specifiers| specifiers.as_slice())
}

/// Whether a specifier stands inside the braces.
fn is_named(specifier: &ImportDeclarationSpecifier) -> bool {
    matches!(specifier, ImportDeclarationSpecifier::ImportSpecifier(_))
}

/// Whether an import has `with { … }`, which `import type` cannot keep.
fn has_attributes(node: &ImportDeclaration) -> bool {
    node.with_clause.as_ref().is_some_and(|clause| !clause.with_entries.is_empty())
}

/// Whether a use of an import still works with `import type`.
fn is_type_use<'a>(reference: &Reference<'a>, is_type_import: bool, ctx: &LintContext<'a>) -> bool {
    let mut child = reference.identifier.node;
    let mut parent = estree_nodes::parent(child, ctx);
    // `export { T }` and the like keep the kind of the import
    if matches!(
        parent.kind(),
        AstKind::ExportSpecifier(_)
            | AstKind::ExportDefaultDeclaration(_)
            | AstKind::TSExportAssignment(_)
    ) && reference.is_value_reference()
        && reference.is_type_reference()
    {
        return is_type_import;
    }
    if reference.is_value_reference() {
        loop {
            let span = ctx.nodes().get_node(child).span();
            match parent.kind() {
                // `typeof x` needs no value at runtime
                AstKind::TSTypeQuery(_) => return true,
                AstKind::TSQualifiedName(name) => {
                    if name.left.span() != span {
                        return false;
                    }
                }
                // Nor does a computed key of a type member
                AstKind::TSPropertySignature(property) => {
                    return property
                        .key
                        .as_expression()
                        .is_some_and(|key| key.without_parentheses().span() == span);
                }
                AstKind::StaticMemberExpression(member) => {
                    if member.object.without_parentheses().span() != span {
                        return false;
                    }
                }
                AstKind::ComputedMemberExpression(member) => {
                    if member.object.without_parentheses().span() != span {
                        return false;
                    }
                }
                AstKind::PrivateFieldExpression(member) => {
                    if member.object.without_parentheses().span() != span {
                        return false;
                    }
                }
                AstKind::Program(_) => break,
                _ => return false,
            }
            child = parent.id();
            parent = estree_nodes::parent(child, ctx);
        }
    }
    reference.is_type_reference()
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires imports that are only used as types to be written as `import type`, or forbids
    /// `import type`.
    ///
    /// ### Why is this bad?
    ///
    /// Without `type`, a reader cannot tell whether an import loads a module at runtime.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// import { Foo } from "foo";
    /// let foo: Foo;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// import type { Foo } from "foo";
    /// let foo: Foo;
    /// ```
    ConsistentTypeImports,
    typescript,
    style,
    tokens,
    fix,
    config = Config,
    version = "1.100.0",
    short_description = "Enforce consistent usage of type imports.",
);

impl Rule for ConsistentTypeImports {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(config.into_inner()))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            AstKind::TSImportType(import) if self.0.disallow_type_annotations => {
                ctx.diagnostic(
                    OxcDiagnostic::warn("`import()` type annotations are forbidden.")
                        .with_label(import.span),
                );
            }
            AstKind::ImportDeclaration(declaration) if self.0.prefer == Prefer::NoTypeImports => {
                check_no_type_imports(declaration, ctx);
            }
            _ => {}
        }
    }

    fn run_once(&self, ctx: &LintContext) {
        if self.0.prefer != Prefer::TypeImports {
            return;
        }
        let is_on = |option: &str| language_option(ctx, option).is_some_and(|value| value == true);
        // The types of decorator metadata are values at runtime, which only the compiler knows
        if is_on("/parserOptions/experimentalDecorators")
            && is_on("/parserOptions/emitDecoratorMetadata")
            && ctx.nodes().iter().any(|node| matches!(node.kind(), AstKind::Decorator(_)))
        {
            return;
        }
        let mut scopes: Option<&ScopeManager> = None;
        let mut sources: Vec<SourceImports> = Vec::new();
        for node in ctx.nodes().iter() {
            let AstKind::ImportDeclaration(declaration) = node.kind() else { continue };
            // `import type` would import the default export instead of the source
            if declaration.phase == Some(ImportPhase::Source) {
                continue;
            }
            let source = js_text(declaration.source.value);
            let index =
                sources.iter().position(|known| known.source == source).unwrap_or_else(|| {
                    sources.push(SourceImports {
                        source: source.into_owned(),
                        reports: Vec::new(),
                        type_only_named: None,
                        value_import: None,
                        value_only_named: None,
                    });
                    sources.len() - 1
                });
            let imports = &mut sources[index];
            let specifiers = specifiers_of(declaration);
            let is_type_import = declaration.import_kind == ImportOrExportKind::Type;
            if is_type_import {
                if imports.type_only_named.is_none() && specifiers.iter().all(is_named) {
                    imports.type_only_named = Some(declaration);
                }
            } else if imports.value_only_named.is_none()
                && !specifiers.is_empty()
                && specifiers.iter().all(is_named)
            {
                imports.value_only_named = Some(declaration);
                imports.value_import = Some(declaration);
            } else if imports.value_import.is_none()
                && specifiers.iter().any(|specifier| {
                    matches!(specifier, ImportDeclarationSpecifier::ImportDefaultSpecifier(_))
                })
            {
                imports.value_import = Some(declaration);
            }

            let mut report = Report { node: declaration, types: Vec::new(), values: 0, unused: 0 };
            for (index, specifier) in specifiers.iter().enumerate() {
                let node = match specifier {
                    ImportDeclarationSpecifier::ImportSpecifier(specifier) => {
                        if specifier.import_kind == ImportOrExportKind::Type {
                            continue;
                        }
                        specifier.node_id.get()
                    }
                    ImportDeclarationSpecifier::ImportDefaultSpecifier(it) => it.node_id.get(),
                    ImportDeclarationSpecifier::ImportNamespaceSpecifier(it) => it.node_id.get(),
                };
                let scopes = scopes.get_or_insert_with(|| ctx.scope_manager());
                let Some(&variable) = scopes.declared_variables(node).first() else { continue };
                let variable = &scopes.variables[variable];
                let mut references =
                    variable.references.iter().map(|&reference| &scopes.references[reference]);
                if variable.references.is_empty() {
                    report.unused += 1;
                } else if variable.defs.iter().any(|def| {
                    matches!(def.kind, DefinitionKind::FunctionName | DefinitionKind::Variable)
                }) {
                    // The name is also declared here, so only its uses as a type mean the import
                    if references.any(Reference::is_type_reference) {
                        report.types.push(index);
                    } else {
                        report.unused += 1;
                    }
                } else if references.all(|reference| is_type_use(reference, is_type_import, ctx)) {
                    report.types.push(index);
                } else {
                    report.values += 1;
                }
            }
            if !is_type_import && !report.types.is_empty() {
                imports.reports.push(report);
            }
        }
        for imports in &sources {
            for report in &imports.reports {
                self.report(report, imports, ctx);
            }
        }
    }
}

impl ConsistentTypeImports {
    /// Reports one declaration with type specifiers, after all imports are sorted by source.
    fn report<'a>(
        &self,
        report: &Report<'a, '_>,
        imports: &SourceImports<'a, '_>,
        ctx: &LintContext<'a>,
    ) {
        let node = report.node;
        let specifiers = specifiers_of(node);
        let fix = |fixer: RuleFixer<'_, 'a>| -> RuleFix {
            let edits = self.fix_to_type_import(report, imports, ctx);
            merge_fixes(fixer, edits, ctx).with_message("Use `import type`")
        };
        if report.values == 0 && report.unused == 0 {
            if !has_attributes(node) {
                ctx.diagnostic_with_fix(
                    OxcDiagnostic::warn(
                        "All imports in the declaration are only used as types. Use `import \
                         type`.",
                    )
                    .with_label(node.span),
                    fix,
                );
            }
            return;
        }
        let names: Vec<String> = report
            .types
            .iter()
            .map(|&index| format!("\"{}\"", specifiers[index].local().name))
            .collect();
        let list = match names.split_last() {
            Some((last, [])) => last.clone(),
            Some((last, others)) => format!("{} and {last}", others.join(", ")),
            None => return,
        };
        let (Some(&first), Some(&last)) = (report.types.first(), report.types.last()) else {
            return;
        };
        // Specifiers next to each other are reported as one range
        let span = if last - first == report.types.len() - 1 {
            Span::new(specifiers[first].span().start, specifiers[last].span().end)
        } else {
            node.span
        };
        ctx.diagnostic_with_fix(
            OxcDiagnostic::warn(format!("Imports {list} are only used as type.")).with_label(span),
            fix,
        );
    }

    /// The edits that move the type specifiers of one declaration to `import type`.
    fn fix_to_type_import<'a>(
        &self,
        report: &Report<'a, '_>,
        imports: &SourceImports<'a, '_>,
        ctx: &LintContext<'a>,
    ) -> Vec<Edit> {
        let node = report.node;
        let specifiers = specifiers_of(node);
        let mut edits = Vec::new();
        let default = matches!(
            specifiers.first(),
            Some(ImportDeclarationSpecifier::ImportDefaultSpecifier(_))
        )
        .then_some(0);
        let namespace = specifiers.iter().position(|specifier| {
            matches!(specifier, ImportDeclarationSpecifier::ImportNamespaceSpecifier(_))
        });
        let named: Vec<usize> =
            (0..specifiers.len()).filter(|&i| is_named(&specifiers[i])).collect();
        let is_type = |index: usize| report.types.contains(&index);
        let is_inline = self.0.fix_style == FixStyle::InlineTypeImports;

        if namespace.is_some() && default.is_none() {
            if !has_attributes(node) {
                insert_type_keyword(node, false, ctx, &mut edits);
            }
            return edits;
        }
        if let Some(default) = default {
            if is_type(default) && named.is_empty() && namespace.is_none() {
                insert_type_keyword(node, true, ctx, &mut edits);
                return edits;
            }
            if is_inline && !is_type(default) && !named.is_empty() && namespace.is_none() {
                inline_types(report, imports, &named, ctx, &mut edits);
                return edits;
            }
        } else if namespace.is_none() {
            if is_inline && named.iter().any(|&i| is_type(i)) {
                inline_types(report, imports, &named, ctx, &mut edits);
                return edits;
            }
            if named.iter().all(|&i| is_type(i)) {
                insert_type_keyword(node, false, ctx, &mut edits);
                return edits;
            }
        }

        let source_code = ctx.source_code();
        let source = ctx.source_range(node.source.span);
        let type_named: Vec<usize> = named.iter().copied().filter(|&i| is_type(i)).collect();
        let (removals, text) = named_specifier_fixes(node, &type_named, &named, ctx);
        let mut after = Vec::new();
        let before_node = Span::empty(node.span.start);
        if !type_named.is_empty() {
            if let Some(target) = imports.type_only_named {
                if let Some(edit) = insert_into_list(target, &text, ctx) {
                    if target.span.end <= node.span.start {
                        edits.push(edit);
                    } else {
                        after.push(edit);
                    }
                }
            } else {
                // A default type import cannot share a declaration with named ones
                let text = if is_inline {
                    let list: Vec<String> = type_named
                        .iter()
                        .map(|&i| format!("type {}", ctx.source_range(specifiers[i].span())))
                        .collect();
                    format!("import {{{}}} from {source};\n", list.join(", "))
                } else {
                    format!("import type {{{text}}} from {source};\n")
                };
                edits.push((before_node, text));
            }
        }
        let mut namespace_removal = None;
        if let Some(namespace) = namespace.filter(|&i| is_type(i)) {
            let span = specifiers[namespace].span();
            if let Some(comma) = source_code.token_before_of(span.start, Kind::Comma) {
                namespace_removal = Some((Span::new(comma.start(), span.end), String::new()));
                edits.push((
                    before_node,
                    format!("import type {} from {source};\n", ctx.source_range(span)),
                ));
            }
        }
        if let Some(default) = default.filter(|&i| is_type(i)) {
            let span = specifiers[default].span();
            if report.types.len() == specifiers.len() {
                if let Some(keyword) = source_code.token_after_of(node.span.start, Kind::Import) {
                    edits.push((Span::empty(keyword.end()), " type".to_string()));
                }
            } else if let Some(comma) = source_code.token_after_of(span.end, Kind::Comma) {
                let text = ctx.source_range(Span::new(span.start, comma.start())).trim();
                edits.push((before_node, format!("import type {text} from {source};\n")));
                let next = source_code
                    .token_or_comment_after(comma.end())
                    .map_or(comma.end(), |next| next.start);
                edits.push((Span::new(span.start, next), String::new()));
            }
        }
        edits.extend(removals);
        edits.extend(namespace_removal);
        edits.extend(after);
        edits
    }
}

/// `import` becomes `import type`, and empty braces behind a default import go away.
fn insert_type_keyword(
    node: &ImportDeclaration,
    is_default: bool,
    ctx: &LintContext,
    edits: &mut Vec<Edit>,
) {
    let source_code = ctx.source_code();
    let Some(keyword) = source_code.token_after_of(node.span.start, Kind::Import) else { return };
    // `import type defer` is no syntax
    match source_code.token_after(keyword.end()) {
        Some(defer) if node.phase == Some(ImportPhase::Defer) => {
            edits.push((defer.span(), "type".to_string()));
        }
        _ => edits.push((Span::empty(keyword.end()), " type".to_string())),
    }
    if !is_default {
        return;
    }
    let between = Span::new(keyword.end(), node.source.span.start);
    let brace = |from: u32, kind: Kind| {
        source_code.token_after_of(from, kind).filter(|token| token.end() <= between.end)
    };
    let Some(open) = brace(between.start, Kind::LCurly) else { return };
    let comma = source_code.token_before_of(open.start(), Kind::Comma);
    let close = brace(open.end(), Kind::RCurly);
    let (Some(comma), Some(close)) = (comma, close) else { return };
    edits.push((Span::new(comma.start(), close.end()), String::new()));
    if specifiers_of(node).len() > 1 {
        let list = ctx.source_range(Span::new(comma.end(), close.end()));
        let source = ctx.source_range(node.source.span);
        edits.push((Span::empty(node.span.end), format!("\nimport type{list} from {source};")));
    }
}

/// Puts `type` in front of the named type specifiers.
fn inline_types<'a>(
    report: &Report<'a, '_>,
    imports: &SourceImports<'a, '_>,
    named: &[usize],
    ctx: &LintContext<'a>,
    edits: &mut Vec<Edit>,
) {
    let Some(value_import) = imports.value_import else { return };
    if imports.value_only_named.is_none() && !specifiers_of(value_import).iter().any(is_named) {
        return;
    }
    let specifiers = specifiers_of(report.node);
    for &index in named.iter().filter(|&&i| report.types.contains(&i)) {
        let span = specifiers[index].span();
        edits.push((span, format!("type {}", ctx.source_range(span))));
    }
}

/// The edits that cut the given named specifiers out, and their text.
fn named_specifier_fixes<'a>(
    node: &ImportDeclaration<'a>,
    subset: &[usize],
    all: &[usize],
    ctx: &LintContext<'a>,
) -> (Vec<Edit>, String) {
    if all.is_empty() {
        return (Vec::new(), String::new());
    }
    let specifiers = specifiers_of(node);
    let source_code = ctx.source_code();
    if subset.len() == all.len() {
        let first = specifiers[subset[0]].span();
        let Some(open) = source_code.token_before_of(first.start, Kind::LCurly) else {
            return (Vec::new(), String::new());
        };
        let comma = source_code.token_before_of(open.start(), Kind::Comma);
        let close = source_code.token_after_of(open.end(), Kind::RCurly);
        let (Some(comma), Some(close)) = (comma, close) else {
            return (Vec::new(), String::new());
        };
        let removal = (Span::new(comma.start(), close.end()), String::new());
        return (vec![removal], ctx.source_range(Span::new(open.end(), close.start())).to_string());
    }
    let mut removals = Vec::new();
    let mut texts = Vec::new();
    // Neighbors are cut out together
    let mut start = 0;
    while start < all.len() {
        if !subset.contains(&all[start]) {
            start += 1;
            continue;
        }
        let mut end = start;
        while end + 1 < all.len() && subset.contains(&all[end + 1]) {
            end += 1;
        }
        let first = specifiers[all[start]].span();
        let last = specifiers[all[end]].span();
        let is_comma = |token: &Token| token.kind() == Kind::Comma;
        if let (Some(before), Some(after)) =
            (source_code.token_before(first.start), source_code.token_after(last.end))
        {
            let remove_start = if is_comma(before) { before.start() } else { before.end() };
            let is_at_edge = start == 0 || end == all.len() - 1;
            let remove_end = if is_at_edge && is_comma(after) { after.end() } else { last.end };
            removals.push((Span::new(remove_start, remove_end), String::new()));
            texts.push(ctx.source_range(Span::new(before.end(), after.start())));
        }
        start = end + 1;
    }
    (removals, texts.join(","))
}

/// The edit that adds specifiers in front of the `}` of another declaration.
fn insert_into_list(target: &ImportDeclaration, text: &str, ctx: &LintContext) -> Option<Edit> {
    let source_code: SourceCode = ctx.source_code();
    let close = source_code
        .token_after_of(target.span.start, Kind::RCurly)
        .filter(|token| token.end() <= target.source.span.start)?;
    let before = source_code.token_before(close.start())?;
    let comma = if matches!(before.kind(), Kind::Comma | Kind::LCurly) { "" } else { "," };
    Some((Span::empty(close.start()), format!("{comma}{text}")))
}

/// With `prefer: "no-type-imports"`, takes every `type` off an import.
fn check_no_type_imports<'a>(declaration: &ImportDeclaration<'a>, ctx: &LintContext<'a>) {
    let message = "Use an `import` instead of an `import type`.";
    let remove_type = |fixer: RuleFixer<'_, 'a>, from: u32| -> RuleFix {
        let source_code = ctx.source_code();
        let Some(keyword) =
            source_code.find_token_after(from, |token| source_code.value(token) == "type")
        else {
            return fixer.noop();
        };
        let next = source_code
            .token_or_comment_after(keyword.end())
            .map_or(keyword.end(), |next| next.start);
        fixer.delete_range(Span::new(keyword.start(), next))
    };
    if declaration.import_kind == ImportOrExportKind::Type {
        ctx.diagnostic_with_fix(
            OxcDiagnostic::warn(message).with_label(declaration.span),
            |fixer| {
                let source_code = ctx.source_code();
                let from = source_code
                    .token_after_of(declaration.span.start, Kind::Import)
                    .map_or(declaration.span.start, Token::end);
                remove_type(fixer, from)
            },
        );
    }
    for specifier in specifiers_of(declaration) {
        if let ImportDeclarationSpecifier::ImportSpecifier(specifier) = specifier
            && specifier.import_kind == ImportOrExportKind::Type
        {
            ctx.diagnostic_with_fix(
                OxcDiagnostic::warn(message).with_label(specifier.span),
                |fixer| remove_type(fixer, specifier.span.start),
            );
        }
    }
}

/// Puts several edits of one fix together, as ESLint's `mergeFixes` does.
///
/// Edits at one place keep their order. Rules whose original yields many edits call it.
///
/// @param `edits` - Ranges that do not overlap, each with its new text.
fn merge_fixes<'a>(
    fixer: RuleFixer<'_, 'a>,
    mut edits: Vec<(Span, String)>,
    ctx: &LintContext<'a>,
) -> RuleFix {
    edits.sort_by_key(|(span, _)| (span.start, span.end));
    let Some(&(first, _)) = edits.first() else { return fixer.noop() };
    let mut text = String::new();
    let mut end = first.start;
    for (span, edit) in edits {
        text.push_str(ctx.source_range(Span::new(end, span.start)));
        text.push_str(&edit);
        end = span.end;
    }
    fixer.replace(Span::new(first.start, end), text)
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<ConsistentTypeImports>();
}
