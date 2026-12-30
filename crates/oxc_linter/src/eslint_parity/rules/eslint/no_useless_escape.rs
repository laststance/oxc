use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{RegExpFlags, RegExpLiteral},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_regular_expression::{
    ast::{Character, CharacterClass, CharacterClassContents, CharacterClassContentsKind},
    visit::Visit,
};
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::estree_nodes::is_static_block_directive,
    fixer::RuleFixer,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct NoUselessEscape(Box<Config>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct Config {
    /// Characters that may always have a `\` in a regular expression.
    allow_regex_characters: Vec<String>,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows a `\` that changes nothing in strings, templates and regular expressions.
    ///
    /// ### Why is this bad?
    ///
    /// A reader has to stop and check whether the `\` means something.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// const quote = "\'";
    /// const at = /\@/;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const quote = "'";
    /// const at = /@/;
    /// const line = "a\nb";
    /// ```
    NoUselessEscape,
    eslint,
    correctness,
    suggestion,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow unnecessary escape characters.",
);

/// What to offer besides the removal of the `\`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Offer {
    /// A second `\`, so that the text shows one.
    DoubleIt,
    /// The same for a directive, where any change can matter.
    DoubleItInDirective,
    OnlyRemoval,
}

/// Reports the `\` at `position`.
fn report(position: u32, character: char, offer: Offer, ctx: &LintContext) {
    let backslash = Span::sized(position, 1);
    let fixer = RuleFixer::new(FixKind::Suggestion, ctx);
    let removal = if offer == Offer::DoubleItInDirective {
        "Remove the `\\` if it was inserted by mistake."
    } else {
        "Remove the `\\`. This maintains the current functionality."
    };
    let doubling = (offer != Offer::OnlyRemoval).then(|| {
        fixer
            .insert_text_before_range(backslash, "\\")
            .with_message("Replace the `\\` with `\\\\` to include the actual backslash character.")
    });
    ctx.diagnostic_with_suggestions(
        OxcDiagnostic::warn(format!("Unnecessary escape character: \\{character}."))
            .with_label(backslash),
        std::iter::once(fixer.delete_range(backslash).with_message(removal)).chain(doubling),
    );
}

/// Calls `check` with each escaped character of a text and its position.
fn for_each_escape(text: &str, mut check: impl FnMut(usize, char)) {
    let mut chars = text.char_indices();
    while let Some((at, char)) = chars.next() {
        if char == '\\'
            && let Some((_, escaped)) = chars.next()
            && !escaped.is_ascii_digit()
        {
            check(at, escaped);
        }
    }
}

/// Whether the escape means something in every string.
fn is_valid_in_string(escaped: char) -> bool {
    matches!(
        escaped,
        '\\' | 'n'
            | 'r'
            | 'v'
            | 't'
            | 'b'
            | 'f'
            | 'u'
            | 'x'
            | '\n'
            | '\r'
            | '\u{2028}'
            | '\u{2029}'
    )
}

/// Whether the escape means something in a regular expression, also between `[` and `]`.
fn is_valid_in_class(escaped: char) -> bool {
    matches!(
        escaped,
        '\\' | 'b'
            | 'c'
            | 'd'
            | 'D'
            | 'f'
            | 'n'
            | 'p'
            | 'P'
            | 'r'
            | 's'
            | 'S'
            | 't'
            | 'v'
            | 'w'
            | 'W'
            | 'x'
            | 'u'
            | '0'..='9' | ']'
    )
}

fn is_valid_outside_class(escaped: char) -> bool {
    is_valid_in_class(escaped)
        || matches!(
            escaped,
            '^' | '/' | '.' | '$' | '*' | '+' | '?' | '[' | '{' | '}' | '|' | '(' | ')' | 'B' | 'k'
        )
}

/// Same as [`is_valid_in_class`] with the `v` flag, which gives more characters a meaning.
fn is_valid_in_class_set(escaped: char) -> bool {
    is_valid_in_class(escaped)
        || matches!(escaped, 'q' | '/' | '[' | '{' | '}' | '|' | '(' | ')' | '-')
}

/// Whether two of the character in a row are an operator with the `v` flag.
fn is_reserved_double(char: char) -> bool {
    "!#$%&*+,.:;<=>?@^`~".contains(char)
}

/// Checks the characters of one regular expression.
struct PatternChecker<'c, 'a> {
    config: &'c Config,
    ctx: &'c LintContext<'a>,
    is_unicode_sets: bool,
}

impl PatternChecker<'_, '_> {
    /// @param `class` - Closest `[...]` around the character.
    /// @param `is_operand` - Whether it stands right next to `--` or `&&`.
    fn check(&self, character: &Character, class: Option<&CharacterClass>, is_operand: bool) {
        let span = character.span;
        // Half an emoji has no place of its own in the text
        let Some(text) = self.ctx.source_text().get(span.start as usize..) else { return };
        let Some(char) = text.strip_prefix('\\').and_then(|text| text.chars().next()) else {
            return;
        };
        // Without the flag `u`, the `\` only escapes the first half of an emoji
        let is_first_half = char.len_utf16() == 2
            && u32::from(char.encode_utf16(&mut [0; 2])[0]) == character.value;
        // Escapes such as `\n` and `\u0075` are more than the character itself
        let is_itself =
            u32::from(char) == character.value && span.size() as usize == 1 + char.len_utf8();
        if !(is_itself || is_first_half)
            || self
                .config
                .allow_regex_characters
                .iter()
                .any(|allowed| is_itself && allowed.chars().eq(std::iter::once(char)))
        {
            return;
        }
        let is_valid = match class {
            Some(_) if self.is_unicode_sets => is_valid_in_class_set(char),
            Some(_) => is_valid_in_class(char),
            None => is_valid_outside_class(char),
        };
        if is_valid || class.is_some_and(|class| self.is_needed_in(class, char, span)) {
            return;
        }
        let offer = if is_operand { Offer::OnlyRemoval } else { Offer::DoubleIt };
        report(span.start, char, offer, self.ctx);
    }

    /// Whether the place inside of `[...]` makes the `\` necessary.
    fn is_needed_in(&self, class: &CharacterClass, char: char, span: Span) -> bool {
        let is_first = class.span.start + 1 == span.start;
        // `[^a]` means something else than `[\^a]`
        if char == '^' && is_first {
            return true;
        }
        if !self.is_unicode_sets {
            // `[a-z]` means something else than `[a\-z]`
            return char == '-' && !is_first && span.end != class.span.end - 1;
        }
        if !is_reserved_double(char) {
            return false;
        }
        let source = self.ctx.source_text();
        if source[span.end as usize..].starts_with(char) {
            return true;
        }
        source[..span.start as usize].ends_with(char)
            // The `^` right before can be the one that negates the class
            && !(char == '^' && class.negative && class.span.start + 1 >= span.start - 1)
    }
}

impl<'a> Visit<'a> for PatternChecker<'_, '_> {
    fn visit_character(&mut self, it: &Character) {
        self.check(it, None, false);
    }

    fn visit_character_class(&mut self, it: &CharacterClass<'a>) {
        let is_operand = it.kind != CharacterClassContentsKind::Union;
        for content in &it.body {
            match content {
                CharacterClassContents::Character(character) => {
                    self.check(character, Some(it), is_operand);
                }
                CharacterClassContents::CharacterClassRange(range) => {
                    self.check(&range.min, Some(it), false);
                    self.check(&range.max, Some(it), false);
                }
                CharacterClassContents::NestedCharacterClass(class) => {
                    self.visit_character_class(class);
                }
                CharacterClassContents::ClassStringDisjunction(strings) => {
                    for character in strings.body.iter().flat_map(|string| &string.body) {
                        self.check(character, Some(it), false);
                    }
                }
                CharacterClassContents::CharacterClassEscape(_)
                | CharacterClassContents::UnicodePropertyEscape(_) => {}
            }
        }
    }
}

impl NoUselessEscape {
    fn check_regex(&self, literal: &RegExpLiteral, ctx: &LintContext) {
        // A pattern with an error has no tree
        if let Some(pattern) = &literal.regex.pattern.pattern {
            let is_unicode_sets = literal.regex.flags.contains(RegExpFlags::V);
            PatternChecker { config: &self.0, ctx, is_unicode_sets }.visit_pattern(pattern);
        }
    }
}

impl Rule for NoUselessEscape {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let start = node.span().start;
        match node.kind() {
            AstKind::StringLiteral(literal) => {
                let text = ctx.source_range(literal.span);
                if !text.contains('\\') {
                    return;
                }
                let offer = match ctx.nodes().parent_kind(node.id()) {
                    // JSX has no escapes
                    AstKind::JSXAttribute(_) => return,
                    AstKind::Directive(_) => Offer::DoubleItInDirective,
                    AstKind::ExpressionStatement(_)
                        if is_static_block_directive(ctx.nodes().parent_id(node.id()), ctx) =>
                    {
                        Offer::DoubleItInDirective
                    }
                    _ => Offer::DoubleIt,
                };
                for_each_escape(text, |at, escaped| {
                    if !is_valid_in_string(escaped) && !text.starts_with(escaped) {
                        #[expect(
                            clippy::cast_possible_truncation,
                            reason = "files are under 4 GiB"
                        )]
                        report(start + at as u32, escaped, offer, ctx);
                    }
                });
            }
            AstKind::TemplateElement(element) => {
                let text = ctx.source_range(element.span);
                if !text.contains('\\') {
                    return;
                }
                // The function in front of a template can read the `\`
                let mut around = ctx.nodes().ancestor_kinds(node.id());
                let literal = around.next().map(|kind| kind.span());
                let is_tagged = matches!(
                    around.next(),
                    Some(AstKind::TaggedTemplateExpression(tagged))
                        if literal == Some(tagged.quasi.span)
                );
                if is_tagged {
                    return;
                }
                for_each_escape(text, |at, escaped| {
                    let is_useless = match escaped {
                        '`' => false,
                        // `\${` and `$\{` keep the text from being a placeholder
                        '$' => !text[at + 2..].starts_with('{'),
                        '{' => !text[..at].ends_with('$'),
                        _ => !is_valid_in_string(escaped),
                    };
                    if is_useless {
                        #[expect(
                            clippy::cast_possible_truncation,
                            reason = "files are under 4 GiB"
                        )]
                        report(start + at as u32, escaped, Offer::DoubleIt, ctx);
                    }
                });
            }
            AstKind::RegExpLiteral(literal) => self.check_regex(literal, ctx),
            _ => {}
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUselessEscape>();
}
