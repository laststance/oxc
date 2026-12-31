use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{
        ArrayAssignmentTargetElement, ArrayExpressionElement, ArrayPatternElement,
        FormalParameters, FunctionType, ImportDeclarationSpecifier,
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
        utils::{eslint_tokens::next_location, scope_manager::ecma_version},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct CommaDangle(Box<Config>);

/// One value for every kind of list, or one for each.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum Config {
    All(Value),
    Each(Each),
}

impl Default for Config {
    fn default() -> Self {
        Self::Each(Each::default())
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Value {
    /// Require a trailing comma when the closing token is on a later line, else disallow it.
    AlwaysMultiline,
    /// Require a trailing comma.
    Always,
    /// Disallow a trailing comma.
    #[default]
    Never,
    /// Allow a trailing comma when the closing token is on a later line, else disallow it.
    OnlyMultiline,
    /// Check nothing.
    Ignore,
}

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default)]
pub struct Each {
    arrays: Value,
    objects: Value,
    imports: Value,
    exports: Value,
    functions: Value,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires or disallows a comma after the last item of a list.
    ///
    /// ### Why is this bad?
    ///
    /// Mixing both styles makes diffs noisier and the code harder to scan.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// const list = [1, 2,];
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const list = [1, 2];
    /// ```
    CommaDangle,
    eslint,
    style,
    tokens,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Require or disallow trailing commas.",
);

/// Which option of `Each` covers a node.
#[derive(Clone, Copy)]
enum List {
    Arrays,
    Objects,
    Imports,
    Exports,
    Functions,
}

/// The last element, property, specifier, parameter or argument of a list.
struct LastItem {
    span: Span,
    /// No comma may follow a rest element.
    is_rest: bool,
}

impl LastItem {
    fn new(span: Span) -> Self {
        Self { span, is_rest: false }
    }

    fn rest(span: Span) -> Self {
        Self { span, is_rest: true }
    }
}

impl Rule for CommaDangle {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        if !matches!(
            node.kind(),
            AstKind::ObjectExpression(_)
                | AstKind::ObjectPattern(_)
                | AstKind::ObjectAssignmentTarget(_)
                | AstKind::ArrayExpression(_)
                | AstKind::ArrayPattern(_)
                | AstKind::ArrayAssignmentTarget(_)
                | AstKind::ImportDeclaration(_)
                | AstKind::ExportNamedDeclaration(_)
                | AstKind::ExportFromDeclaration(_)
                | AstKind::Function(_)
                | AstKind::ArrowFunctionExpression(_)
                | AstKind::CallExpression(_)
                | AstKind::NewExpression(_)
        ) {
            return;
        }
        let Some((list, last_item)) = last_item(node) else { return };
        let value = self.value_of(list, ctx);
        if value == Value::Ignore {
            return;
        }
        let checker = Checker { ctx, source_code: ctx.source_code(), node, last_item };
        match value {
            Value::Ignore => {}
            Value::OnlyMultiline if checker.is_multiline() => {}
            Value::AlwaysMultiline if checker.is_multiline() => checker.force_comma(),
            Value::Always => checker.force_comma(),
            Value::Never | Value::AlwaysMultiline | Value::OnlyMultiline => checker.forbid_comma(),
        }
    }
}

impl CommaDangle {
    fn value_of(&self, list: List, ctx: &LintContext) -> Value {
        match &*self.0 {
            // Before ES2017 a comma after the last parameter was a syntax error
            Config::All(_) if matches!(list, List::Functions) && ecma_version(ctx) < 2017 => {
                Value::Ignore
            }
            Config::All(value) => *value,
            Config::Each(each) => match list {
                List::Arrays => each.arrays,
                List::Objects => each.objects,
                List::Imports => each.imports,
                List::Exports => each.exports,
                List::Functions => each.functions,
            },
        }
    }
}

fn last_item(node: &AstNode) -> Option<(List, LastItem)> {
    Some(match node.kind() {
        AstKind::ObjectExpression(object) => {
            (List::Objects, LastItem::new(object.properties.last()?.span()))
        }
        AstKind::ObjectPattern(pattern) => {
            let item = match &pattern.rest {
                Some(rest) => LastItem::rest(rest.span),
                None => LastItem::new(pattern.properties.last()?.span),
            };
            (List::Objects, item)
        }
        AstKind::ObjectAssignmentTarget(target) => {
            let item = match &target.rest {
                Some(rest) => LastItem::rest(rest.span),
                None => LastItem::new(target.properties.last()?.span()),
            };
            (List::Objects, item)
        }
        AstKind::ArrayExpression(array) => {
            let element = array.elements.last()?;
            // A hole is no element
            if matches!(element, ArrayExpressionElement::Elision(_)) {
                return None;
            }
            (List::Arrays, LastItem::new(element.span()))
        }
        AstKind::ArrayPattern(pattern) => {
            let item = if let Some(rest) = &pattern.rest {
                LastItem::rest(rest.span)
            } else {
                let element = pattern.elements.last()?;
                if matches!(element, ArrayPatternElement::Elision(_)) {
                    return None;
                }
                LastItem::new(element.span())
            };
            (List::Arrays, item)
        }
        AstKind::ArrayAssignmentTarget(target) => {
            let item = if let Some(rest) = &target.rest {
                LastItem::rest(rest.span)
            } else {
                let element = target.elements.last()?;
                if matches!(element, ArrayAssignmentTargetElement::Elision(_)) {
                    return None;
                }
                LastItem::new(element.span())
            };
            (List::Arrays, item)
        }
        AstKind::ImportDeclaration(declaration) => {
            let specifier = declaration.specifiers.as_ref()?.last()?;
            // Only braces can hold a trailing comma
            let ImportDeclarationSpecifier::ImportSpecifier(specifier) = specifier else {
                return None;
            };
            (List::Imports, LastItem::new(specifier.span))
        }
        AstKind::ExportNamedDeclaration(declaration) => {
            (List::Exports, LastItem::new(declaration.specifiers.last()?.span))
        }
        AstKind::ExportFromDeclaration(declaration) => {
            (List::Exports, LastItem::new(declaration.specifiers.last()?.span))
        }
        // ESTree has other names for functions without a body
        AstKind::Function(function)
            if matches!(
                function.r#type,
                FunctionType::FunctionDeclaration | FunctionType::FunctionExpression
            ) =>
        {
            let this = function.this_param.as_ref().map(|this| LastItem::new(this.span));
            (List::Functions, last_parameter(&function.params).or(this)?)
        }
        AstKind::ArrowFunctionExpression(arrow) => {
            (List::Functions, last_parameter(&arrow.params)?)
        }
        AstKind::CallExpression(call) => {
            (List::Functions, LastItem::new(call.arguments.last()?.span()))
        }
        AstKind::NewExpression(call) => {
            (List::Functions, LastItem::new(call.arguments.last()?.span()))
        }
        _ => return None,
    })
}

fn last_parameter(params: &FormalParameters) -> Option<LastItem> {
    match &params.rest {
        Some(rest) => Some(LastItem::rest(rest.span)),
        None => params.items.last().map(|param| LastItem::new(param.span)),
    }
}

/// One list of one file.
struct Checker<'c, 'n, 'a> {
    ctx: &'c LintContext<'a>,
    source_code: SourceCode<'c>,
    node: &'n AstNode<'a>,
    last_item: LastItem,
}

impl<'c> Checker<'c, '_, '_> {
    /// The trailing comma, or the token that a trailing comma would follow.
    fn trailing_token(&self) -> Option<&'c Token> {
        let source_code = &self.source_code;
        match self.node.kind() {
            // The token before the closing one
            AstKind::ObjectExpression(_)
            | AstKind::ArrayExpression(_)
            | AstKind::CallExpression(_)
            | AstKind::NewExpression(_) => {
                let closing = source_code.last_token(self.node.kind().span())?;
                source_code.token_before(closing.start())
            }
            _ => source_code
                .token_after(self.last_item.span.end)
                .filter(|token| token.kind() == Kind::Comma)
                .or_else(|| source_code.last_token(self.last_item.span)),
        }
    }

    /// Whether the token that closes the list sits on a later line.
    fn is_multiline(&self) -> bool {
        let Some(penultimate) = self.trailing_token() else { return false };
        self.source_code
            .token_after(penultimate.end())
            .is_some_and(|last| !self.source_code.is_same_line(penultimate.end(), last.end()))
    }

    fn forbid_comma(&self) {
        let Some(comma) = self.trailing_token() else { return };
        if comma.kind() != Kind::Comma {
            return;
        }
        let source_code = &self.source_code;
        // The fix spans both neighbors, so that no other fix adds or removes items meanwhile
        let start = source_code.token_before(comma.start()).unwrap_or(comma).start();
        let end = source_code.token_after(comma.end()).unwrap_or(comma).end();
        let kept = format!(
            "{}{}",
            source_code.text_of(Span::new(start, comma.start())),
            source_code.text_of(Span::new(comma.end(), end)),
        );
        self.ctx.diagnostic_with_fix(
            OxcDiagnostic::warn("Unexpected trailing comma.").with_label(comma.span()),
            |fixer| fixer.replace(Span::new(start, end), kept),
        );
    }

    fn force_comma(&self) {
        if self.last_item.is_rest {
            self.forbid_comma();
            return;
        }
        let Some(token) = self.trailing_token() else { return };
        if token.kind() == Kind::Comma {
            return;
        }
        let source_code = &self.source_code;
        let location = Span::new(token.end(), next_location(source_code, token.end()));
        // The same wider range as above, up to the next token
        let end = source_code.token_after(token.end()).unwrap_or(token).end();
        let kept = format!(
            "{},{}",
            source_code.value(token),
            source_code.text_of(Span::new(token.end(), end)),
        );
        self.ctx.diagnostic_with_fix(
            OxcDiagnostic::warn("Missing trailing comma.").with_label(location),
            |fixer| fixer.replace(Span::new(token.start(), end), kept),
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<CommaDangle>();
}
