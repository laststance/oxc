use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{MethodDefinitionType, PropertyDefinitionType, PropertyKey, TemplateLiteral},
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
pub struct Quotes(Box<Config>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default)]
pub struct Config(Style, Option<Second>);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Style {
    #[default]
    Double,
    Single,
    Backtick,
}

/// `"avoid-escape"`, or an object.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(untagged)]
enum Second {
    Flag(AvoidEscape),
    Object(Options),
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
enum AvoidEscape {
    #[serde(rename = "avoid-escape")]
    AvoidEscape,
}

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
struct Options {
    /// Allows the other quote when the string holds the wanted one.
    avoid_escape: bool,
    /// Allows template literals that need no backticks.
    allow_template_literals: bool,
}

impl Style {
    fn quote(self) -> char {
        match self {
            Self::Double => '"',
            Self::Single => '\'',
            Self::Backtick => '`',
        }
    }

    /// The quote that `avoidEscape` allows.
    fn alternate_quote(self) -> char {
        match self {
            Self::Single | Self::Backtick => '"',
            Self::Double => '\'',
        }
    }

    fn message(self) -> &'static str {
        match self {
            Self::Double => "Strings must use doublequote.",
            Self::Single => "Strings must use singlequote.",
            Self::Backtick => "Strings must use backtick.",
        }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Enforces one kind of quote for strings.
    ///
    /// ### Why is this bad?
    ///
    /// Mixed quotes make code look uneven and add noise to reviews.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// const single = 'single';
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const double = "double";
    /// ```
    Quotes,
    eslint,
    style,
    tokens,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Enforce the consistent use of either backticks, double, or single quotes.",
);

impl Rule for Quotes {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<TupleRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            AstKind::StringLiteral(literal) => self.check_string(node, literal.span, ctx),
            AstKind::TemplateLiteral(template) => self.check_template(node, template, ctx),
            _ => {}
        }
    }
}

impl Quotes {
    fn check_string<'a>(&self, node: &AstNode<'a>, span: Span, ctx: &LintContext<'a>) {
        let Config(style, second) = &*self.0;
        let style = *style;
        let raw = ctx.source_range(span);
        // Oxc stands an empty string where the source has none, as in `import(T)`
        if !raw.starts_with(['"', '\'']) {
            return;
        }
        let is_surrounded_by = |quote: char| raw.starts_with(quote) && raw.ends_with(quote);
        let avoid_escape = match second {
            Some(Second::Flag(AvoidEscape::AvoidEscape)) => true,
            Some(Second::Object(options)) => options.avoid_escape,
            None => false,
        };
        if is_surrounded_by(style.quote())
            || (avoid_escape
                && is_surrounded_by(style.alternate_quote())
                && raw.contains(style.quote()))
            || matches!(estree_parent(node, ctx).kind(), AstKind::JSXAttribute(_))
            || (style == Style::Backtick && is_allowed_as_non_backtick(node, span, ctx))
        {
            return;
        }
        let diagnostic = OxcDiagnostic::warn(style.message()).with_label(span);
        // A template literal may not hold an octal escape
        if style == Style::Backtick && has_octal_escape(raw) {
            ctx.diagnostic(diagnostic);
            return;
        }
        let converted = convert(raw, style.quote());
        ctx.diagnostic_with_fix(diagnostic, |fixer| fixer.replace(span, converted));
    }

    fn check_template<'a>(
        &self,
        node: &AstNode<'a>,
        template: &TemplateLiteral,
        ctx: &LintContext<'a>,
    ) {
        let Config(style, second) = &*self.0;
        let style = *style;
        let allowed =
            matches!(second, Some(Second::Object(options)) if options.allow_template_literals);
        if allowed || style == Style::Backtick {
            return;
        }
        let parent = estree_parent(node, ctx);
        let is_tagged = matches!(
            parent.kind(),
            AstKind::TaggedTemplateExpression(tagged) if tagged.quasi.span == template.span
        );
        // It uses something that only template literals offer
        if is_tagged
            || !template.expressions.is_empty()
            || template.quasis.first().is_some_and(|quasi| has_line_break(&quasi.value.raw))
        {
            return;
        }
        let span = template.span;
        let diagnostic = OxcDiagnostic::warn(style.message()).with_label(span);
        // A fix could turn this statement into a directive
        if is_top_level_expression_statement(parent, ctx) && !is_parenthesized(span, ctx) {
            ctx.diagnostic(diagnostic);
            return;
        }
        let converted = convert(ctx.source_range(span), style.quote());
        ctx.diagnostic_with_fix(diagnostic, |fixer| fixer.replace(span, converted));
    }
}

/// The parent that ESTree has, which knows no parentheses.
fn estree_parent<'a, 'c>(node: &AstNode<'a>, ctx: &'c LintContext<'a>) -> &'c AstNode<'a> {
    let mut parent = ctx.nodes().parent_node(node.id());
    while matches!(parent.kind(), AstKind::ParenthesizedExpression(_)) {
        parent = ctx.nodes().parent_node(parent.id());
    }
    parent
}

/// Mirrors `astUtils.isParenthesised`, which only looks at the two tokens around.
fn is_parenthesized(span: Span, ctx: &LintContext) -> bool {
    let source_code = ctx.source_code();
    source_code.token_before(span.start).is_some_and(|token| token.kind() == Kind::LParen)
        && source_code.token_after(span.end).is_some_and(|token| token.kind() == Kind::RParen)
}

/// An expression statement directly in a file, a function body or a TypeScript module.
fn is_top_level_expression_statement<'a>(node: &AstNode<'a>, ctx: &LintContext<'a>) -> bool {
    matches!(node.kind(), AstKind::ExpressionStatement(_))
        && matches!(
            ctx.nodes().parent_kind(node.id()),
            AstKind::Program(_) | AstKind::TSModuleBlock(_) | AstKind::FunctionBody(_)
        )
}

/// Places where a string cannot become a template literal.
fn is_allowed_as_non_backtick<'a>(node: &AstNode<'a>, span: Span, ctx: &LintContext<'a>) -> bool {
    let is_key = |key: &PropertyKey| matches!(key, PropertyKey::StaticStringLiteral(literal) if literal.span == span);
    match estree_parent(node, ctx).kind() {
        // A directive. A string that comes right after them is one too, unless parenthesized
        AstKind::Directive(_) => true,
        AstKind::ObjectProperty(property) => is_key(&property.key),
        AstKind::ObjectMethodProperty(property) => is_key(&property.key),
        AstKind::BindingProperty(property) => is_key(&property.key),
        AstKind::AssignmentTargetPropertyProperty(property) => is_key(&property.name),
        AstKind::PropertyDefinition(property) => {
            property.r#type == PropertyDefinitionType::PropertyDefinition && is_key(&property.key)
        }
        AstKind::MethodDefinition(method) => {
            method.r#type == MethodDefinitionType::MethodDefinition && is_key(&method.key)
        }
        AstKind::ImportDeclaration(declaration) => declaration.source.span == span,
        AstKind::ExportFromDeclaration(declaration) => declaration.source.span == span,
        AstKind::ExportAllDeclaration(declaration) => {
            declaration.source.span == span
                || declaration.exported.as_ref().is_some_and(|name| name.span() == span)
        }
        AstKind::ImportSpecifier(specifier) => specifier.imported.span() == span,
        AstKind::ExportSpecifier(specifier) => {
            specifier.local.span() == span || specifier.exported.span() == span
        }
        _ => false,
    }
}

fn is_line_break(char: char) -> bool {
    matches!(char, '\r' | '\n' | '\u{2028}' | '\u{2029}')
}

/// Whether the text holds a line break that no backslash escapes.
fn has_line_break(raw: &str) -> bool {
    let mut backslashes = 0_usize;
    for char in raw.chars() {
        if is_line_break(char) && backslashes.is_multiple_of(2) {
            return true;
        }
        backslashes = if char == '\\' { backslashes + 1 } else { 0 };
    }
    false
}

/// `\1` to `\9`, or `\0` before a digit.
fn has_octal_escape(raw: &str) -> bool {
    let mut chars = raw.chars();
    while let Some(char) = chars.next() {
        if char == '\\' {
            match chars.next() {
                Some('1'..='9') => return true,
                Some('0') if chars.clone().next().is_some_and(|next| next.is_ascii_digit()) => {
                    return true;
                }
                _ => {}
            }
        }
    }
    false
}

/// Puts other quotes around a string or template literal, and changes only the needed escapes.
fn convert(raw: &str, new_quote: char) -> String {
    let Some(old_quote) = raw.chars().next() else { return String::new() };
    if old_quote == new_quote {
        return raw.to_string();
    }
    let body = &raw[1..raw.len().saturating_sub(1).max(1)];
    let mut result = String::with_capacity(raw.len() + 2);
    result.push(new_quote);
    let mut rest = body;
    while let Some(char) = rest.chars().next() {
        rest = &rest[char.len_utf8()..];
        match char {
            '\\' => {
                let Some(escaped) = rest.chars().next() else {
                    result.push('\\');
                    continue;
                };
                // The original's pattern does not see U+2028 and U+2029 as escaped
                if matches!(escaped, '\u{2028}' | '\u{2029}') {
                    result.push('\\');
                    continue;
                }
                let is_placeholder = rest.starts_with("${");
                let length =
                    if is_placeholder || rest.starts_with("\r\n") { 2 } else { escaped.len_utf8() };
                let sequence = &rest[..length];
                rest = &rest[length..];
                let unescape = (length == escaped.len_utf8() && escaped == old_quote)
                    || (old_quote == '`' && is_placeholder);
                if !unescape {
                    result.push('\\');
                }
                result.push_str(sequence);
            }
            '"' | '\'' | '`' => {
                if char == new_quote {
                    result.push('\\');
                }
                result.push(char);
            }
            '$' if rest.starts_with('{') => {
                if new_quote == '`' {
                    result.push('\\');
                }
                result.push_str("${");
                rest = &rest[1..];
            }
            '\r' | '\n' if old_quote == '`' => {
                // One escape for `\r\n`
                if char == '\r' && rest.starts_with('\n') {
                    rest = &rest[1..];
                }
                result.push_str("\\n");
            }
            _ => result.push(char),
        }
    }
    result.push(new_quote);
    result
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<Quotes>();
}
