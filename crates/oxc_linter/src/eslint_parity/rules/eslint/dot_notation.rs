use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{ComputedMemberExpression, Expression, StaticMemberExpression},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};
use oxc_str::JSStr;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{ecma_regex::EcmaRegex, estree_nodes::identifier_name},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Clone)]
pub struct DotNotation(Box<Options>);

#[derive(Debug, Clone)]
struct Options {
    allow_keywords: bool,
    allow_pattern: Option<EcmaRegex>,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct DotNotationConfig {
    /// Allow `foo.class`. With `false`, keywords must be in brackets, as ES3 requires.
    allow_keywords: bool,
    /// Regular expression for names that may stay in brackets.
    allow_pattern: String,
}

impl Default for DotNotationConfig {
    fn default() -> Self {
        Self { allow_keywords: true, allow_pattern: String::new() }
    }
}

impl Default for DotNotation {
    fn default() -> Self {
        Self(Box::new(Options { allow_keywords: true, allow_pattern: None }))
    }
}

const KEYWORDS: [&str; 59] = [
    "abstract",
    "boolean",
    "break",
    "byte",
    "case",
    "catch",
    "char",
    "class",
    "const",
    "continue",
    "debugger",
    "default",
    "delete",
    "do",
    "double",
    "else",
    "enum",
    "export",
    "extends",
    "false",
    "final",
    "finally",
    "float",
    "for",
    "function",
    "goto",
    "if",
    "implements",
    "import",
    "in",
    "instanceof",
    "int",
    "interface",
    "long",
    "native",
    "new",
    "null",
    "package",
    "private",
    "protected",
    "public",
    "return",
    "short",
    "static",
    "super",
    "switch",
    "synchronized",
    "this",
    "throw",
    "throws",
    "transient",
    "true",
    "try",
    "typeof",
    "var",
    "void",
    "volatile",
    "while",
    "with",
];

fn is_valid_identifier(name: &str) -> bool {
    !name.starts_with(|char: char| char.is_ascii_digit())
        && !name.is_empty()
        && name.chars().all(|char| char.is_ascii_alphanumeric() || matches!(char, '_' | '$'))
}

/// Matches `5`, where a dot right after it would belong to the number.
fn is_decimal_integer(expression: &Expression, ctx: &LintContext) -> bool {
    let Expression::NumericLiteral(literal) = expression.without_parentheses() else {
        return false;
    };
    let raw = ctx.source_range(literal.span).as_bytes();
    let is_digits = raw.iter().all(|byte| byte.is_ascii_digit() || *byte == b'_');
    match raw {
        [b'0'] => true,
        // `08` is decimal, `07` is octal
        [b'0', rest @ ..] => is_digits && rest.iter().any(|byte| matches!(byte, b'8' | b'9')),
        _ => is_digits,
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires `foo.bar` instead of `foo["bar"]` where both mean the same.
    ///
    /// ### Why is this bad?
    ///
    /// Dot notation is shorter and easier to read, and minifiers handle it better.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// var x = foo["bar"];
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// var x = foo.bar;
    /// var y = foo[bar];
    /// ```
    DotNotation,
    eslint,
    style,
    fix = fix,
    config = DotNotationConfig,
    version = "1.100.0",
    short_description = "Enforce dot notation whenever possible.",
);

impl Rule for DotNotation {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        let config =
            serde_json::from_value::<DefaultRuleConfig<DotNotationConfig>>(value)?.into_inner();
        Self::new(config.allow_keywords, &config.allow_pattern).map_err(serde::de::Error::custom)
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            AstKind::ComputedMemberExpression(member) => self.check_computed(member, ctx),
            AstKind::StaticMemberExpression(member) if !self.0.allow_keywords => {
                check_keyword(member, ctx);
            }
            _ => {}
        }
    }
}

impl DotNotation {
    /// The rule of `typescript` calls it, too. It adds options to this one.
    ///
    /// @param `allow_pattern` - Pattern of names that are fine in brackets. An empty one allows none.
    pub fn new(allow_keywords: bool, allow_pattern: &str) -> Result<Self, String> {
        let allow_pattern =
            if allow_pattern.is_empty() { None } else { Some(EcmaRegex::new(allow_pattern, "u")?) };
        Ok(Self(Box::new(Options { allow_keywords, allow_pattern })))
    }

    fn check_computed(&self, member: &ComputedMemberExpression, ctx: &LintContext) {
        let property = member.expression.without_parentheses();
        let (value, key) = match property {
            Expression::StringLiteral(literal) => {
                let Some(value) = literal.value.as_str() else { return };
                (value, format!("\"{value}\""))
            }
            Expression::BooleanLiteral(literal) => {
                let value = if literal.value { "true" } else { "false" };
                (value, value.to_string())
            }
            Expression::NullLiteral(_) => ("null", "null".to_string()),
            Expression::TemplateLiteral(literal) => {
                let Some(value) = literal.single_quasi().and_then(JSStr::as_str) else {
                    return;
                };
                (value, format!("`{value}`"))
            }
            _ => return,
        };
        if !is_valid_identifier(value)
            || (!self.0.allow_keywords && KEYWORDS.contains(&value))
            || self.0.allow_pattern.as_ref().is_some_and(|pattern| pattern.is_match(value))
        {
            return;
        }

        let diagnostic = OxcDiagnostic::warn(format!("[{key}] is better written in dot notation."))
            .with_label(property.span());
        let object_end = member.object.span().end;
        let Some(bracket) = ctx.find_next_token_within(object_end, member.span.end, "[") else {
            return;
        };
        let brackets = Span::new(object_end + bracket, member.span.end);
        // A comment inside the brackets has no place to go
        if ctx.semantic().has_comments_between(brackets) {
            ctx.diagnostic(diagnostic);
            return;
        }
        // `a?.["b"]` keeps its `?.`
        let dot = match (member.optional, is_decimal_integer(&member.object, ctx)) {
            (true, _) => "",
            (false, true) => " .",
            (false, false) => ".",
        };
        // Without a space, `a["b"]in c` would become `a.bin c`
        let next = ctx.source_text()[brackets.end as usize..].chars().next();
        let space = if next.is_some_and(|next| {
            next.is_ascii_alphanumeric() || matches!(next, '_' | '$' | '\\') || next.is_alphabetic()
        }) {
            " "
        } else {
            ""
        };
        ctx.diagnostic_with_fix(diagnostic, |fixer| {
            fixer.replace(brackets, format!("{dot}{value}{space}"))
        });
    }
}

fn check_keyword(member: &StaticMemberExpression, ctx: &LintContext) {
    let property = &member.property;
    let name = property.name.as_str();
    if !KEYWORDS.contains(&name) {
        return;
    }
    let diagnostic =
        OxcDiagnostic::warn(format!(".{name} is a syntax error.")).with_label(property.span);
    let object_end = member.object.span().end;
    let dot_text = if member.optional { "?." } else { "." };
    let Some(dot) = ctx.find_next_token_within(object_end, property.span.start, dot_text) else {
        return;
    };
    let gap = Span::new(object_end + dot + u32::from(member.optional) + 1, property.span.start);
    // `let[` at the start of a statement declares variables
    if (identifier_name(&member.object) == Some("let") && !member.optional)
        || ctx.semantic().has_comments_between(gap)
    {
        ctx.diagnostic(diagnostic);
    } else if member.optional {
        ctx.diagnostic_with_fix(diagnostic, |fixer| {
            fixer.replace(property.span, format!("[\"{name}\"]"))
        });
    } else {
        let space = ctx.source_range(gap);
        ctx.diagnostic_with_fix(diagnostic, |fixer| {
            fixer.replace(
                Span::new(gap.start - 1, property.span.end),
                format!("{space}[\"{name}\"]"),
            )
        });
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<DotNotation>();
}
