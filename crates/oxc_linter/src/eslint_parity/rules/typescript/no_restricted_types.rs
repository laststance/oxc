use rustc_hash::FxHashMap;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::source_code::is_whitespace,
    fixer::RuleFixer,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct NoRestrictedTypes(Box<FxHashMap<String, Ban>>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default)]
struct Config {
    /// Types to ban, each written as it appears in code. Spaces do not count.
    types: serde_json::Map<String, serde_json::Value>,
}

/// What to do with one banned type.
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
enum Ban {
    Banned(bool),
    Message(String),
    Detailed {
        #[serde(rename = "fixWith")]
        fix_with: Option<String>,
        message: Option<String>,
        #[serde(default)]
        suggest: Vec<String>,
    },
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows the types that the config lists.
    ///
    /// ### Why is this bad?
    ///
    /// A project may want one name for a type, or none of some types at all.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule with `{ "types": { "Foo": "Use Bar." } }`:
    /// ```ts
    /// let value: Foo;
    /// ```
    ///
    /// Examples of **correct** code for this rule with the same options:
    /// ```ts
    /// let value: Bar;
    /// ```
    NoRestrictedTypes,
    typescript,
    restriction,
    fix_suggestion,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow certain types.",
);

fn without_spaces(text: &str) -> String {
    text.chars().filter(|char| !is_whitespace(*char)).collect()
}

impl Rule for NoRestrictedTypes {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        let config = serde_json::from_value::<DefaultRuleConfig<Config>>(value)?.into_inner();
        config
            .types
            .into_iter()
            .map(|(name, ban)| Ok((without_spaces(&name), serde_json::from_value(ban)?)))
            .collect::<Result<_, _>>()
            .map(|types| Self(Box::new(types)))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        if self.0.is_empty() {
            return;
        }
        let keyword = match node.kind() {
            AstKind::TSBigIntKeyword(_) => "bigint",
            AstKind::TSBooleanKeyword(_) => "boolean",
            AstKind::TSNeverKeyword(_) => "never",
            AstKind::TSNullKeyword(_) => "null",
            AstKind::TSNumberKeyword(_) => "number",
            AstKind::TSObjectKeyword(_) => "object",
            AstKind::TSStringKeyword(_) => "string",
            AstKind::TSSymbolKeyword(_) => "symbol",
            AstKind::TSUndefinedKeyword(_) => "undefined",
            AstKind::TSUnknownKeyword(_) => "unknown",
            AstKind::TSVoidKeyword(_) => "void",
            AstKind::TSClassImplements(implements) => {
                self.check(ctx, implements.expression.span());
                if implements.type_arguments.is_some() {
                    self.check(ctx, implements.span);
                }
                return;
            }
            AstKind::TSInterfaceHeritage(heritage) => {
                self.check(ctx, heritage.type_name.span());
                if heritage.type_arguments.is_some() {
                    self.check(ctx, heritage.span);
                }
                return;
            }
            AstKind::TSTypeReference(reference) => {
                self.check(ctx, reference.type_name.span());
                if reference.type_arguments.is_some() {
                    self.check(ctx, reference.span);
                }
                return;
            }
            AstKind::TSTupleType(tuple) if tuple.element_types.is_empty() => {
                return self.check(ctx, tuple.span);
            }
            AstKind::TSTypeLiteral(literal) if literal.members.is_empty() => {
                return self.check(ctx, literal.span);
            }
            _ => return,
        };
        self.report(ctx, node.span(), keyword);
    }
}

impl NoRestrictedTypes {
    /// Reports the node if its text, without spaces, is banned.
    fn check(&self, ctx: &LintContext, span: Span) {
        self.report(ctx, span, &without_spaces(ctx.source_range(span)));
    }

    fn report(&self, ctx: &LintContext, span: Span, name: &str) {
        let Some(ban) = self.0.get(name) else { return };
        let (message, fix_with, suggest) = match ban {
            Ban::Banned(false) => return,
            Ban::Banned(true) => (None, None, &[][..]),
            Ban::Message(message) => (Some(message), None, &[][..]),
            Ban::Detailed { fix_with, message, suggest } => {
                (message.as_ref(), fix_with.as_ref(), suggest.as_slice())
            }
        };
        let custom = message
            .filter(|message| !message.is_empty())
            .map_or_else(String::new, |message| format!(" {message}"));
        let diagnostic =
            OxcDiagnostic::warn(format!("Don't use `{name}` as a type.{custom}")).with_label(span);
        let fix = RuleFixer::new(FixKind::Fix, ctx);
        let suggestion = RuleFixer::new(FixKind::Suggestion, ctx);
        let fixes = fix_with
            .filter(|text| !text.is_empty())
            .map(|text| fix.replace(span, text.clone()).with_message("Replace the type"))
            .into_iter()
            .chain(suggest.iter().map(|replacement| {
                suggestion
                    .replace(span, replacement.clone())
                    .with_message(format!("Replace `{name}` with `{replacement}`."))
            }));
        ctx.diagnostic_with_suggestions(diagnostic, fixes);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoRestrictedTypes>();
}
