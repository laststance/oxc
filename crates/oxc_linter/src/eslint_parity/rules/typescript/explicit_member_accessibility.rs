use rustc_hash::FxHashSet;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{Decorator, FormalParameter, MethodDefinitionKind, PropertyKey, TSAccessibility},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Token;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::typescript_a::name_from_member,
    fixer::RuleFixer,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct ExplicitMemberAccessibility(Box<Config>);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
enum Level {
    /// Every member has a modifier.
    Explicit,
    /// No member says `public`.
    NoPublic,
    /// The members are not checked.
    Off,
}

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct Overrides {
    accessors: Option<Level>,
    constructors: Option<Level>,
    methods: Option<Level>,
    parameter_properties: Option<Level>,
    properties: Option<Level>,
}

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Config {
    accessibility: Option<Level>,
    ignored_method_names: FxHashSet<String>,
    overrides: Overrides,
}

/// Where a report about a member points: from its first modifier to the end of its key.
fn member_head<'a>(
    span: Span,
    decorators: &[Decorator<'a>],
    key: &PropertyKey<'a>,
    ctx: &LintContext<'a>,
) -> Span {
    let source_code = ctx.source_code();
    let start = after_decorators(span, decorators, ctx);
    let key_span =
        key.as_expression().map_or_else(|| key.span(), |key| key.without_parentheses().span());
    let end = if key.is_computed() {
        source_code
            .find_token_after(key_span.end, |token| source_code.value(token) == "]")
            .map_or(key_span.end, Token::end)
    } else {
        key_span.end
    };
    Span::new(start, end)
}

/// Start of a member behind its decorators.
fn after_decorators(span: Span, decorators: &[Decorator], ctx: &LintContext) -> u32 {
    decorators
        .last()
        .and_then(|decorator| ctx.source_code().token_after(decorator.span.end))
        .map_or(span.start, Token::start)
}

/// Offers the three modifiers in front of a member.
fn report_missing<'a>(
    diagnostic: OxcDiagnostic,
    span: Span,
    decorators: &[Decorator<'a>],
    ctx: &LintContext<'a>,
) {
    let at = after_decorators(span, decorators, ctx);
    let fixer = RuleFixer::new(crate::fixer::FixKind::Suggestion, ctx);
    let suggestions = ["public", "private", "protected"].map(|modifier| {
        fixer
            .insert_text_before(&Span::empty(at), format!("{modifier} "))
            .with_message(format!("Add '{modifier}' accessibility modifier"))
    });
    ctx.diagnostic_with_suggestions(diagnostic, suggestions);
}

/// Reports the `public` of a member, and removes it.
///
/// A decorator can have the same name, as in `@public public foo() {}`.
fn report_public(member: Span, decorators: &[Decorator<'_>], message: String, ctx: &LintContext) {
    let source_code = ctx.source_code();
    let tokens = source_code.tokens_in(member);
    let is_modifier = |token: &&Token| {
        source_code.value(token) == "public"
            && !decorators.iter().any(|decorator| decorator.span.contains_inclusive(token.span()))
    };
    let Some(keyword) = tokens.iter().find(is_modifier) else { return };
    let diagnostic = OxcDiagnostic::warn(message).with_label(keyword.span());
    ctx.diagnostic_with_fix(diagnostic, |fixer| {
        // Up to a comment or the next token, whichever comes first
        let end = source_code
            .token_or_comment_after(keyword.end())
            .map_or(keyword.end(), |next| next.start);
        fixer.delete_range(Span::new(keyword.start(), end))
    });
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires or forbids accessibility modifiers on class members.
    ///
    /// ### Why is this bad?
    ///
    /// A mix of members with and without modifiers leaves the reader to guess what is public.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// class A {
    ///   foo() {}
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// class A {
    ///   public foo() {}
    /// }
    /// ```
    ExplicitMemberAccessibility,
    typescript,
    restriction,
    tokens,
    fix_suggestion,
    config = Config,
    version = "1.100.0",
    short_description = "Require explicit accessibility modifiers on class properties and methods.",
);

impl Rule for ExplicitMemberAccessibility {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let base = self.0.accessibility.unwrap_or(Level::Explicit);
        let overrides = &self.0.overrides;
        match node.kind() {
            AstKind::MethodDefinition(method) => {
                if matches!(method.key, PropertyKey::PrivateIdentifier(_)) {
                    return;
                }
                let (level, kind) = match method.kind {
                    MethodDefinitionKind::Method => (overrides.methods, "method definition"),
                    MethodDefinitionKind::Constructor => {
                        (overrides.constructors, "method definition")
                    }
                    MethodDefinitionKind::Get => (overrides.accessors, "get property accessor"),
                    MethodDefinitionKind::Set => (overrides.accessors, "set property accessor"),
                };
                let level = level.unwrap_or(base);
                if level == Level::Off {
                    return;
                }
                let name = name_from_member(&method.key, ctx).0;
                if self.0.ignored_method_names.contains(name.as_ref()) {
                    return;
                }
                check_member(
                    level,
                    method.accessibility,
                    (method.span, &method.decorators, &method.key),
                    &format!("{kind} {name}"),
                    ctx,
                );
            }
            AstKind::PropertyDefinition(property) => {
                self.check_property(
                    property.accessibility,
                    (property.span, &property.decorators, &property.key),
                    ctx,
                );
            }
            AstKind::AccessorProperty(property) => {
                self.check_property(
                    property.accessibility,
                    (property.span, &property.decorators, &property.key),
                    ctx,
                );
            }
            AstKind::FormalParameter(parameter) => {
                check_parameter(parameter, overrides.parameter_properties.unwrap_or(base), ctx);
            }
            _ => {}
        }
    }
}

impl ExplicitMemberAccessibility {
    /// Checks a field or an `accessor`. Both kinds of member call it.
    fn check_property<'a>(
        &self,
        accessibility: Option<TSAccessibility>,
        member: (Span, &[Decorator<'a>], &PropertyKey<'a>),
        ctx: &LintContext<'a>,
    ) {
        let (_, _, key) = member;
        if matches!(key, PropertyKey::PrivateIdentifier(_)) {
            return;
        }
        let level = self.0.overrides.properties.or(self.0.accessibility).unwrap_or(Level::Explicit);
        let name = name_from_member(key, ctx).0;
        check_member(level, accessibility, member, &format!("class property {name}"), ctx);
    }
}

/// Reports a method or a field whose modifier is not what the level asks.
///
/// @param `what` - Kind and name of the member, as the message words them.
fn check_member<'a>(
    level: Level,
    accessibility: Option<TSAccessibility>,
    (span, decorators, key): (Span, &[Decorator<'a>], &PropertyKey<'a>),
    what: &str,
    ctx: &LintContext<'a>,
) {
    match level {
        Level::NoPublic if accessibility == Some(TSAccessibility::Public) => {
            report_public(
                span,
                decorators,
                format!("Public accessibility modifier on {what}."),
                ctx,
            );
        }
        Level::Explicit if accessibility.is_none() => {
            let diagnostic =
                OxcDiagnostic::warn(format!("Missing accessibility modifier on {what}."))
                    .with_label(member_head(span, decorators, key, ctx));
            report_missing(diagnostic, span, decorators, ctx);
        }
        _ => {}
    }
}

/// Checks a constructor parameter that declares a field.
fn check_parameter<'a>(parameter: &FormalParameter<'a>, level: Level, ctx: &LintContext<'a>) {
    if parameter.accessibility.is_none() && !parameter.readonly && !parameter.r#override {
        return;
    }
    let Some(name) = parameter.pattern.get_binding_identifier() else { return };
    let what = format!("parameter property {}", name.name);
    match level {
        Level::Explicit if parameter.accessibility.is_none() => {
            // The original counts the length of the name from the start of the parameter
            let length = name.name.encode_utf16().count();
            let end = ctx.source_code().offset_after(name.span.start, length);
            let start = after_decorators(parameter.span, &parameter.decorators, ctx);
            let diagnostic =
                OxcDiagnostic::warn(format!("Missing accessibility modifier on {what}."))
                    .with_label(Span::new(start, end));
            report_missing(diagnostic, parameter.span, &parameter.decorators, ctx);
        }
        Level::NoPublic
            if parameter.accessibility == Some(TSAccessibility::Public) && parameter.readonly =>
        {
            report_public(
                parameter.span,
                &parameter.decorators,
                format!("Public accessibility modifier on {what}."),
                ctx,
            );
        }
        _ => {}
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<ExplicitMemberAccessibility>();
}
