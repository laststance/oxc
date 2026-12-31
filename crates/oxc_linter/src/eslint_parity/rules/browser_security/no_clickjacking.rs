use lazy_regex::{Lazy, Regex, lazy_regex};
use schemars::JsonSchema;
use serde::Deserialize;
use smallvec::SmallVec;

use cow_utils::CowUtils;
use oxc_ast::{AstKind, ast::*};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};
use oxc_syntax::node::NodeId;

use crate::{
    context::LintContext,
    eslint_parity::{
        source_code::is_whitespace,
        utils::{
            browser_security::{Member, MemberKey, es_parent, identifier, key_name},
            browser_security_csp::{is_fetch_directive_name, parse_policy},
            browser_security_scope::{resolve_initializer, table_element},
            browser_security_sinks::is_input_safe,
            js_text::{is_lower_case_of, js_text, js_trim, literal_value},
            variables::references,
        },
    },
    rule::{DefaultRuleConfig, Rule},
};

const MISSING_BUSTING: &str = "🔒 CWE-1021 OWASP:A05-Injection CVSS:6.5 | No frame-busting code to prevent clickjacking | HIGH\n   Fix: Add frame-busting JavaScript to prevent framing | https://cheatsheetseries.owasp.org/cheatsheets/Clickjacking_Defense_Cheat_Sheet.html";
const UNSAFE_IFRAME: &str = "🔒 CWE-1021 OWASP:A05-Injection CVSS:6.5 | iframe may enable clickjacking attacks | MEDIUM\n   Fix: Add X-Frame-Options or CSP frame-ancestors protection | https://cheatsheetseries.owasp.org/cheatsheets/Clickjacking_Defense_Cheat_Sheet.html";
const TRANSPARENT: &str = "🔒 CWE-1021 OWASP:A05-Injection CVSS:6.5 | Transparent elements may hide clickjacking attacks | MEDIUM\n   Fix: Use frame-busting or CSP protections | https://cheatsheetseries.owasp.org/cheatsheets/Clickjacking_Defense_Cheat_Sheet.html";
const WEAK_PROTECTION: &str = "🔒 CWE-1021 OWASP:A05-Injection CVSS:6.5 | This X-Frame-Options value or Content-Security-Policy does not forbid framing | MEDIUM\n   Fix: Use X-Frame-Options: DENY / SAMEORIGIN, or CSP frame-ancestors 'none' / 'self' | https://cheatsheetseries.owasp.org/cheatsheets/Clickjacking_Defense_Cheat_Sheet.html";
const FRAME_MANIPULATION: &str = "🔒 CWE-1021 OWASP:A05-Injection CVSS:6.5 | Code attempts to manipulate parent frames | LOW\n   Fix: Implement proper frame communication or prevent framing | https://cheatsheetseries.owasp.org/cheatsheets/Clickjacking_Defense_Cheat_Sheet.html";

/// `\s` of a JavaScript regular expression, as a class for the `regex` crate.
macro_rules! space {
    () => {
        r"[\t\n\x0B\x0C\r \u{a0}\u{1680}\u{2000}-\u{200a}\u{2028}\u{2029}\u{202f}\u{205f}\u{3000}\u{feff}]"
    };
}

static FRAME_ANCESTORS: Lazy<Regex> =
    Lazy::new(|| Regex::new(concat!(r"frame-ancestors", space!(), r"+([^;]+)")).unwrap());
static FRAME_OPTIONS_TEXT: Lazy<Regex> = Lazy::new(|| {
    Regex::new(concat!(
        r#"x-frame-options["']?"#,
        space!(),
        r"*[:,=]",
        space!(),
        r#"*["']?"#,
        space!(),
        r"*(deny|sameorigin)(?-u:\b)"
    ))
    .unwrap()
});
static FRAME_OPTIONS_VALUE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(concat!(r"^", space!(), r"*(deny|sameorigin)", space!(), r"*$")).unwrap()
});
/// `property: value` in a piece of CSS.
static DECLARATION: Lazy<Regex> = Lazy::new(|| {
    Regex::new(concat!(r"(?:^|[^a-z-])([a-z-]+)", space!(), r"*:", space!(), r#"*([^;{}"'`\n]*)"#))
        .unwrap()
});
static ORIGIN: Lazy<Regex> = lazy_regex!(r"^([a-zA-Z][a-zA-Z0-9+.-]*:)?//([^/?#]+)");

#[derive(Debug, Default, Clone, Deserialize)]
pub struct NoClickjacking(Box<Config>);

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct Config {
    /// Origins whose frames are safe. `self` and `same-origin` accept relative URLs.
    trusted_sources: Vec<String>,
    /// Require frame-busting code in a document that sets no header.
    require_frame_busting: bool,
    /// Report styles that hide an element over something clickable.
    detect_transparent_overlays: bool,
    /// More comment words that mark code as safe.
    trusted_annotations: Vec<String>,
    /// Ignore every mark of safety.
    strict_mode: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            trusted_sources: ["self", "same-origin"].map(String::from).to_vec(),
            require_frame_busting: true,
            detect_transparent_overlays: true,
            trusted_annotations: Vec::new(),
            strict_mode: false,
        }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports frames of unknown origin, styles that hide them, weak frame headers and
    /// documents without any frame protection.
    ///
    /// ### Why is this bad?
    ///
    /// Another page can lay a hidden frame over its own buttons and steal the user's clicks.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <iframe src="https://ads.acme.io" />;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <iframe src="/help" />;
    /// ```
    NoClickjacking,
    browser_security,
    restriction,
    config = Config,
    version = "1.100.0",
    short_description = "Detect clickjacking risks and missing frame protection.",
);

impl Rule for NoClickjacking {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run_once(&self, ctx: &LintContext<'_>) {
        let config = self.0.as_ref();
        let report = |span: Span, message: &'static str| {
            ctx.diagnostic(OxcDiagnostic::warn(message).with_label(span));
        };
        let is_safe = |node_id: NodeId| {
            !config.strict_mode && is_input_safe(node_id, &config.trusted_annotations, ctx)
        };
        let mut frame_busting = false;
        let mut builds_document = false;
        let mut declares_protection = false;
        let mut weak = Vec::new();
        for node in ctx.nodes().iter() {
            match node.kind() {
                AstKind::IfStatement(statement) => {
                    frame_busting |= is_frame_busting(&statement.test);
                }
                AstKind::JSXElement(element) => {
                    let opening = &element.opening_element;
                    let Some(tag) = tag_name(&opening.name) else { continue };
                    builds_document |= matches!(tag, "html" | "head" | "body");
                    if tag != "iframe" {
                        continue;
                    }
                    let source = frame_source(ctx, opening);
                    if !source.is_empty()
                        && !is_trusted_source(&config.trusted_sources, &source)
                        && !is_safe(node.id())
                    {
                        report(opening.span, UNSAFE_IFRAME);
                    }
                }
                AstKind::StaticMemberExpression(_)
                | AstKind::ComputedMemberExpression(_)
                | AstKind::PrivateFieldExpression(_) => {
                    let Some(member) = Member::of_kind(node.kind()) else { continue };
                    if !is_frame_ref(member.object)
                        || identifier(member.object).is_some_and(|object| object.name == "self")
                        || !member.is_named_one_of(&["location", "top"])
                        || !is_assigned(ctx, node.id())
                    {
                        continue;
                    }
                    if !is_safe(node.id()) && !is_in_frame_busting_guard(ctx, node.id()) {
                        report(node.kind().span(), FRAME_MANIPULATION);
                    }
                }
                AstKind::StringLiteral(literal) => {
                    let value = literal_value(literal, ctx);
                    let in_slot = is_frame_options_value(ctx, node.id());
                    if declares_frame_protection(&value, in_slot) {
                        declares_protection = true;
                    } else if in_slot || permits_framing(&value) {
                        weak.push(literal.span);
                    }
                    if config.detect_transparent_overlays
                        && hides_element(&value)
                        && !is_safe(node.id())
                    {
                        report(literal.span, TRANSPARENT);
                    }
                }
                AstKind::TemplateLiteral(template) => {
                    let text = || {
                        let raw: Vec<_> =
                            template.quasis.iter().map(|quasi| quasi.value.raw.as_str()).collect();
                        raw.join(" ")
                    };
                    if template
                        .quasis
                        .iter()
                        .any(|quasi| declares_frame_protection(&quasi.value.raw, false))
                    {
                        declares_protection = true;
                    } else if permits_framing(&text()) {
                        weak.push(template.span);
                    }
                    if config.detect_transparent_overlays
                        && hides_element(&text())
                        && !is_safe(node.id())
                    {
                        report(template.span, TRANSPARENT);
                    }
                }
                _ => {}
            }
        }
        if config.require_frame_busting && builds_document && !frame_busting && !declares_protection
        {
            report(ctx.nodes().program().span, MISSING_BUSTING);
            return;
        }
        if !declares_protection {
            for span in weak {
                report(span, WEAK_PROTECTION);
            }
        }
    }
}

/// The name of a tag that ESTree has as a `JSXIdentifier`.
fn tag_name<'a>(name: &'a JSXElementName<'a>) -> Option<&'a str> {
    match name {
        JSXElementName::Identifier(name) => Some(name.name.as_str()),
        JSXElementName::IdentifierReference(name) => Some(name.name.as_str()),
        _ => None,
    }
}

/// The `src` of a frame, as far as it can be read. The last `src` wins.
fn frame_source<'a>(ctx: &LintContext<'a>, element: &'a JSXOpeningElement<'a>) -> String {
    let mut source = String::new();
    for item in &element.attributes {
        let JSXAttributeItem::Attribute(attribute) = item else { continue };
        if !matches!(&attribute.name, JSXAttributeName::Identifier(name) if name.name == "src") {
            continue;
        }
        match &attribute.value {
            Some(JSXAttributeValue::StringLiteral(literal)) => {
                source = literal_value(literal, ctx).into_owned();
            }
            Some(JSXAttributeValue::ExpressionContainer(container)) => {
                source = container
                    .expression
                    .as_expression()
                    .and_then(|value| fold_to_string(ctx, value, &mut SmallVec::new()))
                    .unwrap_or_default();
            }
            _ => {}
        }
    }
    source
}

/// A string that is written in the code, through variables and constant tables. Templates do
/// not count.
fn fold_to_string<'a>(
    ctx: &LintContext<'a>,
    expression: &'a Expression<'a>,
    seen: &mut SmallVec<NodeId, 8>,
) -> Option<String> {
    let expression = expression.without_parentheses();
    let next = match expression {
        Expression::StringLiteral(literal) => return Some(js_text(literal.value).into_owned()),
        Expression::Identifier(name) => resolve_initializer(name, ctx)?,
        _ => return fold_to_string(ctx, table_element(expression, seen, ctx)?, seen),
    };
    if seen.contains(&next.node_id()) {
        return None;
    }
    seen.push(next.node_id());
    fold_to_string(ctx, next, seen)
}

fn origin_of(url: &str) -> Option<String> {
    let captures = ORIGIN.captures(url)?;
    let scheme = captures.get(1).map_or("", |scheme| scheme.as_str());
    Some(format!("{}//{}", scheme.cow_to_lowercase(), captures[2].cow_to_lowercase()))
}

fn is_trusted_source(trusted: &[String], source: &str) -> bool {
    trusted.iter().any(|trusted| {
        trusted == source
            || (matches!(trusted.as_str(), "self" | "same-origin")
                && source.starts_with('/')
                && !source.starts_with("//"))
            || origin_of(trusted).is_some_and(|origin| Some(origin) == origin_of(source))
    })
}

/// `top`, `self`, `parent`, `window`, or one of them read from `window`.
fn is_frame_ref<'a>(expression: &'a Expression<'a>) -> bool {
    let is_frame = |name: &str| matches!(name, "top" | "self" | "parent" | "window");
    if let Some(name) = identifier(expression) {
        return is_frame(&name.name);
    }
    Member::of(expression).is_some_and(|member| {
        identifier(member.object).is_some_and(|object| object.name == "window")
            && match member.key {
                MemberKey::Identifier(name) => is_frame(name),
                // `window[top]` counts too
                MemberKey::Computed(key) => identifier(key).is_some_and(|key| is_frame(&key.name)),
                MemberKey::Private(_) => false,
            }
    })
}

/// `top !== self`
fn is_frame_comparison<'a>(test: &'a Expression<'a>) -> bool {
    matches!(test.without_parentheses(), Expression::BinaryExpression(binary)
        if binary.operator.is_equality()
            && is_frame_ref(&binary.left)
            && is_frame_ref(&binary.right))
}

fn reads_frame_location<'a>(expression: &'a Expression<'a>) -> bool {
    if Member::of(expression)
        .is_some_and(|member| member.is_named_one_of(&["location"]) && is_frame_ref(member.object))
    {
        return true;
    }
    match expression.without_parentheses() {
        Expression::BinaryExpression(binary) => {
            reads_frame_location(&binary.left) || reads_frame_location(&binary.right)
        }
        Expression::LogicalExpression(logical) => {
            reads_frame_location(&logical.left) || reads_frame_location(&logical.right)
        }
        Expression::PrivateInExpression(test) => reads_frame_location(&test.right),
        Expression::UnaryExpression(unary) => reads_frame_location(&unary.argument),
        _ => false,
    }
}

fn is_frame_busting<'a>(test: &'a Expression<'a>) -> bool {
    is_frame_comparison(test) || reads_frame_location(test)
}

/// Whether the node is the left side of an assignment.
fn is_assigned(ctx: &LintContext<'_>, node_id: NodeId) -> bool {
    matches!(es_parent(node_id, ctx).kind(), AstKind::AssignmentExpression(assignment)
        if assignment.left.span() == ctx.nodes().kind(node_id).span())
}

/// Whether the node only runs when an `if` found the page inside a frame.
fn is_in_frame_busting_guard(ctx: &LintContext<'_>, node_id: NodeId) -> bool {
    let mut crossed: SmallVec<NodeId, 4> = SmallVec::new();
    let mut current = node_id;
    while !matches!(ctx.nodes().kind(current), AstKind::Program(_)) {
        let parent = es_parent(current, ctx);
        match parent.kind() {
            AstKind::Function(_) | AstKind::ArrowFunctionExpression(_) => crossed.push(parent.id()),
            AstKind::IfStatement(guard) if is_frame_busting(&guard.test) => {
                return crossed.iter().all(|function| runs_only_inside(ctx, *function, guard.span));
            }
            _ => {}
        }
        current = parent.id();
    }
    false
}

/// Whether nothing outside the guard can call the function.
fn runs_only_inside(ctx: &LintContext<'_>, function: NodeId, guard: Span) -> bool {
    let parent = es_parent(function, ctx);
    if matches!(parent.kind(), AstKind::CallExpression(_)) {
        return true;
    }
    let declaration = match (ctx.nodes().kind(function), parent.kind()) {
        (AstKind::Function(it), _) if it.is_declaration() => function,
        (_, AstKind::VariableDeclarator(_)) => parent.id(),
        _ => return false,
    };
    let scopes = ctx.scope_manager();
    scopes.declared_variables(declaration).iter().all(|variable| {
        references(&scopes.variables[*variable], ctx)
            .all(|reference| guard.contains_inclusive(reference.identifier.span))
    })
}

/// Whether a string sits where the value of `X-Frame-Options` goes.
fn is_frame_options_value(ctx: &LintContext<'_>, node_id: NodeId) -> bool {
    let parent = es_parent(node_id, ctx);
    match parent.kind() {
        AstKind::ObjectProperty(property)
            if property.value.without_parentheses().node_id() == node_id =>
        {
            let key = key_name(&property.key).unwrap_or_default();
            if is_lower_case_of("x-frame-options", &key) {
                return true;
            }
            // `{ key: "X-Frame-Options", value: "…" }`
            let AstKind::ObjectExpression(object) = es_parent(parent.id(), ctx).kind() else {
                return false;
            };
            is_lower_case_of("value", &key)
                && object.properties.iter().any(|sibling| {
                    let ObjectPropertyKind::ObjectProperty(sibling) = sibling else {
                        return false;
                    };
                    key_name(&sibling.key).is_some_and(|name| is_lower_case_of("key", &name))
                        && is_frame_options_name(sibling.value.without_parentheses())
                })
        }
        // `res.setHeader("X-Frame-Options", "…")`
        AstKind::CallExpression(call) => {
            let is_setter = Member::of(&call.callee)
                .and_then(|callee| callee.property_name())
                .is_some_and(|name| {
                    matches!(
                        name.cow_to_lowercase().as_ref(),
                        "setheader" | "setrequestheader" | "header" | "set" | "append"
                    )
                });
            if !is_setter {
                return false;
            }
            let index = call.arguments.iter().position(|argument| {
                argument
                    .as_expression()
                    .is_some_and(|it| it.without_parentheses().node_id() == node_id)
            });
            index
                .and_then(|index| index.checked_sub(1))
                .and_then(|index| call.arguments[index].as_expression())
                .is_some_and(|name| is_frame_options_name(name.without_parentheses()))
        }
        _ => false,
    }
}

fn is_frame_options_name(expression: &Expression<'_>) -> bool {
    matches!(expression, Expression::StringLiteral(name)
        if is_lower_case_of("x-frame-options", &js_text(name.value)))
}

/// Whether the text forbids framing.
///
/// @param `in_slot` - Whether the text is the value of `X-Frame-Options`.
fn declares_frame_protection(value: &str, in_slot: bool) -> bool {
    // Both names have one, and most strings of a file do not
    if !in_slot && !value.contains('-') {
        return false;
    }
    let text = value.cow_to_lowercase();
    if FRAME_ANCESTORS.captures(&text).is_some_and(|found| js_trim(&found[1]) != "*") {
        return true;
    }
    if text.contains("x-frame-options") {
        return FRAME_OPTIONS_TEXT.is_match(&text);
    }
    in_slot && FRAME_OPTIONS_VALUE.is_match(&text)
}

/// A policy that restricts what loads but not who may frame the page.
fn permits_framing(text: &str) -> bool {
    let directives = parse_policy(text);
    directives.iter().any(|(name, _)| is_fetch_directive_name(name))
        && !directives
            .iter()
            .any(|(name, sources)| name == "frame-ancestors" && sources.join(" ") != "*")
}

/// Whether the text is CSS that makes an element invisible but leaves it in place.
fn hides_element(text: &str) -> bool {
    // Every declaration has one, and most strings of a file do not
    if !text.contains(':') {
        return false;
    }
    let text = text.cow_to_lowercase();
    if !["opacity", "visibility", "z-index"].iter().any(|property| text.contains(property)) {
        return false;
    }
    let declarations: Vec<(&str, &str)> = DECLARATION
        .captures_iter(&text)
        .filter_map(|captures| {
            let property = captures.get(1)?.as_str();
            let mut value = js_trim(captures.get(2)?.as_str());
            if let Some(before) = value.strip_suffix("!important") {
                value = before.trim_end_matches(is_whitespace);
            }
            Some((property, js_trim(value.strip_suffix(',').unwrap_or(value))))
        })
        .collect();
    let has = |property: &str, matches: &dyn Fn(&str) -> bool| {
        declarations.iter().any(|(name, value)| *name == property && matches(value))
    };
    let animates = |property: &str| {
        declarations.iter().any(|(name, value)| {
            *name == "animation"
                || (*name == "transition"
                    && value
                        .split(|char| is_whitespace(char) || char == ',')
                        .any(|token| token == property || token == "all"))
        })
    };
    if has("display", &|value| value == "none") {
        return false;
    }
    (has("opacity", &is_zero) && !animates("opacity"))
        || (has("visibility", &|value| value == "hidden") && !animates("visibility"))
        || has("z-index", &|value| {
            value.strip_prefix('-').is_some_and(|digits| {
                !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit())
            })
        })
}

/// `/^0(?:\.0+)?%?$/`
fn is_zero(value: &str) -> bool {
    let value = value.strip_suffix('%').unwrap_or(value);
    value == "0"
        || value
            .strip_prefix("0.")
            .is_some_and(|zeros| !zeros.is_empty() && zeros.bytes().all(|byte| byte == b'0'))
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoClickjacking>();
}
