use std::collections::BTreeMap;

use cow_utils::CowUtils;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{JSXChild, JSXElementName},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Kind;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::{SourceCode, source_code::is_whitespace, utils::react_jsx::is_blank},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct JsxOneExpressionPerLine(Config);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
enum Allow {
    /// Every child needs its own line.
    #[default]
    None,
    /// A single text child may share the line of its element.
    Literal,
    /// A single child of any kind may share the line of its element.
    SingleChild,
    /// Children may share lines if none of them is an element or a fragment.
    NonJsx,
}

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
struct Config {
    allow: Allow,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires every child of an element to be on its own line.
    ///
    /// ### Why is this bad?
    ///
    /// Several children on one line are easy to miss and make diffs larger.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <App><Hello /></App>;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <App>
    ///   <Hello />
    /// </App>;
    /// ```
    JsxOneExpressionPerLine,
    react,
    style,
    tokens,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Require one JSX element or expression per line.",
);

/// A child, or the closing tag, as far as the spacing checks care.
#[derive(Clone, Copy)]
struct Neighbor<'t> {
    span: Span,
    /// The source of a text child.
    text: Option<&'t str>,
}

/// What the fix of one child has to add around it.
#[derive(Default, Clone, Copy)]
struct Fix {
    leading_space: bool,
    leading_new_line: bool,
    trailing_new_line: bool,
    trailing_space: bool,
}

/// `isSpaceBetweenTokens`: a gap between two nodes, or a text token with whitespace in between.
///
/// The rule calls it for two neighbors on one line, which skipped blank text may separate.
fn is_space_between_nodes(source_code: &SourceCode, start: u32, end: u32) -> bool {
    source_code.is_space_between(start, end)
        || source_code.tokens_in(Span::new(start, end.max(start))).iter().any(|token| {
            token.kind() == Kind::JSXText && source_code.value(token).contains(is_whitespace)
        })
}

/// `nodeDescriptor`: how the message names a child.
fn descriptor(child: &JSXChild, source_code: &SourceCode) -> String {
    let JSXChild::Element(element) = child else {
        return source_code.text_of(child.span()).cow_replace('\n', "").into_owned();
    };
    match &element.opening_element.name {
        // The original reads `name.name`, which these two do not have as a string
        JSXElementName::MemberExpression(_) => "undefined".to_string(),
        JSXElementName::NamespacedName(_) => "[object Object]".to_string(),
        name => name.to_string(),
    }
}

impl Rule for JsxOneExpressionPerLine {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let (children, opening_end, closing) = match node.kind() {
            AstKind::JSXElement(element) => {
                let Some(closing) = &element.closing_element else { return };
                (&element.children, element.opening_element.span.end, closing.span)
            }
            AstKind::JSXFragment(fragment) => (
                &fragment.children,
                fragment.opening_fragment.span.end,
                fragment.closing_fragment.span,
            ),
            _ => return,
        };
        if children.is_empty() {
            return;
        }
        let allow = self.0.allow;
        if allow == Allow::NonJsx
            && !children
                .iter()
                .any(|child| matches!(child, JSXChild::Element(_) | JSXChild::Fragment(_)))
        {
            return;
        }

        let source_code = ctx.source_code();
        let line = |offset| source_code.line_of(offset);
        let opening = Span::new(node.span().start, opening_end);
        let opening_end_line = line(opening.end);
        let closing_start_line = line(closing.start);
        if let [child] = children.as_slice()
            && source_code.is_same_line(opening.start, closing.end)
            && source_code.is_same_line(closing.end, child.span().start)
            && (allow == Allow::SingleChild
                || (allow == Allow::Literal && matches!(child, JSXChild::Text(_))))
        {
            return;
        }

        // Children by the lines where their content starts and ends
        let mut lines: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for (index, child) in children.iter().enumerate() {
            let span = child.span();
            let (mut blank_before, mut blank_after) = (0, 0);
            if let JSXChild::Text(text) = child {
                let raw = source_code.text_of(text.span);
                if is_blank(raw) {
                    continue;
                }
                let content_start = raw.len() - raw.trim_start_matches(is_whitespace).len();
                // At most one line is skipped on either side, however many are blank
                blank_before = usize::from(raw[..content_start].contains('\n'));
                blank_after =
                    usize::from(raw[raw.trim_end_matches(is_whitespace).len()..].contains('\n'));
            }
            let start_line = line(span.start) + blank_before;
            let end_line = line(span.end) - blank_after;
            lines.entry(start_line).or_default().push(index);
            if start_line != end_line {
                lines.entry(end_line).or_default().push(index);
            }
        }

        let neighbor = |span: Span, is_text: bool| Neighbor {
            span,
            text: is_text.then(|| source_code.text_of(span)),
        };
        let of_child = |index: usize| {
            neighbor(children[index].span(), matches!(children[index], JSXChild::Text(_)))
        };
        // In order of the first line that needs a change, then by position
        let mut fixes: Vec<(usize, Fix)> = vec![];
        for (&number, group) in &lines {
            for (position, &index) in group.iter().enumerate() {
                let child = of_child(index);
                let previous = if position == 0 {
                    (number == opening_end_line).then(|| neighbor(opening, false))
                } else {
                    Some(of_child(group[position - 1]))
                };
                let next = (position + 1 == group.len() && number == closing_start_line)
                    .then(|| neighbor(closing, false));
                if previous.is_none() && next.is_none() {
                    continue;
                }
                let starts_with_space =
                    |side: Neighbor| side.text.is_some_and(|text| text.starts_with(' '));
                let ends_with_space =
                    |side: Neighbor| side.text.is_some_and(|text| text.ends_with(' '));
                let space_before = previous.is_some_and(|previous| {
                    ends_with_space(previous)
                        || starts_with_space(child)
                        || is_space_between_nodes(&source_code, previous.span.end, child.span.start)
                });
                let space_after = next.is_some_and(|next| {
                    ends_with_space(child)
                        || is_space_between_nodes(&source_code, child.span.end, next.span.start)
                });

                let at = fixes.iter().position(|(other, _)| *other == index).unwrap_or_else(|| {
                    fixes.push((index, Fix::default()));
                    fixes.len() - 1
                });
                let fix = &mut fixes[at].1;
                fix.leading_space |= space_before;
                fix.leading_new_line |= previous.is_some();
                fix.trailing_new_line |= next.is_some();
                fix.trailing_space |= space_after;
            }
        }

        for (index, fix) in fixes {
            let child = &children[index];
            let span = child.span();
            let message =
                format!("`{}` must be placed on a new line", descriptor(child, &source_code));
            ctx.diagnostic_with_fix(OxcDiagnostic::warn(message).with_label(span), |fixer| {
                let part = |is_needed: bool, text: &'static str| if is_needed { text } else { "" };
                let text = [
                    part(fix.leading_space, "\n{' '}"),
                    part(fix.leading_new_line, "\n"),
                    source_code.text_of(span).trim_matches(' '),
                    part(fix.trailing_new_line, "\n"),
                    part(fix.trailing_space, "{' '}\n"),
                ]
                .concat();
                fixer.replace(span, text)
            });
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<JsxOneExpressionPerLine>();
}
