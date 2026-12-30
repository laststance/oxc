use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Token;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::SourceCode,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct JsxTagSpacing(Box<Config>);

/// What one place in a tag asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
enum Space {
    Always,
    Never,
    /// Anything goes.
    Allow,
    /// `beforeSelfClosing` and `beforeClosing`: a line break before the bracket of a multiline tag.
    ProportionalAlways,
    /// `afterOpening`: no space, but a line break is fine.
    AllowMultiline,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
struct Config {
    /// Between `/` and `>` of `/>`, and between `<` and `/` of `</`.
    closing_slash: Space,
    /// Before `/>`.
    before_self_closing: Space,
    /// After `<` and `</`.
    after_opening: Space,
    /// Before `>` of a tag that does not close itself.
    before_closing: Space,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            closing_slash: Space::Never,
            before_self_closing: Space::Always,
            after_opening: Space::Never,
            before_closing: Space::Allow,
        }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Enforces whitespace in and around the brackets of JSX tags.
    ///
    /// ### Why is this bad?
    ///
    /// Mixed spacing around brackets is inconsistent.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// <!-- oxfmt-ignore-start -->
    /// ```jsx
    /// <App/>;
    /// ```
    /// <!-- oxfmt-ignore-end -->
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <App />;
    /// ```
    JsxTagSpacing,
    react,
    style,
    tokens,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Enforce whitespace in and around JSX brackets.",
);

/// The tag that is checked.
struct Tag {
    span: Span,
    name: Span,
    /// The last prop, or the name. The original takes this node for the token before the bracket.
    last_node: Span,
    is_opening: bool,
    self_closing: bool,
}

impl Config {
    /// Checks `/>` or `</`, whichever the tag has.
    fn closing_slash(&self, tag: &Tag, source_code: &SourceCode, ctx: &LintContext) {
        if self.closing_slash == Space::Allow {
            return;
        }
        let tokens = source_code.tokens_in(tag.span);
        let pair =
            if tag.self_closing { tokens.last_chunk::<2>() } else { tokens.first_chunk::<2>() };
        let Some([first, second]) = pair else { return };
        let span = Span::new(first.start(), second.end());
        let has_space = source_code.is_space_between(first.end(), second.start());
        let (forbidden, required) = if tag.self_closing {
            (
                "Whitespace is forbidden between `/` and `>`; write `/>`",
                "Whitespace is required between `/` and `>`; write `/ >`",
            )
        } else {
            (
                "Whitespace is forbidden between `<` and `/`; write `</`",
                "Whitespace is required between `<` and `/`; write `< /`",
            )
        };
        if self.closing_slash == Space::Never && has_space {
            ctx.diagnostic_with_fix(OxcDiagnostic::warn(forbidden).with_label(span), |fixer| {
                fixer.delete_range(Span::new(first.end(), second.start()))
            });
        } else if self.closing_slash == Space::Always && !has_space {
            ctx.diagnostic_with_fix(OxcDiagnostic::warn(required).with_label(span), |fixer| {
                fixer.insert_text_before_range(second.span(), " ")
            });
        }
    }

    /// Checks the space between `<` or `/` and the name.
    fn after_opening(&self, tag: &Tag, source_code: &SourceCode, ctx: &LintContext) {
        if self.after_opening == Space::Allow {
            return;
        }
        let Some(bracket) = source_code.token_before(tag.name.start) else { return };
        if self.after_opening == Space::AllowMultiline
            && !source_code.is_same_line(bracket.start(), tag.name.start)
        {
            return;
        }
        let span = Span::new(bracket.start(), tag.name.start);
        let gap = Span::new(bracket.end(), tag.name.start);
        let has_space = source_code.is_space_between(gap.start, gap.end);
        if matches!(self.after_opening, Space::Never | Space::AllowMultiline) && has_space {
            ctx.diagnostic_with_fix(
                OxcDiagnostic::warn("A space is forbidden after opening bracket").with_label(span),
                |fixer| fixer.delete_range(gap),
            );
        } else if self.after_opening == Space::Always && !has_space {
            ctx.diagnostic_with_fix(
                OxcDiagnostic::warn("A space is required after opening bracket").with_label(span),
                |fixer| fixer.insert_text_before_range(tag.name, " "),
            );
        }
    }

    /// Checks the space before `/>`.
    fn before_self_closing(&self, tag: &Tag, source_code: &SourceCode, ctx: &LintContext) {
        let option = self.before_self_closing;
        if option == Space::Allow {
            return;
        }
        let left = tag.last_node;
        let Some(slash) = source_code.token_after(left.end) else { return };
        let same_line = source_code.is_same_line(left.end, slash.start());
        if option == Space::ProportionalAlways
            && same_line
            && !source_code.is_same_line(tag.span.start, tag.span.end)
        {
            ctx.diagnostic_with_fix(
                OxcDiagnostic::warn("A newline is required before closing bracket")
                    .with_label(Span::empty(left.end)),
                |fixer| fixer.insert_text_before_range(slash.span(), "\n"),
            );
            return;
        }
        if !same_line {
            return;
        }
        let has_space = source_code.is_space_between(left.end, slash.start());
        if matches!(option, Space::Always | Space::ProportionalAlways) && !has_space {
            ctx.diagnostic_with_fix(
                OxcDiagnostic::warn("A space is required before closing bracket")
                    .with_label(slash.span()),
                |fixer| fixer.insert_text_before_range(slash.span(), " "),
            );
        } else if option == Space::Never && has_space {
            let from = source_code.token_before(slash.start()).map_or(left.end, Token::end);
            ctx.diagnostic_with_fix(
                OxcDiagnostic::warn("A space is forbidden before closing bracket")
                    .with_label(slash.span()),
                |fixer| fixer.delete_range(Span::new(from, slash.start())),
            );
        }
    }

    /// Checks the space before `>` of a tag that does not close itself.
    fn before_closing(&self, tag: &Tag, source_code: &SourceCode, ctx: &LintContext) {
        let option = self.before_closing;
        if option == Space::Allow || tag.self_closing {
            return;
        }
        let left = if option == Space::ProportionalAlways {
            tag.last_node
        } else {
            let Some([left, _]) = source_code.tokens_in(tag.span).last_chunk::<2>() else { return };
            left.span()
        };
        let Some(bracket) = source_code.token_after(left.end) else { return };
        let span = Span::new(left.end, bracket.start());
        let multiline = !source_code.is_same_line(tag.span.start, tag.span.end);
        if option == Space::ProportionalAlways
            && multiline
            && source_code.is_same_line(left.end, bracket.start())
        {
            ctx.diagnostic_with_fix(
                OxcDiagnostic::warn("A newline is required before closing bracket")
                    .with_label(Span::empty(left.end)),
                |fixer| fixer.insert_text_before_range(bracket.span(), "\n"),
            );
            return;
        }
        if !source_code.is_same_line(left.start, bracket.start()) {
            return;
        }
        let has_space = source_code.is_space_between(left.end, bracket.start());
        let required = || {
            ctx.diagnostic_with_fix(
                OxcDiagnostic::warn("Whitespace is required before closing bracket")
                    .with_label(span),
                |fixer| fixer.insert_text_before_range(bracket.span(), " "),
            );
        };
        if option == Space::Never && has_space {
            ctx.diagnostic_with_fix(
                OxcDiagnostic::warn("A space is forbidden before closing bracket").with_label(span),
                |fixer| fixer.delete_range(span),
            );
        } else if option == Space::Always && !has_space {
            required();
        } else if option == Space::ProportionalAlways && tag.is_opening && has_space != multiline {
            // For a tag on one line this asks for a space where there is one, as the original does
            required();
        }
    }
}

impl Rule for JsxTagSpacing {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let config = &self.0;
        match node.kind() {
            AstKind::JSXOpeningElement(element) => {
                let AstKind::JSXElement(parent) = ctx.nodes().parent_kind(node.id()) else {
                    return;
                };
                let name = element.name.span();
                let tag = Tag {
                    span: element.span,
                    name,
                    last_node: element.attributes.last().map_or(name, GetSpan::span),
                    is_opening: true,
                    self_closing: parent.closing_element.is_none(),
                };
                let source_code = ctx.source_code();
                if tag.self_closing {
                    config.closing_slash(&tag, &source_code, ctx);
                }
                config.after_opening(&tag, &source_code, ctx);
                if tag.self_closing {
                    config.before_self_closing(&tag, &source_code, ctx);
                }
                config.before_closing(&tag, &source_code, ctx);
            }
            AstKind::JSXClosingElement(element) => {
                let name = element.name.span();
                let tag = Tag {
                    span: element.span,
                    name,
                    last_node: name,
                    is_opening: false,
                    self_closing: false,
                };
                let source_code = ctx.source_code();
                config.after_opening(&tag, &source_code, ctx);
                config.closing_slash(&tag, &source_code, ctx);
                config.before_closing(&tag, &source_code, ctx);
            }
            _ => {}
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<JsxTagSpacing>();
}
