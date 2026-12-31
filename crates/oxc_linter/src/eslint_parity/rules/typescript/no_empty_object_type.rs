use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{ecma_regex::EcmaRegex, scope_manager::DefinitionKind},
    fixer::{RuleFix, RuleFixer},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct NoEmptyObjectType(Box<Settings>);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
enum AllowInterfaces {
    Always,
    #[default]
    Never,
    WithSingleExtends,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum AllowObjectTypes {
    Always,
    #[default]
    Never,
}

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
#[expect(clippy::struct_field_names, reason = "the original names every option `allow…`")]
pub struct Config {
    allow_interfaces: AllowInterfaces,
    allow_object_types: AllowObjectTypes,
    /// A regular expression for names of interfaces and type aliases that may be empty.
    allow_with_name: Option<String>,
}

#[derive(Debug, Default, Clone)]
#[expect(clippy::struct_field_names, reason = "the original names every option `allow…`")]
struct Settings {
    allow_interfaces: AllowInterfaces,
    allow_object_types: AllowObjectTypes,
    allow_with_name: Option<EcmaRegex>,
}

const REPLACEMENTS: [&str; 2] = ["object", "unknown"];

/// The message about an empty type, which ends with what to write instead.
fn empty_message(what: &str, option: &str) -> String {
    format!(
        "{what} allows any non-nullish value, including literals like `0` and `\"\"`.\n\
         - If that's what you want, disable this lint rule with an inline comment or configure the \
         '{option}' rule option.\n\
         - If you want a type meaning \"any object\", you probably want `object` instead.\n\
         - If you want a type meaning \"any value\", you probably want `unknown` instead."
    )
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows the type `{}` and empty interfaces.
    ///
    /// ### Why is this bad?
    ///
    /// `{}` allows any value but `null` and `undefined`, not only objects without properties.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// let value: {};
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// let value: object;
    /// ```
    NoEmptyObjectType,
    typescript,
    restriction,
    suggestion,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow accidentally using the empty object type.",
);

impl Rule for NoEmptyObjectType {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        let config = serde_json::from_value::<DefaultRuleConfig<Config>>(value)?.into_inner();
        let allow_with_name = config
            .allow_with_name
            .filter(|pattern| !pattern.is_empty())
            .map(|pattern| EcmaRegex::new(&pattern, "u").map_err(serde::de::Error::custom))
            .transpose()?;
        Ok(Self(Box::new(Settings {
            allow_interfaces: config.allow_interfaces,
            allow_object_types: config.allow_object_types,
            allow_with_name,
        })))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            AstKind::TSInterfaceDeclaration(_) => self.check_interface(node, ctx),
            AstKind::TSTypeLiteral(literal) => {
                self.check_literal(node, literal.span, literal.members.is_empty(), ctx);
            }
            _ => {}
        }
    }
}

impl NoEmptyObjectType {
    /// Whether `allowWithName` allows an empty type of this name.
    fn is_allowed_name(&self, name: &str) -> bool {
        self.0.allow_with_name.as_ref().is_some_and(|pattern| pattern.is_match(name))
    }

    /// Reports an interface without members.
    fn check_interface<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::TSInterfaceDeclaration(interface) = node.kind() else { return };
        if self.0.allow_interfaces == AllowInterfaces::Always
            || self.is_allowed_name(&interface.id.name)
            || !interface.body.body.is_empty()
            || interface.extends.len() > 1
            || interface.extends.len() == 1
                && self.0.allow_interfaces == AllowInterfaces::WithSingleExtends
        {
            return;
        }
        let scopes = ctx.scope_manager();
        let scope = scopes.scope_of(node.id(), ctx);
        let merges =
            scopes.variable_in(scope, interface.id.name.as_str()).is_some_and(|variable| {
                scopes.variables[variable].defs.iter().any(|def| {
                    def.node != node.id()
                        && match ctx.nodes().kind(def.node) {
                            AstKind::Class(class) => class.is_declaration(),
                            AstKind::TSInterfaceDeclaration(_) => def.kind == DefinitionKind::Type,
                            _ => false,
                        }
                })
            });
        let is_suggested = !merges
            && !matches!(ctx.nodes().parent_kind(node.id()), AstKind::ExportDefaultDeclaration(_));
        let id = interface.id.span;
        let heritage = interface.extends.first();
        let message = match heritage {
            None => empty_message("An empty interface declaration", "allowInterfaces"),
            Some(_) => {
                "An interface declaring no members is equivalent to its supertype.".to_string()
            }
        };
        let diagnostic = OxcDiagnostic::warn(message).with_label(id);
        if !is_suggested {
            ctx.diagnostic(diagnostic);
            return;
        }
        let type_parameters = interface
            .type_parameters
            .as_ref()
            .map_or("", |parameters| ctx.source_range(parameters.span));
        let name = ctx.source_range(id);
        let replace = |value: &str, message: String| -> RuleFix {
            RuleFixer::new(crate::fixer::FixKind::Suggestion, ctx)
                .replace(interface.span, format!("type {name}{type_parameters} = {value}"))
                .with_message(message)
        };
        let suggestions: Vec<RuleFix> = match heritage {
            None => REPLACEMENTS
                .iter()
                .map(|replacement| {
                    replace(replacement, format!("Replace empty interface with `{replacement}`."))
                })
                .collect(),
            Some(heritage) => vec![replace(
                ctx.source_range(heritage.span),
                "Replace empty interface with a type alias.".to_string(),
            )],
        };
        ctx.diagnostic_with_suggestions(diagnostic, suggestions);
    }

    /// Reports `{}` as a type.
    fn check_literal<'a>(
        &self,
        node: &AstNode<'a>,
        span: Span,
        is_empty: bool,
        ctx: &LintContext<'a>,
    ) {
        if self.0.allow_object_types == AllowObjectTypes::Always || !is_empty {
            return;
        }
        let mut parent = ctx.nodes().parent_node(node.id());
        while matches!(parent.kind(), AstKind::TSParenthesizedType(_)) {
            parent = ctx.nodes().parent_node(parent.id());
        }
        match parent.kind() {
            AstKind::TSIntersectionType(_) => return,
            AstKind::TSTypeAliasDeclaration(alias) if self.is_allowed_name(&alias.id.name) => {
                return;
            }
            _ => {}
        }
        let fixer = RuleFixer::new(crate::fixer::FixKind::Suggestion, ctx);
        let suggestions = REPLACEMENTS.map(|replacement| {
            fixer
                .replace(span, replacement)
                .with_message(format!("Replace `{{}}` with `{replacement}`."))
        });
        let message = empty_message("The `{}` (\"empty object\") type", "allowObjectTypes");
        ctx.diagnostic_with_suggestions(OxcDiagnostic::warn(message).with_label(span), suggestions);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoEmptyObjectType>();
}
