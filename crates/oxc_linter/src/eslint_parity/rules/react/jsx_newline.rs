use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{AstKind, ast::JSXChild};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::{
        source_code::is_line_break,
        utils::{
            js_text::jsx_child_text,
            react_jsx::{is_blank, is_same_line},
        },
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct JsxNewline(Config);

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
struct Config {
    /// Disallow an empty line between siblings instead of requiring one.
    prevent: bool,
    /// Still require an empty line around an element over several lines. Needs `prevent`.
    allow_multilines: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires or disallows an empty line after a JSX element or expression that has a sibling.
    ///
    /// ### Why is this bad?
    ///
    /// Mixed spacing between siblings is inconsistent.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <div>
    ///   <Button />
    ///   <Button />
    /// </div>;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <div>
    ///   <Button />
    ///
    ///   <Button />
    /// </div>;
    /// ```
    JsxNewline,
    react,
    style,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Require or prevent a new line after JSX elements and expressions.",
);

/// Matches `/\n\s*\n/`. The rule calls it on the text after an element.
fn has_empty_line(text: &str) -> bool {
    let mut parts = text.split('\n').skip(1).peekable();
    // A blank part counts only if another line break follows it
    while let Some(part) = parts.next() {
        if parts.peek().is_some() && is_blank(part) {
            return true;
        }
    }
    false
}

/// Replaces like `text.replace(/(pattern)(?!.*\1)/g, replacement)` for a pattern of line feeds.
///
/// The fixes call it to double or halve the last line break. `.` stops at every line break, so a
/// match is refused only if the next break starts the pattern again.
fn replace_last(text: &str, pattern: &str, replacement: &str) -> String {
    let mut result = String::new();
    let mut rest = text;
    while let Some(at) = rest.find(pattern) {
        let after = &rest[at + pattern.len()..];
        let again =
            after.find(is_line_break).is_some_and(|next| after[next..].starts_with(pattern));
        result.push_str(&rest[..at]);
        if again {
            result.push('\n');
            rest = &rest[at + 1..];
        } else {
            result.push_str(replacement);
            rest = after;
        }
    }
    result.push_str(rest);
    result
}

impl Rule for JsxNewline {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let children = match node.kind() {
            AstKind::JSXElement(element) => &element.children,
            AstKind::JSXFragment(fragment) => &fragment.children,
            _ => return,
        };
        let Config { prevent, allow_multilines } = self.0;
        let is_block_comment = |child: &JSXChild| ctx.source_range(child.span()).starts_with("{/*");
        let is_multiline = |child: &JSXChild| {
            let span = child.span();
            !is_same_line(ctx, span.start, span.end)
        };

        for (index, siblings) in children.windows(3).enumerate() {
            let [child, JSXChild::Text(text), second] = siblings else { continue };
            if !matches!(child, JSXChild::Element(_) | JSXChild::ExpressionContainer(_))
                || is_block_comment(child)
            {
                continue;
            }
            let has_empty_line = has_empty_line(&jsx_child_text(text, ctx));
            let fix = |pattern: &str, replacement: &str| {
                replace_last(ctx.source_range(text.span), pattern, replacement)
            };

            if allow_multilines
                && (is_multiline(child)
                    || children[index + 2..]
                        .iter()
                        .find(|child| {
                            matches!(child, JSXChild::Element(_) | JSXChild::ExpressionContainer(_))
                                && !is_block_comment(child)
                        })
                        .is_some_and(is_multiline))
            {
                if !has_empty_line {
                    ctx.diagnostic_with_fix(
                        OxcDiagnostic::warn("Multiline JSX elements should start in a new line")
                            .with_label(second.span()),
                        |fixer| fixer.replace(text.span, fix("\n", "\n\n")),
                    );
                }
                continue;
            }

            if has_empty_line != prevent {
                continue;
            }
            let (message, pattern, replacement) = if prevent {
                ("JSX element should not start in a new line", "\n\n", "\n")
            } else {
                ("JSX element should start in a new line", "\n", "\n\n")
            };
            ctx.diagnostic_with_fix(
                OxcDiagnostic::warn(message).with_label(second.span()),
                |fixer| fixer.replace(text.span, fix(pattern, replacement)),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<JsxNewline>();
}
