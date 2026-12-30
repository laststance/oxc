use std::borrow::Cow;

use rustc_hash::{FxHashMap, FxHashSet};
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Kind;
use oxc_span::{GetSpan, Span};

use crate::{
    context::LintContext,
    eslint_parity::{
        SourceCode,
        source_code::{TokenOrComment, is_line_break},
        utils::{
            eslint_blocks::{EstreeNode, push_estree_nodes},
            estree::decorators_before_export,
        },
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct NoMultiSpaces(Box<Config>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
struct Config {
    /// ESTree node types inside which extra spaces are allowed. `Property` is on by default.
    exceptions: FxHashMap<String, bool>,
    /// Allow extra spaces before a comment that ends its line.
    #[serde(rename = "ignoreEOLComments")]
    ignore_eol_comments: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows two or more spaces in a row, apart from indentation.
    ///
    /// ### Why is this bad?
    ///
    /// Extra spaces are usually typos, and they make lines harder to read.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// <!-- oxfmt-ignore-start -->
    /// ```js
    /// var a =  1;
    /// ```
    /// <!-- oxfmt-ignore-end -->
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// var a = 1;
    /// ```
    NoMultiSpaces,
    eslint,
    style,
    tokens,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow multiple spaces.",
);

/// Two neighbors with extra spaces between them.
struct Candidate<'c> {
    left: Span,
    right: TokenOrComment<'c>,
}

impl Rule for NoMultiSpaces {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run_once(&self, ctx: &LintContext<'_>) {
        let source_code = ctx.source_code();
        let candidates = self.candidates(&source_code);
        if candidates.is_empty() {
            return;
        }
        // The last byte before each right side is a space, so the node there holds the gap
        let offsets = candidates.iter().map(|candidate| candidate.right.span().start - 1);
        let excepted = self.excepted_offsets(ctx, offsets);

        for Candidate { left, right } in candidates {
            if excepted.contains(&(right.span().start - 1)) {
                continue;
            }
            let value = display_value(&source_code, right);
            let gap = Span::new(left.end, right.span().start);
            ctx.diagnostic_with_fix(
                OxcDiagnostic::warn(format!("Multiple spaces found before '{value}'."))
                    .with_label(gap),
                |fixer| fixer.replace(gap, " "),
            );
        }
    }
}

impl NoMultiSpaces {
    /// Neighbors on one line with two spaces in a row between them.
    fn candidates<'c>(&self, source_code: &SourceCode<'c>) -> Vec<Candidate<'c>> {
        let mut candidates = vec![];
        let mut items = source_code.tokens_and_comments().peekable();
        while let Some(left) = items.next() {
            let Some(&right) = items.peek() else { break };
            let (left, span) = (left.span(), right.span());
            let gap = &source_code.text()[left.end as usize..span.start as usize];
            if !gap.contains("  ") || gap.contains(is_line_break) {
                continue;
            }
            if self.0.ignore_eol_comments && right.kind().is_none() {
                let mut rest = items.clone();
                rest.next();
                if rest.next().is_none_or(|next| {
                    source_code.line_of(span.end) < source_code.line_of(next.span().start)
                }) {
                    continue;
                }
            }
            candidates.push(Candidate { left, right });
        }
        candidates
    }

    /// The offsets whose innermost ESTree node has an excepted type.
    ///
    /// @param offsets - Offsets in increasing order.
    fn excepted_offsets(
        &self,
        ctx: &LintContext<'_>,
        offsets: impl Iterator<Item = u32>,
    ) -> FxHashSet<u32> {
        let exceptions = &self.0.exceptions;
        let is_excepted = |name: &Cow<'static, str>| {
            exceptions.get(name.as_ref()).copied().unwrap_or(name == "Property")
        };
        let mut excepted = FxHashSet::default();
        // Nothing to look up if every exception is off
        if exceptions.get("Property") == Some(&false) && !exceptions.values().any(|on| *on) {
            return excepted;
        }
        let mut nodes: Vec<EstreeNode> = vec![];
        let decorators = decorators_before_export(ctx);
        for node in ctx.nodes() {
            let span = node.span();
            if !decorators.iter().any(|(around, _)| around.contains_inclusive(span)) {
                push_estree_nodes(node, ctx, &mut nodes);
            }
        }
        // Outer nodes first, so the last one that is still open is the innermost
        nodes.sort_by_key(|(_, span)| (span.start, std::cmp::Reverse(span.end)));

        let mut nodes = nodes.into_iter().peekable();
        let mut open: Vec<EstreeNode> = vec![];
        for offset in offsets {
            while let Some(node) = nodes.next_if(|(_, span)| span.start <= offset) {
                while open.pop_if(|(_, span)| span.end <= node.1.start).is_some() {}
                open.push(node);
            }
            while open.pop_if(|(_, span)| span.end <= offset).is_some() {}
            if open.last().is_some_and(|(name, _)| is_excepted(name)) {
                excepted.insert(offset);
            }
        }
        excepted
    }
}

/// The text that the message shows for what follows the spaces.
fn display_value<'c>(source_code: &SourceCode<'c>, item: TokenOrComment<'c>) -> Cow<'c, str> {
    match item {
        TokenOrComment::Comment(comment) => {
            let text = source_code.text_of(comment.content_span());
            let (open, close) = if comment.is_line() { ("//", "") } else { ("/*", "*/") };
            let line = text.split('\n').next().unwrap_or_default();
            let units: Vec<u16> = line.encode_utf16().take(13).collect();
            let value = if line.len() == text.len() && units.len() <= 12 {
                Cow::Borrowed(line)
            } else {
                // The original cuts after 12 UTF-16 units, even inside a character
                Cow::Owned(format!(
                    "{}...",
                    String::from_utf16_lossy(&units[..units.len().min(12)])
                ))
            };
            Cow::Owned(format!("{open}{value}{close}"))
        }
        TokenOrComment::Token(token) => {
            let text = source_code.value(token);
            match token.kind() {
                // ESLint's value of a private name has no `#`
                Kind::PrivateIdentifier => decode_escapes(&text[1..]),
                kind if kind.is_identifier_name() && token.escaped() => decode_escapes(text),
                _ => Cow::Borrowed(text),
            }
        }
    }
}

/// Replaces `\uXXXX` and `\u{X}` in an identifier, whose token value in ESLint is the name.
fn decode_escapes(name: &str) -> Cow<'_, str> {
    if !name.contains('\\') {
        return Cow::Borrowed(name);
    }
    let mut decoded = String::with_capacity(name.len());
    let mut rest = name;
    while let Some(start) = rest.find("\\u") {
        decoded.push_str(&rest[..start]);
        rest = &rest[start + 2..];
        let (digits, length) = match rest.strip_prefix('{') {
            Some(braced) => {
                let end = braced.find('}').unwrap_or(braced.len());
                (&braced[..end], end + 2)
            }
            None => (&rest[..rest.len().min(4)], 4),
        };
        if let Some(char) = u32::from_str_radix(digits, 16).ok().and_then(char::from_u32) {
            decoded.push(char);
        }
        rest = &rest[length.min(rest.len())..];
    }
    decoded.push_str(rest);
    Cow::Owned(decoded)
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoMultiSpaces>();
}
