use std::collections::BTreeMap;

use rustc_hash::{FxHashMap, FxHashSet};
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{
        BindingPattern, Expression, ImportDeclarationSpecifier, JSXAttributeValue, JSXElementName,
        JSXMemberExpression, JSXMemberExpressionObject, MemberExpression, ModuleExportName,
        PropertyKey,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::Span;

use crate::{
    context::LintContext,
    eslint_parity::{
        source_code::is_whitespace,
        utils::{
            jsx_a11y::decode_jsx,
            react_jsx::{is_blank, string_value},
        },
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct JsxNoLiterals(Box<Settings>);

#[derive(Debug, Default, Clone)]
struct Settings {
    base: ElementConfig,
    overrides: FxHashMap<String, Override>,
}

#[derive(Debug, Default, Clone)]
struct ElementConfig {
    no_strings: bool,
    allowed_strings: FxHashSet<String>,
    ignore_props: bool,
    no_attribute_strings: bool,
}

#[derive(Debug, Clone)]
struct Override {
    element: ElementConfig,
    allow_element: bool,
    apply_to_nested_elements: bool,
}

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default, rename_all = "camelCase")]
struct Common {
    /// Also report strings in expression containers.
    no_strings: bool,
    /// Strings that are fine.
    allowed_strings: Vec<String>,
    /// Do not report strings in props.
    ignore_props: bool,
    /// Report strings in attributes.
    no_attribute_strings: bool,
}

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default, rename_all = "camelCase")]
struct OverrideOptions {
    #[serde(flatten)]
    common: Common,
    /// Accept any literal in the element.
    allow_element: bool,
    /// Whether elements inside take these settings too, by default they do.
    apply_to_nested_elements: Option<bool>,
}

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default, rename_all = "camelCase")]
struct Config {
    #[serde(flatten)]
    common: Common,
    /// Settings for elements by name.
    element_overrides: BTreeMap<String, OverrideOptions>,
}

impl From<Common> for ElementConfig {
    fn from(common: Common) -> Self {
        Self {
            no_strings: common.no_strings,
            allowed_strings: common
                .allowed_strings
                .iter()
                .map(|string| string.trim_matches(is_whitespace).to_string())
                .collect(),
            ignore_props: common.ignore_props,
            no_attribute_strings: common.no_attribute_strings,
        }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows string literals as children in JSX, and optionally in attributes.
    ///
    /// ### Why is this bad?
    ///
    /// Text in the markup cannot be translated.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <div>test</div>;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <div>{t("test")}</div>;
    /// ```
    JsxNoLiterals,
    react,
    style,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow usage of string literals in JSX.",
);

/// `/^[A-Z][\w.]*$/`
fn is_overridable(name: &str) -> bool {
    name.starts_with(|char: char| char.is_ascii_uppercase())
        && name.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'.')
}

/// What the checks of one file share.
struct File<'c, 'a> {
    ctx: &'c LintContext<'a>,
    settings: &'c Settings,
    /// Local names of imports and of destructured `require` calls, by the name they stand for.
    renamed: FxHashMap<&'c str, &'c str>,
}

/// The settings for one place, and the name of the override that they come from.
#[derive(Clone, Copy)]
struct Resolved<'c> {
    element: &'c ElementConfig,
    name: Option<&'c str>,
    allow_element: bool,
}

impl<'c, 'a> File<'c, 'a> {
    /// The parts of an element name, with the first one renamed, or `None` for `a:b`.
    fn name_of(&self, name: &JSXElementName<'a>) -> Option<(String, Option<String>)> {
        let renamed = |name: &str| self.renamed.get(name).copied().unwrap_or(name).to_string();
        match name {
            JSXElementName::Identifier(name) => Some((renamed(&name.name), None)),
            JSXElementName::IdentifierReference(name) => Some((renamed(&name.name), None)),
            JSXElementName::ThisExpression(_) => Some((renamed("this"), None)),
            JSXElementName::NamespacedName(_) => None,
            JSXElementName::MemberExpression(member) => {
                fn parts<'b>(member: &'b JSXMemberExpression, parts_: &mut Vec<&'b str>) {
                    match &member.object {
                        JSXMemberExpressionObject::IdentifierReference(name) => {
                            parts_.push(&name.name);
                        }
                        JSXMemberExpressionObject::MemberExpression(object) => {
                            parts(object, parts_);
                        }
                        JSXMemberExpressionObject::ThisExpression(_) => parts_.push("this"),
                    }
                    parts_.push(&member.property.name);
                }
                let mut names = vec![];
                parts(member, &mut names);
                let mut names: Vec<String> = names.into_iter().map(str::to_string).collect();
                names[0] = renamed(&names[0]);
                Some((names.last()?.clone(), Some(names.join("."))))
            }
        }
    }

    /// `getOverrideConfig(node) || config`.
    fn resolve(&self, node: NodeId) -> Resolved<'c> {
        let base = Resolved { element: &self.settings.base, name: None, allow_element: false };
        if self.settings.overrides.is_empty() {
            return base;
        }
        let nodes = self.ctx.nodes();
        let elements = std::iter::once(node).chain(nodes.ancestor_ids(node)).filter_map(|id| {
            match nodes.kind(id) {
                AstKind::JSXElement(element) => Some(element),
                _ => None,
            }
        });
        for (depth, element) in elements.enumerate() {
            let Some((name, compound)) = self.name_of(&element.opening_element.name) else {
                continue;
            };
            let found = compound
                .and_then(|compound| self.settings.overrides.get_key_value(&compound))
                .or_else(|| self.settings.overrides.get_key_value(&name));
            if let Some((name, found)) = found
                && (depth == 0 || found.apply_to_nested_elements)
            {
                return Resolved {
                    element: &found.element,
                    name: Some(name),
                    allow_element: found.allow_element,
                };
            }
        }
        base
    }

    /// The parent in ESTree terms, without parentheses.
    fn parent(&self, node: NodeId) -> NodeId {
        let nodes = self.ctx.nodes();
        let mut parent = nodes.parent_id(node);
        while matches!(nodes.kind(parent), AstKind::ParenthesizedExpression(_)) {
            parent = nodes.parent_id(parent);
        }
        parent
    }

    /// `getParentIgnoringBinaryExpressions`.
    fn outer_parent(&self, node: NodeId) -> NodeId {
        let mut parent = self.parent(node);
        while matches!(
            self.ctx.nodes().kind(parent),
            AstKind::BinaryExpression(_) | AstKind::PrivateInExpression(_)
        ) {
            parent = self.parent(parent);
        }
        parent
    }

    /// `hasJSXElementParentOrGrandParent`.
    fn is_in_element(&self, node: NodeId) -> bool {
        let parent = self.outer_parent(node);
        [parent, self.parent(parent)].into_iter().any(|id| {
            matches!(self.ctx.nodes().kind(id), AstKind::JSXElement(_) | AstKind::JSXFragment(_))
        })
    }

    /// `isViableTextNode` for a string or a JSX text.
    fn is_viable(&self, node: NodeId, raw: &str, value: &str, config: &ElementConfig) -> bool {
        let trim = |text: &str| text.trim_matches(is_whitespace).to_string();
        if [raw, value].iter().any(|text| config.allowed_strings.contains(&trim(text))) {
            return false;
        }
        let parent = self.ctx.nodes().kind(self.outer_parent(node));
        let in_attribute = matches!(parent, AstKind::JSXAttribute(_));
        let in_container = matches!(parent, AstKind::JSXExpressionContainer(_));
        let in_element = matches!(parent, AstKind::JSXElement(_));
        let in_jsx =
            in_attribute || in_container || in_element || matches!(parent, AstKind::JSXFragment(_));
        // Only whitespace, and at least some
        let is_space = !value.is_empty() && is_blank(value);
        let is_standard = !is_space
            && in_jsx
            && if config.no_attribute_strings { in_attribute || in_element } else { !in_attribute };
        is_standard && (config.no_strings || !in_container)
    }

    /// `reportLiteralNode` with `defaultMessageId`.
    fn report(&self, span: Span, config: Resolved, in_element: bool) {
        let message = if config.element.no_attribute_strings && !in_element {
            "Strings not allowed in attributes:"
        } else if config.element.no_strings {
            "Strings not allowed in JSX files:"
        } else {
            "Missing JSX expression container around literal string:"
        };
        self.report_message(span, message, config);
    }

    fn report_message(&self, span: Span, message: &str, config: Resolved) {
        let text = self.ctx.source_range(span).trim_matches(is_whitespace);
        let element = config.name.map_or_else(String::new, |name| format!(" in {name}"));
        self.ctx.diagnostic(
            OxcDiagnostic::warn(format!("{message} \"{text}\"{element}")).with_label(span),
        );
    }
}

impl Rule for JsxNoLiterals {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        let config = serde_json::from_value::<DefaultRuleConfig<Config>>(value)?.into_inner();
        let overrides = config
            .element_overrides
            .into_iter()
            .filter(|(name, _)| is_overridable(name))
            .map(|(name, options)| {
                let element = Override {
                    element: options.common.into(),
                    allow_element: options.allow_element,
                    apply_to_nested_elements: options.apply_to_nested_elements.unwrap_or(true),
                };
                (name, element)
            })
            .collect();
        Ok(Self(Box::new(Settings { base: config.common.into(), overrides })))
    }

    fn run_once(&self, ctx: &LintContext) {
        let mut file = File { ctx, settings: &self.0, renamed: FxHashMap::default() };
        let has_overrides = !self.0.overrides.is_empty();
        // In source order, because an element only sees the renames before it
        for node in ctx.nodes() {
            match node.kind() {
                AstKind::ImportDeclaration(import) if has_overrides => {
                    for specifier in import.specifiers.iter().flatten() {
                        // A name in quotes leaves the original without one
                        if let ImportDeclarationSpecifier::ImportSpecifier(specifier) = specifier
                            && !matches!(specifier.imported, ModuleExportName::StringLiteral(_))
                        {
                            file.renamed.insert(
                                specifier.local.name.as_str(),
                                specifier.imported.name().as_str(),
                            );
                        }
                    }
                }
                AstKind::VariableDeclaration(declaration) if has_overrides => {
                    for declarator in &declaration.declarations {
                        let BindingPattern::ObjectPattern(pattern) = &declarator.id else {
                            continue;
                        };
                        let mut init = declarator.init.as_ref();
                        // `require("x")` or a member of it
                        let is_require = loop {
                            let Some(expression) = init.map(Expression::without_parentheses) else {
                                break false;
                            };
                            match expression {
                                Expression::CallExpression(call) => {
                                    break matches!(
                                        call.callee.without_parentheses(),
                                        Expression::Identifier(callee) if callee.name == "require"
                                    );
                                }
                                expression => {
                                    init = expression
                                        .as_member_expression()
                                        .map(MemberExpression::object);
                                }
                            }
                        };
                        if !is_require {
                            continue;
                        }
                        for property in &pattern.properties {
                            let key = match &property.key {
                                PropertyKey::StaticIdentifier(key) => key.name.as_str(),
                                PropertyKey::Identifier(key) => key.name.as_str(),
                                _ => continue,
                            };
                            if let BindingPattern::BindingIdentifier(value) = &property.value {
                                file.renamed.insert(value.name.as_str(), key);
                            }
                        }
                    }
                }
                AstKind::StringLiteral(literal) => {
                    // Only strings in JSX can be reported
                    let parent = ctx.nodes().kind(file.outer_parent(node.id()));
                    let in_attribute = matches!(parent, AstKind::JSXAttribute(_));
                    if !in_attribute && !matches!(parent, AstKind::JSXExpressionContainer(_)) {
                        continue;
                    }
                    let config = file.resolve(node.id());
                    let in_element = file.is_in_element(node.id());
                    if in_element && config.allow_element {
                        continue;
                    }
                    // A string that is written as the attribute value has its entities replaced
                    let value =
                        if matches!(ctx.nodes().parent_kind(node.id()), AstKind::JSXAttribute(_)) {
                            decode_jsx(&string_value(literal.value)).into()
                        } else {
                            string_value(literal.value)
                        };
                    let raw = ctx.source_range(literal.span);
                    if file.is_viable(node.id(), raw, &value, config.element)
                        && (in_element || !self.0.base.ignore_props)
                    {
                        file.report(literal.span, config, in_element);
                    }
                }
                AstKind::JSXAttribute(attribute) => {
                    let Some(JSXAttributeValue::StringLiteral(literal)) = &attribute.value else {
                        continue;
                    };
                    let config = file.resolve(node.id());
                    if config.element.no_strings
                        && !config.element.ignore_props
                        && !config
                            .element
                            .allowed_strings
                            .contains(&decode_jsx(&string_value(literal.value)))
                    {
                        file.report_message(attribute.span, "Invalid prop value:", config);
                    }
                }
                AstKind::JSXText(text) => {
                    let config = file.resolve(node.id());
                    if config.allow_element {
                        continue;
                    }
                    let raw = ctx.source_range(text.span);
                    if file.is_viable(node.id(), raw, &decode_jsx(&text.value), config.element) {
                        file.report(text.span, config, file.is_in_element(node.id()));
                    }
                }
                AstKind::TemplateLiteral(template) => {
                    let parent = file.outer_parent(node.id());
                    if !matches!(ctx.nodes().kind(parent), AstKind::JSXExpressionContainer(_)) {
                        continue;
                    }
                    let in_element =
                        matches!(ctx.nodes().kind(file.parent(parent)), AstKind::JSXElement(_));
                    let config = file.resolve(node.id());
                    if config.element.no_strings && (in_element || !config.element.ignore_props) {
                        file.report(template.span, config, in_element);
                    }
                }
                _ => {}
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<JsxNoLiterals>();
}
