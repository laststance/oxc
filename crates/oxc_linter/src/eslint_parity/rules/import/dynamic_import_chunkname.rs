use std::sync::LazyLock;

use javascript_globals::GLOBALS_BUILTIN;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_allocator::Allocator;
use oxc_ast::{
    AstKind, Comment,
    ast::{ArrayExpressionElement, Expression, ObjectPropertyKind, Statement},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_ecmascript::{ToBoolean, WithoutGlobalReferenceInformation};
use oxc_macros::declare_oxc_lint;
use oxc_parser::Source;
use oxc_span::{GetSpan, SourceType, Span};
use oxc_syntax::operator::{LogicalOperator, UnaryOperator};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        ecma_regex::EcmaRegex,
        import::{Original, trim},
    },
    fixer::{RuleFix, RuleFixer},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct DynamicImportChunkname(Box<ChunknameRule>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
pub struct Config {
    /// Functions that count as a dynamic import, such as `dynamicImport`.
    import_functions: Vec<String>,
    /// Allow imports without a leading comment.
    allow_empty: bool,
    /// Pattern of a valid chunk name.
    webpack_chunkname_format: Option<String>,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires a comment with a `webpackChunkName` in front of the path of each dynamic import.
    ///
    /// ### Why is this bad?
    ///
    /// Without the comment, webpack names the chunk with a number. The number can change with each
    /// build, so browsers cannot cache the file for long.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// import("someModule");
    /// import(/* someModule */ "someModule");
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// import(/* webpackChunkName: "someModule" */ "someModule");
    /// ```
    DynamicImportChunkname,
    import,
    style,
    tokens,
    suggestion,
    config = Config,
    version = "1.100.0",
    short_description = "Require a `webpackChunkName` comment in dynamic imports.",
);

impl Rule for DynamicImportChunkname {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        ChunknameRule::new(value, Original::Import).map(|rule| Self(Box::new(rule)))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        if !matches!(node.kind(), AstKind::ImportExpression(_) | AstKind::CallExpression(_)) {
            return;
        }
        self.0.run(node, ctx, Original::Import);
    }
}

/// The body of the rule. `rules/import_x/dynamic_import_chunkname.rs` runs it too.
#[derive(Debug, Default, Clone)]
pub struct ChunknameRule {
    import_functions: Vec<String>,
    allow_empty: bool,
    /// The form of the comment, as the message shows it.
    chunk_format: String,
    /// `None` only in the rule that a config never set up.
    chunk_name: Option<EcmaRegex>,
}

static PADDED: LazyLock<EcmaRegex> =
    LazyLock::new(|| EcmaRegex::new(r"^ (\S[\s\S]+\S) $", "").unwrap());

static STYLE_IMPORT: LazyLock<EcmaRegex> = LazyLock::new(|| {
    EcmaRegex::new(r#"^( ((webpackChunkName: .+)|((webpackPrefetch|webpackPreload): (true|false|-?[0-9]+))|(webpackIgnore: (true|false))|((webpackInclude|webpackExclude): \/.*\/)|(webpackMode: ["'](lazy|lazy-once|eager|weak)["'])|(webpackExports: (['"]\w+['"]|\[(['"]\w+['"], *)+(['"]\w+['"]*)\]))),?)+ $"#, "").unwrap()
});

static STYLE_IMPORT_X: LazyLock<EcmaRegex> = LazyLock::new(|| {
    EcmaRegex::new(r#"^( (((webpackChunkName|webpackFetchPriority): .+)|((webpackPrefetch|webpackPreload): (true|false|-?\d+))|(webpackIgnore: (true|false))|((webpackInclude|webpackExclude): \/.+\/)|(webpackMode: ["'](lazy|lazy-once|eager|weak)["'])|(webpackExports: (["'][\w$]+["']|\[(["'][\w$]+["'], *)*["'][\w$]+["']]))),?)+ $"#, "").unwrap()
});

// The pattern of `eslint-plugin-import` ends in a space
static EAGER_IMPORT: LazyLock<EcmaRegex> =
    LazyLock::new(|| EcmaRegex::new(r#"webpackMode: ["']eager["'],? "#, "").unwrap());

static EAGER_IMPORT_X: LazyLock<EcmaRegex> =
    LazyLock::new(|| EcmaRegex::new(r#"webpackMode: ["']eager["'],?"#, "").unwrap());

impl ChunknameRule {
    /// # Errors
    /// Returns an error for options of the wrong type, and for a pattern that is not valid.
    pub fn new(value: serde_json::Value, original: Original) -> Result<Self, serde_json::Error> {
        let config = serde_json::from_value::<DefaultRuleConfig<Config>>(value)?.into_inner();
        let name = config
            .webpack_chunkname_format
            .unwrap_or_else(|| r"([0-9a-zA-Z-_/.]|\[(request|index)\])+".to_string());
        let end = if original == Original::Import { " " } else { "" };
        let chunk_format = format!(r#"webpackChunkName: ["']{name}["'],?{end}"#);
        let chunk_name = EcmaRegex::new(&chunk_format, "")
            .map_err(<serde_json::Error as serde::de::Error>::custom)?;
        Ok(Self {
            import_functions: config.import_functions,
            allow_empty: config.allow_empty,
            chunk_format,
            chunk_name: Some(chunk_name),
        })
    }

    pub fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>, original: Original) {
        match node.kind() {
            AstKind::ImportExpression(import) => {
                self.check(import.span, import.source.without_parentheses().span(), ctx, original);
            }
            AstKind::CallExpression(call) => {
                let Expression::Identifier(callee) = call.callee.without_parentheses() else {
                    return;
                };
                if !self.import_functions.iter().any(|name| callee.name == name.as_str()) {
                    return;
                }
                // The originals crash on a call without arguments
                let Some(argument) = call.arguments.first() else { return };
                let path = argument
                    .as_expression()
                    .map_or(argument.span(), |argument| argument.without_parentheses().span());
                self.check(call.span, path, ctx, original);
            }
            _ => {}
        }
    }

    fn check(&self, import: Span, path: Span, ctx: &LintContext<'_>, original: Original) {
        let report = |text: String| OxcDiagnostic::warn(text).with_label(import);
        let source_code = ctx.source_code();
        let comments = source_code.comments_before(path.start);
        if comments.is_empty() && !self.allow_empty {
            ctx.diagnostic(report(
                "dynamic imports require a leading comment with the webpack chunkname".to_string(),
            ));
            return;
        }

        let (style, eager_mode) = match original {
            Original::Import => (&STYLE_IMPORT, &EAGER_IMPORT),
            Original::ImportX => (&STYLE_IMPORT_X, &EAGER_IMPORT_X),
        };
        let Some(chunk_name) = &self.chunk_name else { return };
        let (mut has_chunk_name, mut has_eager_mode) = (false, false);
        // Only the first bad comment is reported
        for comment in comments {
            let value = source_code.text_of(comment.content_span());
            let problem = if comment.is_line() {
                "dynamic imports require a /* foo */ style comment, not a // foo comment"
            } else if !PADDED.is_match(value) {
                "dynamic imports require a block comment padded with spaces - /* foo */"
            } else if !is_valid_object(value) || !style.is_match(value) {
                r#"dynamic imports require a "webpack" comment with valid syntax"#
            } else {
                has_eager_mode |= eager_mode.is_match(value);
                has_chunk_name |= chunk_name.is_match(value);
                continue;
            };
            ctx.diagnostic(report(problem.to_string()));
            return;
        }

        if has_chunk_name && has_eager_mode {
            let fixer = RuleFixer::new(crate::fixer::FixKind::Suggestion, ctx);
            let without = |pattern: &EcmaRegex, message: &'static str| {
                remove_part(comments, pattern, fixer, ctx, original)
                    .map(|fix| fix.with_message(message))
            };
            ctx.diagnostic_with_suggestions(
                report(
                    "dynamic imports using eager mode do not need a webpackChunkName".to_string(),
                ),
                [
                    without(chunk_name, "Remove webpackChunkName"),
                    without(eager_mode, "Remove webpackMode"),
                ]
                .into_iter()
                .flatten(),
            );
        } else if !has_chunk_name && !has_eager_mode && !self.allow_empty {
            let space = if original == Original::ImportX { " " } else { "" };
            ctx.diagnostic(report(format!(
                "dynamic imports require a leading comment in the form /*{space}{}{space}*/",
                self.chunk_format
            )));
        }
    }
}

/// Cuts the first match of `pattern` out of the first comment that has one.
fn remove_part(
    comments: &[Comment],
    pattern: &EcmaRegex,
    fixer: RuleFixer<'_, '_>,
    ctx: &LintContext<'_>,
    original: Original,
) -> Option<RuleFix> {
    let source_code = ctx.source_code();
    let (comment, value, part) = comments.iter().find_map(|comment| {
        let value = source_code.text_of(comment.content_span());
        Some((comment, value, pattern.find(value)?))
    })?;
    let rest = format!("{}{}", &value[..part.start], &value[part.end..]);
    let rest = trim(&rest);
    let rest = rest.strip_suffix(',').unwrap_or(rest);
    if !rest.is_empty() {
        return Some(fixer.replace(comment.span, format!("/* {rest} */")));
    }
    // `eslint-plugin-import-x` also removes the space in front of the comment
    let start = match original {
        Original::Import => comment.span.start,
        Original::ImportX => source_code
            .token_or_comment_before(comment.span.start)
            .map_or(comment.span.start, |before| before.end),
    };
    Some(fixer.delete_range(Span::new(start, comment.span.end)))
}

/// Whether `{<text>}` is an object that JavaScript can build, which is how webpack reads a comment.
fn is_valid_object(text: &str) -> bool {
    let allocator = Allocator::default();
    let source = format!("(function() {{return {{{text}}}}})()");
    let parsed = Source::from_str(&source, SourceType::script(), &allocator).parse();
    if !parsed.diagnostics.is_empty() {
        return false;
    }
    let [Statement::ExpressionStatement(statement)] = parsed.program.body.as_slice() else {
        return true;
    };
    let Expression::CallExpression(call) = statement.expression.without_parentheses() else {
        return true;
    };
    let Expression::FunctionExpression(function) = call.callee.without_parentheses() else {
        return true;
    };
    let Some(body) = &function.body else { return true };
    match body.statements.first() {
        Some(Statement::ReturnStatement(result)) => {
            result.argument.as_ref().is_none_or(can_evaluate)
        }
        _ => true,
    }
}

/// Whether an expression gives a value without an error.
///
/// A name that is not a part of JavaScript throws a `ReferenceError`. Calls and member accesses
/// count as errors as well, because their result would need an interpreter.
fn can_evaluate(expression: &Expression) -> bool {
    match expression.without_parentheses() {
        Expression::Identifier(name) => {
            matches!(name.name.as_str(), "undefined" | "arguments")
                || GLOBALS_BUILTIN.contains_key(name.name.as_str())
        }
        Expression::ObjectExpression(object) => {
            object.properties.iter().all(|property| match property {
                ObjectPropertyKind::ObjectProperty(property) => {
                    can_evaluate(&property.value)
                        && property.key.as_expression().is_none_or(can_evaluate)
                }
                ObjectPropertyKind::MethodProperty(method) => {
                    method.key.as_expression().is_none_or(can_evaluate)
                }
                ObjectPropertyKind::SpreadProperty(spread) => can_evaluate(&spread.argument),
            })
        }
        Expression::ArrayExpression(array) => array.elements.iter().all(|element| match element {
            ArrayExpressionElement::SpreadElement(_) => false,
            ArrayExpressionElement::Elision(_) => true,
            element => element.as_expression().is_none_or(can_evaluate),
        }),
        Expression::UnaryExpression(unary) => {
            // These two accept a name that nothing declares
            let accepts_any_name =
                matches!(unary.operator, UnaryOperator::Typeof | UnaryOperator::Delete);
            (accepts_any_name && unary.argument.without_parentheses().is_identifier_reference())
                || can_evaluate(&unary.argument)
        }
        Expression::BinaryExpression(binary) => {
            can_evaluate(&binary.left) && can_evaluate(&binary.right)
        }
        Expression::LogicalExpression(logical) => {
            // `1 || a` never gets to `a`
            let stops = match logical.operator {
                LogicalOperator::And => is_truthy(&logical.left) == Some(false),
                LogicalOperator::Or => is_truthy(&logical.left) == Some(true),
                LogicalOperator::Coalesce => false,
            };
            can_evaluate(&logical.left) && (stops || can_evaluate(&logical.right))
        }
        Expression::ConditionalExpression(conditional) => {
            let test = is_truthy(&conditional.test);
            can_evaluate(&conditional.test)
                && (test == Some(false) || can_evaluate(&conditional.consequent))
                && (test == Some(true) || can_evaluate(&conditional.alternate))
        }
        Expression::SequenceExpression(sequence) => sequence.expressions.iter().all(can_evaluate),
        Expression::TemplateLiteral(template) => template.expressions.iter().all(can_evaluate),
        Expression::FunctionExpression(_)
        | Expression::ArrowFunctionExpression(_)
        | Expression::ThisExpression(_)
        | Expression::NewTarget(_) => true,
        expression => expression.is_literal(),
    }
}

/// Whether a value counts as true, if it is known.
fn is_truthy(expression: &Expression) -> Option<bool> {
    expression.to_boolean(&WithoutGlobalReferenceInformation {})
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<DynamicImportChunkname>();
}
