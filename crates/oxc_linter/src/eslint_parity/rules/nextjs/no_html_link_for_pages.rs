use std::{
    borrow::Cow,
    path::{Component, Path, PathBuf},
    sync::{Arc, LazyLock, Mutex},
};

use cow_utils::CowUtils;
use oxc_ast::{
    AstKind,
    ast::{Expression, JSXAttribute, JSXAttributeValue},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::GetSpan;
use rustc_hash::FxHashMap;
use schemars::JsonSchema;
use serde::Deserialize;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        ecma_regex::EcmaRegex,
        js_text::{from_units, units},
        nextjs::{element_name, find_attribute, string_value},
        scope_manager::DefinitionKind,
        static_value::{Key, Value, static_value},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct NoHtmlLinkForPages(Box<Config>);

/// The `pages` folders to read instead of `pages` and `src/pages`.
#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(transparent)]
pub struct Config(Option<PagesDirs>);

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(untagged)]
enum PagesDirs {
    One(String),
    Many(Vec<String>),
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows an `<a>` element that leads to a page of the `pages` or `app` folder.
    ///
    /// ### Why is this bad?
    ///
    /// It loads the whole page again. `<Link />` of `next/link` only loads what changes.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule, with a file `pages/about.js`:
    /// ```jsx
    /// <a href="/about">About</a>
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <Link href="/about">About</Link>
    /// ```
    NoHtmlLinkForPages,
    nextjs,
    correctness,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow `<a>` elements that lead to internal pages.",
);

impl Rule for NoHtmlLinkForPages {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXOpeningElement(element) = node.kind() else { return };
        if element_name(&element.name) != Some("a") {
            return;
        }
        let target = find_attribute(element, "target");
        if target.is_some_and(|target| is_blank(target, ctx)) {
            return;
        }
        let Some(href) = find_attribute(element, "href") else { return };
        if href.value.is_none() || find_attribute(element, "download").is_some() {
            return;
        }
        let paths: Vec<String> = href_values(href, ctx)
            .into_iter()
            .filter_map(|value| normalize_url(&value))
            // Links that lead out of the site
            .filter(|path| {
                !["http://", "https://", "//"].iter().any(|start| path.starts_with(start))
            })
            .collect();
        if paths.is_empty() {
            return;
        }
        let Some(pages) = self.pages(ctx) else { return };
        // A mapped link can have several internal destinations, and only one of them is named
        if let Some(path) = paths.iter().find(|path| pages.iter().any(|page| page.is_match(path))) {
            ctx.diagnostic(
                OxcDiagnostic::warn(format!(
                    "Do not use an `<a>` element to navigate to `{path}`. Use `<Link />` from `next/link` instead. See: https://nextjs.org/docs/messages/no-html-link-for-pages"
                ))
                .with_label(element.span),
            );
        }
    }
}

fn is_blank<'a>(target: &'a JSXAttribute<'a>, ctx: &LintContext<'a>) -> bool {
    match &target.value {
        Some(JSXAttributeValue::ExpressionContainer(container)) => {
            matches!(
                container.expression.as_expression().and_then(|e| static_value(e, ctx)),
                Some(Value::String(value)) if value == "_blank"
            )
        }
        _ => string_value(target, ctx).is_some_and(|value| value == "_blank"),
    }
}

/// `getHrefValues`: the value if it is known, else the values that a `map` over a known array
/// gives to the parameter of its callback.
fn href_values<'a>(href: &'a JSXAttribute<'a>, ctx: &LintContext<'a>) -> Vec<String> {
    let Some(JSXAttributeValue::ExpressionContainer(container)) = &href.value else {
        return string_value(href, ctx).map(Cow::into_owned).into_iter().collect();
    };
    let Some(expression) = container.expression.as_expression() else { return vec![] };
    let strings = |values: Vec<Value>| {
        values
            .into_iter()
            .filter_map(|value| match value {
                Value::String(value) => Some(value),
                _ => None,
            })
            .collect()
    };
    if let Some(value) = static_value(expression, ctx) {
        return strings(vec![value]);
    }
    mapped_values(expression.without_parentheses(), ctx).map_or_else(Vec::new, strings)
}

/// `[...].map((item) => <a href={item.href} />)`.
fn mapped_values<'a>(node: &'a Expression<'a>, ctx: &LintContext<'a>) -> Option<Vec<Value>> {
    let member = node.as_member_expression();
    let object = member.map_or(node, |member| member.object().without_parentheses());
    let Expression::Identifier(identifier) = object else { return None };
    let scopes = ctx.scope_manager();
    let reference = identifier.node_id();
    let variable = scopes
        .variable_by_name(scopes.scope_of(reference, ctx), &identifier.name)
        .map(|variable| &scopes.variables[variable])?;
    let [definition] = variable.defs.as_slice() else { return None };
    if definition.kind != DefinitionKind::Parameter {
        return None;
    }
    // The first parameter of the first argument of a `map`, written as a plain name
    let callback = definition.node;
    let params = match ctx.nodes().kind(callback) {
        AstKind::ArrowFunctionExpression(arrow) => &arrow.params,
        AstKind::Function(function)
            if function.is_expression() && function.this_param.is_none() =>
        {
            &function.params
        }
        _ => return None,
    };
    let first = params.items.first()?;
    if first.initializer.is_some()
        || !first.pattern.is_binding_identifier()
        || first.pattern.span().start != definition.name.start
    {
        return None;
    }
    let AstKind::CallExpression(call) = outer_kind(callback, ctx).0 else { return None };
    if call.arguments.first()?.span() != parenthesized_span(callback, ctx) {
        return None;
    }
    let callee = call.callee.without_parentheses().as_member_expression()?;
    if property_name(callee, ctx).as_deref() != Some("map") {
        return None;
    }
    // A parameter that is changed or passed on can hold anything
    let is_read_in_jsx_only = variable.references.iter().all(|&reference| {
        let reference = &scopes.references[reference];
        if reference.is_write {
            return false;
        }
        let at = reference.identifier.node;
        let (mut parent, parent_id) = outer_kind(at, ctx);
        let is_object = parent.as_member_expression_kind().is_some_and(|member| {
            member.object().without_parentheses().span() == ctx.nodes().kind(at).span()
        });
        if is_object {
            parent = outer_kind(parent_id, ctx).0;
        }
        matches!(parent, AstKind::JSXExpressionContainer(_))
    });
    if !is_read_in_jsx_only {
        return None;
    }
    let Value::Array(items) = static_value(callee.object(), ctx)? else { return None };
    // `map` keeps holes, which `for...of` reads as `undefined`, and no page has that name
    let items = items.into_iter().flatten();
    let Some(member) = member else { return Some(items.collect()) };
    let property = property_name(member, ctx)?;
    Some(items.filter_map(|item| own_property(&item, &property)).collect())
}

/// The parent of a node, without the parentheses that ESTree does not have.
fn outer_kind<'a>(node: NodeId, ctx: &LintContext<'a>) -> (AstKind<'a>, NodeId) {
    let mut id = ctx.nodes().parent_id(node);
    while matches!(ctx.nodes().kind(id), AstKind::ParenthesizedExpression(_)) {
        id = ctx.nodes().parent_id(id);
    }
    (ctx.nodes().kind(id), id)
}

/// Span of a node with the parentheses around it.
fn parenthesized_span(node: NodeId, ctx: &LintContext<'_>) -> oxc_span::Span {
    let mut span = ctx.nodes().kind(node).span();
    let mut id = ctx.nodes().parent_id(node);
    while let AstKind::ParenthesizedExpression(outer) = ctx.nodes().kind(id) {
        span = outer.span;
        id = ctx.nodes().parent_id(id);
    }
    span
}

/// `getPropertyName` of `eslint-utils`.
fn property_name<'a>(
    member: &'a oxc_ast::ast::MemberExpression<'a>,
    ctx: &LintContext<'a>,
) -> Option<String> {
    use oxc_ast::ast::MemberExpression;
    match member {
        MemberExpression::StaticMemberExpression(member) => Some(member.property.name.to_string()),
        MemberExpression::ComputedMemberExpression(member) => {
            match static_value(&member.expression, ctx)? {
                Value::String(name) => Some(name),
                Value::Number(number) => {
                    Some(oxc_syntax::number::ToJsString::to_js_string(&number))
                }
                Value::Boolean(value) => Some(value.to_string()),
                Value::Null => Some("null".to_string()),
                Value::Undefined => Some("undefined".to_string()),
                _ => None,
            }
        }
        MemberExpression::PrivateFieldExpression(_) => None,
    }
}

/// `item[property]`, if the item has it as its own. Only a string can name a page.
fn own_property(item: &Value, property: &str) -> Option<Value> {
    let index = || property.parse::<usize>().ok().filter(|index| index.to_string() == property);
    match item {
        Value::Object(entries) => entries
            .iter()
            .find(|(key, _)| matches!(key, Key::String(key) if key == property))
            .map(|(_, value)| value.clone()),
        Value::Array(values) => values.get(index()?).cloned().flatten(),
        Value::String(text) => {
            let unit = *units(text).get(index()?)?;
            Some(Value::String(from_units([unit])))
        }
        // `new String('a')`
        Value::Boxed(inner) => own_property(inner, property),
        _ => None,
    }
}

/// `normalizeURL`, which gives nothing for an empty text.
fn normalize_url(url: &str) -> Option<String> {
    if url.is_empty() {
        return None;
    }
    let url = url.split('?').next().unwrap_or_default();
    let url = url.split('#').next().unwrap_or_default();
    let mut url =
        url.strip_suffix("/index.html").map_or_else(|| url.to_string(), |rest| format!("{rest}/"));
    if !url.is_empty() && !url.ends_with('/') {
        url.push('/');
    }
    Some(url)
}

/// The folders that were read, each only once, as the original caches them for its whole run.
type Cache = Mutex<FxHashMap<(Vec<PathBuf>, Vec<PathBuf>), Arc<[EcmaRegex]>>>;
static PAGES: LazyLock<Cache> = LazyLock::new(Cache::default);

impl NoHtmlLinkForPages {
    /// One pattern per page. `None` if the project has neither a `pages` nor an `app` folder, and
    /// then the original does nothing.
    fn pages(&self, ctx: &LintContext<'_>) -> Option<Arc<[EcmaRegex]>> {
        let cwd = ctx.cwd();
        let roots = root_dirs(ctx);
        let in_roots = |name: &str| {
            roots
                .iter()
                .flat_map(|root| {
                    [root.join(name), root.join("src").join(name)].map(|dir| resolve(cwd, &dir))
                })
                .collect::<Vec<_>>()
        };
        let mut page_dirs = match &self.0.0 {
            Some(PagesDirs::One(dir)) if !dir.is_empty() => vec![resolve(cwd, Path::new(dir))],
            Some(PagesDirs::Many(dirs)) => {
                dirs.iter().map(|dir| resolve(cwd, Path::new(dir))).collect()
            }
            _ => in_roots("pages"),
        };
        let mut app_dirs = in_roots("app");
        page_dirs.retain(|dir| dir.exists());
        app_dirs.retain(|dir| dir.exists());
        if page_dirs.is_empty() && app_dirs.is_empty() {
            return None;
        }
        let mut cache = PAGES.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let pages = cache
            .entry((page_dirs, app_dirs))
            .or_insert_with_key(|(page_dirs, app_dirs)| patterns(page_dirs, app_dirs).into());
        Some(Arc::clone(pages))
    }
}

/// `path.join` and the way Node.js reads a relative path.
fn resolve(cwd: &Path, path: &Path) -> PathBuf {
    let mut result = PathBuf::new();
    for component in cwd.join(path).components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                result.pop();
            }
            component => result.push(component),
        }
    }
    result
}

/// `getRootDirs`: the folder that the linter runs in, or what `settings.next.rootDir` names.
fn root_dirs(ctx: &LintContext<'_>) -> Vec<PathBuf> {
    let setting = ctx.settings().json.as_ref().and_then(|json| json.get("next")?.get("rootDir"));
    match setting {
        Some(serde_json::Value::String(pattern)) => glob_dirs(ctx.cwd(), pattern),
        Some(serde_json::Value::Array(patterns)) => patterns
            .iter()
            .filter_map(serde_json::Value::as_str)
            .flat_map(|pattern| glob_dirs(ctx.cwd(), pattern))
            .collect(),
        _ => vec![ctx.cwd().to_path_buf()],
    }
}

/// `globSync(pattern, { onlyDirectories: true })` of `fast-glob`.
fn glob_dirs(cwd: &Path, pattern: &str) -> Vec<PathBuf> {
    let pattern = pattern.cow_replace('\\', "/");
    let segments: Vec<&str> = pattern.split('/').collect();
    let is_magic = |segment: &&str| segment.contains(['*', '?', '[', '{']);
    let Some(first) = segments.iter().position(is_magic) else {
        let dir = resolve(cwd, Path::new(pattern.as_ref()));
        return if !pattern.is_empty() && dir.is_dir() { vec![dir] } else { vec![] };
    };
    let base = segments[..first].join("/");
    let base = if base.is_empty() && first > 0 { "/".to_string() } else { base };
    let base = resolve(cwd, Path::new(&base));
    let rest = segments[first..].join("/");
    let rest = rest.trim_end_matches('/');
    // How deep a match can be, where `**` stands for any number of folders
    let depth = if rest.contains("**") { 32 } else { rest.split('/').count() };
    let shows_hidden = rest.starts_with('.') || rest.contains("/.");
    let mut found = vec![];
    let mut pending = vec![(base.clone(), 0)];
    while let Some((dir, level)) = pending.pop() {
        if level == depth {
            continue;
        }
        for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let name = entry.file_name();
            if !entry.file_type().is_ok_and(|kind| kind.is_dir())
                || (!shows_hidden && name.to_string_lossy().starts_with('.'))
            {
                continue;
            }
            let path = entry.path();
            let relative = path.strip_prefix(&base).unwrap_or(&path).to_string_lossy();
            if fast_glob::glob_match(rest, relative.as_ref()) {
                found.push(path.clone());
            }
            pending.push((path, level + 1));
        }
    }
    found
}

/// The patterns of all pages, `getUrlFromPagesDirectories` and `getUrlFromAppDirectory`.
fn patterns(page_dirs: &[PathBuf], app_dirs: &[PathBuf]) -> Vec<EcmaRegex> {
    let mut urls = vec![];
    for dir in page_dirs {
        page_urls("/", dir, &mut urls);
    }
    let mut patterns: Vec<String> =
        urls.iter().filter_map(|url| normalize_url(url)).map(|url| format!("^{url}$")).collect();
    let mut app_urls = vec![];
    for dir in app_dirs {
        app_dir_urls(dir, &mut app_urls);
    }
    patterns.extend(app_urls.iter().map(|url| format!("^{}$", normalize_app_path(url))));
    patterns.sort_unstable();
    patterns.dedup();
    patterns
        .iter()
        .filter_map(|pattern| {
            // `/\[.*\]/g`, from the first `[` to the last `]`
            let pattern = match (pattern.find('['), pattern.rfind(']')) {
                (Some(start), Some(end)) if start < end => {
                    format!("{}((?!.+?\\..+?).*?){}", &pattern[..start], &pattern[end + 1..])
                }
                _ => pattern.clone(),
            };
            // The original throws on a file name that makes no regular expression
            EcmaRegex::new(&pattern, "").ok()
        })
        .collect()
}

/// The name without `.js`, `.jsx`, `.ts` or `.tsx`, for a name that has one of them.
fn without_extension(name: &str) -> Option<&str> {
    [".js", ".jsx", ".ts", ".tsx"].iter().find_map(|extension| name.strip_suffix(extension))
}

/// `parseUrlForPages`.
fn page_urls(prefix: &str, dir: &Path, urls: &mut Vec<String>) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if let Some(stem) = without_extension(&name) {
            if stem == "index" {
                urls.push(prefix.to_string());
            }
            urls.push(format!("{prefix}{stem}"));
        } else if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            page_urls(&format!("{prefix}{name}/"), &entry.path(), urls);
        }
    }
}

/// `parseUrlForAppDir`, which reads the folders below the first level like `pages` folders.
fn app_dir_urls(dir: &Path, urls: &mut Vec<String>) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if let Some(stem) = without_extension(&name) {
            if stem == "page" {
                urls.push("/".to_string());
            } else if stem != "layout" {
                urls.push(format!("/{stem}"));
            }
        } else if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            page_urls(&format!("/{name}/"), &entry.path(), urls);
        }
    }
}

/// `normalizeAppPath`, which drops groups, slots and a last `page` or `route`.
fn normalize_app_path(route: &str) -> String {
    let segments: Vec<&str> = route.split('/').collect();
    let path: String = segments
        .iter()
        .enumerate()
        .filter(|&(index, segment)| {
            !(segment.is_empty()
                || (segment.starts_with('(') && segment.ends_with(')'))
                || segment.starts_with('@')
                || ((*segment == "page" || *segment == "route") && index == segments.len() - 1))
        })
        .flat_map(|(_, segment)| ["/", *segment])
        .collect();
    if path.is_empty() { "/".to_string() } else { path }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoHtmlLinkForPages>();
}
