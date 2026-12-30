use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{AstKind, ast::ImportDeclarationSpecifier};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Kind;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::estree_nodes::estree_span,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct ObjectCurlyNewline(Box<Config>);

/// One setting for all nodes, or one per kind of node.
#[derive(Debug, Default, Clone, Deserialize)]
#[serde(from = "Option<OptionValue>")]
pub struct Config {
    object_expression: Breaks,
    object_pattern: Breaks,
    import_declaration: Breaks,
    export_declaration: Breaks,
}

/// `"always"`, `"never"` or an object, also one that holds these for single kinds of node.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum OptionValue {
    Keyword(Keyword),
    Object(Box<Settings>),
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Keyword {
    /// Require line breaks inside the braces.
    Always,
    /// Disallow line breaks inside the braces.
    Never,
}

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default)]
pub struct Settings {
    /// Require line breaks if a line break is inside the braces.
    multiline: Option<bool>,
    /// Require line breaks from this number of properties on.
    #[serde(rename = "minProperties")]
    min_properties: Option<u64>,
    /// Require both braces to have a line break, or neither.
    consistent: Option<bool>,
    #[serde(rename = "ObjectExpression")]
    object_expression: Option<OptionValue>,
    #[serde(rename = "ObjectPattern")]
    object_pattern: Option<OptionValue>,
    #[serde(rename = "ImportDeclaration")]
    import_declaration: Option<OptionValue>,
    #[serde(rename = "ExportDeclaration")]
    export_declaration: Option<OptionValue>,
}

/// The normalized setting of one kind of node.
#[derive(Debug, Clone, Copy)]
struct Breaks {
    multiline: bool,
    min_properties: u64,
    consistent: bool,
}

impl Default for Breaks {
    fn default() -> Self {
        // Without any option only consistency counts
        Self { multiline: false, min_properties: u64::MAX, consistent: true }
    }
}

impl From<Option<&OptionValue>> for Breaks {
    fn from(value: Option<&OptionValue>) -> Self {
        let off = Self { multiline: false, min_properties: u64::MAX, consistent: false };
        match value {
            None => Self::default(),
            Some(OptionValue::Keyword(Keyword::Always)) => Self { min_properties: 0, ..off },
            Some(OptionValue::Keyword(Keyword::Never)) => off,
            Some(OptionValue::Object(object)) => Self {
                multiline: object.multiline.unwrap_or(false),
                // `0` means no minimum
                min_properties: object
                    .min_properties
                    .filter(|count| *count > 0)
                    .unwrap_or(u64::MAX),
                consistent: object.consistent.unwrap_or(false),
            },
        }
    }
}

impl From<Option<OptionValue>> for Config {
    fn from(value: Option<OptionValue>) -> Self {
        if let Some(OptionValue::Object(object)) = &value
            && (object.object_expression.is_some()
                || object.object_pattern.is_some()
                || object.import_declaration.is_some()
                || object.export_declaration.is_some())
        {
            return Self {
                object_expression: object.object_expression.as_ref().into(),
                object_pattern: object.object_pattern.as_ref().into(),
                import_declaration: object.import_declaration.as_ref().into(),
                export_declaration: object.export_declaration.as_ref().into(),
            };
        }
        let breaks = Breaks::from(value.as_ref());
        Self {
            object_expression: breaks,
            object_pattern: breaks,
            import_declaration: breaks,
            export_declaration: breaks,
        }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Enforces line breaks after `{` and before `}` of objects, patterns, imports and exports.
    ///
    /// ### Why is this bad?
    ///
    /// Braces that open on one line and close on another in different ways are harder to scan.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// <!-- oxfmt-ignore-start -->
    /// ```js
    /// const object = {foo: 1
    /// };
    /// ```
    /// <!-- oxfmt-ignore-end -->
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const object = {foo: 1};
    /// ```
    ObjectCurlyNewline,
    eslint,
    style,
    tokens,
    fix = fix,
    config = OptionValue,
    version = "1.100.0",
    short_description = "Enforce consistent line breaks inside braces.",
);

impl Rule for ObjectCurlyNewline {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let config = &*self.0;
        // The number of properties, or of specifiers in braces
        let (breaks, count) = match node.kind() {
            AstKind::ObjectExpression(object) => {
                (config.object_expression, object.properties.len())
            }
            AstKind::ObjectPattern(pattern) => (
                config.object_pattern,
                pattern.properties.len() + usize::from(pattern.rest.is_some()),
            ),
            AstKind::ObjectAssignmentTarget(target) => (
                config.object_pattern,
                target.properties.len() + usize::from(target.rest.is_some()),
            ),
            AstKind::ImportDeclaration(declaration) => {
                let count = declaration.specifiers.iter().flatten().filter(|specifier| {
                    matches!(specifier, ImportDeclarationSpecifier::ImportSpecifier(_))
                });
                (config.import_declaration, count.count())
            }
            AstKind::ExportNamedDeclaration(declaration) => {
                (config.export_declaration, declaration.specifiers.len())
            }
            AstKind::ExportFromDeclaration(declaration) => {
                (config.export_declaration, declaration.specifiers.len())
            }
            _ => return,
        };
        let is_module = !matches!(
            node.kind(),
            AstKind::ObjectExpression(_)
                | AstKind::ObjectPattern(_)
                | AstKind::ObjectAssignmentTarget(_)
        );
        if is_module && count == 0 {
            return;
        }
        check(node, breaks, count, ctx);
    }
}

fn check<'a>(node: &AstNode<'a>, breaks: Breaks, count: usize, ctx: &LintContext<'a>) {
    let source_code = ctx.source_code();
    let span = node.kind().span();
    let Some(open) = source_code.tokens_in(span).iter().find(|token| token.kind() == Kind::LCurly)
    else {
        return;
    };
    let annotated_end = match node.kind() {
        AstKind::ObjectPattern(_) => estree_span(ctx, node).end,
        _ => span.end,
    };
    let close = if annotated_end > span.end {
        // The original takes the token before the type annotation
        source_code
            .token_after(span.end)
            .filter(|token| token.kind() == Kind::Question)
            .or_else(|| source_code.token_before(span.end))
    } else {
        source_code.tokens_in(span).iter().rfind(|token| token.kind() == Kind::RCurly)
    };
    let Some(close) = close else { return };

    let (Some(first), Some(last)) = (
        source_code.token_or_comment_after(open.end()),
        source_code.token_or_comment_before(close.start()),
    ) else {
        return;
    };
    let needs_breaks = count as u64 >= breaks.min_properties
        || (breaks.multiline && count > 0 && !source_code.is_same_line(first.start, last.end));
    let is_comment = |span: Span| {
        let text = source_code.text_of(span);
        text.starts_with("//") || text.starts_with("/*")
    };
    let has_first_comment = is_comment(first);
    let has_last_comment = is_comment(last);

    let (Some(first), Some(last)) =
        (source_code.token_after(open.end()), source_code.token_before(close.start()))
    else {
        return;
    };
    let break_after_open = !source_code.is_same_line(open.end(), first.start());
    let break_before_close = !source_code.is_same_line(last.end(), close.start());

    // A fix would drop or move a comment, so there is none then
    let report = |message: &'static str, at: Span, fix: Option<(Span, &'static str)>| {
        let diagnostic = OxcDiagnostic::warn(message).with_label(at);
        match fix {
            Some((range, text)) => {
                ctx.diagnostic_with_fix(diagnostic, |fixer| fixer.replace(range, text));
            }
            None => ctx.diagnostic(diagnostic),
        }
    };

    if needs_breaks {
        if !break_after_open {
            let fix = (!has_first_comment).then(|| (Span::empty(open.end()), "\n"));
            report("Expected a line break after this opening brace.", open.span(), fix);
        }
        if !break_before_close {
            let fix = (!has_last_comment).then(|| (Span::empty(close.start()), "\n"));
            report("Expected a line break before this closing brace.", close.span(), fix);
        }
    } else {
        let consistent = breaks.consistent;
        if break_after_open && !(consistent && break_before_close) {
            let fix = (!has_first_comment).then(|| (Span::new(open.end(), first.start()), ""));
            report("Unexpected line break after this opening brace.", open.span(), fix);
        }
        if break_before_close && !(consistent && break_after_open) {
            let fix = (!has_last_comment).then(|| (Span::new(last.end(), close.start()), ""));
            report("Unexpected line break before this closing brace.", close.span(), fix);
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<ObjectCurlyNewline>();
}
