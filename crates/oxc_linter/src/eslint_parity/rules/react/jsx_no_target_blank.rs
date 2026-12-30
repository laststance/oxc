use cow_utils::CowUtils;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{
        Expression, JSXAttribute, JSXAttributeItem, JSXAttributeName, JSXAttributeValue,
        JSXElementName,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::Semantic;
use oxc_span::GetSpan;
use oxc_str::Ident;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        js_text::{js_text, jsx_attribute_text},
        react_jsx::{form_components, link_components},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct JsxNoTargetBlank(Box<Config>);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum DynamicLinks {
    #[default]
    Always,
    Never,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
struct Config {
    /// Accept `rel="noopener"`, which keeps the referrer.
    allow_referrer: bool,
    /// Whether a URL from an expression counts as external.
    enforce_dynamic_links: DynamicLinks,
    /// Treat a spread as something that may set the URL or remove `rel`.
    warn_on_spread_attributes: bool,
    links: bool,
    /// Check forms too.
    forms: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            allow_referrer: false,
            enforce_dynamic_links: DynamicLinks::Always,
            warn_on_spread_attributes: false,
            links: true,
            forms: false,
        }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `target="_blank"` on an external link without `rel="noreferrer"`.
    ///
    /// ### Why is this bad?
    ///
    /// In older browsers the new page can change the page that opened it.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <a target="_blank" href="https://example.com/">Go</a>;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <a target="_blank" rel="noreferrer" href="https://example.com/">Go</a>;
    /// ```
    JsxNoTargetBlank,
    react,
    correctness,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow `target=\"_blank\"` without `rel=\"noreferrer\"`.",
);

/// The last attribute that `filter` accepts, with its index. Spreads never are.
fn find_last<'b, 'a>(
    attributes: &'b [JSXAttributeItem<'a>],
    filter: impl Fn(&JSXAttribute<'a>) -> bool,
) -> Option<(usize, &'b JSXAttribute<'a>)> {
    attributes.iter().enumerate().rev().find_map(|(index, item)| match item {
        JSXAttributeItem::Attribute(attribute) if filter(attribute) => Some((index, &**attribute)),
        _ => None,
    })
}

fn is_named(attribute: &JSXAttribute, name: &str) -> bool {
    matches!(&attribute.name, JSXAttributeName::Identifier(identifier) if identifier.name == name)
}

/// A string that is written as an attribute value or as an expression.
fn is_blank_target(text: &str) -> bool {
    text.cow_to_lowercase() == "_blank"
}

fn string_of<'b>(expression: &'b Expression) -> Option<&'b str> {
    match expression.without_parentheses() {
        Expression::StringLiteral(literal) => literal.value.as_str(),
        _ => None,
    }
}

/// `attributeValuePossiblyBlank`.
fn may_be_blank(attribute: Option<&JSXAttribute>, semantic: &Semantic) -> bool {
    match attribute.and_then(|attribute| attribute.value.as_ref()) {
        Some(JSXAttributeValue::StringLiteral(literal)) => {
            is_blank_target(&jsx_attribute_text(literal, semantic))
        }
        Some(JSXAttributeValue::ExpressionContainer(container)) => {
            match container.expression.as_expression().map(Expression::without_parentheses) {
                Some(Expression::ConditionalExpression(conditional)) => {
                    string_of(&conditional.alternate).is_some_and(is_blank_target)
                        || string_of(&conditional.consequent).is_some_and(is_blank_target)
                }
                Some(expression) => string_of(expression).is_some_and(is_blank_target),
                None => false,
            }
        }
        _ => false,
    }
}

/// Whether a URL names a scheme or a host. `/^(?:\w+:|\/\/)/`.
fn is_external(url: &str) -> bool {
    let word = url.find(|char: char| !char.is_ascii_alphanumeric() && char != '_');
    url.starts_with("//") || word.is_some_and(|end| end > 0 && url[end..].starts_with(':'))
}

/// One value that `rel` can take, as far as the original reads it.
type Rel = Option<String>;

/// What the check of one tag reads.
struct Tag<'b, 'a> {
    attributes: &'b [JSXAttributeItem<'a>],
    /// Index of the last spread.
    spread: Option<usize>,
    semantic: &'b Semantic<'a>,
}

impl<'a> Tag<'_, 'a> {
    /// `hasExternalLink` for one of the given attributes.
    fn has_external_link(&self, names: &[String], warn_on_spread: bool) -> bool {
        let link = find_last(self.attributes, |attribute| {
            names.iter().any(|name| is_named(attribute, name))
        });
        let is_external_link = link.is_some_and(|(_, attribute)| {
            matches!(
                &attribute.value,
                Some(JSXAttributeValue::StringLiteral(url))
                    if is_external(&jsx_attribute_text(url, self.semantic))
            )
        });
        // A spread after the last link may hold one
        let index = link.map(|(index, _)| index);
        is_external_link
            || (warn_on_spread && self.spread.is_some_and(|spread| index < Some(spread)))
    }

    /// `hasDynamicLink`.
    fn has_dynamic_link(&self, names: &[String]) -> bool {
        find_last(self.attributes, |attribute| {
            names.iter().any(|name| is_named(attribute, name))
                && matches!(attribute.value, Some(JSXAttributeValue::ExpressionContainer(_)))
        })
        .is_some()
    }

    /// `getStringFromValue` for `rel`: the values that it may have.
    fn rel_values(
        rel: &JSXAttribute<'a>,
        target: Option<&JSXAttribute<'a>>,
        semantic: &Semantic<'a>,
    ) -> Vec<Rel> {
        let owned = |expression: &Expression| string_of(expression).map(str::to_string);
        match &rel.value {
            Some(JSXAttributeValue::StringLiteral(literal)) => {
                vec![Some(jsx_attribute_text(literal, semantic).into_owned())]
            }
            Some(JSXAttributeValue::ExpressionContainer(container)) => {
                match container.expression.as_expression().map(Expression::without_parentheses) {
                    Some(Expression::TemplateLiteral(template)) => {
                        vec![template.quasis.first().and_then(|quasi| {
                            quasi.value.cooked.map(|cooked| js_text(cooked).into_owned())
                        })]
                    }
                    Some(Expression::ConditionalExpression(conditional)) => {
                        let values =
                            [owned(&conditional.consequent), owned(&conditional.alternate)];
                        // The same test in `target` picks the branch that matters
                        if let Some(JSXAttributeValue::ExpressionContainer(target)) =
                            target.and_then(|target| target.value.as_ref())
                            && let Some(Expression::ConditionalExpression(other)) = target
                                .expression
                                .as_expression()
                                .map(Expression::without_parentheses)
                        {
                            fn test_name<'a>(test: &Expression<'a>) -> Option<Ident<'a>> {
                                match test.without_parentheses() {
                                    Expression::Identifier(name) => Some(name.name),
                                    _ => None,
                                }
                            }
                            if test_name(&other.test) == test_name(&conditional.test) {
                                let blank =
                                    |branch: &Expression| string_of(branch) == Some("_blank");
                                let picked = if blank(&other.consequent) {
                                    values[0].clone()
                                } else if blank(&other.alternate) {
                                    values[1].clone()
                                } else {
                                    None
                                };
                                return vec![picked];
                            }
                        }
                        values.to_vec()
                    }
                    Some(expression) => vec![owned(expression)],
                    None => vec![None],
                }
            }
            _ => vec![None],
        }
    }

    /// `hasSecureRel`: whether every value of `rel` protects the opener.
    fn has_secure_rel(&self, allow_referrer: bool, warn_on_spread: bool) -> bool {
        let Some((index, rel)) = find_last(self.attributes, |attribute| is_named(attribute, "rel"))
        else {
            return false;
        };
        if warn_on_spread && self.spread.is_some_and(|spread| index < spread) {
            return false;
        }
        let target = find_last(self.attributes, |attribute| is_named(attribute, "target"));
        Self::rel_values(rel, target.map(|(_, target)| target), self.semantic).iter().all(|value| {
            value.as_ref().is_some_and(|value| {
                let value = value.cow_to_lowercase();
                value.split(' ').any(|tag| tag == "noreferrer")
                    || (allow_referrer && value.split(' ').any(|tag| tag == "noopener"))
            })
        })
    }
}

/// `parts = value.split('noreferrer').filter(Boolean)` with `noreferrer` added, in quotes.
fn with_noreferrer(value: &str) -> String {
    let parts = value.split("noreferrer").filter(|part| !part.is_empty()).chain(["noreferrer"]);
    format!("\"{}\"", parts.collect::<Vec<_>>().join(" "))
}

impl Rule for JsxNoTargetBlank {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXOpeningElement(element) = node.kind() else { return };
        let name = match &element.name {
            JSXElementName::Identifier(name) => name.name.as_str(),
            JSXElementName::IdentifierReference(name) => name.name.as_str(),
            JSXElementName::ThisExpression(_) => "this",
            _ => return,
        };
        let config = &*self.0;
        let attributes = &element.attributes;
        let warn_on_spread = config.warn_on_spread_attributes;
        let allow_referrer = config.allow_referrer;
        let target = find_last(attributes, |attribute| is_named(attribute, "target"));
        let spread = attributes
            .iter()
            .rposition(|item| matches!(item, JSXAttributeItem::SpreadAttribute(_)));
        let target_index = target.map(|(index, _)| index);
        // Whether the tag can open a new window at all
        let may_open = || {
            may_be_blank(target.map(|(_, attribute)| attribute), ctx.semantic())
                || (warn_on_spread && spread.is_some())
        };
        let tag = Tag { attributes, spread, semantic: ctx.semantic() };
        let message = if allow_referrer {
            "Using target=\"_blank\" without rel=\"noreferrer\" or rel=\"noopener\" (the former implies the latter and is preferred due to wider support) is a security risk: see https://mathiasbynens.github.io/rel-noopener/#recommendations"
        } else {
            "Using target=\"_blank\" without rel=\"noreferrer\" (which implies rel=\"noopener\") is a security risk in older browsers: see https://mathiasbynens.github.io/rel-noopener/#recommendations"
        };
        let is_dangerous = |names: &[String], warn_on_spread: bool| {
            tag.has_external_link(names, warn_on_spread)
                || (config.enforce_dynamic_links == DynamicLinks::Always
                    && tag.has_dynamic_link(names))
        };

        let links = link_components(ctx, true);
        if let Some(names) = links.get(name) {
            if !may_open() {
                return;
            }
            if is_dangerous(names, warn_on_spread)
                && !tag.has_secure_rel(allow_referrer, warn_on_spread)
            {
                let relation = if allow_referrer { "noopener" } else { "noreferrer" };
                let rel = attributes.iter().find_map(|item| match item {
                    JSXAttributeItem::Attribute(attribute) if is_named(attribute, "rel") => {
                        Some(attribute)
                    }
                    _ => None,
                });
                let diagnostic = OxcDiagnostic::warn(message).with_label(element.span);
                // A spread may override what the fix writes
                let spread_wins =
                    spread.is_some_and(|spread| target_index < Some(spread) || rel.is_none());
                if spread_wins {
                    ctx.diagnostic(diagnostic);
                } else if let Some(rel) = rel {
                    match &rel.value {
                        None => ctx.diagnostic_with_fix(diagnostic, |fixer| {
                            fixer.insert_text_after_range(rel.span, format!("=\"{relation}\""))
                        }),
                        Some(value @ JSXAttributeValue::StringLiteral(literal)) => {
                            let text = with_noreferrer(&jsx_attribute_text(literal, ctx));
                            ctx.diagnostic_with_fix(diagnostic, |fixer| {
                                fixer.replace(value.span(), text)
                            });
                        }
                        Some(value @ JSXAttributeValue::ExpressionContainer(container)) => {
                            let literal = container
                                .expression
                                .as_expression()
                                .map(Expression::without_parentheses)
                                .filter(|expression| {
                                    expression.is_literal()
                                        && !matches!(expression, Expression::TemplateLiteral(_))
                                });
                            match literal {
                                Some(Expression::StringLiteral(literal)) => {
                                    let text = with_noreferrer(&js_text(literal.value));
                                    ctx.diagnostic_with_fix(diagnostic, |fixer| {
                                        fixer.replace(literal.span, text)
                                    });
                                }
                                Some(_) => ctx.diagnostic_with_fix(diagnostic, |fixer| {
                                    fixer.replace(value.span(), "\"noreferrer\"")
                                }),
                                None => ctx.diagnostic(diagnostic),
                            }
                        }
                        Some(_) => ctx.diagnostic(diagnostic),
                    }
                } else if let Some(last) = attributes.last() {
                    ctx.diagnostic_with_fix(diagnostic, |fixer| {
                        fixer.insert_text_after_range(last.span(), format!(" rel=\"{relation}\""))
                    });
                }
            }
        }
        let forms = form_components(ctx);
        if let Some(names) = forms.get(name) {
            if !may_open() {
                return;
            }
            // The original passes only the node here, so no option reaches these two checks
            if config.forms && !tag.has_secure_rel(false, false) && is_dangerous(names, false) {
                ctx.diagnostic(OxcDiagnostic::warn(message).with_label(element.span));
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<JsxNoTargetBlank>();
}
