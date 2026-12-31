use indexmap::{IndexMap, IndexSet};
use rustc_hash::{FxBuildHasher, FxHashSet};
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{ImportDeclaration, ImportDeclarationSpecifier},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};

use crate::eslint_parity::utils::js_text::js_text_in;
use crate::{
    context::LintContext,
    eslint_parity::utils::{
        estree_nodes::specifiers_of,
        import::{Original, trim},
        import_duplicates::{
            braces, default_name, has_inline_type, has_names, has_namespace,
            has_problematic_comments, module_key, remove_statement,
        },
        import_edits::Edits,
        import_file::ImportContext,
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct NoDuplicates(Config);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default)]
pub struct Config {
    /// Treat `./a?b` and `./a?c` as two modules.
    #[serde(rename = "considerQueryString")]
    consider_query_string: bool,
    /// Join `import type { A }` and `import { b }` to `import { type A, b }`.
    #[serde(rename = "prefer-inline")]
    prefer_inline: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports two imports from one module.
    ///
    /// ### Why is this bad?
    ///
    /// A reader has to look at both to see what a file takes from the module.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// import { a } from "a";
    /// import { b } from "a";
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// import { a, b } from "a";
    /// ```
    NoDuplicates,
    import,
    style,
    tokens,
    fix,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow two imports from one module.",
);

/// Imports that can become one have the same block, kind and module.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Key {
    parent: NodeId,
    kind: ImportKind,
    module: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum ImportKind {
    Values,
    Namespace,
    DefaultType,
    NamedTypes,
}

impl Rule for NoDuplicates {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn run_once(&self, ctx: &LintContext) {
        let imports = ImportContext::new(ctx, Original::Import);
        let mut groups: IndexMap<Key, Vec<&ImportDeclaration>, FxBuildHasher> = IndexMap::default();
        for node in ctx.nodes().iter() {
            let AstKind::ImportDeclaration(import) = node.kind() else { continue };
            let specifier = js_text_in(import.source.value, ctx);
            let key = Key {
                parent: ctx.nodes().parent_id(node.id()),
                kind: self.kind_of(import),
                module: module_key(specifier, self.0.consider_query_string, &imports),
            };
            groups.entry(key).or_default().push(import);
        }
        for (Key { module, .. }, group) in &groups {
            let [first, rest @ ..] = group.as_slice() else { continue };
            if rest.is_empty() {
                continue;
            }
            let report = |import: &ImportDeclaration| {
                OxcDiagnostic::warn(format!("'{module}' imported multiple times."))
                    .with_label(import.source.span)
            };
            match self.join(first, rest, ctx).and_then(|edits| edits.join(ctx.source_text())) {
                Some((span, text)) => {
                    ctx.diagnostic_with_fix(report(first), |fixer| fixer.replace(span, text));
                }
                None => ctx.diagnostic(report(first)),
            }
            for import in rest {
                ctx.diagnostic(report(import));
            }
        }
    }
}

/// Names in the braces of an import that goes away.
struct Names<'n, 'a> {
    import: &'n ImportDeclaration<'a>,
    /// The text between the commas.
    texts: Vec<&'n str>,
}

impl NoDuplicates {
    fn kind_of(&self, import: &ImportDeclaration) -> ImportKind {
        let has_default_first = matches!(
            specifiers_of(import).first(),
            Some(ImportDeclarationSpecifier::ImportDefaultSpecifier(_))
        );
        if !self.0.prefer_inline && import.import_kind.is_type() {
            return if has_default_first {
                ImportKind::DefaultType
            } else {
                ImportKind::NamedTypes
            };
        }
        if !self.0.prefer_inline && has_inline_type(import) {
            return ImportKind::NamedTypes;
        }
        if has_namespace(import) { ImportKind::Namespace } else { ImportKind::Values }
    }

    /// Moves what the other imports take into the first one.
    ///
    /// @returns `None` if that would lose a comment or change what the code does.
    fn join(
        &self,
        first: &ImportDeclaration,
        rest: &[&ImportDeclaration],
        ctx: &LintContext,
    ) -> Option<Edits> {
        let source_code = ctx.source_code();
        let has_comments = |import: &ImportDeclaration| {
            has_problematic_comments(import.span, u32::MAX, &source_code)
        };
        let braces = |import: &ImportDeclaration| braces(import.span, u32::MAX, &source_code);
        if has_comments(first) || has_namespace(first) {
            return None;
        }
        let defaults: IndexSet<&str, FxBuildHasher> =
            std::iter::once(&first).chain(rest).filter_map(|import| default_name(import)).collect();
        if defaults.len() > 1 {
            return None;
        }
        let mut removed = rest.to_vec();
        removed.retain(|import| !has_comments(import) && !has_namespace(import));
        let mut names: Vec<Names> = vec![];
        let mut unneeded: Vec<&ImportDeclaration> = vec![];
        for import in removed {
            if let (Some(open), Some(close)) = braces(import) {
                let text = source_code.text().get(open.end as usize..close.start as usize)?;
                names.push(Names { import, texts: text.split(',').collect() });
            } else if !has_names(import) {
                unneeded.push(import);
            }
        }
        let default = defaults.first().filter(|_| default_name(first).is_none());
        if default.is_none() && names.is_empty() && unneeded.is_empty() {
            return None;
        }

        let (open, close) = braces(first);
        let mut known: FxHashSet<&str> = FxHashSet::default();
        if has_names(first)
            && let (Some(open), Some(close)) = (open, close)
        {
            let text = source_code.text_of(Span::new(open.end, close.start));
            known.extend(text.split(',').map(trim));
        }
        let has_trailing_comma = close
            .and_then(|close| source_code.token_before(close.start))
            .is_some_and(|token| source_code.value(token) == ",");
        let needs_comma = !has_trailing_comma && has_names(first);
        let text = self.join_names(&names, &mut known, needs_comma);
        let mut edits = Edits::default();
        if !names.is_empty() && self.0.prefer_inline && first.import_kind.is_type() {
            // The original looks for the names of all imports here, not only for those of the first
            move_type_inside(first, &known, ctx, &mut edits);
        }

        let after_import = first.span.start + 6;
        match (default, open.and(close)) {
            (Some(default), None) if !names.is_empty() => {
                edits.insert(after_import, format!(" {default}, {{{text}}} from"));
            }
            (Some(default), None) => edits.insert(after_import, format!(" {default} from")),
            (Some(default), Some(close)) => {
                edits.insert(after_import, format!(" {default},"));
                if !names.is_empty() {
                    edits.insert(close.start, text);
                }
            }
            (None, None) if !names.is_empty() => match specifiers_of(first).first() {
                None => edits.insert(after_import, format!(" {{{text}}} from")),
                Some(only) => edits.insert(only.span().end, format!(", {{{text}}}")),
            },
            (None, None) => {}
            (None, Some(close)) => edits.insert(close.start, text),
        }
        for import in names.iter().map(|names| names.import).chain(unneeded) {
            remove_statement(import.span, &source_code, &mut edits);
        }
        Some(edits)
    }

    /// Joins the names of the imports that go away, without those that the first one has.
    ///
    /// @param `known` - The names of the first import. It gets the other names too.
    fn join_names<'n>(
        &self,
        imports: &'n [Names<'n, '_>],
        known: &mut FxHashSet<&'n str>,
        mut needs_comma: bool,
    ) -> String {
        let mut joined = String::new();
        for names in imports {
            let is_type = self.0.prefer_inline && names.import.import_kind.is_type();
            let mut text = String::new();
            for name in &names.texts {
                if !known.insert(trim(name)) {
                    continue;
                }
                if !text.is_empty() {
                    text.push(',');
                }
                if is_type && !trim(name).is_empty() {
                    text.push_str("type ");
                }
                text.push_str(name);
            }
            let is_empty = !has_names(names.import);
            if needs_comma && !is_empty && !text.is_empty() {
                joined.push(',');
            }
            joined.push_str(&text);
            needs_comma |= !is_empty;
        }
        joined
    }
}

/// Turns `import type { A }` into `import { type A }`.
fn move_type_inside(
    import: &ImportDeclaration,
    names: &FxHashSet<&str>,
    ctx: &LintContext,
    edits: &mut Edits,
) {
    let source_code = ctx.source_code();
    let tokens = source_code.tokens_in(import.span);
    if let Some(word) = tokens.iter().find(|token| source_code.value(token) == "type") {
        edits.remove(Span::new(word.start(), word.end() + 1));
    }
    for token in tokens {
        let value = source_code.value(token);
        if names.contains(value) {
            edits.replace(token.span(), format!("type {value}"));
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoDuplicates>();
}
