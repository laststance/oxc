use std::cell::OnceCell;

use rustc_hash::FxHashSet;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{AstKind, ast::ImportDeclarationSpecifier};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::{Kind, Token};
use oxc_semantic::AstNode;
use oxc_span::{GetSpan, Span};

use crate::{
    context::LintContext,
    eslint_parity::SourceCode,
    rule::{Rule, TupleRuleConfig},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct ObjectCurlySpacing(Box<Config>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default)]
pub struct Config(Mode, Options);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Mode {
    /// Require a space inside braces.
    Always,
    /// Disallow spaces inside braces.
    #[default]
    Never,
}

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
struct Options {
    /// Overrides the setting before the `}` of an object that ends with an array.
    arrays_in_objects: Option<bool>,
    /// Overrides the setting before the `}` of an object that ends with an object.
    objects_in_objects: Option<bool>,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires or disallows spaces inside the braces of objects, patterns, imports and exports.
    ///
    /// ### Why is this bad?
    ///
    /// Mixed spacing inside braces makes code look uneven.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// const object = { foo: 1 };
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const object = {foo: 1};
    /// ```
    ObjectCurlySpacing,
    eslint,
    style,
    tokens,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Enforce consistent spacing inside braces.",
);

/// State for one file.
struct Checker<'c, 'a> {
    ctx: &'c LintContext<'a>,
    source_code: SourceCode<'c>,
    spaced: bool,
    /// The last tokens before `}` that reverse `spaced`.
    arrays_exception: bool,
    objects_exception: bool,
    /// Where an array literal ends.
    array_ends: OnceCell<FxHashSet<u32>>,
    /// Where an object literal or pattern ends.
    object_ends: OnceCell<FxHashSet<u32>>,
}

impl Rule for ObjectCurlySpacing {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<TupleRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run_once(&self, ctx: &LintContext) {
        let Config(mode, options) = &*self.0;
        let spaced = *mode == Mode::Always;
        let checker = Checker {
            ctx,
            source_code: ctx.source_code(),
            spaced,
            arrays_exception: options.arrays_in_objects == Some(!spaced),
            objects_exception: options.objects_in_objects == Some(!spaced),
            array_ends: OnceCell::new(),
            object_ends: OnceCell::new(),
        };
        for node in ctx.nodes() {
            checker.check(node.kind());
        }
    }
}

impl<'c> Checker<'c, '_> {
    fn check(&self, node: AstKind) {
        match node {
            AstKind::ObjectExpression(object) => {
                self.check_object(object.span, object.properties.last().map(GetSpan::span));
            }
            AstKind::ObjectPattern(pattern) => {
                let last = pattern
                    .rest
                    .as_ref()
                    .map(|rest| rest.span)
                    .or_else(|| pattern.properties.last().map(|property| property.span));
                self.check_object(pattern.span, last);
            }
            AstKind::ObjectAssignmentTarget(target) => {
                let last = target
                    .rest
                    .as_ref()
                    .map(|rest| rest.span)
                    .or_else(|| target.properties.last().map(GetSpan::span));
                self.check_object(target.span, last);
            }
            AstKind::ImportDeclaration(declaration) => {
                let Some(specifiers) = &declaration.specifiers else { return };
                let is_named = |specifier: &&ImportDeclarationSpecifier| {
                    matches!(specifier, ImportDeclarationSpecifier::ImportSpecifier(_))
                };
                if let Some(last) = specifiers.last().filter(is_named)
                    && let Some(first) = specifiers.iter().find(is_named)
                {
                    self.check_specifiers(first.span(), last.span());
                }
            }
            AstKind::ExportNamedDeclaration(declaration) => {
                if let (Some(first), Some(last)) =
                    (declaration.specifiers.first(), declaration.specifiers.last())
                {
                    self.check_specifiers(first.span, last.span);
                }
            }
            AstKind::ExportFromDeclaration(declaration) => {
                if let (Some(first), Some(last)) =
                    (declaration.specifiers.first(), declaration.specifiers.last())
                {
                    self.check_specifiers(first.span, last.span);
                }
            }
            _ => {}
        }
    }

    fn check_object(&self, span: Span, last_property: Option<Span>) {
        let Some(last_property) = last_property else { return };
        let Some(first) = self.source_code.first_token(span) else { return };
        let Some(last) = self
            .source_code
            .find_token_after(last_property.end, |token| token.kind() == Kind::RCurly)
        else {
            return;
        };
        self.check_braces(first, last);
    }

    /// The braces around the specifiers of an import or export.
    fn check_specifiers(&self, first_specifier: Span, last_specifier: Span) {
        let Some(first) = self.source_code.token_before(first_specifier.start) else { return };
        let Some(last) = self
            .source_code
            .find_token_after(last_specifier.end, |token| token.kind() != Kind::Comma)
        else {
            return;
        };
        self.check_braces(first, last);
    }

    fn check_braces(&self, first: &Token, last: &'c Token) {
        let source_code = &self.source_code;
        let (Some(second), Some(penultimate)) = (
            source_code.token_or_comment_after(first.end()),
            source_code.token_or_comment_before(last.start()),
        ) else {
            return;
        };

        if source_code.is_same_line(first.end(), second.start) {
            let has_space = source_code.is_space_between(first.end(), second.start);
            let brace = source_code.value(first);
            if self.spaced && !has_space {
                self.ctx.diagnostic_with_fix(
                    OxcDiagnostic::warn(format!("A space is required after '{brace}'."))
                        .with_label(first.span()),
                    |fixer| fixer.replace(Span::empty(first.end()), " "),
                );
            }
            if !self.spaced && has_space && !source_code.text_of(second).starts_with("//") {
                let gap = Span::new(first.end(), second.start);
                self.ctx.diagnostic_with_fix(
                    OxcDiagnostic::warn(format!("There should be no space after '{brace}'."))
                        .with_label(gap),
                    |fixer| fixer.delete_range(gap),
                );
            }
        }

        if source_code.is_same_line(penultimate.end, last.start()) {
            let must_be_spaced = if self.is_exception(source_code.text_of(penultimate), penultimate)
            {
                !self.spaced
            } else {
                self.spaced
            };
            let has_space = source_code.is_space_between(penultimate.end, last.start());
            let brace = source_code.value(last);
            if must_be_spaced && !has_space {
                self.ctx.diagnostic_with_fix(
                    OxcDiagnostic::warn(format!("A space is required before '{brace}'."))
                        .with_label(last.span()),
                    |fixer| fixer.replace(Span::empty(last.start()), " "),
                );
            }
            if !must_be_spaced && has_space {
                let gap = Span::new(penultimate.end, last.start());
                self.ctx.diagnostic_with_fix(
                    OxcDiagnostic::warn(format!("There should be no space before '{brace}'."))
                        .with_label(gap),
                    |fixer| fixer.delete_range(gap),
                );
            }
        }
    }

    /// Whether the token before `}` closes an array or object that reverses the setting.
    fn is_exception(&self, value: &str, penultimate: Span) -> bool {
        (self.arrays_exception
            && value == "]"
            && self
                .array_ends
                .get_or_init(|| self.ends_of(|node| matches!(node, AstKind::ArrayExpression(_))))
                .contains(&penultimate.end))
            || (self.objects_exception
                && value == "}"
                && self
                    .object_ends
                    .get_or_init(|| {
                        self.ends_of(|node| {
                            matches!(
                                node,
                                AstKind::ObjectExpression(_)
                                    | AstKind::ObjectPattern(_)
                                    | AstKind::ObjectAssignmentTarget(_)
                            )
                        })
                    })
                    .contains(&penultimate.end))
    }

    fn ends_of(&self, filter: impl Fn(AstKind) -> bool) -> FxHashSet<u32> {
        self.ctx
            .nodes()
            .iter()
            .map(AstNode::kind)
            .filter(|kind| filter(*kind))
            .map(|kind| kind.span().end)
            .collect()
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<ObjectCurlySpacing>();
}
