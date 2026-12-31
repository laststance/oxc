//! What the `react/jsx-*` rules share, much of it ports of `eslint-plugin-react/lib/util`.

use std::borrow::Cow;

use rustc_hash::FxHashMap;

use oxc_ast::ast::{Expression, JSXAttributeName, JSXExpression};
use oxc_parser::{Kind, Token};
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};

use crate::{
    context::LintContext,
    eslint_parity::{
        SourceCode,
        source_code::{is_line_break, is_whitespace},
        utils::{
            js_text::decode_jsx,
            scope_manager::{ScopeIndex, ScopeManager, VariableIndex},
        },
    },
};

/// Whether no line break lies between two offsets, as ESLint counts lines.
///
/// Layout rules that need no tokens call it to compare `loc.start.line` and `loc.end.line`.
pub fn is_same_line(ctx: &LintContext, a: u32, b: u32) -> bool {
    !ctx.source_range(Span::new(a.min(b), a.max(b))).contains(is_line_break)
}

/// `astUtil.getFirstNodeInLine`: despite its name, the token before a node, not counting comments
/// or text tokens whose last line is blank.
///
/// [`is_node_first_in_line`] and `jsx-indent` call it.
///
/// @param start - Where the node starts.
pub fn token_before_in_line<'c>(
    source_code: &SourceCode<'c>,
    start: u32,
    ctx: &LintContext,
) -> Option<&'c Token> {
    let is_typescript = ctx.source_type().is_typescript();
    let tokens = source_code.tokens();
    let before = &tokens[..tokens.partition_point(|token| token.end() <= start)];
    before.iter().rfind(|token| {
        if token.kind() != Kind::JSXText {
            return true;
        }
        let raw = source_code.value(token);
        // A line of `&nbsp;` is blank for `espree`, which decodes the text of its tokens. The
        // TypeScript parser leaves the text as it is written.
        let value = if is_typescript { Cow::Borrowed(raw) } else { decode_jsx(raw, true, false) };
        !value.rsplit('\n').next().is_some_and(is_blank)
    })
}

/// `astUtil.isNodeFirstInLine`: whether only whitespace precedes a node on its line.
///
/// Rules that indent or move a node call it.
///
/// @param start - Where the node starts.
pub fn is_node_first_in_line(source_code: &SourceCode, start: u32, ctx: &LintContext) -> bool {
    token_before_in_line(source_code, start, ctx)
        .is_none_or(|token| !source_code.is_same_line(token.end(), start))
}

/// Matches `/^\s*$/` in a JavaScript regular expression.
///
/// Called wherever an original tests text for whitespace only.
pub fn is_blank(text: &str) -> bool {
    text.chars().all(is_whitespace)
}

/// `node.name.name` of an attribute, as a message shows it.
///
/// Rules that name a prop in a message call it. For `a:b` the original passes a node, which the
/// message prints as an object.
pub fn attribute_name_data<'a>(name: &JSXAttributeName<'a>) -> &'a str {
    match name {
        JSXAttributeName::Identifier(identifier) => identifier.name.as_str(),
        JSXAttributeName::NamespacedName(_) => "[object Object]",
    }
}

/// Range that ESTree gives the expression of a `{}` container, which has no parentheses.
///
/// Rules that look at the lines or the text of the expression call it.
pub fn expression_span(expression: &JSXExpression) -> Span {
    expression.as_expression().map_or_else(
        || expression.span(),
        |expression: &Expression| expression.without_parentheses().span(),
    )
}

/// Text that `/^\s*/` matches on the line that holds `offset`. All of it is one UTF-16 unit per char.
///
/// Rules that align a bracket or a tag with a line call it.
pub fn leading_whitespace<'c>(source_code: &SourceCode<'c>, offset: u32) -> &'c str {
    let line = source_code.text_of(source_code.line_span(source_code.line_of(offset)));
    &line[..line.len() - line.trim_start_matches(is_whitespace).len()]
}

/// Where the line that holds `offset` starts. A fix that reindents a node replaces from here.
///
/// The original counts `loc.start.column` back from the node, which lands on the same offset.
pub fn line_start(source_code: &SourceCode, offset: u32) -> u32 {
    source_code.line_starts()[source_code.line_of(offset)]
}

/// `variableUtil.getVariableFromContext`: a variable by name in the scopes around a node. On the
/// way up it also looks into the first child scope, and into the first child of that one.
///
/// Rules that look up what a name holds call it.
pub fn variable_in_context<'a>(
    scopes: &ScopeManager<'a>,
    node: NodeId,
    name: &str,
    ctx: &LintContext<'a>,
) -> Option<VariableIndex> {
    let find = |scope: &ScopeIndex| {
        let variables = &scopes.scopes[*scope].variables;
        variables.iter().copied().find(|variable| scopes.variables[*variable].name == name)
    };
    let first_child = |scope: &ScopeIndex| scopes.scopes[*scope].child_scopes.first();
    let mut current = Some(scopes.scope_of(node, ctx));
    while let Some(scope) = current {
        let child = first_child(&scope);
        let found = find(&scope)
            .or_else(|| child.and_then(find))
            .or_else(|| child.and_then(first_child).and_then(find));
        if found.is_some() {
            return found;
        }
        current = scopes.scopes[scope].upper;
    }
    None
}

/// `linkComponentsUtil`: the components that link, and the props that hold their URL.
///
/// `jsx-no-target-blank` and `jsx-no-script-url` call it for the elements they check.
///
/// @param from_settings - Whether to read `settings.linkComponents` too.
pub fn link_components(ctx: &LintContext, from_settings: bool) -> FxHashMap<String, Vec<String>> {
    components(ctx, from_settings, "linkComponents", ("a", "href"), "linkAttribute")
}

/// The same for forms, from `settings.formComponents`.
///
/// `jsx-no-target-blank` calls it.
pub fn form_components(ctx: &LintContext) -> FxHashMap<String, Vec<String>> {
    components(ctx, true, "formComponents", ("form", "action"), "formAttribute")
}

/// One default component, then what the setting adds. A later entry of a name wins.
fn components(
    ctx: &LintContext,
    from_settings: bool,
    key: &str,
    (element, default_attribute): (&str, &str),
    attribute_key: &str,
) -> FxHashMap<String, Vec<String>> {
    let mut components = FxHashMap::default();
    components.insert(element.to_string(), vec![default_attribute.to_string()]);
    let setting = ctx.settings().json.as_ref().and_then(|json| json.get(key));
    let Some(setting) = setting.filter(|_| from_settings) else { return components };
    // As with `concat`, one value that is no list counts as a list of it
    let entries = setting.as_array().map_or_else(|| std::slice::from_ref(setting), Vec::as_slice);
    for entry in entries {
        if let Some(name) = entry.as_str() {
            components.insert(name.to_string(), vec![default_attribute.to_string()]);
        } else if let Some(name) = entry.get("name").and_then(serde_json::Value::as_str) {
            let attributes = match entry.get(attribute_key) {
                Some(serde_json::Value::Array(values)) => values.iter().collect(),
                value => value.into_iter().collect::<Vec<_>>(),
            };
            let attributes = attributes.iter().filter_map(|value| value.as_str());
            components.insert(name.to_string(), attributes.map(str::to_string).collect());
        }
    }
    components
}
