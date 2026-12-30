//! Helpers shared by the parity rules that port the DOM, JSX, naming, RSC and web API rules of
//! `@eslint-react/eslint-plugin`.
//!
//! The originals read ESTree. Oxc keeps parentheses and some wrappers as nodes of their own, so
//! the helpers here hide them.

use std::{borrow::Cow, cell::RefCell, cmp::Ordering, sync::OnceLock};

use oxc_allocator::Allocator;
use oxc_ast::{
    AstKind,
    ast::{
        Argument, AssignmentTarget, BindingPattern, CallExpression, ChainElement, Expression,
        FunctionType, ImportDeclarationSpecifier, JSXAttribute, JSXAttributeItem, JSXAttributeName,
        JSXAttributeValue, JSXChild, JSXElement, JSXElementName, JSXExpression,
        JSXMemberExpression, JSXMemberExpressionObject, JSXText, ModuleExportName,
        ObjectPropertyKind, Program, PropertyKey, Statement,
    },
};
use oxc_semantic::{AstNode, NodeId, SymbolId};
use oxc_span::{GetSpan, Span};
use oxc_str::{Ident, JSStrBuilder};
use oxc_syntax::xml_entities::decode_entities;

use super::eslint_react_dom_static_value::{Value, static_value};
use crate::{context::LintContext, eslint_parity::source_code::is_whitespace};

/// Strips parentheses, type assertions and optional chain wrappers.
///
/// The rules call it wherever the original calls `Extract.unwrap`.
pub fn unwrap(mut node: AstKind<'_>) -> AstKind<'_> {
    loop {
        node = match node {
            AstKind::ParenthesizedExpression(it) => AstKind::from_expression(&it.expression),
            AstKind::TSAsExpression(it) => AstKind::from_expression(&it.expression),
            AstKind::TSSatisfiesExpression(it) => AstKind::from_expression(&it.expression),
            AstKind::TSNonNullExpression(it) => AstKind::from_expression(&it.expression),
            AstKind::TSTypeAssertion(it) => AstKind::from_expression(&it.expression),
            AstKind::TSInstantiationExpression(it) => AstKind::from_expression(&it.expression),
            AstKind::ChainExpression(it) => match &it.expression {
                ChainElement::CallExpression(it) => AstKind::CallExpression(it),
                ChainElement::TSNonNullExpression(it) => AstKind::TSNonNullExpression(it),
                ChainElement::ComputedMemberExpression(it) => AstKind::ComputedMemberExpression(it),
                ChainElement::StaticMemberExpression(it) => AstKind::StaticMemberExpression(it),
                ChainElement::PrivateFieldExpression(it) => AstKind::PrivateFieldExpression(it),
            },
            _ => return node,
        };
    }
}

/// [`unwrap`] for an expression.
pub fn unwrap_expression<'a>(expression: &'a Expression<'a>) -> AstKind<'a> {
    unwrap(AstKind::from_expression(expression))
}

/// Whether ESTree calls this node a type expression, which most parent walks step over.
pub fn is_type_expression(node: AstKind) -> bool {
    matches!(
        node,
        AstKind::TSAsExpression(_)
            | AstKind::TSSatisfiesExpression(_)
            | AstKind::TSNonNullExpression(_)
            | AstKind::TSTypeAssertion(_)
            | AstKind::TSInstantiationExpression(_)
    )
}

/// The parent that ESTree would give a node. Oxc adds nodes for parentheses.
pub fn es_parent<'c, 'a>(ctx: &'c LintContext<'a>, id: NodeId) -> Option<&'c AstNode<'a>> {
    let nodes = ctx.nodes();
    if matches!(nodes.kind(id), AstKind::Program(_)) {
        return None;
    }
    let mut parent = nodes.parent_node(id);
    while matches!(parent.kind(), AstKind::ParenthesizedExpression(_)) {
        parent = nodes.parent_node(parent.id());
    }
    Some(parent)
}

/// The first ancestor that passes `test`, like `Traverse.findParent`.
pub fn find_parent<'c, 'a>(
    ctx: &'c LintContext<'a>,
    id: NodeId,
    mut test: impl FnMut(&AstNode<'a>) -> bool,
) -> Option<&'c AstNode<'a>> {
    let mut current = id;
    while let Some(parent) = es_parent(ctx, current) {
        if test(parent) {
            return Some(parent);
        }
        current = parent.id();
    }
    None
}

/// Whether ESTree calls this node a function. A method without a body is not one.
pub fn is_function(node: AstKind) -> bool {
    match node {
        AstKind::ArrowFunctionExpression(_) => true,
        AstKind::Function(function) => matches!(
            function.r#type,
            FunctionType::FunctionDeclaration | FunctionType::FunctionExpression
        ),
        _ => false,
    }
}

/// What a local name means to the imports of one module.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Imported<'a> {
    Named(&'a str),
    Default,
    Namespace,
}

/// Finds what `local` was imported as from `source` or one of its subpaths.
///
/// The `react-dom` rules call it through [`is_react_dom_call`]. It matches by name only, so a
/// local variable that shadows the import still counts, as in the original.
pub fn imported_from<'a>(
    program: &'a Program<'a>,
    source: &str,
    local: &str,
) -> Option<Imported<'a>> {
    let mut found = None;
    for statement in &program.body {
        let Statement::ImportDeclaration(declaration) = statement else { continue };
        let is_from_source = declaration.source.value.as_str().is_some_and(|specifier| {
            specifier
                .strip_prefix(source)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        });
        if declaration.import_kind.is_type() || !is_from_source {
            continue;
        }
        // The last import of a name wins
        for specifier in declaration.specifiers.iter().flatten() {
            if specifier.local().name != local {
                continue;
            }
            match specifier {
                ImportDeclarationSpecifier::ImportSpecifier(specifier) => {
                    let name = match &specifier.imported {
                        ModuleExportName::IdentifierName(name) => name.name.as_str(),
                        ModuleExportName::IdentifierReference(name) => name.name.as_str(),
                        // The original ignores `import { "name" as local }`
                        ModuleExportName::StringLiteral(_) => continue,
                    };
                    if specifier.import_kind.is_type() {
                        continue;
                    }
                    found = Some(if name == "default" {
                        Imported::Default
                    } else {
                        Imported::Named(name)
                    });
                }
                ImportDeclarationSpecifier::ImportDefaultSpecifier(_) => {
                    found = Some(Imported::Default);
                }
                ImportDeclarationSpecifier::ImportNamespaceSpecifier(_) => {
                    found = Some(Imported::Namespace);
                }
            }
        }
    }
    found
}

/// Whether `callee` is the `react-dom` API `api`, imported directly or read from the module.
///
/// The `react-dom` rules call it for every call they see.
///
/// @param `namespaces` - Globals that stand for the module without an import.
/// @param `allow_global` - Whether a bare `api()` counts without an import.
pub fn is_react_dom_call<'a>(
    callee: &'a Expression<'a>,
    program: &'a Program<'a>,
    api: &str,
    namespaces: &[&str],
    allow_global: bool,
) -> bool {
    let binding = |local: &str| {
        imported_from(program, "react-dom", local)
            .or_else(|| namespaces.contains(&local).then_some(Imported::Namespace))
    };
    match unwrap_expression(callee) {
        AstKind::IdentifierReference(name) => {
            (allow_global && name.name == api)
                || match binding(&name.name) {
                    Some(Imported::Named(imported)) => imported == api,
                    Some(Imported::Default) => api == "default",
                    _ => false,
                }
        }
        AstKind::StaticMemberExpression(member) => {
            // `(ReactDOM as any).render` does not count, only parentheses do not show
            let Expression::Identifier(object) = member.object.without_parentheses() else {
                return false;
            };
            member.property.name == api
                && matches!(binding(&object.name), Some(Imported::Default | Imported::Namespace))
        }
        _ => false,
    }
}

/// A setting under `settings["react-x"]`, if the whole object is valid.
///
/// The original drops every setting when one of them has a wrong type.
fn react_x_setting<'c>(ctx: &'c LintContext, key: &str) -> Option<&'c str> {
    let settings = ctx.settings().json.as_ref()?.get("react-x")?.as_object()?;
    let is_valid = [
        "importSource",
        "polymorphicPropName",
        "version",
        "additionalRefHooks",
        "additionalStateHooks",
        "additionalEffectHooks",
    ]
    .iter()
    .all(|key| settings.get(*key).is_none_or(serde_json::Value::is_string))
        && settings.get("compilationMode").is_none_or(|mode| {
            matches!(mode.as_str(), Some("infer" | "annotation" | "syntax" | "all"))
        });
    if is_valid { settings.get(key)?.as_str() } else { None }
}

/// The prop that renames a component, `as` by default. `dom_element_type` reads it.
pub fn polymorphic_prop_name<'c>(ctx: &'c LintContext) -> &'c str {
    react_x_setting(ctx, "polymorphicPropName").unwrap_or("as")
}

/// The module that React hooks come from, `react` by default. `dom-no-use-form-state` reads it.
pub fn import_source<'c>(ctx: &'c LintContext) -> &'c str {
    react_x_setting(ctx, "importSource").unwrap_or("react")
}

/// The setting that names more `useRef`-like hooks. `is_ref_hook_call` reads it.
pub fn additional_ref_hooks<'c>(ctx: &'c LintContext) -> Option<&'c str> {
    react_x_setting(ctx, "additionalRefHooks")
}

/// The version of the `react` package that the current folder resolves, like Node does.
fn detected_react_version() -> &'static str {
    static VERSION: OnceLock<String> = OnceLock::new();
    VERSION.get_or_init(|| {
        let installed = std::env::current_dir().ok().and_then(|folder| {
            let manifest = folder.ancestors().find_map(|folder| {
                std::fs::read_to_string(folder.join("node_modules/react/package.json")).ok()
            })?;
            let manifest: serde_json::Value = serde_json::from_str(&manifest).ok()?;
            manifest.get("version")?.as_str().map(str::to_string)
        });
        installed.unwrap_or_else(|| "19.3.0".to_string())
    })
}

/// The React version from the settings, or the installed one. The version checks call it.
pub fn react_version<'c>(ctx: &'c LintContext) -> &'c str {
    match react_x_setting(ctx, "version") {
        None | Some("" | "detect") => detected_react_version(),
        Some(version) => version,
    }
}

/// `compare(a, b)` of the `compare-versions` package.
///
/// @returns `None` where the package throws because a text is not a version.
fn compare_versions(a: &str, b: &str) -> Option<Ordering> {
    let pattern = lazy_regex::regex!(
        r"(?i-u)^[v^~<>=]*?([0-9]+)(?:\.([x*]|[0-9]+)(?:\.([x*]|[0-9]+)(?:\.([x*]|[0-9]+))?(?:-([0-9a-z\-]+(?:\.[0-9a-z\-]+)*))?(?:\+[0-9a-z\-]+(?:\.[0-9a-z\-]+)*)?)?)?$"
    );
    let a = pattern.captures(a)?;
    let b = pattern.captures(b)?;
    let part = |captures: &lazy_regex::Captures, index: usize| {
        captures.get(index).map_or_else(|| "0".to_string(), |found| found.as_str().to_string())
    };
    let compare = |a: &str, b: &str| {
        let is_wildcard = |text: &str| matches!(text, "*" | "x" | "X");
        if is_wildcard(a) || is_wildcard(b) {
            return Ordering::Equal;
        }
        match (a.parse::<u64>(), b.parse::<u64>()) {
            (Ok(a), Ok(b)) => a.cmp(&b),
            _ => a.cmp(b),
        }
    };
    for index in 1..=4 {
        let order = compare(&part(&a, index), &part(&b, index));
        if order.is_ne() {
            return Some(order);
        }
    }
    // A pre-release comes before its release
    Some(match (a.get(5), b.get(5)) {
        (Some(a), Some(b)) => {
            let a: Vec<&str> = a.as_str().split('.').collect();
            let b: Vec<&str> = b.as_str().split('.').collect();
            (0..a.len().max(b.len()))
                .map(|i| compare(a.get(i).unwrap_or(&"0"), b.get(i).unwrap_or(&"0")))
                .find(|order| order.is_ne())
                .unwrap_or(Ordering::Equal)
        }
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    })
}

/// Whether the React version is `minimum` or later.
///
/// @returns `None` for a setting that is not a version. The original crashes on it.
pub fn is_react_at_least(ctx: &LintContext, minimum: &str) -> Option<bool> {
    compare_versions(react_version(ctx), minimum).map(Ordering::is_ge)
}

/// Whether the React version is `maximum` or earlier.
pub fn is_react_at_most(ctx: &LintContext, maximum: &str) -> Option<bool> {
    compare_versions(react_version(ctx), maximum).map(Ordering::is_le)
}

/// Decodes HTML entities, which ESTree does for JSX text and attribute strings.
pub fn decode_jsx(raw: &str) -> Cow<'_, str> {
    if !raw.contains('&') {
        return Cow::Borrowed(raw);
    }
    let allocator = Allocator::default();
    let mut decoded = None;
    decode_entities(raw, &mut decoded, raw.len(), &allocator);
    decoded.map_or(Cow::Borrowed(raw), |builder| {
        Cow::Owned(JSStrBuilder::into_js_str(builder).display().to_string())
    })
}

/// The name of an element as ESTree's `JSXIdentifier`, or `None` for `a:b` and `a.b`.
pub fn jsx_identifier<'a>(name: &JSXElementName<'a>) -> Option<&'a str> {
    match name {
        JSXElementName::Identifier(name) => Some(name.name.as_str()),
        JSXElementName::IdentifierReference(name) => Some(name.name.as_str()),
        JSXElementName::ThisExpression(_) => Some("this"),
        JSXElementName::NamespacedName(_) | JSXElementName::MemberExpression(_) => None,
    }
}

/// The dotted name of `<a.b.c>`. `element_name` calls it.
fn member_name(member: &JSXMemberExpression) -> String {
    let object = match &member.object {
        JSXMemberExpressionObject::IdentifierReference(name) => name.name.to_string(),
        JSXMemberExpressionObject::MemberExpression(member) => member_name(member),
        JSXMemberExpressionObject::ThisExpression(_) => "this".to_string(),
    };
    format!("{object}.{}", member.property.name)
}

/// The full name of an element, like `a`, `ns:name` or `Foo.Bar`.
pub fn element_name<'a>(name: &JSXElementName<'a>) -> Cow<'a, str> {
    match name {
        JSXElementName::NamespacedName(name) => {
            Cow::Owned(format!("{}:{}", name.namespace.name, name.name.name))
        }
        JSXElementName::MemberExpression(member) => Cow::Owned(member_name(member)),
        _ => Cow::Borrowed(jsx_identifier(name).unwrap_or_default()),
    }
}

/// Whether the element is a DOM element by its spelling, like `div` or `svg:path`.
pub fn is_host_element(element: &JSXElement) -> bool {
    let name = &element.opening_element.name;
    let name = match name {
        JSXElementName::NamespacedName(name) => Some(name.name.name.as_str()),
        _ => jsx_identifier(name),
    };
    name.is_some_and(|name| name.starts_with(|char: char| char.is_ascii_lowercase()))
}

/// The name of an attribute, with its namespace. `find_attribute` compares it.
pub fn attribute_name<'a>(name: &JSXAttributeName<'a>) -> Cow<'a, str> {
    match name {
        JSXAttributeName::Identifier(name) => Cow::Borrowed(name.name.as_str()),
        JSXAttributeName::NamespacedName(name) => {
            Cow::Owned(format!("{}:{}", name.namespace.name, name.name.name))
        }
    }
}

/// The attributes of an element that are not spreads.
pub fn attributes<'b, 'a>(
    element: &'b JSXElement<'a>,
) -> impl DoubleEndedIterator<Item = &'b JSXAttribute<'a>> {
    element.opening_element.attributes.iter().filter_map(|item| match item {
        JSXAttributeItem::Attribute(attribute) => Some(&**attribute),
        JSXAttributeItem::SpreadAttribute(_) => None,
    })
}

/// The last attribute with this name. A later spread does not change the answer.
pub fn find_attribute<'b, 'a>(
    element: &'b JSXElement<'a>,
    name: &str,
) -> Option<&'b JSXAttribute<'a>> {
    attributes(element).rev().find(|attribute| attribute_name(&attribute.name) == name)
}

/// The span of an attribute value without the `{}` around it, or of the attribute if it has none.
pub fn attribute_value_span(attribute: &JSXAttribute) -> Span {
    match &attribute.value {
        None => attribute.span,
        Some(JSXAttributeValue::ExpressionContainer(container)) => match &container.expression {
            JSXExpression::EmptyExpression(empty) => empty.span,
            expression => expression.to_expression().without_parentheses().span(),
        },
        Some(value) => value.span(),
    }
}

/// The value of an attribute, if it is known without running the code.
pub fn attribute_static_value<'a>(
    ctx: &LintContext<'a>,
    attribute: &'a JSXAttribute<'a>,
) -> Option<Value> {
    match &attribute.value {
        None => Some(Value::Boolean(true)),
        Some(JSXAttributeValue::StringLiteral(literal)) => {
            Some(Value::String(decode_jsx(&literal.value.display().to_string()).into_owned()))
        }
        Some(JSXAttributeValue::ExpressionContainer(container)) => {
            static_value(container.expression.as_expression()?, ctx)
        }
        Some(JSXAttributeValue::Element(_) | JSXAttributeValue::Fragment(_)) => None,
    }
}

/// The static value of an attribute, if it is a string.
pub fn attribute_string<'a>(
    ctx: &LintContext<'a>,
    attribute: &'a JSXAttribute<'a>,
) -> Option<String> {
    match attribute_static_value(ctx, attribute)? {
        Value::String(string) => Some(string),
        _ => None,
    }
}

/// The DOM element that an element renders.
///
/// A component takes it from its polymorphic prop, so `<Box as="iframe">` is an `iframe`.
pub fn dom_element_type<'a>(ctx: &LintContext<'a>, element: &'a JSXElement<'a>) -> String {
    let name = &element.opening_element.name;
    let full = element_name(name);
    let is_lowercase = jsx_identifier(name).is_some_and(|name| {
        name.chars().next().is_some_and(|first| {
            u32::from(first) > 0xFFFF || first.to_lowercase().eq(std::iter::once(first))
        })
    });
    if !is_lowercase
        && let Some(prop) = find_attribute(element, polymorphic_prop_name(ctx))
        && let Some(value) = attribute_string(ctx, prop)
    {
        return value.to_lowercase();
    }
    full.into_owned()
}

/// Text of JSX text as React renders it, or `None` if nothing is left.
pub fn collapse_multiline_text(text: &str) -> Option<String> {
    // `\r\n` is one break
    let text = text.replace("\r\n", "\n");
    let lines: Vec<&str> = text.split(['\n', '\r']).collect();
    let last_non_empty =
        lines.iter().rposition(|line| line.chars().any(|c| c != ' ' && c != '\t')).unwrap_or(0);
    let mut result = String::new();
    for (index, line) in lines.iter().enumerate() {
        let line = line.replace('\t', " ");
        let mut trimmed = line.as_str();
        if index != 0 {
            trimmed = trimmed.trim_start_matches(' ');
        }
        if index != lines.len() - 1 {
            trimmed = trimmed.trim_end_matches(' ');
        }
        if !trimmed.is_empty() {
            result.push_str(trimmed);
            if index != last_non_empty {
                result.push(' ');
            }
        }
    }
    (!result.is_empty()).then_some(result)
}

/// Whether a child is only the line breaks and indentation between tags.
pub fn is_padding_whitespace(child: &JSXChild) -> bool {
    let JSXChild::Text(text) = child else { return false };
    let value = decode_jsx(text.value.as_str());
    value.contains(['\r', '\n']) && collapse_multiline_text(&value).is_none()
}

/// Whether text is only whitespace in the source.
pub fn is_whitespace_text(text: &JSXText) -> bool {
    text.value.as_str().chars().all(is_whitespace)
}

/// `{}` or `{/* comment */}`.
pub fn is_empty_expression_container(child: &JSXChild) -> bool {
    matches!(
        child,
        JSXChild::ExpressionContainer(container)
            if matches!(container.expression, JSXExpression::EmptyExpression(_))
    )
}

/// Whether a child counts as content that `dangerouslySetInnerHTML` would fight with.
pub fn is_child_content(child: &JSXChild) -> bool {
    !is_padding_whitespace(child) && !is_empty_expression_container(child)
}

/// Whether a child renders something. Unlike [`is_child_content`], spaces and `{""}` do not.
pub fn is_meaningful_child(child: &JSXChild) -> bool {
    match child {
        JSXChild::Text(text) => !is_whitespace_text(text),
        JSXChild::ExpressionContainer(container) => match &container.expression {
            JSXExpression::EmptyExpression(_) => false,
            expression => !matches!(
                expression.to_expression().without_parentheses(),
                Expression::StringLiteral(literal) if literal.value == ""
            ),
        },
        _ => true,
    }
}

/// How to make `name` importable from `source`.
pub enum ImportFix {
    /// Insert `text` at `at`.
    Add { at: u32, text: String },
    /// The file already imports it.
    Exists,
    /// The name means something else, so the whole fix must not run.
    Conflict,
}

/// Whether a comment sits on a later line. `import_fix` asks before it moves past it.
fn has_line_break(text: &str) -> bool {
    text.contains(['\n', '\r', '\u{2028}', '\u{2029}'])
}

/// Plans the import that a fix needs, the way the original's `addImportFix` does.
///
/// `dom-no-hydrate`, `dom-no-render` and `dom-no-use-form-state` call it.
pub fn import_fix(ctx: &LintContext, name: &str, source: &str) -> ImportFix {
    let program = ctx.nodes().program();
    let text = ctx.source_text();
    let mut last_import = None;
    let mut same_source = None;
    for statement in &program.body {
        let Statement::ImportDeclaration(declaration) = statement else { continue };
        last_import = Some(declaration.span);
        if declaration.import_kind.is_type() {
            continue;
        }
        for specifier in declaration.specifiers.iter().flatten() {
            let imported = match specifier {
                ImportDeclarationSpecifier::ImportSpecifier(specifier) => {
                    if specifier.import_kind.is_type() {
                        continue;
                    }
                    Some(specifier.imported.name())
                }
                _ => None,
            };
            if specifier.local().name != name {
                continue;
            }
            let is_same =
                declaration.source.value == source && imported.is_some_and(|it| it == name);
            return if is_same { ImportFix::Exists } else { ImportFix::Conflict };
        }
        if declaration.source.value == source && same_source.is_none() {
            same_source = Some(declaration);
        }
    }
    // Add to the braces of an import from the same module
    let last_named = same_source.and_then(|declaration| {
        declaration.specifiers.iter().flatten().rev().find_map(|specifier| match specifier {
            ImportDeclarationSpecifier::ImportSpecifier(specifier) => Some(specifier.span),
            _ => None,
        })
    });
    if let Some(span) = last_named {
        return ImportFix::Add { at: span.end, text: format!(", {name}") };
    }
    let import = format!("import {{ {name} }} from \"{source}\";");
    let eol = if text.contains("\r\n") { "\r\n" } else { "\n" };
    if let Some(span) = last_import.or_else(|| program.directives.last().map(|it| it.span)) {
        // A comment on the same line stays with its statement
        let mut end = span.end;
        for comment in ctx.comments() {
            if comment.span.start < end {
                continue;
            }
            let gap = &text[end as usize..comment.span.start as usize];
            if has_line_break(gap) || !gap.chars().all(is_whitespace) {
                break;
            }
            end = comment.span.end;
        }
        return ImportFix::Add { at: end, text: format!("{eol}{import}") };
    }
    // Comments that open the file stay on top
    let first = program.body.first().map_or(u32::MAX, |statement| statement.span().start);
    let last_comment = ctx
        .comments()
        .iter()
        .take_while(|comment| comment.span.end <= first)
        .map(|comment| comment.span.end)
        .last()
        .or_else(|| program.hashbang.as_ref().map(|hashbang| hashbang.span.end));
    match last_comment {
        Some(end) => ImportFix::Add { at: end, text: format!("{eol}{import}") },
        None => {
            // A byte order mark stays first in the file
            let at = if text.starts_with('\u{feff}') { 3 } else { 0 };
            ImportFix::Add { at, text: format!("{import}{eol}") }
        }
    }
}

/// Whether a call reads `name` as `name()` or `object.name()`.
///
/// The original compares the full name of the callee, so `a.b.createContext` counts too.
pub fn is_api_call<'a>(call: &'a CallExpression<'a>, name: &str) -> bool {
    match unwrap_expression(&call.callee) {
        AstKind::IdentifierReference(identifier) => identifier.name == name,
        AstKind::StaticMemberExpression(member) => member.property.name == name,
        _ => false,
    }
}

/// The name of the called function, or `None` for a computed or private member.
pub fn callee_name<'a>(call: &'a CallExpression<'a>) -> Option<&'a str> {
    match unwrap_expression(&call.callee) {
        AstKind::IdentifierReference(identifier) => Some(identifier.name.as_str()),
        AstKind::StaticMemberExpression(member) => Some(member.property.name.as_str()),
        _ => None,
    }
}

/// The argument of a call as an expression. `None` for a spread or a missing argument.
pub fn argument<'b, 'a>(call: &'b CallExpression<'a>, index: usize) -> Option<&'b Expression<'a>> {
    call.arguments.get(index).and_then(Argument::as_expression)
}

/// The static name of an object property, like `children` in `{ ["child" + "ren"]: 1 }`.
pub fn static_property_name<'a>(ctx: &LintContext<'a>, key: &'a PropertyKey<'a>) -> Option<String> {
    match key {
        PropertyKey::StaticIdentifier(name) => Some(name.name.to_string()),
        PropertyKey::StaticStringLiteral(literal) => Some(literal.value.display().to_string()),
        PropertyKey::StaticNumericLiteral(_)
        | PropertyKey::StaticBigIntLiteral(_)
        | PropertyKey::PrivateIdentifier(_) => None,
        // A computed key
        _ => match static_value(key.as_expression()?, ctx)? {
            Value::String(name) => Some(name),
            _ => None,
        },
    }
}

/// The last property `name` in the props object of a `createElement` call.
///
/// The `jsx-no-children-prop` rules call it.
///
/// @returns The span of the whole property.
pub fn create_element_prop<'a>(
    ctx: &LintContext<'a>,
    call: &'a CallExpression<'a>,
    name: &str,
) -> Option<Span> {
    if !is_api_call(call, "createElement") {
        return None;
    }
    let AstKind::ObjectExpression(props) = unwrap_expression(argument(call, 1)?) else {
        return None;
    };
    props.properties.iter().rev().find_map(|property| {
        let (key, span) = match property {
            ObjectPropertyKind::ObjectProperty(property) => (&property.key, property.span),
            ObjectPropertyKind::MethodProperty(property) => (&property.key, property.span),
            ObjectPropertyKind::SpreadProperty(_) => return None,
        };
        (static_property_name(ctx, key)? == name).then_some(span)
    })
}

/// What `@jsx` comments at the top of a file say about how JSX compiles.
///
/// The original also reads `tsconfig.json` under typed linting, which Oxc has no part in.
pub struct JsxConfig<'a> {
    /// `@jsxRuntime classic`
    pub is_classic: bool,
    pub fragment_factory: &'a str,
}

/// The word after `tag`, like `Preact.Fragment` after `@jsxFrag`.
fn annotation<'a>(comment: &'a str, tag: &str) -> Option<&'a str> {
    comment.match_indices(tag).find_map(|(at, _)| {
        let rest = &comment[at + tag.len()..];
        let word = rest.trim_start_matches(is_whitespace);
        if word.len() == rest.len() {
            return None;
        }
        word.split(is_whitespace).next().filter(|word| !word.is_empty())
    })
}

/// Reads the `@jsx` comments of a file. `jsx-no-key-after-spread` and `jsx-no-useless-fragment` call it.
pub fn jsx_config<'a>(ctx: &LintContext<'a>) -> JsxConfig<'a> {
    let mut fragment_factory = None;
    let mut runtime = None;
    if ctx.source_text().contains("@jsx") {
        for comment in ctx.comments() {
            let value = ctx.source_range(comment.content_span());
            // The first factory and the last runtime win
            fragment_factory = fragment_factory.or_else(|| annotation(value, "@jsxFrag"));
            runtime = annotation(value, "@jsxRuntime").or(runtime);
        }
    }
    JsxConfig {
        is_classic: runtime == Some("classic"),
        fragment_factory: fragment_factory.unwrap_or("React.Fragment"),
    }
}

/// A variable as ESLint's scope analysis tells them apart.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Variable<'a> {
    Declared(SymbolId),
    /// A built-in or configured global, which has no definition.
    Global(&'a str),
}

/// The variable that `name` means at a node, like `findVariable`.
pub fn find_variable<'a>(ctx: &LintContext, name: &'a str, at: NodeId) -> Option<Variable<'a>> {
    let scope = ctx.nodes().get_node(at).scope_id();
    if let Some(symbol) = ctx.scoping().find_binding(scope, Ident::from(name)) {
        return Some(Variable::Declared(symbol));
    }
    ctx.is_global_defined(name).then_some(Variable::Global(name))
}

/// What a definition stands for.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Projection {
    /// The value that the name holds.
    Value,
    /// Where the name comes from, which also covers parameters, imports and patterns.
    Origin,
}

/// Which definition of a variable to read, for names that are declared more than once.
#[derive(Clone, Copy)]
pub enum Definition {
    First,
    Last,
}

/// The node of one definition of a variable.
pub fn definition(ctx: &LintContext, symbol: SymbolId, which: Definition) -> Option<NodeId> {
    let mut declarations = ctx.scoping().symbol_declarations(symbol);
    match which {
        Definition::First => declarations.next(),
        Definition::Last => declarations.last(),
    }
}

/// The function that has the parameter declared by `declaration`, if it is one.
fn parameter_owner<'a>(ctx: &LintContext<'a>, declaration: NodeId) -> Option<AstKind<'a>> {
    let nodes = ctx.nodes();
    for ancestor in nodes.ancestor_ids(declaration) {
        match nodes.kind(ancestor) {
            AstKind::FormalParameters(_) => {
                let owner = nodes.parent_kind(ancestor);
                return is_function(owner).then_some(owner);
            }
            AstKind::VariableDeclarator(_) | AstKind::CatchClause(_) => return None,
            _ => {}
        }
    }
    None
}

/// What a variable stands for, like `resolve` and `resolveOrigin` of `@eslint-react/var`.
pub fn resolve_definition<'a>(
    ctx: &LintContext<'a>,
    symbol: SymbolId,
    which: Definition,
    projection: Projection,
) -> Option<AstKind<'a>> {
    let declaration = definition(ctx, symbol, which)?;
    let is_origin = projection == Projection::Origin;
    match ctx.nodes().kind(declaration) {
        node @ (AstKind::Function(_) | AstKind::Class(_) | AstKind::TSEnumDeclaration(_)) => {
            Some(node)
        }
        AstKind::VariableDeclarator(declarator) => {
            // A destructured name holds a part of the value, not the value
            if !is_origin && !matches!(declarator.id, BindingPattern::BindingIdentifier(_)) {
                return None;
            }
            declarator.init.as_ref().map(AstKind::from_expression)
        }
        node @ (AstKind::ImportSpecifier(_)
        | AstKind::ImportDefaultSpecifier(_)
        | AstKind::ImportNamespaceSpecifier(_)
        | AstKind::TSImportEqualsDeclaration(_)) => is_origin.then_some(node),
        AstKind::TSEnumMember(member) => member.initializer.as_ref().map(AstKind::from_expression),
        _ => parameter_owner(ctx, declaration).filter(|_| is_origin),
    }
}

/// The value of the first definition of `name`, like `resolve(context, node)`.
pub fn resolve_value<'a>(ctx: &LintContext<'a>, name: &str, at: NodeId) -> Option<AstKind<'a>> {
    let Variable::Declared(symbol) = find_variable(ctx, name, at)? else { return None };
    resolve_definition(ctx, symbol, Definition::First, Projection::Value)
}

/// Whether a call creates a ref, by the `useRef` name or the `additionalRefHooks` setting.
pub fn is_ref_hook_call<'a>(ctx: &LintContext<'a>, call: &'a CallExpression<'a>) -> bool {
    let Some(name) = callee_name(call) else { return false };
    name == "useRef"
        || additional_ref_hooks(ctx).is_some_and(|pattern| matches_hook_setting(pattern, name))
}

/// Matches a setting that is either a `/pattern/flags` or an exact name.
fn matches_hook_setting(setting: &str, name: &str) -> bool {
    thread_local! {
        // Every call asks, and a setting rarely changes between files
        static COMPILED: RefCell<Option<(String, Option<lazy_regex::Regex>)>> =
            const { RefCell::new(None) };
    }
    let form = lazy_regex::regex!(r"^/(.+)/([A-Za-z]*)$");
    let Some(parts) = form.captures(setting) else { return setting == name };
    COMPILED.with_borrow_mut(|compiled| {
        if compiled.as_ref().is_none_or(|(known, _)| known != setting) {
            let flags: String = parts[2].chars().filter(|flag| "ims".contains(*flag)).collect();
            let pattern = if flags.is_empty() {
                parts[1].to_string()
            } else {
                format!("(?{flags}){}", &parts[1])
            };
            *compiled = Some((setting.to_string(), lazy_regex::Regex::new(&pattern).ok()));
        }
        compiled
            .as_ref()
            .and_then(|(_, regex)| regex.as_ref())
            .is_some_and(|regex| regex.is_match(name))
    })
}

/// A property key that reads as a name: `a`, `"a"` or `["a"]`, but not `[a]`.
fn literal_key_name(key: &PropertyKey) -> Option<(Span, String)> {
    match key {
        PropertyKey::StaticIdentifier(name) => Some((name.span, name.name.to_string())),
        PropertyKey::StaticStringLiteral(literal) => {
            Some((literal.span, literal.value.display().to_string()))
        }
        _ => match key.as_expression()?.without_parentheses() {
            Expression::StringLiteral(literal) => {
                Some((literal.span, literal.value.display().to_string()))
            }
            _ => None,
        },
    }
}

/// The name of the left side of an assignment, and the node that stands for it.
fn assignment_name(left: &AssignmentTarget) -> Option<(Span, String)> {
    match left {
        AssignmentTarget::AssignmentTargetIdentifier(name) => {
            Some((name.span, name.name.to_string()))
        }
        AssignmentTarget::StaticMemberExpression(member) => {
            Some((member.span, member.property.name.to_string()))
        }
        AssignmentTarget::ComputedMemberExpression(member) => {
            match member.expression.without_parentheses() {
                Expression::StringLiteral(literal) => {
                    Some((member.span, literal.value.display().to_string()))
                }
                _ => None,
            }
        }
        _ => None,
    }
}

/// The name that the value of a call ends up with, and where it is written.
///
/// The naming rules call it. It walks out through conditions, objects and arguments, and takes
/// the name of the outermost property of an object literal that it passes.
pub fn naming_target(ctx: &LintContext, call: NodeId) -> Option<(Span, String)> {
    let mut node = call;
    let mut property_target = None;
    loop {
        let span = ctx.nodes().kind(node).span();
        let is_node = |expression: &Expression| expression.without_parentheses().span() == span;
        let parent = es_parent(ctx, node)?;
        match parent.kind() {
            AstKind::ObjectProperty(property) => {
                if !is_node(&property.value) {
                    return None;
                }
                let target = literal_key_name(&property.key)?;
                property_target.get_or_insert(target);
            }
            AstKind::VariableDeclarator(declarator) => {
                let BindingPattern::BindingIdentifier(id) = &declarator.id else { return None };
                // ESTree's identifier takes in its type annotation
                let end = declarator.type_annotation.as_ref().map_or(id.span.end, |it| it.span.end);
                return property_target
                    .or_else(|| Some((Span::new(id.span.start, end), id.name.to_string())));
            }
            AstKind::AssignmentExpression(assignment) => {
                let target = assignment_name(&assignment.left)?;
                return property_target.or(Some(target));
            }
            AstKind::PropertyDefinition(property) => {
                let target = literal_key_name(&property.key)?;
                return property_target.or(Some(target));
            }
            AstKind::ConditionalExpression(_)
            | AstKind::LogicalExpression(_)
            | AstKind::AwaitExpression(_)
            | AstKind::ChainExpression(_)
            | AstKind::ObjectExpression(_) => {}
            kind if is_type_expression(kind) => {}
            AstKind::SequenceExpression(sequence) => {
                if !sequence.expressions.last().is_some_and(is_node) {
                    return None;
                }
            }
            AstKind::CallExpression(outer) => {
                if !outer.arguments.iter().filter_map(Argument::as_expression).any(is_node) {
                    return None;
                }
            }
            AstKind::NewExpression(outer) => {
                if !outer.arguments.iter().filter_map(Argument::as_expression).any(is_node) {
                    return None;
                }
            }
            _ => return None,
        }
        node = parent.id();
    }
}
