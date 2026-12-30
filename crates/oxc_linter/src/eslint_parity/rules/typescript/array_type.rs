use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{TSType, TSTypeName, TSTypeOperatorOperator, TSTypeReference},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::scope_manager::ScopeManager,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct ArrayType(Config);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
enum Style {
    /// `T[]`
    #[default]
    Array,
    /// `Array<T>`
    Generic,
    /// `T[]` for simple types, `Array<T>` for the others.
    ArraySimple,
}

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// The array type expected for mutable cases.
    default: Style,
    /// The array type expected for readonly cases. If omitted, the value for `default` is used.
    readonly: Option<Style>,
}

/// Whether `array-simple` writes a type as `T[]`.
fn is_simple_type(node: &TSType) -> bool {
    match node.without_parenthesized() {
        TSType::TSAnyKeyword(_)
        | TSType::TSBooleanKeyword(_)
        | TSType::TSNeverKeyword(_)
        | TSType::TSNumberKeyword(_)
        | TSType::TSBigIntKeyword(_)
        | TSType::TSObjectKeyword(_)
        | TSType::TSStringKeyword(_)
        | TSType::TSSymbolKeyword(_)
        | TSType::TSUnknownKeyword(_)
        | TSType::TSVoidKeyword(_)
        | TSType::TSNullKeyword(_)
        | TSType::TSArrayType(_)
        | TSType::TSUndefinedKeyword(_)
        | TSType::TSThisType(_) => true,
        TSType::TSTypeReference(reference) => match &reference.type_name {
            TSTypeName::IdentifierReference(name) if name.name == "Array" => {
                reference.type_arguments.as_ref().is_none_or(|arguments| {
                    arguments.params.len() == 1 && is_simple_type(&arguments.params[0])
                })
            }
            TSTypeName::ThisExpression(_) => false,
            _ => reference.type_arguments.is_none(),
        },
        _ => false,
    }
}

/// Whether a type needs parentheses in front of `[]`.
fn needs_parentheses(node: &TSType) -> bool {
    match node {
        TSType::TSTypeReference(reference) => matches!(
            &reference.type_name,
            TSTypeName::IdentifierReference(name) if name.name == "ReadonlyArray"
        ),
        TSType::TSUnionType(_)
        | TSType::TSFunctionType(_)
        | TSType::TSIntersectionType(_)
        | TSType::TSTypeOperatorType(_)
        | TSType::TSInferType(_)
        | TSType::TSConstructorType(_)
        | TSType::TSConditionalType(_) => true,
        _ => false,
    }
}

/// Closest node around a type that is not a pair of parentheses, and whether there was one.
fn type_parent<'c, 'a>(node: &AstNode<'a>, ctx: &'c LintContext<'a>) -> (&'c AstNode<'a>, bool) {
    let mut parent = ctx.nodes().parent_node(node.id());
    let mut is_parenthesized = false;
    while matches!(parent.kind(), AstKind::TSParenthesizedType(_)) {
        parent = ctx.nodes().parent_node(parent.id());
        is_parenthesized = true;
    }
    (parent, is_parenthesized)
}

/// Text of a type in a message, which names only simple ones.
fn message_type<'a>(node: &TSType<'a>, ctx: &LintContext<'a>) -> &'a str {
    if is_simple_type(node) { ctx.source_range(node.without_parenthesized().span()) } else { "T" }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires array types to be written as `T[]` or as `Array<T>`.
    ///
    /// ### Why is this bad?
    ///
    /// Two ways to write one type make code harder to read.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// const x: Array<string> = ["a"];
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// const x: string[] = ["a"];
    /// ```
    ArrayType,
    typescript,
    style,
    fix,
    config = Config,
    version = "1.100.0",
    short_description = "Require consistently using either `T[]` or `Array<T>` for arrays.",
);

impl Rule for ArrayType {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(config.into_inner()))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            AstKind::TSArrayType(array) => {
                let (parent, _) = type_parent(node, ctx);
                let readonly = match parent.kind() {
                    AstKind::TSTypeOperator(operator)
                        if operator.operator == TSTypeOperatorOperator::Readonly =>
                    {
                        Some(operator.span)
                    }
                    _ => None,
                };
                let is_readonly = readonly.is_some();
                let style = self.style(is_readonly);
                let element = &array.element_type;
                if style == Style::Array || style == Style::ArraySimple && is_simple_type(element) {
                    return;
                }
                let error = readonly.unwrap_or(array.span);
                let (class, prefix) =
                    if is_readonly { ("ReadonlyArray", "readonly ") } else { ("Array", "") };
                let name = message_type(element, ctx);
                let scope = if style == Style::Generic { "" } else { " for non-simple types" };
                let diagnostic = OxcDiagnostic::warn(format!(
                    "Array type using '{prefix}{name}[]' is forbidden{scope}. Use \
                     '{class}<{name}>' instead."
                ))
                .with_label(error);
                ctx.diagnostic_with_fix(diagnostic, |fixer| {
                    let element = ctx.source_range(element.without_parenthesized().span());
                    fixer.replace(error, format!("{class}<{element}>"))
                });
            }
            AstKind::TSTypeReference(reference) => self.check_reference(node, reference, ctx),
            _ => {}
        }
    }
}

impl ArrayType {
    /// The configured form for a type, which `default` and `readonly` pick between.
    fn style(&self, is_readonly: bool) -> Style {
        if is_readonly { self.0.readonly.unwrap_or(self.0.default) } else { self.0.default }
    }

    /// Reports `Array<T>`, `ReadonlyArray<T>` and `Readonly<T[]>`.
    fn check_reference<'a>(
        &self,
        node: &AstNode<'a>,
        reference: &TSTypeReference<'a>,
        ctx: &LintContext<'a>,
    ) {
        let TSTypeName::IdentifierReference(type_name) = &reference.type_name else { return };
        let name = type_name.name.as_str();
        if !matches!(name, "Array" | "ReadonlyArray" | "Readonly") {
            return;
        }
        let params = reference.type_arguments.as_ref().map(|arguments| &arguments.params);
        let is_readonly_generic = name == "Readonly"
            && params.and_then(|params| params.first()).is_some_and(|first| {
                matches!(first.without_parenthesized(), TSType::TSArrayType(_))
            });
        if name == "Readonly" && !is_readonly_generic {
            return;
        }
        let is_readonly = name == "ReadonlyArray" || is_readonly_generic;
        let style = self.style(is_readonly);
        if style == Style::Generic {
            return;
        }
        let Some(params) = params else { return };
        if params.len() != 1 || style == Style::ArraySimple && !is_simple_type(&params[0]) {
            return;
        }
        // A name declared in the file means another type
        let scopes = ctx.scope_manager();
        if is_declared_below_global(scopes, scopes.scope_of(node.id(), ctx), name) {
            return;
        }

        let element = params[0].without_parenthesized();
        let type_parens = needs_parentheses(element);
        let (parent, is_parenthesized) = type_parent(node, ctx);
        let parent_parens = is_readonly
            && !is_parenthesized
            && match parent.kind() {
                AstKind::TSArrayType(_) => true,
                AstKind::TSIndexedAccessType(access) => access.object_type.span() == reference.span,
                _ => false,
            };
        let prefix = if is_readonly { "readonly " } else { "" };
        let class = if is_readonly { name } else { "Array" };
        let type_text = message_type(element, ctx);
        let forbidden = if style == Style::Array { "" } else { " for simple types" };
        // `Readonly<T[]>` shows the array already
        let brackets = if is_readonly_generic { "" } else { "[]" };
        let diagnostic = OxcDiagnostic::warn(format!(
            "Array type using '{class}<{type_text}>' is forbidden{forbidden}. Use \
             '{prefix}{type_text}{brackets}' instead."
        ))
        .with_label(reference.span);
        ctx.diagnostic_with_fix(diagnostic, |fixer| {
            let text = ctx.source_range(element.span());
            let (open, close) = if type_parens { ("(", ")") } else { ("", "") };
            let (outer_open, outer_close) = if parent_parens { ("(", ")") } else { ("", "") };
            fixer.replace(
                reference.span,
                format!("{outer_open}{prefix}{open}{text}{close}{brackets}{outer_close}"),
            )
        });
    }
}

/// Whether a scope below the global one declares a name, as seen from `scope`.
fn is_declared_below_global(
    scopes: &ScopeManager,
    scope: crate::eslint_parity::utils::scope_manager::ScopeIndex,
    name: &str,
) -> bool {
    std::iter::successors(Some(scope), |&scope| scopes.scopes[scope].upper)
        .filter(|&scope| scopes.scopes[scope].upper.is_some())
        .any(|scope| scopes.variable_in(scope, name).is_some())
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<ArrayType>();
}
