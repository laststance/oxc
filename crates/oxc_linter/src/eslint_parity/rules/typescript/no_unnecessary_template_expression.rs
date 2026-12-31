use cow_utils::CowUtils;

use oxc_ast::{
    AstKind,
    ast::{Expression, TSLiteral, TSType, TemplateElement, TemplateLiteral},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};
use oxc_syntax::number::ToJsString;
use oxc_type_aware::{ast::Kind as TsKind, checker::Type, core::P};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        js_text::js_text,
        ts_api_utils::{is_type_parameter, type_constituents},
        type_utils::is_string_like,
        typescript::unparenthesized,
        typescript_wrapping_fixer::{is_strong_precedence_node, is_weak_precedence_parent},
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoUnnecessaryTemplateExpression;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `${…}` in a template where the text could stand by itself.
    ///
    /// ### Why is this bad?
    ///
    /// `${'a'}` is harder to read than `a`, and a template with only a text in it is that text.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// const greeting = `Hello ${'world'}`;
    ///
    /// declare const name: string;
    /// const label = `${name}`;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// const greeting = `Hello world`;
    ///
    /// declare const name: string;
    /// const label = name;
    /// ```
    NoUnnecessaryTemplateExpression,
    typescript,
    suspicious,
    fix,
    tokens,
    types,
    version = "1.100.0",
    short_description = "Disallow unnecessary template expressions.",
);

/// What stands between `${` and `}`.
#[derive(Clone, Copy)]
enum Inserted<'a> {
    Value(&'a Expression<'a>),
    Type(&'a TSType<'a>),
}

/// The value of a literal.
enum Literal<'a> {
    /// A string, by its text in the code without quotes, and its value.
    String { raw: &'a str, value: String },
    /// The value of anything else as text.
    Other(String),
}

struct Interpolation<'a> {
    inserted: Inserted<'a>,
    previous: &'a TemplateElement<'a>,
    next: &'a TemplateElement<'a>,
}

impl Rule for NoUnnecessaryTemplateExpression {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let (quasis, inserted): (&'a [TemplateElement<'a>], Vec<Inserted<'a>>) = match node.kind() {
            AstKind::TemplateLiteral(it) => {
                if matches!(
                    ctx.nodes().parent_kind(node.id()),
                    AstKind::TaggedTemplateExpression(_)
                ) {
                    return;
                }
                let values = it.expressions.iter().map(|it| Inserted::Value(unparenthesized(it)));
                (&it.quasis, values.collect())
            }
            AstKind::TSTemplateLiteralType(it) => {
                let types = it.types.iter().map(|it| Inserted::Type(it.without_parenthesized()));
                (&it.quasis, types.collect())
            }
            _ => return,
        };
        let has_comment = |previous: &TemplateElement, next: &TemplateElement| {
            ctx.source_code().comments_exist_between(previous.span.end, next.span.start)
        };
        if let ([previous, next], [inserted]) = (quasis, inserted.as_slice())
            && previous.value.raw.is_empty()
            && next.value.raw.is_empty()
            && !has_comment(previous, next)
            && is_string(node.kind(), *inserted, ctx)
        {
            report_whole(node.kind(), *inserted, ctx);
            return;
        }
        let interpolations: Vec<Interpolation<'a>> = inserted
            .into_iter()
            .zip(quasis.iter().zip(&quasis[1..]))
            .map(|(inserted, (previous, next))| Interpolation { inserted, previous, next })
            .filter(|it| !has_comment(it.previous, it.next) && it.is_unnecessary(ctx))
            .collect();
        report_each(&interpolations, ctx);
    }
}

/// Whether the inserted value is always text, so the template around it does nothing.
fn is_string<'a>(node: AstKind<'a>, inserted: Inserted<'a>, ctx: &LintContext<'a>) -> bool {
    let types = ctx.types();
    match inserted {
        Inserted::Value(expression) => {
            let mut ty = Some(types.type_of(expression));
            if let Some(parameter) = ty.filter(|ty| is_type_parameter(*ty)) {
                ty = types.checker().get_base_constraint_of_type(parameter);
            }
            ty.is_some_and(is_string_like)
        }
        Inserted::Type(_) => {
            let node = types.ts_node(node);
            let spans = node.as_template_literal_type_node().template_spans;
            let Some(span) = spans.nodes().first() else { return false };
            let ty =
                types.checker().get_type_at_location(span.as_template_literal_type_span().type_());
            !is_type_parameter(ty) && is_string_like(ty) && !has_enum_member(ty)
        }
    }
}

fn has_enum_member(ty: P<Type>) -> bool {
    type_constituents(&ty).iter().any(|part| {
        part.symbol()
            .and_then(|symbol| symbol.value_declaration())
            .is_some_and(|declaration| declaration.kind() == TsKind::EnumMember)
    })
}

const MESSAGE: &str = "Template literal expression is unnecessary and can be simplified.";

fn report_whole<'a>(node: AstKind<'a>, inserted: Inserted<'a>, ctx: &LintContext<'a>) {
    let span = inserted.span();
    // The original counts from the value, whatever stands between it and the `${`
    let diagnostic =
        OxcDiagnostic::warn(MESSAGE).with_label(Span::new(span.start - 2, span.end + 1));
    ctx.diagnostic_with_fix(diagnostic, |fixer| {
        let code = ctx.source_range(span);
        let needs_parentheses = match inserted {
            Inserted::Value(it) => {
                !is_strong_precedence_node(AstKind::from_expression(it))
                    && is_weak_precedence_parent(node, ctx)
            }
            Inserted::Type(_) => false,
        };
        let code = if needs_parentheses { format!("({code})") } else { code.to_string() };
        fixer.replace(node.span(), code)
    });
}

impl<'a> Inserted<'a> {
    fn span(self) -> Span {
        match self {
            Self::Value(it) => it.span(),
            Self::Type(it) => it.span(),
        }
    }

    fn template(self) -> Option<&'a TemplateLiteral<'a>> {
        match self {
            Self::Value(Expression::TemplateLiteral(it)) => Some(it),
            Self::Type(TSType::TSLiteralType(it)) => match &it.literal {
                TSLiteral::TemplateLiteral(it) => Some(it),
                _ => None,
            },
            _ => None,
        }
    }

    fn literal(self, ctx: &LintContext<'a>) -> Option<Literal<'a>> {
        let string = |span: Span, value: String| {
            let raw = ctx.source_range(Span::new(span.start + 1, span.end - 1));
            Literal::String { raw, value }
        };
        Some(match self {
            Self::Value(expression) => match expression {
                Expression::StringLiteral(it) => string(it.span, js_text(it.value).into_owned()),
                Expression::NumericLiteral(it) => Literal::Other(it.value.to_js_string()),
                Expression::BigIntLiteral(it) => Literal::Other(it.value.to_string()),
                Expression::BooleanLiteral(it) => Literal::Other(it.value.to_string()),
                Expression::NullLiteral(_) => Literal::Other("null".to_string()),
                Expression::RegExpLiteral(it) => {
                    Literal::Other(ctx.source_range(it.span).to_string())
                }
                _ => return None,
            },
            Self::Type(TSType::TSLiteralType(it)) => match &it.literal {
                TSLiteral::StringLiteral(it) => string(it.span, js_text(it.value).into_owned()),
                TSLiteral::NumericLiteral(it) => Literal::Other(it.value.to_js_string()),
                TSLiteral::BigIntLiteral(it) => Literal::Other(it.value.to_string()),
                TSLiteral::BooleanLiteral(it) => Literal::Other(it.value.to_string()),
                _ => return None,
            },
            Self::Type(_) => return None,
        })
    }
}

impl<'a> Interpolation<'a> {
    fn is_unnecessary(&self, ctx: &LintContext<'a>) -> bool {
        // Spaces at the end of a line are easy to miss, so they may stay in `${' '}`
        let is_before_line_break =
            self.next.value.raw.starts_with(['\r', '\n', '\u{2028}', '\u{2029}']);
        if let Some(literal) = self.inserted.literal(ctx) {
            return !(is_before_line_break
                && matches!(literal, Literal::String { value, .. } if is_blank(&value)));
        }
        if let Some(template) = self.inserted.template() {
            return !(is_before_line_break
                && matches!(template.quasis.as_slice(), [only] if is_blank(&only.value.raw)));
        }
        match self.inserted {
            Inserted::Value(Expression::Identifier(it)) => {
                matches!(it.name.as_str(), "undefined" | "Infinity" | "NaN")
            }
            Inserted::Type(ty) => {
                matches!(ty, TSType::TSNullKeyword(_) | TSType::TSUndefinedKeyword(_))
            }
            Inserted::Value(_) => false,
        }
    }
}

/// `/^\s*$/` of JavaScript.
fn is_blank(text: &str) -> bool {
    text.chars().all(|char| char == '\u{feff}' || char != '\u{85}' && char.is_whitespace())
}

/// Whether an even number of backslashes stands before the index, so the next character is not
/// escaped.
fn is_unescaped(text: &str, index: usize) -> bool {
    text[..index].bytes().rev().take_while(|byte| *byte == b'\\').count() % 2 == 0
}

fn ends_with_unescaped_dollar(text: &str) -> bool {
    text.ends_with('$') && is_unescaped(text, text.len() - 1)
}

/// Escapes what would end the template or start a new `${`.
fn escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for (index, char) in text.char_indices() {
        let is_special = char == '`' || text[index..].starts_with("${");
        if is_special && is_unescaped(text, index) {
            escaped.push('\\');
        }
        escaped.push(char);
    }
    escaped
}

/// Reports from the last one to the first, because a `$` before a `{` needs a backslash.
fn report_each<'a>(interpolations: &[Interpolation<'a>], ctx: &LintContext<'a>) {
    let mut is_next_brace = false;
    for Interpolation { inserted, previous, next } in interpolations.iter().rev() {
        let mut changes: Vec<(Span, String)> = vec![];
        if !next.value.raw.is_empty() {
            is_next_brace = next.value.raw.starts_with('{');
        }
        let span = inserted.span();
        if let Some(literal) = inserted.literal(ctx) {
            let mut text = match literal {
                Literal::String { raw, .. } => escape(raw),
                Literal::Other(text) => escape(&text.cow_replace('\\', "\\\\")),
            };
            if is_next_brace && ends_with_unescaped_dollar(&text) {
                text.insert(text.len() - 1, '\\');
            }
            if !text.is_empty() {
                is_next_brace = text.starts_with('{');
            }
            changes.push((span, text));
        } else if let Some(template) = inserted.template() {
            let last = template.quasis.last().map_or("", |last| last.value.raw.as_str());
            if is_next_brace && ends_with_unescaped_dollar(last) {
                changes.push((Span::empty(span.end - 2), "\\".to_string()));
            }
            if let [only] = template.quasis.as_slice()
                && !only.value.raw.is_empty()
            {
                is_next_brace = only.value.raw.starts_with('{');
            }
            changes.push((Span::new(span.start, span.start + 1), String::new()));
            changes.push((Span::new(span.end - 1, span.end), String::new()));
        } else {
            is_next_brace = false;
        }
        if is_next_brace && ends_with_unescaped_dollar(&previous.value.raw) {
            let dollar = Span::new(previous.span.end - 1, previous.span.end);
            changes.push((dollar, "\\$".to_string()));
        }

        let whole = Span::new(previous.span.end, next.span.start);
        ctx.diagnostic_with_fix(OxcDiagnostic::warn(MESSAGE).with_label(whole), |fixer| {
            let fixer = fixer.for_multifix();
            let mut fix = fixer.new_fix_with_capacity(changes.len() + 2);
            fix.push(fixer.delete_range(Span::new(whole.start, span.start)));
            fix.push(fixer.delete_range(Span::new(span.end, whole.end)));
            for (span, code) in changes {
                fix.push(fixer.replace(span, code));
            }
            fix.with_message("Remove the `${}`.")
        });
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUnnecessaryTemplateExpression>();
}
