use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{MethodDefinitionType, PropertyDefinitionType, PropertyKey},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Kind;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    rule::{Rule, TupleRuleConfig},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct ComputedPropertySpacing(Box<Config>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default)]
pub struct Config(Mode, Options);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Mode {
    /// Require a space inside the brackets.
    Always,
    /// Disallow spaces inside the brackets.
    #[default]
    Never,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
struct Options {
    /// Also check computed names of class members.
    enforce_for_class_members: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self { enforce_for_class_members: true }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires or disallows spaces inside the brackets of computed properties.
    ///
    /// ### Why is this bad?
    ///
    /// Mixed spacing inside brackets makes code look uneven.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// <!-- oxfmt-ignore-start -->
    /// ```js
    /// object[ key ];
    /// ```
    /// <!-- oxfmt-ignore-end -->
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// object[key];
    /// ```
    ComputedPropertySpacing,
    eslint,
    style,
    tokens,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Enforce consistent spacing inside computed property brackets.",
);

impl Rule for ComputedPropertySpacing {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<TupleRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let computed = |key: &PropertyKey| key.is_computed().then(|| key.span());
        let for_members = self.0.1.enforce_for_class_members;
        // The part of the node that sits inside the brackets
        let property = match node.kind() {
            AstKind::ComputedMemberExpression(member) => Some(member.expression.span()),
            AstKind::ObjectProperty(property) => computed(&property.key),
            AstKind::ObjectMethodProperty(property) => computed(&property.key),
            AstKind::BindingProperty(property) => computed(&property.key),
            AstKind::AssignmentTargetPropertyProperty(property) => computed(&property.name),
            AstKind::PropertyDefinition(property)
                if for_members && property.r#type == PropertyDefinitionType::PropertyDefinition =>
            {
                computed(&property.key)
            }
            AstKind::MethodDefinition(method)
                if for_members && method.r#type == MethodDefinitionType::MethodDefinition =>
            {
                computed(&method.key)
            }
            _ => return,
        };
        let Some(property) = property else { return };
        self.check(node.kind().span(), property, ctx);
    }
}

impl ComputedPropertySpacing {
    fn check(&self, node: Span, property: Span, ctx: &LintContext) {
        let spaced = self.0.0 == Mode::Always;
        let source_code = ctx.source_code();
        let (Some(open), Some(close)) = (
            source_code.token_before_of(property.start, Kind::LBrack),
            source_code.token_after_of(property.end, Kind::RBrack),
        ) else {
            return;
        };
        if close.end() > node.end {
            return;
        }
        let (Some(first), Some(last)) = (
            source_code.token_or_comment_after(open.end()),
            source_code.token_or_comment_before(close.start()),
        ) else {
            return;
        };

        if source_code.is_same_line(open.end(), first.start) {
            let has_space = source_code.is_space_between(open.end(), first.start);
            if spaced && !has_space {
                ctx.diagnostic_with_fix(
                    OxcDiagnostic::warn("A space is required after '['.").with_label(open.span()),
                    |fixer| fixer.replace(Span::empty(open.end()), " "),
                );
            } else if !spaced && has_space {
                let gap = Span::new(open.end(), first.start);
                ctx.diagnostic_with_fix(
                    OxcDiagnostic::warn("There should be no space after '['.").with_label(gap),
                    |fixer| fixer.delete_range(gap),
                );
            }
        }

        if source_code.is_same_line(last.end, close.start()) {
            let has_space = source_code.is_space_between(last.end, close.start());
            if spaced && !has_space {
                ctx.diagnostic_with_fix(
                    OxcDiagnostic::warn("A space is required before ']'.").with_label(close.span()),
                    |fixer| fixer.replace(Span::empty(close.start()), " "),
                );
            } else if !spaced && has_space {
                let gap = Span::new(last.end, close.start());
                ctx.diagnostic_with_fix(
                    OxcDiagnostic::warn("There should be no space before ']'.").with_label(gap),
                    |fixer| fixer.delete_range(gap),
                );
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<ComputedPropertySpacing>();
}
