use cow_utils::CowUtils;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;
use schemars::JsonSchema;
use serde::Deserialize;

use crate::{
    context::LintContext,
    eslint_parity::utils::react::{END, Kind, Node, React},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct FunctionComponentDefinition(Box<FunctionComponentDefinitionConfig>);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires one way to define function components.
    ///
    /// By default a component with a name has to be a function declaration, and one without a name a function expression. The options `namedComponents` and `unnamedComponents` change that. Each takes one style or a list.
    ///
    /// ### Why is this bad?
    ///
    /// Several styles for the same thing make a code base harder to read.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// const Component = (props) => {
    ///   return <div>{props.content}</div>;
    /// };
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// function Component(props) {
    ///   return <div>{props.content}</div>;
    /// }
    /// ```
    FunctionComponentDefinition,
    react,
    style,
    fix = fix,
    config = FunctionComponentDefinitionConfig,
    version = "1.100.0",
    short_description = "Require one way to define function components.",
);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
pub struct FunctionComponentDefinitionConfig {
    /// Allowed styles for components with a name. The fix uses the first one.
    named_components: Option<OneOrMany<NamedStyle>>,
    /// Allowed styles for components without a name. The fix uses the first one.
    unnamed_components: Option<OneOrMany<UnnamedStyle>>,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(untagged)]
enum OneOrMany<T> {
    One(T),
    Many(Vec<T>),
}

impl<T: Copy> OneOrMany<T> {
    fn to_vec(&self) -> Vec<T> {
        match self {
            Self::One(style) => vec![*style],
            Self::Many(styles) => styles.clone(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
enum NamedStyle {
    FunctionDeclaration,
    ArrowFunction,
    FunctionExpression,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
enum UnnamedStyle {
    ArrowFunction,
    FunctionExpression,
}

impl Rule for FunctionComponentDefinition {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        DefaultRuleConfig::<Self>::from_value(value).map(DefaultRuleConfig::into_inner)
    }

    fn run_once(&self, ctx: &LintContext) {
        use NamedStyle::{ArrowFunction, FunctionDeclaration, FunctionExpression};
        if !ctx.may_have_components() {
            return;
        }
        let react = ctx.react();
        let named =
            self.0.named_components.as_ref().map_or(vec![FunctionDeclaration], OneOrMany::to_vec);
        let unnamed: Vec<NamedStyle> = self
            .0
            .unnamed_components
            .as_ref()
            .map_or(vec![UnnamedStyle::FunctionExpression], OneOrMany::to_vec)
            .into_iter()
            .map(|style| match style {
                UnnamedStyle::ArrowFunction => ArrowFunction,
                UnnamedStyle::FunctionExpression => FunctionExpression,
            })
            .collect();
        let mut variable_kind = None;
        for node in react.nodes_of([
            Kind::FunctionDeclaration,
            Kind::FunctionExpression,
            Kind::ArrowFunctionExpression,
        ]) {
            let Some(parent) = node.parent() else { continue };
            if react.component(node, END).is_none() || parent.is(Kind::Property) {
                continue;
            }
            let style = match node.kind() {
                Kind::FunctionDeclaration => FunctionDeclaration,
                Kind::ArrowFunctionExpression => ArrowFunction,
                _ => FunctionExpression,
            };
            let has_name =
                node.is(Kind::FunctionDeclaration) || parent.is(Kind::VariableDeclarator);
            let allowed = if has_name { &named } else { &unnamed };
            let Some(wanted) = allowed.first().filter(|_| !allowed.contains(&style)) else {
                continue;
            };
            let message = match wanted {
                FunctionDeclaration => "Function component is not a function declaration",
                FunctionExpression => "Function component is not a function expression",
                ArrowFunction => "Function component is not an arrow function",
            };
            let error = OxcDiagnostic::warn(message).with_label(node.span());
            let variable_kind = *variable_kind.get_or_insert_with(|| default_variable_kind(react));
            match rewrite(node, parent, *wanted, has_name, variable_kind) {
                Some((span, text)) => {
                    ctx.diagnostic_with_fix(error, |fixer| fixer.replace(span, text));
                }
                None => ctx.diagnostic(error),
            }
        }
    }
}

/// `const` in a file with modern syntax, and `var` in an old one.
fn default_variable_kind(react: React) -> &'static str {
    let modern_kinds = [
        Kind::ImportDeclaration,
        Kind::ExportNamedDeclaration,
        Kind::ExportDefaultDeclaration,
        Kind::ExportAllDeclaration,
        Kind::ExportSpecifier,
        Kind::JSXElement,
        Kind::TSExportAssignment,
        Kind::TSImportEqualsDeclaration,
    ];
    let is_modern = modern_kinds.into_iter().any(|kind| react.has(kind))
        || react
            .nodes_of([Kind::VariableDeclaration])
            .any(|node| matches!(node.string("kind"), Some("const" | "let")));
    if is_modern { "const" } else { "var" }
}

/// Writes the component in another style.
///
/// @returns The code to replace with its new text, or `None` if the original gives no fix.
#[expect(
    clippy::literal_string_with_formatting_args,
    reason = "the parts look like the original's"
)]
fn rewrite(
    node: Node,
    parent: Node,
    style: NamedStyle,
    has_name: bool,
    variable_kind: &str,
) -> Option<(Span, String)> {
    let is_declaration = node.is(Kind::FunctionDeclaration);
    let id = if is_declaration { node.get("id") } else { parent.get("id").filter(|_| has_name) };
    let annotation = id.filter(|_| !is_declaration).and_then(|id| id.get("typeAnnotation"));
    let type_parameters = node.type_arguments();
    let is_ambiguous = type_parameters.is_some_and(|parameters| {
        // `<T>() => {}` looks like JSX
        parameters.count("params") == 1
            && parameters.nodes("params").next().is_some_and(|it| it.get("constraint").is_none())
    });
    if (style == NamedStyle::FunctionDeclaration && annotation.is_some())
        || (style == NamedStyle::ArrowFunction && is_ambiguous)
        || (is_declaration && parent.is(Kind::ExportDefaultDeclaration))
        || (node.is(Kind::FunctionExpression) && node.get("id").is_some())
    {
        return None;
    }
    let statement = parent.parent().filter(|_| has_name && !is_declaration);
    let variable_kind = statement.and_then(|it| it.string("kind")).unwrap_or(variable_kind);

    let mut parameters = node.nodes("params");
    let first = parameters.next();
    let last = parameters.next_back().or(first);
    let parameters = first.zip(last).map_or("", |(first, last)| {
        let start = (first.span().start - node.span().start) as usize;
        &node.text()[start..(last.span().end - node.span().start) as usize]
    });
    let body = node.get("body")?;
    let body = if body.is(Kind::BlockStatement) {
        body.text().to_string()
    } else {
        format!("{{\n  return {}\n}}", body.text())
    };
    let template = match (style, has_name) {
        (NamedStyle::FunctionDeclaration, _) => {
            "function {name}{typeParams}({params}){returnType} {body}"
        }
        (NamedStyle::ArrowFunction, true) => {
            "{varType} {name}{typeAnnotation} = {typeParams}({params}){returnType} => {body}"
        }
        (NamedStyle::FunctionExpression, true) => {
            "{varType} {name}{typeAnnotation} = function{typeParams}({params}){returnType} {body}"
        }
        (NamedStyle::FunctionExpression, false) => {
            "function{typeParams}({params}){returnType} {body}"
        }
        (NamedStyle::ArrowFunction, false) => "{typeParams}({params}){returnType} => {body}",
    };
    // The original fills one part after the other. A parameter `{name}` then looks like a part.
    let parts = [
        ("{typeAnnotation}", annotation.map_or("", Node::text)),
        ("{typeParams}", type_parameters.map_or("", Node::text)),
        ("{params}", parameters),
        ("{returnType}", node.get("returnType").map_or("", Node::text)),
        ("{body}", &body),
        ("{name}", id.and_then(Node::name).unwrap_or_default()),
        ("{varType}", variable_kind),
    ];
    let mut text = template.to_string();
    for (part, value) in parts {
        text = text.cow_replacen(part, value, 1).into_owned();
    }
    Some((statement.unwrap_or(node).span(), text))
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<FunctionComponentDefinition>();
}
