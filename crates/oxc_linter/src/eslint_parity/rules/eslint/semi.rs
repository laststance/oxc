use std::cell::OnceCell;

use rustc_hash::FxHashSet;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{
        ArrowFunctionBody, ExportDefaultDeclarationKind, FunctionType, PropertyDefinition,
        PropertyDefinitionType, PropertyKey,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Token;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::{
        SourceCode,
        utils::eslint_spacing::{is_closing_brace, is_semicolon, next_location},
    },
    rule::{Rule, TupleRuleConfig},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct Semi(Box<Config>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default)]
pub struct Config(Mode, Options);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Mode {
    /// Require a semicolon at the end of statements.
    #[default]
    Always,
    /// Disallow semicolons wherever automatic semicolon insertion adds them.
    Never,
}

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
struct Options {
    /// With `never`: whether a line that starts like a continuation needs a `;` before it.
    before_statement_continuation_chars: ContinuationChars,
    /// With `always`: allows no `;` before the `}` of a block written on one line.
    omit_last_in_one_line_block: bool,
    /// With `always`: allows no `;` before the `}` of a class body written on one line.
    omit_last_in_one_line_class_body: bool,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum ContinuationChars {
    Always,
    #[default]
    Any,
    Never,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires or disallows semicolons at the end of statements.
    ///
    /// ### Why is this bad?
    ///
    /// Code that mixes both styles is harder to read, and a missing semicolon can join two lines
    /// into one statement.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// const name = "ESLint"
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const name = "ESLint";
    /// ```
    Semi,
    eslint,
    style,
    tokens,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Require or disallow semicolons instead of ASI.",
);

/// State for one file.
struct Checker<'c, 'a> {
    ctx: &'c LintContext<'a>,
    source_code: SourceCode<'c>,
    /// Where the `}` of each arrow function block ends. Only one option reads it.
    arrow_body_ends: OnceCell<FxHashSet<u32>>,
}

impl Rule for Semi {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<TupleRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run_once(&self, ctx: &LintContext) {
        let checker =
            Checker { ctx, source_code: ctx.source_code(), arrow_body_ends: OnceCell::new() };
        for node in ctx.nodes() {
            let span = match node.kind() {
                // The declaration in the head of a `for` has no semicolon of its own
                AstKind::VariableDeclaration(declaration) if !is_for_head(node, ctx) => {
                    declaration.span
                }
                AstKind::ExpressionStatement(statement) => statement.span,
                // ESTree sees a directive as an expression statement
                AstKind::Directive(directive) => directive.span,
                AstKind::ReturnStatement(statement) => statement.span,
                AstKind::ThrowStatement(statement) => statement.span,
                AstKind::DoWhileStatement(statement) => statement.span,
                AstKind::DebuggerStatement(statement) => statement.span,
                AstKind::BreakStatement(statement) => statement.span,
                AstKind::ContinueStatement(statement) => statement.span,
                AstKind::ImportDeclaration(declaration) => declaration.span,
                AstKind::ExportAllDeclaration(declaration) => declaration.span,
                AstKind::ExportNamedDeclaration(declaration) => declaration.span,
                AstKind::ExportFromDeclaration(declaration) => declaration.span,
                AstKind::ExportDefaultDeclaration(declaration)
                    if !is_hoistable_declaration(&declaration.declaration) =>
                {
                    declaration.span
                }
                AstKind::PropertyDefinition(property)
                    if property.r#type == PropertyDefinitionType::PropertyDefinition =>
                {
                    property.span
                }
                _ => continue,
            };
            self.check(node, span, &checker);
        }
    }
}

impl Semi {
    fn check(&self, node: &AstNode, span: Span, checker: &Checker) {
        let Config(mode, options) = &*self.0;
        let source_code = &checker.source_code;
        let Some(last) = source_code.last_token(span) else { return };
        let is_semi = is_semicolon(last);
        let property = match node.kind() {
            AstKind::PropertyDefinition(property) => Some(property),
            _ => None,
        };

        if *mode == Mode::Never {
            if is_semi {
                if self.can_remove_semicolon(node, span, last, checker) {
                    report_extra(last, checker);
                }
            } else if options.before_statement_continuation_chars == ContinuationChars::Always
                && property.is_none()
                && maybe_asi_hazard_before(source_code, source_code.token_after(span.end))
            {
                report_missing(last, checker);
            }
        } else {
            let one_liner = (options.omit_last_in_one_line_block
                && is_last_in_one_liner_block(node, span, checker))
                || (options.omit_last_in_one_line_class_body
                    && is_last_in_one_liner_class_body(node, span, checker));
            if is_semi && one_liner {
                report_extra(last, checker);
            } else if !is_semi && !one_liner {
                report_missing(last, checker);
            }
        }
    }

    /// Whether the code means the same without the `;` that ends this node.
    fn can_remove_semicolon(
        &self,
        node: &AstNode,
        span: Span,
        semi: &Token,
        checker: &Checker,
    ) -> bool {
        let source_code = &checker.source_code;
        let next = source_code.token_after(span.end);
        // `;;` or `;}`
        let after_semi = source_code.token_after(semi.end());
        if after_semi.is_none_or(|token| is_closing_brace(token) || is_semicolon(token)) {
            return true;
        }
        let property = match node.kind() {
            AstKind::PropertyDefinition(property) => Some(property),
            _ => None,
        };
        if property.is_some_and(|property| is_class_field_asi_hazard(property, source_code)) {
            return false;
        }
        let previous = source_code.token_before(semi.start());
        // A one-liner keeps its semicolons
        if let (Some(previous), Some(next)) = (previous, next)
            && source_code.is_same_line(previous.end(), next.start())
        {
            return false;
        }
        // Continuation characters do not apply to class fields
        if property.is_none()
            && self.0.1.before_statement_continuation_chars == ContinuationChars::Never
            && !maybe_asi_hazard_after(node, previous, checker)
        {
            return true;
        }
        !maybe_asi_hazard_before(source_code, next)
    }
}

/// Whether the node is the `init` of a `for` or the `left` of a `for`-`in` or `for`-`of`.
fn is_for_head(node: &AstNode, ctx: &LintContext) -> bool {
    let span = node.kind().span();
    match ctx.nodes().parent_kind(node.id()) {
        AstKind::ForStatement(statement) => {
            statement.init.as_ref().is_some_and(|init| init.span() == span)
        }
        AstKind::ForInStatement(statement) => statement.left.span() == span,
        AstKind::ForOfStatement(statement) => statement.left.span() == span,
        _ => false,
    }
}

/// Whether ESTree calls it `ClassDeclaration` or `FunctionDeclaration`.
fn is_hoistable_declaration(declaration: &ExportDefaultDeclarationKind) -> bool {
    match declaration {
        ExportDefaultDeclarationKind::ClassDeclaration(_) => true,
        // A function without a body is a `TSDeclareFunction`, which gets checked
        ExportDefaultDeclarationKind::FunctionDeclaration(function) => {
            function.r#type == FunctionType::FunctionDeclaration
        }
        _ => false,
    }
}

/// Whether a class field needs its `;` whatever follows on the next line.
fn is_class_field_asi_hazard(property: &PropertyDefinition, source_code: &SourceCode) -> bool {
    // A computed `[get]` is another variant of the key
    if let PropertyKey::StaticIdentifier(key) = &property.key
        && matches!(key.name.as_str(), "get" | "set" | "static")
    {
        // `static static` is clear, other such names are clear with a value
        let is_static_static = property.r#static && key.name == "static";
        if !is_static_static && property.value.is_none() {
            return true;
        }
    }
    source_code
        .token_after(property.span.end)
        .is_some_and(|token| matches!(source_code.value(token), "*" | "in" | "instanceof"))
}

/// Whether the next line could continue this statement.
fn maybe_asi_hazard_after(node: &AstNode, previous: Option<&Token>, checker: &Checker) -> bool {
    match node.kind() {
        AstKind::DoWhileStatement(_)
        | AstKind::BreakStatement(_)
        | AstKind::ContinueStatement(_)
        | AstKind::DebuggerStatement(_)
        | AstKind::ImportDeclaration(_)
        | AstKind::ExportAllDeclaration(_) => false,
        AstKind::ReturnStatement(statement) => statement.argument.is_some(),
        // ESTree names both `ExportNamedDeclaration`, and neither holds a declaration
        AstKind::ExportNamedDeclaration(_) | AstKind::ExportFromDeclaration(_) => false,
        // A `}` that closes an arrow function body ends the expression
        _ => !previous.is_some_and(|token| {
            is_closing_brace(token)
                && checker
                    .arrow_body_ends
                    .get_or_init(|| arrow_body_ends(checker.ctx))
                    .contains(&token.end())
        }),
    }
}

fn arrow_body_ends(ctx: &LintContext) -> FxHashSet<u32> {
    ctx.nodes()
        .iter()
        .filter_map(|node| match node.kind() {
            AstKind::ArrowFunctionExpression(arrow) => match &arrow.body {
                ArrowFunctionBody::FunctionBody(body) => Some(body.span.end),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

/// Whether the token could continue the statement before it.
fn maybe_asi_hazard_before(source_code: &SourceCode, token: Option<&Token>) -> bool {
    token.is_some_and(|token| {
        let value = source_code.value(token);
        value.starts_with(['-', '[', '(', '/', '+', '`']) && value != "++" && value != "--"
    })
}

fn is_last_in_one_liner_block(node: &AstNode, span: Span, checker: &Checker) -> bool {
    let source_code = &checker.source_code;
    if !source_code.token_after(span.end).is_some_and(is_closing_brace) {
        return false;
    }
    match checker.ctx.nodes().parent_kind(node.id()) {
        // ESTree calls a function body `BlockStatement` too
        parent @ (AstKind::BlockStatement(_) | AstKind::FunctionBody(_)) => {
            source_code.is_same_line(parent.span().start, parent.span().end)
        }
        AstKind::StaticBlock(block) => source_code
            .tokens_in(block.span)
            .get(1)
            .is_some_and(|brace| source_code.is_same_line(brace.start(), block.span.end)),
        _ => false,
    }
}

fn is_last_in_one_liner_class_body(node: &AstNode, span: Span, checker: &Checker) -> bool {
    let source_code = &checker.source_code;
    if !source_code.token_after(span.end).is_some_and(is_closing_brace) {
        return false;
    }
    let AstKind::ClassBody(body) = checker.ctx.nodes().parent_kind(node.id()) else { return false };
    source_code.is_same_line(body.span.start, body.span.end)
}

fn report_missing(last: &Token, checker: &Checker) {
    let end = last.end();
    let location = Span::new(end, next_location(&checker.source_code, end));
    checker.ctx.diagnostic_with_fix(
        OxcDiagnostic::warn("Missing semicolon.").with_label(location),
        |fixer| fixer.replace(Span::empty(end), ";"),
    );
}

fn report_extra(semi: &Token, checker: &Checker) {
    let source_code = &checker.source_code;
    // The fix spans both neighbors, so that no other fix of the same pass touches them
    let start = source_code.token_before(semi.start()).unwrap_or(semi).start();
    let end = source_code.token_after(semi.end()).unwrap_or(semi).end();
    let kept = format!(
        "{}{}",
        source_code.text_of(Span::new(start, semi.start())),
        source_code.text_of(Span::new(semi.end(), end)),
    );
    checker.ctx.diagnostic_with_fix(
        OxcDiagnostic::warn("Extra semicolon.").with_label(semi.span()),
        |fixer| fixer.replace(Span::new(start, end), kept),
    );
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<Semi>();
}
