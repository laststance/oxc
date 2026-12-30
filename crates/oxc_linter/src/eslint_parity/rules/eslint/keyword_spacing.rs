use rustc_hash::{FxHashMap, FxHashSet};
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{
        BinaryOperator, FunctionType, MethodDefinitionKind, MethodDefinitionType, ObjectMethodKind,
        PropertyDefinitionType, PropertyKey, StringLiteral,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::{Kind, Token};
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::{
        SourceCode,
        utils::eslint_spacing::{ecma_version, is_keyword},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct KeywordSpacing(Box<Config>);

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(default)]
pub struct Config {
    /// Whether a space must precede a keyword.
    before: bool,
    /// Whether a space must follow a keyword.
    after: bool,
    /// Other settings for single keywords, such as `if` or `else`.
    overrides: FxHashMap<String, Override>,
}

impl Default for Config {
    fn default() -> Self {
        Self { before: true, after: true, overrides: FxHashMap::default() }
    }
}

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
pub struct Override {
    before: Option<bool>,
    after: Option<bool>,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires or disallows spaces before and after keywords.
    ///
    /// ### Why is this bad?
    ///
    /// Keywords mark the structure of the code. Uneven spacing around them hides it.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// <!-- oxfmt-ignore-start -->
    /// ```js
    /// if (foo) {}else{}
    /// ```
    /// <!-- oxfmt-ignore-end -->
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// if (foo) {} else {}
    /// ```
    KeywordSpacing,
    eslint,
    style,
    tokens,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Enforce consistent spacing before and after keywords.",
);

/// Which neighbors need a check. The original lists them as regular expressions.
type Pattern = fn(&str) -> bool;

fn previous_token(value: &str) -> bool {
    matches!(value, ")" | "]" | "}" | ">")
}

fn next_token(value: &str) -> bool {
    matches!(value, "(" | "[" | "{" | "<" | "~" | "!" | "+" | "++" | "-" | "--")
}

/// Around `import` and `export`
fn previous_token_of_module(value: &str) -> bool {
    value == "*" || previous_token(value)
}

fn next_token_of_module(value: &str) -> bool {
    matches!(value, "{" | "*")
}

/// State for one file.
struct Checker<'c, 'a> {
    ctx: &'c LintContext<'a>,
    source_code: SourceCode<'c>,
    config: &'c Config,
    /// The `>` of each comparison, which `space-infix-ops` handles.
    ignored: FxHashSet<u32>,
    is_typescript: bool,
    ecma_version: u64,
}

impl Rule for KeywordSpacing {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run_once(&self, ctx: &LintContext) {
        let mut checker = Checker {
            ctx,
            source_code: ctx.source_code(),
            config: &self.0,
            ignored: FxHashSet::default(),
            is_typescript: ctx.source_type().is_typescript(),
            ecma_version: ecma_version(ctx),
        };
        for node in ctx.nodes() {
            if let AstKind::BinaryExpression(binary) = node.kind()
                && binary.operator == BinaryOperator::GreaterThan
                && let Some(operator) = checker.token_before_operand(binary.right.span().start)
            {
                checker.ignored.insert(operator.start());
            }
        }
        for node in ctx.nodes() {
            checker.check(node);
        }
    }
}

impl<'c> Checker<'c, '_> {
    fn check(&self, node: &AstNode) {
        match node.kind() {
            AstKind::DebuggerStatement(statement) => self.around_first_token(statement.span),
            AstKind::WithStatement(statement) => self.around_first_token(statement.span),
            AstKind::BreakStatement(statement) => self.around_first_token(statement.span),
            AstKind::ContinueStatement(statement) => self.around_first_token(statement.span),
            AstKind::ReturnStatement(statement) => self.around_first_token(statement.span),
            AstKind::ThrowStatement(statement) => self.around_first_token(statement.span),
            AstKind::SwitchStatement(statement) => self.around_first_token(statement.span),
            AstKind::SwitchCase(case) => self.around_first_token(case.span),
            AstKind::ForStatement(statement) => self.around_first_token(statement.span),
            AstKind::WhileStatement(statement) => self.around_first_token(statement.span),
            AstKind::VariableDeclaration(statement) => self.around_first_token(statement.span),
            AstKind::StaticBlock(block) => self.around_first_token(block.span),
            AstKind::TryStatement(statement) => {
                self.around_first_token(statement.span);
                if let Some(handler) = &statement.handler {
                    self.around_first_token(handler.span);
                }
                if let Some(finalizer) = &statement.finalizer {
                    self.around_keyword_before(finalizer.span.start);
                }
            }
            AstKind::IfStatement(statement) => {
                self.around_first_token(statement.span);
                if let Some(alternate) = &statement.alternate {
                    self.around_keyword_before(alternate.span().start);
                }
            }
            AstKind::DoWhileStatement(statement) => {
                self.around_first_token(statement.span);
                self.around_keyword_before(statement.test.span().start);
            }
            AstKind::ForInStatement(statement) => {
                self.around_first_token(statement.span);
                self.around_in_or_of(statement.right.span().start);
            }
            AstKind::ForOfStatement(statement) => {
                if statement.r#await {
                    // `for await`: the space before `for` and after `await`
                    let tokens = self.source_code.tokens_in(statement.span);
                    if let [first, second, ..] = tokens {
                        self.before(first, previous_token);
                        self.after(second, next_token);
                    }
                } else {
                    self.around_first_token(statement.span);
                }
                self.around_in_or_of(statement.right.span().start);
            }
            AstKind::Class(class) => {
                let start = class.decorators.first().map_or(class.span.start, |decorator| {
                    decorator.span.start.min(class.span.start)
                });
                self.around_first_token(Span::new(start, class.span.end));
                if let Some(super_class) = class.heritage_expression() {
                    self.around_keyword_before(super_class.span().start);
                }
            }
            AstKind::ImportDeclaration(declaration) => {
                self.module_declaration(declaration.span, Some(&declaration.source));
            }
            AstKind::ExportDeclaration(declaration) => {
                self.module_declaration(declaration.span, None);
            }
            AstKind::ExportNamedDeclaration(declaration) => {
                self.module_declaration(declaration.span, None);
            }
            AstKind::ExportFromDeclaration(declaration) => {
                self.module_declaration(declaration.span, Some(&declaration.source));
            }
            AstKind::ExportDefaultDeclaration(declaration) => {
                let Some(first) = self.module_first_token(declaration.span) else { return };
                // `default`
                if let Some(second) = self.source_code.token_after(first.end()) {
                    self.around(second);
                }
            }
            AstKind::ExportAllDeclaration(declaration) => {
                if self.module_first_token(declaration.span).is_none() {
                    return;
                }
                if let Some(exported) = &declaration.exported {
                    self.module_keyword_before(exported.span().start);
                }
                self.module_keyword_before(declaration.source.span.start);
            }
            AstKind::Function(function)
                if matches!(
                    function.r#type,
                    FunctionType::FunctionDeclaration | FunctionType::FunctionExpression
                ) =>
            {
                self.function(function.span);
            }
            AstKind::ArrowFunctionExpression(arrow) => self.function(arrow.span),
            AstKind::AwaitExpression(expression) => {
                if let Some(first) = self.source_code.first_token(expression.span) {
                    self.before(first, previous_token);
                }
            }
            AstKind::NewExpression(expression) => self.before_first_token(expression.span),
            AstKind::Super(expression) => self.before_first_token(expression.span),
            AstKind::ThisExpression(expression) => {
                // ESTree calls the `this` of `<this.Foo />` a `JSXIdentifier`
                if !matches!(
                    self.ctx.nodes().parent_kind(node.id()),
                    AstKind::JSXMemberExpression(_)
                        | AstKind::JSXOpeningElement(_)
                        | AstKind::JSXClosingElement(_)
                ) {
                    self.before_first_token(expression.span);
                }
            }
            AstKind::UnaryExpression(expression) => self.before_first_token(expression.span),
            AstKind::YieldExpression(expression) => self.before_first_token(expression.span),
            AstKind::ImportSpecifier(specifier) => {
                if specifier.imported.span().start != specifier.local.span.start
                    && let Some(keyword) =
                        self.source_code.token_before(specifier.local.span.start)
                {
                    self.before(keyword, previous_token_of_module);
                }
            }
            AstKind::ExportSpecifier(specifier) => {
                if specifier.local.span().start != specifier.exported.span().start {
                    self.module_keyword_before(specifier.exported.span().start);
                }
            }
            AstKind::ImportNamespaceSpecifier(specifier) => {
                if let Some(keyword) = self.source_code.tokens_in(specifier.span).get(1) {
                    self.before(keyword, previous_token_of_module);
                }
            }
            AstKind::MethodDefinition(method)
                if method.r#type == MethodDefinitionType::MethodDefinition =>
            {
                if method.r#static {
                    self.around_first_token(method.span);
                }
                if matches!(method.kind, MethodDefinitionKind::Get | MethodDefinitionKind::Set)
                    || method.value.r#async
                {
                    self.around_accessor_keyword(&method.key);
                }
            }
            AstKind::PropertyDefinition(property)
                if property.r#type == PropertyDefinitionType::PropertyDefinition
                    && property.r#static =>
            {
                self.around_first_token(property.span);
            }
            AstKind::ObjectMethodProperty(property) => {
                if property.kind != ObjectMethodKind::Method || property.value.r#async {
                    self.around_accessor_keyword(&property.key);
                }
            }
            _ => {}
        }
    }

    fn is_keyword(&self, token: &Token) -> bool {
        is_keyword(token, self.is_typescript, self.ecma_version)
    }

    /// Token types that need a check whatever their text is.
    fn has_checked_type(token: &Token) -> bool {
        matches!(
            token.kind(),
            Kind::RegExp
                | Kind::Str
                | Kind::NoSubstitutionTemplate
                | Kind::TemplateHead
                | Kind::TemplateMiddle
                | Kind::TemplateTail
                | Kind::PrivateIdentifier
        )
    }

    fn wants(&self, keyword: &str, before: bool) -> bool {
        let fallback = if before { self.config.before } else { self.config.after };
        self.config
            .overrides
            .get(keyword)
            .and_then(|value| if before { value.before } else { value.after })
            .unwrap_or(fallback)
    }

    /// Checks the space between a keyword and the token before it.
    fn before(&self, token: &Token, pattern: Pattern) {
        let source_code = &self.source_code;
        let Some(previous) = source_code.token_before(token.start()) else { return };
        // A template part that ends with `${` is an opening paren
        if !(Self::has_checked_type(previous) || pattern(source_code.value(previous)))
            || matches!(previous.kind(), Kind::TemplateHead | Kind::TemplateMiddle)
            || self.ignored.contains(&previous.start())
            || !source_code.is_same_line(previous.end(), token.start())
        {
            return;
        }
        let gap = Span::new(previous.end(), token.start());
        let has_space = source_code.is_space_between(gap.start, gap.end);
        let value = source_code.value(token);
        match (self.wants(value, true), has_space) {
            (true, false) => self.ctx.diagnostic_with_fix(
                OxcDiagnostic::warn(format!("Expected space(s) before \"{value}\"."))
                    .with_label(token.span()),
                |fixer| fixer.replace(Span::empty(token.start()), " "),
            ),
            (false, true) => self.ctx.diagnostic_with_fix(
                OxcDiagnostic::warn(format!("Unexpected space(s) before \"{value}\"."))
                    .with_label(gap),
                |fixer| fixer.delete_range(gap),
            ),
            _ => {}
        }
    }

    /// Checks the space between a keyword and the token after it.
    fn after(&self, token: &Token, pattern: Pattern) {
        let source_code = &self.source_code;
        let Some(next) = source_code.token_after(token.end()) else { return };
        // A template part that starts with `}` is a closing paren
        if !(Self::has_checked_type(next) || pattern(source_code.value(next)))
            || matches!(next.kind(), Kind::TemplateMiddle | Kind::TemplateTail)
            || self.ignored.contains(&next.start())
            || !source_code.is_same_line(token.end(), next.start())
        {
            return;
        }
        let gap = Span::new(token.end(), next.start());
        let has_space = source_code.is_space_between(gap.start, gap.end);
        let value = source_code.value(token);
        match (self.wants(value, false), has_space) {
            (true, false) => self.ctx.diagnostic_with_fix(
                OxcDiagnostic::warn(format!("Expected space(s) after \"{value}\"."))
                    .with_label(token.span()),
                |fixer| fixer.replace(Span::empty(token.end()), " "),
            ),
            (false, true) => self.ctx.diagnostic_with_fix(
                OxcDiagnostic::warn(format!("Unexpected space(s) after \"{value}\"."))
                    .with_label(gap),
                |fixer| fixer.delete_range(gap),
            ),
            _ => {}
        }
    }

    fn around(&self, token: &Token) {
        self.before(token, previous_token);
        self.after(token, next_token);
    }

    fn around_first_token(&self, span: Span) {
        if let Some(first) = self.source_code.first_token(span)
            && self.is_keyword(first)
        {
            self.around(first);
        }
    }

    fn before_first_token(&self, span: Span) {
        if let Some(first) = self.source_code.first_token(span)
            && self.is_keyword(first)
        {
            self.before(first, previous_token);
        }
    }

    /// For `else`, `finally`, `while` of a `do`, and `extends`.
    fn around_keyword_before(&self, offset: u32) {
        if let Some(keyword) =
            self.source_code.find_token_before(offset, |token| self.is_keyword(token))
        {
            self.around(keyword);
        }
    }

    /// The last token before an operand that is not one of its `(`.
    fn token_before_operand(&self, offset: u32) -> Option<&'c Token> {
        self.source_code.find_token_before(offset, |token| token.kind() != Kind::LParen)
    }

    fn around_in_or_of(&self, right: u32) {
        let Some(keyword) = self.token_before_operand(right) else { return };
        let previous = self.source_code.token_before(keyword.start());
        // `#x in object` belongs to `space-infix-ops`
        if previous.is_none_or(|token| token.kind() != Kind::PrivateIdentifier) {
            self.before(keyword, previous_token);
        }
        self.after(keyword, next_token);
    }

    fn function(&self, span: Span) {
        let Some(first) = self.source_code.first_token(span) else { return };
        let value = self.source_code.value(first);
        // Any first token `async` counts, also a parameter of that name
        if (self.is_keyword(first) && value == "function") || value == "async" {
            self.before(first, previous_token);
        }
    }

    /// `get`, `set` or `async` before the name of a method.
    fn around_accessor_keyword(&self, key: &PropertyKey) {
        if let Some(keyword) = self.source_code.find_token_before(key.span().start, |token| {
            matches!(token.kind(), Kind::Get | Kind::Set | Kind::Async)
        }) {
            self.around(keyword);
        }
    }

    /// `as` or `from`, which precede a name or a path.
    fn module_keyword_before(&self, offset: u32) {
        if let Some(keyword) = self.source_code.token_before(offset) {
            self.before(keyword, previous_token_of_module);
            self.after(keyword, next_token_of_module);
        }
    }

    /// Checks `import` or `export` and returns that token.
    fn module_first_token(&self, span: Span) -> Option<&'c Token> {
        let first = self.source_code.first_token(span)?;
        self.before(first, previous_token_of_module);
        self.after(first, next_token_of_module);
        Some(first)
    }

    fn module_declaration(&self, span: Span, source: Option<&StringLiteral>) {
        if self.module_first_token(span).is_some()
            && let Some(source) = source
        {
            // For `import "a"` this is `import` again, which the original then reports twice
            self.module_keyword_before(source.span.start);
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<KeywordSpacing>();
}
