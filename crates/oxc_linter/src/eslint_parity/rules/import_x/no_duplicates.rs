use std::cmp::Reverse;

use indexmap::{IndexMap, IndexSet};
use lazy_regex::Lazy;
use rustc_hash::{FxBuildHasher, FxHashSet};
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{
        ExportFromDeclaration, ImportAttributeKey, ImportDeclaration, ImportDeclarationSpecifier,
        ImportSpecifier, Statement, StringLiteral, WithClause,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Kind;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};

use crate::{
    context::LintContext,
    eslint_parity::{
        SourceCode,
        utils::{
            collation::locale_compare,
            ecma_regex::EcmaRegex,
            estree_nodes::specifiers_of,
            import::{Original, is_space, trim},
            import_duplicates::{
                braces, default_name, has_inline_type, has_names, has_namespace,
                has_problematic_comments, module_key, remove_statement,
            },
            import_edits::Edits,
            import_file::ImportContext,
            import_module::{Reader, parse, read_text},
        },
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct NoDuplicates(Box<Config>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default)]
pub struct Config {
    /// Treat `./a?b` and `./a?c` as two modules.
    #[serde(rename = "considerQueryString")]
    consider_query_string: bool,
    /// Report `export { a } from "b"` as well.
    #[serde(rename = "considerReexports")]
    consider_reexports: bool,
    /// Join `import type { A }` and `import { b }` to `import { type A, b }`.
    #[serde(rename = "prefer-inline")]
    prefer_inline: bool,
    /// Lists of paths that count as separate modules, even if they lead to one file.
    whitelist: Option<Vec<IndexSet<String, FxBuildHasher>>>,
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
    import_x,
    style,
    tokens,
    fix,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow two imports from one module.",
);

/// `import … from "a"` or `export { … } from "a"`.
#[derive(Clone, Copy)]
struct Request<'a> {
    span: Span,
    source: &'a StringLiteral<'a>,
    attributes: Option<&'a WithClause<'a>>,
    syntax: Syntax<'a>,
}

#[derive(Clone, Copy)]
enum Syntax<'a> {
    Import(&'a ImportDeclaration<'a>),
    Reexport(&'a ExportFromDeclaration<'a>),
}

impl<'a> Request<'a> {
    fn path(&self) -> &'a str {
        self.source.value.as_str().unwrap_or_default()
    }

    /// The path without `?` and the text after it.
    fn path_without_query(&self) -> &'a str {
        without_query(self.path())
    }

    fn import(&self) -> Option<&'a ImportDeclaration<'a>> {
        if let Syntax::Import(import) = self.syntax { Some(import) } else { None }
    }

    fn is_type(&self) -> bool {
        match self.syntax {
            Syntax::Import(import) => import.import_kind.is_type(),
            Syntax::Reexport(export) => export.export_kind.is_type(),
        }
    }

    /// Whether nothing of the import is left when the program runs.
    fn only_has_types(&self) -> bool {
        self.is_type()
            || self.import().is_some_and(|import| {
                let specifiers = specifiers_of(import);
                !specifiers.is_empty() && specifiers.iter().all(is_inline_type)
            })
    }

    fn has_problematic_comments(&self, source_code: &SourceCode) -> bool {
        has_problematic_comments(self.span, self.source.span.start, source_code)
    }

    fn has_comments_inside(&self, source_code: &SourceCode) -> bool {
        !source_code.comments_in(self.span).is_empty()
    }
}

/// Requests that can become one, and the module that the report names.
struct Group<'a> {
    module: String,
    requests: Vec<Request<'a>>,
}

/// Requests with the same block, attributes and kind.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Place {
    parent: NodeId,
    attributes: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum RequestKind {
    Values,
    Namespace,
    DefaultType,
    NamespaceType,
    NamedTypes,
    Reexport,
    TypeReexport,
}

const KINDS: [RequestKind; 7] = [
    RequestKind::Values,
    RequestKind::Namespace,
    RequestKind::DefaultType,
    RequestKind::NamespaceType,
    RequestKind::NamedTypes,
    RequestKind::Reexport,
    RequestKind::TypeReexport,
];

/// Requests by the module that they lead to.
type Modules<'a> = IndexMap<String, Vec<Request<'a>>, FxBuildHasher>;

impl Rule for NoDuplicates {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn run_once(&self, ctx: &LintContext) {
        let imports = ImportContext::new(ctx, Original::ImportX);
        let mut places: IndexMap<(Place, RequestKind), Modules, FxBuildHasher> =
            IndexMap::default();
        for node in ctx.nodes().iter() {
            let Some((request, kind)) = self.read(node.kind()) else { continue };
            let place = Place {
                parent: ctx.nodes().parent_id(node.id()),
                attributes: sorted_attributes(request.attributes),
            };
            let module = module_key(request.path(), self.0.consider_query_string, &imports);
            let modules = places.entry((place, kind)).or_default();
            modules.entry(module).or_default().push(request);
        }
        let parents: IndexSet<Place, FxBuildHasher> =
            places.keys().map(|(place, _)| place.clone()).collect();
        for place in parents {
            for kind in KINDS {
                let Some(modules) = places.get(&(place.clone(), kind)) else { continue };
                let mut groups = self.split(modules, &imports);
                if kind == RequestKind::Values {
                    let namespaces = places.get(&(place.clone(), RequestKind::Namespace));
                    let loaded = self.loaded_by_namespace(modules, namespaces, &imports);
                    groups = split_side_effects(groups, &loaded);
                }
                for group in groups.iter().filter(|group| group.requests.len() > 1) {
                    self.report(group, ctx);
                }
            }
        }
    }
}

impl NoDuplicates {
    fn read<'a>(&self, kind: AstKind<'a>) -> Option<(Request<'a>, RequestKind)> {
        match kind {
            AstKind::ImportDeclaration(import) => {
                let request = Request {
                    span: import.span,
                    source: &import.source,
                    attributes: import.with_clause.as_deref(),
                    syntax: Syntax::Import(import),
                };
                Some((request, self.kind_of(import)))
            }
            AstKind::ExportFromDeclaration(export)
                if self.0.consider_reexports && !export.specifiers.is_empty() =>
            {
                let request = Request {
                    span: export.span,
                    source: &export.source,
                    attributes: export.with_clause.as_deref(),
                    syntax: Syntax::Reexport(export),
                };
                let is_type = export.export_kind.is_type();
                Some((
                    request,
                    if is_type { RequestKind::TypeReexport } else { RequestKind::Reexport },
                ))
            }
            _ => None,
        }
    }

    fn kind_of(&self, import: &ImportDeclaration) -> RequestKind {
        if import.import_kind.is_type() {
            match specifiers_of(import).first() {
                Some(ImportDeclarationSpecifier::ImportDefaultSpecifier(_)) => {
                    return RequestKind::DefaultType;
                }
                Some(ImportDeclarationSpecifier::ImportNamespaceSpecifier(_)) => {
                    return RequestKind::NamespaceType;
                }
                _ if !self.0.prefer_inline => return RequestKind::NamedTypes,
                _ => {}
            }
        }
        if !self.0.prefer_inline && has_inline_type(import) {
            return RequestKind::NamedTypes;
        }
        if has_namespace(import) { RequestKind::Namespace } else { RequestKind::Values }
    }

    /// Splits requests that lead to one file, but name different modules.
    fn split<'a>(&self, modules: &Modules<'a>, imports: &ImportContext) -> Vec<Group<'a>> {
        let groups = modules
            .iter()
            .flat_map(|(module, requests)| self.split_by_declarations(module, requests, imports));
        groups.flat_map(|group| self.split_by_whitelist(group)).collect()
    }

    /// Splits requests by `declare module "a"` in the `.d.ts` file that they lead to.
    fn split_by_declarations<'a>(
        &self,
        key: &str,
        requests: &[Request<'a>],
        imports: &ImportContext,
    ) -> Vec<Group<'a>> {
        let whole = || vec![Group { module: key.to_string(), requests: requests.to_vec() }];
        let path = without_query(key);
        let is_declaration_file =
            [".d.ts", ".d.cts", ".d.mts"].iter().any(|extension| path.ends_with(extension));
        let names: FxHashSet<&str> = requests.iter().map(Request::path_without_query).collect();
        if !is_declaration_file || names.len() < 2 || self.is_split_by_whitelist(requests) {
            return whole();
        }
        let declared = declared_modules(path, imports);
        if declared.is_empty() {
            return whole();
        }
        let query = &key[path.len()..];
        let mut groups: Modules = IndexMap::default();
        for request in requests {
            let name = request.path_without_query();
            let module =
                if declared.contains(name) { format!("{name}{query}") } else { key.to_string() };
            groups.entry(module).or_default().push(*request);
        }
        groups.into_iter().map(|(module, requests)| Group { module, requests }).collect()
    }

    fn is_split_by_whitelist(&self, requests: &[Request]) -> bool {
        let Some(whitelist) = &self.0.whitelist else { return false };
        requests.iter().enumerate().all(|(index, request)| {
            requests[index + 1..].iter().all(|other| {
                request.path() == other.path()
                    || are_different(whitelist, request.path(), other.path())
            })
        })
    }

    fn split_by_whitelist<'a>(&self, group: Group<'a>) -> Vec<Group<'a>> {
        let Some(whitelist) = &self.0.whitelist else { return vec![group] };
        let Group { module, requests } = group;
        let rank = |path: &str| {
            let mut entries = whitelist.iter().flatten();
            entries
                .position(|entry| entry == path || entry == without_query(path))
                .unwrap_or(usize::MAX)
        };
        // The listed paths come first
        let mut paths: Vec<&str> = vec![];
        for request in &requests {
            if !paths.contains(&request.path()) {
                paths.push(request.path());
            }
        }
        paths.sort_by(|a, b| rank(a).cmp(&rank(b)).then_with(|| locale_compare(a, b, "en")));
        let mut members: Vec<Vec<&str>> = vec![];
        for path in paths {
            let known = members
                .iter_mut()
                .find(|known| known.iter().all(|other| !are_different(whitelist, other, path)));
            match known {
                Some(known) => known.push(path),
                None => members.push(vec![path]),
            }
        }
        // A fix keeps the path that the whitelist names
        let listed_first = |mut requests: Vec<Request<'a>>, path: &str| {
            if rank(path) != usize::MAX {
                requests.sort_by_key(|request| Reverse(request.path() == path));
            }
            requests
        };
        if let [paths] = members.as_slice() {
            let requests = listed_first(requests, paths[0]);
            return vec![Group { module, requests }];
        }
        let groups = members.into_iter().map(|paths| {
            let own = requests.iter().filter(|request| paths.contains(&request.path()));
            Group {
                module: paths[0].to_string(),
                requests: listed_first(own.copied().collect(), paths[0]),
            }
        });
        groups.collect()
    }

    /// Imports of modules that `import * as a` loads as well.
    fn loaded_by_namespace<'a>(
        &self,
        values: &Modules<'a>,
        namespaces: Option<&Modules<'a>>,
        imports: &ImportContext,
    ) -> FxHashSet<Span> {
        let Some(namespaces) = namespaces else { return FxHashSet::default() };
        let merged: Modules = namespaces
            .iter()
            .map(|(module, requests)| {
                let others = values.get(module).into_iter().flatten();
                (module.clone(), requests.iter().chain(others).copied().collect())
            })
            .collect();
        let loads = |request: &Request| {
            request.import().is_some_and(has_namespace) && !request.only_has_types()
        };
        self.split(&merged, imports)
            .iter()
            .filter(|group| group.requests.iter().any(loads))
            .flat_map(|group| group.requests.iter().map(|request| request.span))
            .collect()
    }

    fn report(&self, group: &Group, ctx: &LintContext) {
        let requests = &group.requests;
        let [first, ..] = requests.as_slice() else { return };
        let query = |request: &Request| request.path().len() - request.path_without_query().len();
        let has_same_query = requests.iter().all(|request| {
            let (path, other) = (first.path(), request.path());
            path[path.len() - query(first)..] == other[other.len() - query(request)..]
        });
        for (index, request) in requests.iter().enumerate() {
            let module = &group.module;
            let diagnostic = OxcDiagnostic::warn(format!("'{module}' imported multiple times."))
                .with_label(request.source.span);
            let edits = (index == 0 && has_same_query)
                .then(|| self.join(requests, ctx)?.join(ctx.source_text()))
                .flatten();
            match edits {
                Some((span, text)) => {
                    ctx.diagnostic_with_fix(diagnostic, |fixer| fixer.replace(span, text));
                }
                None => ctx.diagnostic(diagnostic),
            }
        }
    }

    /// Moves what the other requests take into the first one.
    ///
    /// @returns `None` if that would lose a comment or change what the code does.
    fn join(&self, requests: &[Request], ctx: &LintContext) -> Option<Edits> {
        let source_code = ctx.source_code();
        let imports: Vec<Import> = requests.iter().filter_map(Import::new).collect();
        let first = requests.first()?;
        let has_whitelist = self.0.whitelist.is_some();
        if imports.is_empty() {
            if has_whitelist && moves_past_others(requests, ctx) {
                return None;
            }
            return join_reexports(requests, &source_code);
        }
        if !self.0.prefer_inline
            && requests.iter().any(Request::is_type)
            && !requests.iter().all(Request::is_type)
        {
            let has_two_paths = requests.iter().any(|request| request.path() != first.path());
            if has_whitelist && has_two_paths {
                return None;
            }
            return join_types(&imports, &source_code);
        }
        if has_whitelist && moves_past_others(requests, ctx) {
            return None;
        }
        self.join_imports(&imports, &source_code)
    }

    fn join_imports(&self, imports: &[Import], source_code: &SourceCode) -> Option<Edits> {
        let prefer_inline = self.0.prefer_inline;
        let [first, rest @ ..] = imports else { return None };
        if first.request.has_problematic_comments(source_code)
            || has_namespace(first.node)
            || (prefer_inline && has_resolution_mode(first.request.attributes))
        {
            return None;
        }
        let defaults: IndexSet<&str, FxBuildHasher> =
            imports.iter().filter_map(|import| default_name(import.node)).collect();
        if defaults.len() > 1 {
            return None;
        }
        let removed: Vec<&Import> = rest
            .iter()
            .filter(|import| {
                !import.request.has_problematic_comments(source_code) && !has_namespace(import.node)
            })
            .collect();
        // `import "a"` loads the module at its place, so names do not move there
        if specifiers_of(first.node).is_empty()
            && removed.iter().any(|import| !specifiers_of(import.node).is_empty())
        {
            return None;
        }
        let mut names: Vec<(&Import, Vec<&str>)> = vec![];
        let mut unneeded: Vec<&Import> = vec![];
        for import in &removed {
            match import.names(source_code) {
                Some(texts) => names.push((import, texts)),
                None if !has_names(import.node) => unneeded.push(import),
                None => {}
            }
        }
        let default = defaults.first().filter(|_| {
            default_name(first.node).is_none()
                && removed.iter().any(|import| default_name(import.node).is_some())
        });
        if default.is_none() && names.is_empty() && unneeded.is_empty() {
            return None;
        }

        let known: FxHashSet<String> = if has_names(first.node) {
            first.names(source_code)?.iter().map(|name| normalize(name)).collect()
        } else {
            FxHashSet::default()
        };
        let mut edits = Edits::default();
        let word = Span::sized(first.request.span.start, 6);
        // The original marks the start of the fix with this, which then goes from the first import
        edits.replace(word, "import");
        let is_type = first.request.is_type();
        let adds_names = default.is_some() || !names.is_empty();
        if prefer_inline && is_type && adds_names {
            let tokens = source_code.tokens_in(first.request.span);
            if let Some(word) = tokens.iter().find(|token| source_code.value(token) == "type") {
                edits.remove(Span::new(word.start(), word.end() + 1));
            }
            for specifier in specifiers_of(first.node) {
                edits.insert(specifier.span().start, "type ");
            }
        }
        let last_in_braces =
            first.braces(source_code).and_then(|(_, close)| source_code.token_before(close.start));
        let has_trailing_comma = last_in_braces.is_some_and(|it| it.kind() == Kind::Comma);
        let text =
            join_names(&names, known, !has_trailing_comma && has_names(first.node), prefer_inline);
        match (default, last_in_braces) {
            (Some(default), None) if !names.is_empty() => {
                edits.insert(word.end, format!(" {default}, {{{text}}} from"));
            }
            (Some(default), None) => edits.insert(word.end, format!(" {default} from")),
            (Some(default), Some(last)) => {
                edits.insert(word.end, format!(" {default},"));
                if !names.is_empty() {
                    edits.insert(last.end(), trim_end(&text));
                }
            }
            (None, None) if !names.is_empty() => match specifiers_of(first.node).first() {
                None => edits.insert(word.end, format!(" {{{text}}} from")),
                Some(only) => edits.insert(only.span().end, format!(", {{{text}}}")),
            },
            (None, None) => {}
            (None, Some(last)) => edits.insert(last.end(), trim_end(&text)),
        }
        for import in names.iter().map(|(import, _)| *import).chain(unneeded) {
            remove_statement(import.request.span, source_code, &mut edits);
        }
        Some(edits)
    }
}

/// An import of a group.
#[derive(Clone, Copy)]
struct Import<'r, 'a> {
    request: &'r Request<'a>,
    node: &'a ImportDeclaration<'a>,
}

impl<'r, 'a> Import<'r, 'a> {
    fn new(request: &'r Request<'a>) -> Option<Self> {
        request.import().map(|node| Self { request, node })
    }

    fn braces(&self, source_code: &SourceCode) -> Option<(Span, Span)> {
        let (open, close) = braces(self.request.span, self.request.source.span.start, source_code);
        open.zip(close)
    }

    /// The texts between the commas in the braces.
    fn names<'c>(&self, source_code: &SourceCode<'c>) -> Option<Vec<&'c str>> {
        let (open, close) = self.braces(source_code)?;
        let mut names = vec![];
        let mut start = open.end;
        let inside = Span::new(open.end, close.start);
        for comma in
            source_code.tokens_in(inside).iter().filter(|token| token.kind() == Kind::Comma)
        {
            names.push(source_code.text_of(Span::new(start, comma.start())));
            start = comma.end();
        }
        names.push(source_code.text_of(Span::new(start, close.start)));
        Some(names)
    }
}

/// Joins the names of the imports that go away, without those that the first one has.
fn join_names(
    imports: &[(&Import, Vec<&str>)],
    mut known: FxHashSet<String>,
    mut needs_comma: bool,
    prefer_inline: bool,
) -> String {
    let mut joined = String::new();
    for (import, names) in imports {
        let is_type = prefer_inline && import.request.is_type();
        let mut text = String::new();
        for name in names {
            let normalized = normalize(name);
            if normalized.is_empty() || known.contains(&normalized) {
                continue;
            }
            if is_only_comments(name) {
                text.push_str(name);
                continue;
            }
            if !text.is_empty() {
                text.push(',');
            }
            let start = leading_comments(name);
            text.push_str(&name[..start]);
            if is_type {
                text.push_str("type ");
            }
            text.push_str(&name[start..]);
            known.insert(normalized);
        }
        let has_new_names = !is_only_comments(&text);
        if needs_comma && has_new_names {
            joined.truncate(trim_end(&joined).len());
            joined.push(',');
        }
        joined.push_str(&text);
        needs_comma |= has_new_names;
    }
    joined
}

/// Moves types from `import { type A, b }` to `import type { C }`.
fn join_types(imports: &[Import], source_code: &SourceCode) -> Option<Edits> {
    let has_comments = |import: &Import| {
        import.request.has_problematic_comments(source_code)
            || import.request.has_comments_inside(source_code)
    };
    let first = imports.iter().find(|import| import.request.is_type())?;
    let rest: Vec<&Import> = imports
        .iter()
        .filter(|import| import.request.span != first.request.span && !has_comments(import))
        .collect();
    if has_comments(first) || rest.is_empty() {
        return None;
    }
    let mut known: FxHashSet<String> = specifiers_of(first.node)
        .iter()
        .map(|specifier| normalize(source_code.text_of(specifier.span())))
        .collect();
    let mut added: Vec<String> = vec![];
    let mut edits = Edits::default();
    for import in rest {
        let named: Vec<&ImportSpecifier> = specifiers_of(import.node)
            .iter()
            .filter_map(|specifier| match specifier {
                ImportDeclarationSpecifier::ImportSpecifier(it) => Some(&**it),
                _ => None,
            })
            .collect();
        let is_type = |it: &&&ImportSpecifier| import.request.is_type() || it.import_kind.is_type();
        for specifier in named.iter().filter(is_type) {
            let before = source_code.token_before(specifier.span.start)?.end();
            let space = source_code.text_of(Span::new(before, specifier.span.start));
            let name = Span::new(specifier.imported.span().start, specifier.span.end);
            let text = format!("{space}{}", source_code.text_of(name));
            if known.insert(normalize(&text)) {
                added.push(text);
            }
        }
        let values: Vec<&str> = named
            .iter()
            .filter(|specifier| !is_type(specifier))
            .map(|specifier| source_code.text_of(specifier.span))
            .collect();
        match named.as_slice() {
            [start, .., end] if !values.is_empty() => {
                let between = Span::new(start.span.end, named[1].span.start);
                let text = values.join(source_code.text_of(between));
                edits.replace(Span::new(start.span.start, end.span.end), text);
            }
            [.., end] if default_name(import.node).is_some() => {
                let default = specifiers_of(import.node).first()?.span();
                let close = source_code.token_after_of(end.span.end, Kind::RCurly)?;
                edits.remove(Span::new(default.end, close.end()));
            }
            _ => remove_statement(import.request.span, source_code, &mut edits),
        }
    }
    if !added.is_empty() {
        let word = source_code.tokens_in(first.request.span).get(1)?;
        edits.replace(word.span(), source_code.value(word));
        let close = source_code
            .tokens_in(first.request.span)
            .iter()
            .find(|token| token.kind() == Kind::RCurly)?;
        let last = source_code.token_before(close.start())?;
        let needs_comma = has_names(first.node) && last.kind() != Kind::Comma;
        let comma = if needs_comma { "," } else { "" };
        edits.insert(last.end(), format!("{comma}{}", added.join(",")));
    }
    Some(edits)
}

/// Moves the names of `export { a } from "b"` into the first one.
fn join_reexports(requests: &[Request], source_code: &SourceCode) -> Option<Edits> {
    let [first, rest @ ..] = requests else { return None };
    if first.has_problematic_comments(source_code) {
        return None;
    }
    let rest: Vec<&Request> = rest
        .iter()
        .filter(|request| {
            !request.has_problematic_comments(source_code)
                && !request.has_comments_inside(source_code)
        })
        .collect();
    if rest.is_empty() {
        return None;
    }
    let names_of = |request: &Request| match request.syntax {
        Syntax::Import(_) => vec![],
        Syntax::Reexport(export) => {
            export.specifiers.iter().map(|it| source_code.text_of(it.span)).collect()
        }
    };
    let mut known: FxHashSet<String> = names_of(first).iter().map(|name| normalize(name)).collect();
    let added: Vec<&str> = rest
        .iter()
        .flat_map(|request| names_of(request))
        .filter(|name| known.insert(normalize(name)))
        .collect();
    let mut edits = Edits::default();
    if !added.is_empty() {
        let (_, close) = braces(first.span, first.source.span.start, source_code);
        let last = source_code.token_before(close?.start)?;
        let names = added.join(", ");
        let text =
            if last.kind() == Kind::Comma { format!(" {names},") } else { format!(", {names}") };
        edits.insert(last.end(), text);
    }
    for request in rest {
        remove_statement(request.span, source_code, &mut edits);
    }
    Some(edits)
}

/// Whether a fix would load a module before others that now come first.
fn moves_past_others(requests: &[Request], ctx: &LintContext) -> bool {
    let end = requests[0].span.start;
    let start = requests.iter().map(|request| request.span.start).min().unwrap_or(end);
    ctx.nodes().program().body.iter().any(|statement| {
        let has_source = matches!(
            statement,
            Statement::ImportDeclaration(_)
                | Statement::ExportFromDeclaration(_)
                | Statement::ExportAllDeclaration(_)
        );
        let span = statement.span();
        has_source
            && span.start > start
            && span.start < end
            && requests.iter().all(|request| request.span != span)
    })
}

/// Splits `import "a"` from imports that only take types, which do not load the module.
fn split_side_effects<'a>(groups: Vec<Group<'a>>, loaded: &FxHashSet<Span>) -> Vec<Group<'a>> {
    let is_side_effect = |request: &Request| {
        !request.is_type()
            && request.import().is_some_and(|import| specifiers_of(import).is_empty())
            && !loaded.contains(&request.span)
    };
    groups
        .into_iter()
        .flat_map(|Group { module, requests }| {
            let (effects, rest): (Vec<_>, Vec<_>) =
                requests.iter().copied().partition(is_side_effect);
            if rest.iter().all(Request::only_has_types) {
                vec![
                    Group { module: module.clone(), requests: effects },
                    Group { module, requests: rest },
                ]
            } else {
                vec![Group { module, requests }]
            }
        })
        .collect()
}

fn is_inline_type(specifier: &ImportDeclarationSpecifier) -> bool {
    matches!(specifier, ImportDeclarationSpecifier::ImportSpecifier(specifier)
        if specifier.import_kind.is_type())
}

fn has_resolution_mode(attributes: Option<&WithClause>) -> bool {
    attributes.is_some_and(|clause| {
        clause.with_entries.iter().any(|attribute| {
            matches!(&attribute.key, ImportAttributeKey::StringLiteral(key)
                if key.value == "resolution-mode")
        })
    })
}

/// Import attributes in a fixed order. Imports with different ones cannot become one.
fn sorted_attributes(attributes: Option<&WithClause>) -> Vec<String> {
    let entries = attributes.into_iter().flat_map(|clause| &clause.with_entries);
    let mut attributes: Vec<String> = entries
        .map(|attribute| {
            let key = match &attribute.key {
                ImportAttributeKey::Identifier(name) => name.name.to_string(),
                ImportAttributeKey::StringLiteral(text) => text.value.display().to_string(),
            };
            serde_json::json!([key, attribute.value.value.display().to_string()]).to_string()
        })
        .collect();
    attributes.sort_unstable();
    attributes
}

fn without_query(path: &str) -> &str {
    path.split('?').next().unwrap_or(path)
}

/// Whether the whitelist says that two paths are two modules.
fn are_different(whitelist: &[IndexSet<String, FxBuildHasher>], path: &str, other: &str) -> bool {
    let is_listed = |group: &IndexSet<String, FxBuildHasher>, path: &str| {
        group.contains(path) || group.contains(without_query(path))
    };
    path != other
        && whitelist.iter().any(|group| {
            if without_query(path) == without_query(other) {
                group.contains(path) && group.contains(other)
            } else {
                is_listed(group, path) && is_listed(group, other)
            }
        })
}

/// Names in `declare module "a"` at the top of a file.
fn declared_modules(path: &str, imports: &ImportContext) -> FxHashSet<String> {
    let Some(text) = read_text(path) else { return FxHashSet::default() };
    let is_typescript =
        imports.settings.is_read_as_typescript(path, imports.ctx.source_type().is_typescript());
    let modules = parse(path, &text, Reader::parser(is_typescript), imports, |module| {
        let modules = module.program.body.iter().filter_map(|statement| match statement {
            Statement::TSExternalModuleDeclaration(module) => module.id.value.as_str(),
            _ => None,
        });
        modules.map(String::from).collect()
    });
    modules.unwrap_or_default()
}

/// Turns `a as a` into `a`, so that both count as one name.
fn normalize(name: &str) -> String {
    static SAME_NAME: Lazy<EcmaRegex> =
        Lazy::new(|| EcmaRegex::new(r"^((?:type\s+)?)(\S+)\s+as\s+\2$", "").unwrap());
    let name = trim(name);
    if !SAME_NAME.is_match(name) {
        return name.to_string();
    }
    let end = name.trim_end_matches(|char| !is_space(char)).trim_end_matches(is_space);
    end.strip_suffix("as").unwrap_or(end).trim_end_matches(is_space).to_string()
}

/// Length of the spaces and comments at the start of a text.
fn leading_comments(text: &str) -> usize {
    let mut rest = text;
    loop {
        rest = rest.trim_start_matches(is_space);
        let length = if rest.starts_with("//") {
            rest.find(['\n', '\r', '\u{2028}', '\u{2029}']).unwrap_or(rest.len())
        } else if rest.starts_with("/*")
            && let Some(end) = rest[2..].find("*/")
        {
            end + 4
        } else {
            return text.len() - rest.len();
        };
        rest = &rest[length..];
    }
}

fn is_only_comments(text: &str) -> bool {
    leading_comments(text) == text.len()
}

/// Removes spaces at the end, unless they close a comment with `//`.
fn trim_end(text: &str) -> &str {
    let trimmed = text.trim_end_matches(is_space);
    let last_line = trimmed.rsplit('\n').next().unwrap_or(trimmed);
    if last_line.contains("//") { text } else { trimmed }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoDuplicates>();
}
