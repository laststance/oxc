use rustc_hash::{FxHashMap, FxHashSet};
use schemars::JsonSchema;
use serde::{Deserialize, de::Error};

use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Kind;
use oxc_span::Span;

use crate::{
    context::LintContext,
    eslint_parity::{
        SourceCode,
        source_code::is_whitespace,
        utils::{
            esquery::{EsTree, Selector},
            estree_nodes::is_module,
            estree_tree::{EstreeId, EstreeTree, Visit},
        },
    },
    rule::{Rule, TupleRuleConfig},
};

#[derive(Debug, Default, Clone)]
pub struct Indent(Box<Settings>);

/// The size of one level, and options for single node types.
#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default)]
struct Config(Size, Options);

/// Number of spaces per level, or `"tab"`.
#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(untagged)]
enum Size {
    Spaces(u32),
    Tab(Tab),
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Tab {
    Tab,
}

impl Default for Size {
    fn default() -> Self {
        Self::Spaces(4)
    }
}

/// Levels that the elements of a list get.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(untagged)]
enum ListIndent {
    Levels(u32),
    Keyword(ListKeyword),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum ListKeyword {
    /// Aligns all elements with the first one.
    First,
    /// Does not check the elements.
    Off,
}

const ONE: ListIndent = ListIndent::Levels(1);
const FIRST: ListIndent = ListIndent::Keyword(ListKeyword::First);
const OFF: ListIndent = ListIndent::Keyword(ListKeyword::Off);

impl Default for ListIndent {
    fn default() -> Self {
        ONE
    }
}

impl ListIndent {
    /// Levels for the tokens between the elements.
    fn levels(self) -> u32 {
        match self {
            Self::Levels(levels) => levels,
            Self::Keyword(_) => 1,
        }
    }
}

/// Levels, or `"off"` to skip the check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(untagged)]
enum LevelsOrOff {
    Levels(u32),
    Off(Off),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Off {
    Off,
}

impl Default for LevelsOrOff {
    fn default() -> Self {
        Self::Levels(1)
    }
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(untagged)]
enum VariableIndent {
    All(ListIndent),
    ByKind(VariableKinds),
}

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
struct VariableKinds {
    var: Option<ListIndent>,
    r#let: Option<ListIndent>,
    r#const: Option<ListIndent>,
}

impl Default for VariableIndent {
    fn default() -> Self {
        Self::All(ONE)
    }
}

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
struct FunctionIndent {
    parameters: ListIndent,
    #[serde(deserialize_with = "deserialize_levels")]
    body: Levels,
}

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
struct BodyIndent {
    #[serde(deserialize_with = "deserialize_levels")]
    body: Levels,
}

/// A number of levels that is 1 by default.
#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
struct Levels(u32);

impl Default for Levels {
    fn default() -> Self {
        Self(1)
    }
}

fn deserialize_levels<'de, D: serde::Deserializer<'de>>(value: D) -> Result<Levels, D::Error> {
    u32::deserialize(value).map(Levels)
}

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
struct CallIndent {
    arguments: ListIndent,
}

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "PascalCase", default, deny_unknown_fields)]
struct Options {
    /// Levels of `case` clauses in a `switch` statement. Defaults to 0.
    switch_case: u32,
    /// Levels of declarators after the first line.
    variable_declarator: VariableIndent,
    /// Levels of the body of a function that the whole file is wrapped in.
    #[serde(rename = "outerIIFEBody")]
    outer_iife_body: LevelsOrOff,
    /// Levels of the properties in a chain over several lines.
    member_expression: LevelsOrOff,
    function_declaration: FunctionIndent,
    function_expression: FunctionIndent,
    static_block: BodyIndent,
    call_expression: CallIndent,
    array_expression: ListIndent,
    object_expression: ListIndent,
    import_declaration: ListIndent,
    /// Requires no indentation for ternary expressions that are nested in other ones.
    #[serde(rename = "flatTernaryExpressions")]
    flat_ternary_expressions: bool,
    /// Requires indentation for values of ternary expressions.
    #[serde(rename = "offsetTernaryExpressions")]
    offset_ternary_expressions: bool,
    /// Does not check nodes that these AST selectors match.
    #[serde(rename = "ignoredNodes")]
    ignored_nodes: Vec<String>,
    /// Does not check comments.
    #[serde(rename = "ignoreComments")]
    ignore_comments: bool,
}

#[derive(Debug, Clone, Default)]
struct Settings {
    size: Size,
    options: Options,
    ignored_nodes: Vec<Selector>,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Enforces a consistent indentation.
    ///
    /// ### Why is this bad?
    ///
    /// Indentation shows which code belongs together. If it does not follow the code, the reader
    /// gets a wrong picture of it. The rule wants 4 spaces per level by default.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule with the `2` option:
    /// <!-- oxfmt-ignore-start -->
    /// ```js
    /// if (a) {
    ///    b=c;
    /// function foo(d) {
    ///            e=f;
    ///  }
    /// }
    /// ```
    /// <!-- oxfmt-ignore-end -->
    ///
    /// Examples of **correct** code for this rule with the `2` option:
    /// ```js
    /// if (a) {
    ///   b = c;
    ///   function foo(d) {
    ///     e = f;
    ///   }
    /// }
    /// ```
    Indent,
    eslint,
    style,
    tokens,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Enforce consistent indentation.",
);

impl Rule for Indent {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        let Config(size, options) =
            serde_json::from_value::<TupleRuleConfig<Config>>(value)?.into_inner();
        let mut ignored_nodes = vec![];
        for source in &options.ignored_nodes {
            let selector = Selector::parse(source).map_err(serde_json::Error::custom)?;
            // The original's schema refuses them, because a node is ignored before its children
            if selector.is_exit {
                let message = format!("`ignoredNodes` cannot hold \"{source}\" with `:exit`");
                return Err(serde_json::Error::custom(message));
            }
            ignored_nodes.push(selector);
        }
        Ok(Self(Box::new(Settings { size, options, ignored_nodes })))
    }

    fn run_once(&self, ctx: &LintContext) {
        let source_code = ctx.source_code();
        let tokens = TokenInfo::new(&source_code);
        if tokens.all.is_empty() {
            return;
        }
        let tree = ctx.estree_tree();
        let (indent_size, indent_char) = match self.0.size {
            Size::Spaces(size) => (size as usize, ' '),
            Size::Tab(_) => (1, '\t'),
        };
        let offsets = OffsetStorage::new(&tokens, indent_size, indent_char);
        let mut checker = Checker {
            settings: &self.0,
            tokens: &tokens,
            tree: &tree,
            offsets,
            parameter_parens: FxHashSet::default(),
        };
        checker.set_offsets(&selected_nodes(ctx, &self.0.ignored_nodes, &tree));
        checker.report(ctx, &source_code);
    }
}

/// Finds the nodes that the selectors in `ignoredNodes` match.
///
/// Selectors run on a tree of their own, which holds more fields and takes longer to build. So it
/// is made only if the option is in use. Type and range tell which nodes are the same.
fn selected_nodes(
    ctx: &LintContext,
    selectors: &[Selector],
    tree: &EstreeTree,
) -> FxHashSet<EstreeId> {
    let mut selected = FxHashSet::default();
    if selectors.is_empty() {
        return selected;
    }
    let program = ctx.nodes().program();
    let json = ctx.estree_json();
    let selectable = EsTree::new(json, program, is_module(ctx));
    let mut wanted = FxHashSet::default();
    selectable.traverse(&mut |node, is_exit| {
        if !is_exit && selectors.iter().any(|selector| selector.matches(node, &selectable)) {
            let node = &selectable.nodes[node];
            wanted.insert((node.kind.as_ref(), node.span));
        }
    });
    // The original throws here. Without a report, a typing mistake would go unnoticed.
    if let Some((node, name)) = selectable.unknown_class.get() {
        ctx.diagnostic(
            OxcDiagnostic::warn(format!("Unknown class name: {name}"))
                .with_label(selectable.nodes[*node].span),
        );
    }
    for event in tree.events() {
        if let Visit::Enter(node) = *event
            && wanted.contains(&(tree.r#type(node), tree.span(node)))
        {
            selected.insert(node);
        }
    }
    selected
}

/// Index of a token or comment in `TokenInfo::all`.
type TokenId = usize;

#[derive(Clone, Copy)]
struct TokenOrComment {
    span: Span,
    /// `None` for a comment.
    kind: Option<Kind>,
    first_line: usize,
    last_line: usize,
    /// Number of tokens before this one, without comments.
    token_index: usize,
}

/// All tokens and comments of a file with the lines they stand on.
struct TokenInfo<'c> {
    source_code: &'c SourceCode<'c>,
    all: Vec<TokenOrComment>,
    /// Places in `all` that hold a token and no comment.
    tokens: Vec<TokenId>,
    /// First token or comment of each line, by line. Lines without one count as blank.
    first_of_line: Vec<Option<TokenId>>,
    /// Where each token starts. The rule asks for the tokens of every node, several times, so it
    /// counts them instead of searching.
    starts: Marks,
    /// Where each token ends.
    ends: Marks,
}

/// Marked places in the file, which can tell how many of them stand before an offset.
struct Marks {
    /// A bit for each place.
    bits: Vec<u64>,
    /// For each word of `bits`, the number of marks before it. The last word has no mark.
    before: Vec<u32>,
}

impl Marks {
    /// @param `places` - No two are the same.
    /// @param `length` - The last possible place.
    fn new(places: impl Iterator<Item = u32>, length: usize) -> Self {
        let mut bits = vec![0_u64; length / 64 + 2];
        for place in places {
            bits[place as usize / 64] |= 1 << (place % 64);
        }
        let mut sum = 0;
        let before = bits
            .iter()
            .map(|word| {
                let before = sum;
                sum += word.count_ones();
                before
            })
            .collect();
        Self { bits, before }
    }

    /// Number of marks in front of `offset`, or all of them behind the end of the file.
    fn count_before(&self, offset: usize) -> usize {
        let (word, bit) = (offset / 64, offset % 64);
        let count = match self.bits.get(word) {
            Some(bits) => self.before[word] + (bits & ((1 << bit) - 1)).count_ones(),
            None => self.before.last().copied().unwrap_or_default(),
        };
        count as usize
    }
}

impl<'c> TokenInfo<'c> {
    fn new(source_code: &'c SourceCode<'c>) -> Self {
        let mut all: Vec<_> = source_code
            .tokens()
            .iter()
            .map(|token| (token.span(), Some(token.kind())))
            .chain(source_code.comment_spans().map(|span| (span, None)))
            .collect();
        all.sort_unstable_by_key(|(span, _)| (span.start, span.end));
        let mut tokens = Vec::with_capacity(source_code.tokens().len());
        let line_starts = source_code.line_starts();
        let line_after = |mut line: usize, offset: u32| {
            while line_starts.get(line + 1).is_some_and(|start| *start <= offset) {
                line += 1;
            }
            line
        };
        // The tokens are in order, so the line of each one is at or after that of the one before
        let mut line = 0;
        let all: Vec<_> = all
            .into_iter()
            .enumerate()
            .map(|(id, (span, kind))| {
                let token_index = tokens.len();
                if kind.is_some() {
                    tokens.push(id);
                }
                line = line_after(line, span.start);
                TokenOrComment {
                    span,
                    kind,
                    first_line: line,
                    last_line: line_after(line, span.end),
                    token_index,
                }
            })
            .collect();

        let mut first_of_line = vec![None; line_starts.len()];
        for (id, token) in all.iter().enumerate() {
            first_of_line[token.first_line].get_or_insert(id);
            // A token over several lines also comes first on its last line, unless it ends in
            // whitespace there, as JSX text can
            if token.last_line != token.first_line {
                let line_start = source_code.line_span(token.last_line).start;
                let text = source_code.text_of(Span::new(line_start, token.span.end));
                if !text.chars().all(is_whitespace) {
                    first_of_line[token.last_line].get_or_insert(id);
                }
            }
        }

        let length = source_code.text().len();
        let starts = Marks::new(tokens.iter().map(|id| all[*id].span.start), length);
        let ends = Marks::new(tokens.iter().map(|id| all[*id].span.end), length);
        Self { source_code, all, tokens, first_of_line, starts, ends }
    }

    fn get(&self, id: TokenId) -> &TokenOrComment {
        &self.all[id]
    }

    fn span(&self, id: TokenId) -> Span {
        self.all[id].span
    }

    fn is_kind(&self, id: TokenId, kind: Kind) -> bool {
        self.all[id].kind == Some(kind)
    }

    fn text(&self, id: TokenId) -> &'c str {
        self.source_code.text_of(self.span(id))
    }

    fn first_token_of_line(&self, id: TokenId) -> TokenId {
        self.first_of_line[self.get(id).first_line].unwrap_or(id)
    }

    fn is_first_token_of_line(&self, id: TokenId) -> bool {
        self.first_token_of_line(id) == id
    }

    /// Text between the start of the line and the token.
    fn indent_of(&self, id: TokenId) -> &'c str {
        let start = self.source_code.line_span(self.get(id).first_line).start;
        self.source_code.text_of(Span::new(start, self.span(id).start))
    }

    /// Column of the token, in UTF-16 units.
    fn column_of(&self, id: TokenId) -> usize {
        self.source_code.column_of(self.span(id).start)
    }

    /// Number of tokens that start before `offset`.
    fn count_starting_before(&self, offset: u32) -> usize {
        self.starts.count_before(offset as usize)
    }

    /// Number of tokens that end at or before `offset`.
    fn count_ending_by(&self, offset: u32) -> usize {
        self.ends.count_before(offset as usize + 1)
    }

    /// Places in `tokens` that lie inside `span`.
    fn range(&self, span: Span) -> std::ops::Range<usize> {
        let from = self.count_starting_before(span.start);
        let to = self.count_ending_by(span.end);
        from..to.max(from)
    }

    fn first_in(&self, span: Span, skip: usize) -> Option<TokenId> {
        self.tokens[self.range(span)].get(skip).copied()
    }

    fn last_in(&self, span: Span, skip: usize) -> Option<TokenId> {
        self.tokens[self.range(span)].iter().rev().nth(skip).copied()
    }

    fn find_in(&self, span: Span, matches: impl Fn(TokenId) -> bool) -> Option<TokenId> {
        self.tokens[self.range(span)].iter().copied().find(|id| matches(*id))
    }

    fn rfind_in(&self, span: Span, matches: impl Fn(TokenId) -> bool) -> Option<TokenId> {
        self.tokens[self.range(span)].iter().copied().rfind(|id| matches(*id))
    }

    fn count_in(&self, span: Span, matches: impl Fn(TokenId) -> bool) -> usize {
        self.tokens[self.range(span)].iter().filter(|id| matches(**id)).count()
    }

    /// Token before `offset`, after `skip` other ones.
    fn before(&self, offset: u32, skip: usize) -> Option<TokenId> {
        let end = self.count_ending_by(offset);
        end.checked_sub(skip + 1).map(|index| self.tokens[index])
    }

    fn find_before(&self, offset: u32, matches: impl Fn(TokenId) -> bool) -> Option<TokenId> {
        let end = self.count_ending_by(offset);
        self.tokens[..end].iter().copied().rfind(|id| matches(*id))
    }

    fn find_after(&self, offset: u32, matches: impl Fn(TokenId) -> bool) -> Option<TokenId> {
        let start = self.count_starting_before(offset);
        self.tokens[start..].iter().copied().find(|id| matches(*id))
    }

    /// Token before another token.
    fn previous(&self, id: TokenId) -> Option<TokenId> {
        self.get(id).token_index.checked_sub(1).map(|index| self.tokens[index])
    }

    /// Token after another token.
    fn next(&self, id: TokenId) -> Option<TokenId> {
        self.tokens.get(self.get(id).token_index + 1).copied()
    }

    fn is_on_same_line(&self, left: TokenId, right: TokenId) -> bool {
        self.get(left).last_line == self.get(right).first_line
    }

    /// Whether a line without tokens lies between two tokens.
    fn has_blank_lines_between(&self, first: TokenId, second: TokenId) -> bool {
        let (from, to) = (self.get(first).last_line + 1, self.get(second).first_line);
        (from..to).any(|line| self.first_of_line.get(line).copied().flatten().is_none())
    }
}

/// How far a token stands from another one.
#[derive(Clone, Copy)]
struct Offset {
    levels: u32,
    /// `None` for the start of the file.
    from: Option<TokenId>,
    /// Whether the offset counts even if both tokens stand on the same line.
    force: bool,
}

impl Offset {
    /// The bit of `force` in a packed offset. A file has far fewer tokens.
    const FORCE: u64 = 1 << 31;

    /// The offset as one number, which is zero for the start of the file.
    fn pack(self) -> u64 {
        let from = self.from.map_or(0, |from| from as u64 + 1);
        let force = if self.force { Self::FORCE } else { 0 };
        (u64::from(self.levels) << 32) | force | from
    }

    #[expect(clippy::cast_possible_truncation, reason = "`pack` puts `levels` into the upper half")]
    fn unpack(packed: u64) -> Self {
        let from = packed & (Self::FORCE - 1);
        Self {
            levels: (packed >> 32) as u32,
            from: from.checked_sub(1).map(|from| from as TokenId),
            force: packed & Self::FORCE != 0,
        }
    }
}

/// The `BinarySearchTree` of the original: the offset of a position is the one at the closest key at
/// or before it.
///
/// `OffsetStorage` reads and writes it for every node and token. So a key is a bit, one for each byte
/// of the file, instead of a node in a tree.
struct OffsetMap {
    /// A bit for each position that is a key.
    keys: Vec<u64>,
    /// A bit for each word of `keys` with a key, so that a search can skip the others.
    words: Vec<u64>,
    /// The packed offset at each position that is a key. The system gives such a list of zeros
    /// without writing it, and most positions never get an offset.
    values: Vec<u64>,
}

impl OffsetMap {
    /// A map for positions from 0 to `length`, with one key at 0 that never goes away.
    fn new(length: usize) -> Self {
        let size = length + 1;
        let mut map = Self {
            keys: vec![0; size.div_ceil(64)],
            words: vec![0; size.div_ceil(64 * 64)],
            values: vec![0; size],
        };
        map.insert(0, Offset { levels: 0, from: None, force: false });
        map
    }

    fn insert(&mut self, position: u32, offset: Offset) {
        let position = position as usize;
        self.keys[position / 64] |= 1 << (position % 64);
        self.words[position / 64 / 64] |= 1 << (position / 64 % 64);
        self.values[position] = offset.pack();
    }

    /// The offset at the last key up to `position`.
    fn at(&self, position: u32) -> Offset {
        let position = position as usize;
        let mut word = position / 64;
        let mut bits = self.keys[word] & (u64::MAX >> (63 - position % 64));
        if bits == 0 {
            let mut group = word / 64;
            let mut live = self.words[group] & ((1 << (word % 64)) - 1);
            // The key at 0 ends the search
            while live == 0 {
                group -= 1;
                live = self.words[group];
            }
            word = group * 64 + 63 - live.leading_zeros() as usize;
            bits = self.keys[word];
        }
        Offset::unpack(self.values[word * 64 + 63 - bits.leading_zeros() as usize])
    }

    /// Removes the keys after `start` and before `end`.
    fn remove_between(&mut self, start: u32, end: u32) {
        let (first, last) = (start as usize + 1, (end as usize).saturating_sub(1));
        if first > last {
            return;
        }
        let (first_word, last_word) = (first / 64, last / 64);
        for group in first_word / 64..=last_word / 64 {
            let mut live = self.words[group];
            while live != 0 {
                let word = group * 64 + live.trailing_zeros() as usize;
                live &= live - 1;
                if word < first_word || word > last_word {
                    continue;
                }
                let mut removed = u64::MAX;
                if word == first_word {
                    removed &= u64::MAX << (first % 64);
                }
                if word == last_word {
                    removed &= u64::MAX >> (63 - last % 64);
                }
                self.keys[word] &= !removed;
                if self.keys[word] == 0 {
                    self.words[group] &= !(1 << (word % 64));
                }
            }
        }
    }
}

/// Indentation of a token: the one that an ignored token has in the file, and more behind it.
///
/// Every token on the way to a line's first one gets its own, so it holds no text.
#[derive(Clone, Copy)]
struct Indentation {
    ignored: Option<TokenId>,
    /// Number of spaces or tabs.
    width: usize,
}

/// Offsets between tokens, as the original's class of the same name keeps them.
///
/// The rule sets an offset for every node it visits, and later nodes overwrite earlier ones. Only
/// the first token of a line needs its indentation in the end. So the storage keeps a list of
/// places where the offset changes, and follows the tokens that an offset counts from.
struct OffsetStorage<'c> {
    tokens: &'c TokenInfo<'c>,
    indent_size: usize,
    indent_char: char,
    /// Each offset counts from its key up to the next key.
    offsets: OffsetMap,
    /// Tokens that align with another token, whatever column that one has.
    locked_first_tokens: FxHashMap<TokenId, TokenId>,
    /// For each token, its indentation if it was already asked for.
    desired_indents: Vec<Option<Indentation>>,
    ignored: FxHashSet<TokenId>,
}

impl<'c> OffsetStorage<'c> {
    fn new(tokens: &'c TokenInfo<'c>, indent_size: usize, indent_char: char) -> Self {
        Self {
            tokens,
            indent_size,
            indent_char,
            offsets: OffsetMap::new(tokens.source_code.text().len()),
            locked_first_tokens: FxHashMap::default(),
            desired_indents: vec![None; tokens.all.len()],
            ignored: FxHashSet::default(),
        }
    }

    /// Aligns `token` with `base`.
    fn match_offset_of(&mut self, base: TokenId, token: TokenId) {
        self.locked_first_tokens.insert(token, base);
    }

    fn set_token(&mut self, token: TokenId, from: TokenId, levels: u32) {
        self.set_range(self.tokens.span(token), Some(from), levels, false);
    }

    /// Sets the offset of all tokens in `span`, except for `from` if it lies there.
    fn set_range(&mut self, span: Span, from: Option<TokenId>, levels: u32, force: bool) {
        let offset = Offset { levels, from, force };
        let after = self.offsets.at(span.end);
        let inner = from
            .map(|from| self.tokens.span(from))
            .filter(|from| from.start >= span.start && from.end <= span.end);
        let of_inner = inner.map(|inner| self.offsets.at(inner.start));

        self.offsets.remove_between(span.start, span.end);
        self.offsets.insert(span.start, offset);
        // An offset from itself would never end, so the inner token keeps its own
        if let (Some(inner), Some(of_inner)) = (inner, of_inner) {
            self.offsets.insert(inner.start, of_inner);
            self.offsets.insert(inner.end, offset);
        }
        self.offsets.insert(span.end, after);
    }

    /// Indentation that a token should have.
    ///
    /// Offsets chain from token to token. A loop follows the chain, because one recursive call per
    /// token could overflow the stack on a huge file.
    fn desired_indent(&mut self, token: TokenId) -> Indentation {
        let mut chain: Vec<(TokenId, usize)> = vec![];
        let mut current = token;
        let mut indent = loop {
            if let Some(indent) = self.desired_indents[current] {
                break indent;
            }
            if self.ignored.contains(&current) {
                let indent = Indentation { ignored: Some(current), width: 0 };
                self.desired_indents[current] = Some(indent);
                break indent;
            }
            let (from, width) = if let Some(base) = self.locked_first_tokens.get(&current) {
                let first = self.tokens.first_token_of_line(*base);
                // The original throws if a token over several lines ends in front of its start
                let width =
                    self.tokens.column_of(*base).saturating_sub(self.tokens.column_of(first));
                (Some(first), width)
            } else {
                let offset = self.offsets.at(self.tokens.span(current).start);
                let is_on_line_of_base = offset.from.is_some_and(|from| {
                    self.tokens.get(from).first_line == self.tokens.get(current).first_line
                });
                let is_flat =
                    is_on_line_of_base && !self.starts_with_line_break(current) && !offset.force;
                let levels = if is_flat { 0 } else { offset.levels as usize };
                (offset.from, levels * self.indent_size)
            };
            chain.push((current, width));
            match from {
                Some(from) => current = from,
                None => break Indentation { ignored: None, width: 0 },
            }
        };
        for (token, width) in chain.into_iter().rev() {
            indent.width += width;
            self.desired_indents[token] = Some(indent);
        }
        indent
    }

    /// The part of an indentation that stands in the file, in front of an ignored token.
    fn ignored_part(&self, indent: Indentation) -> &'c str {
        indent.ignored.map_or("", |token| self.tokens.indent_of(token))
    }

    /// Whether a line may start with `actual`.
    ///
    /// Lines with both spaces and tabs pass, because `no-mixed-spaces-and-tabs` reports them.
    fn is_valid_indent(&self, actual: &str, wanted: Indentation) -> bool {
        let is_wanted = actual.strip_prefix(self.ignored_part(wanted)).is_some_and(|rest| {
            rest.len() == wanted.width && rest.chars().all(|char| char == self.indent_char)
        });
        is_wanted || (actual.contains(' ') && actual.contains('\t'))
    }

    /// Whether the text of a token has nothing but whitespace on its first line.
    ///
    /// JSX text can start that way, and so can a comment after its `/*`.
    fn starts_with_line_break(&self, token: TokenId) -> bool {
        let text = self.tokens.text(token);
        let text = match self.tokens.get(token).kind {
            Some(_) => text,
            None => &text[2..],
        };
        text.find('\n').is_some_and(|end| text[..end].chars().all(is_whitespace))
    }

    /// Accepts the indentation of a token as it is.
    fn ignore(&mut self, token: TokenId) {
        if self.tokens.is_first_token_of_line(token) {
            self.ignored.insert(token);
        }
    }

    /// Token that the offset of another token counts from.
    fn first_dependency(&self, token: TokenId) -> Option<TokenId> {
        self.offsets.at(self.tokens.span(token).start).from
    }
}

struct Checker<'c> {
    settings: &'c Settings,
    tokens: &'c TokenInfo<'c>,
    tree: &'c EstreeTree,
    offsets: OffsetStorage<'c>,
    /// Parentheses of parameters and arguments, which `add_parens_indent` leaves alone.
    parameter_parens: FxHashSet<TokenId>,
}

impl Checker<'_> {
    /// Sets the offset of every token, in the order of the original.
    ///
    /// @param `selected` - Nodes that the `ignoredNodes` option leaves out.
    fn set_offsets(&mut self, selected: &FxHashSet<EstreeId>) {
        let mut is_ignored = FxHashSet::default();
        let mut ignored = vec![];
        for event in self.tree.events() {
            let ignored_node = match *event {
                Visit::Enter(node) => selected.contains(&node).then_some(node),
                // Nobody knows how to indent the children of an unknown node
                Visit::Exit(node) => (!is_known(self.tree.r#type(node))).then_some(node),
            };
            if let Some(node) = ignored_node
                && is_ignored.insert(node)
            {
                ignored.push(node);
            }
        }
        let ignored_first_tokens: FxHashSet<_> = ignored
            .iter()
            .filter_map(|node| self.tokens.first_in(self.tree.span(*node), 0))
            .collect();

        if self.settings.options.ignore_comments {
            for id in 0..self.tokens.all.len() {
                if self.tokens.get(id).kind.is_none() {
                    self.offsets.ignore(id);
                }
            }
        }
        for event in self.tree.events() {
            match *event {
                Visit::Enter(node) if !is_ignored.contains(&node) => {
                    // Children stand at least as deep as the first token of their node
                    let span = self.tree.span(node);
                    if let Some(first) = self.tokens.first_in(span, 0)
                        && !ignored_first_tokens.contains(&first)
                    {
                        self.offsets.set_range(span, Some(first), 0, false);
                    }
                    let _ = self.enter(node);
                }
                Visit::Exit(node) if !is_ignored.contains(&node) => {
                    let _ = self.exit(node);
                }
                _ => {}
            }
        }
        for node in ignored {
            self.ignore_node(self.tree.span(node));
        }
        self.add_parens_indent();
    }

    // Shortcuts for the tree

    fn child(&self, node: EstreeId, name: &str) -> Option<EstreeId> {
        self.tree.node(node, name)
    }

    fn span(&self, node: EstreeId) -> Span {
        self.tree.span(node)
    }

    fn first_token(&self, node: EstreeId) -> Option<TokenId> {
        self.tokens.first_in(self.span(node), 0)
    }

    fn last_token(&self, node: EstreeId) -> Option<TokenId> {
        self.tokens.last_in(self.span(node), 0)
    }

    fn between(&self, left: EstreeId, right: EstreeId) -> Span {
        let start = self.span(left).end;
        Span::new(start, self.span(right).start.max(start))
    }

    fn set_between(&mut self, start: u32, end: u32, from: TokenId, levels: u32) {
        self.offsets.set_range(Span::new(start, end.max(start)), Some(from), levels, false);
    }

    /// First token of an element with the parentheses around it.
    fn first_token_of_element(&self, element: EstreeId, start: TokenId) -> Option<TokenId> {
        let mut token = self.tokens.before(self.span(element).start, 0)?;
        while self.tokens.is_kind(token, Kind::LParen) && token != start {
            token = self.tokens.previous(token)?;
        }
        self.tokens.next(token)
    }

    /// Indents a list such as the elements of an array or the parameters of a function.
    fn add_element_list_indent(
        &mut self,
        elements: &[Option<EstreeId>],
        start: TokenId,
        end: TokenId,
        indent: ListIndent,
    ) -> Option<()> {
        // Covers comments between the elements. The elements overwrite it later.
        self.set_between(
            self.tokens.span(start).end,
            self.tokens.span(end).start,
            start,
            indent.levels(),
        );
        self.offsets.set_token(end, start, 0);

        // `[, a]` has no first element to align with
        if indent == FIRST && elements.first().is_some_and(Option::is_none) {
            return None;
        }
        for (index, element) in elements.iter().enumerate() {
            let Some(element) = *element else { continue };
            let first_token = self.first_token_of_element(element, start)?;
            if indent == OFF {
                self.offsets.ignore(first_token);
            }
            if index == 0 {
                continue;
            }
            if indent == FIRST && self.tokens.is_first_token_of_line(first_token) {
                let first = self.first_token_of_element(elements[0]?, start)?;
                self.offsets.match_offset_of(first, first_token);
            } else if let Some(previous) = elements[index - 1] {
                let first_of_previous = self.first_token_of_element(previous, start)?;
                let last_of_previous = self.last_token(previous)?;
                let last_line = self.tokens.get(last_of_previous).last_line
                    - count_trailing_line_breaks(self.tokens.text(last_of_previous));
                // An element that ends on a later line can start the next one on that line
                if last_line > self.tokens.get(start).last_line {
                    let (from, to) = (self.span(previous).end, self.span(element).end);
                    self.set_between(from, to, first_of_previous, 0);
                }
            }
        }
        Some(())
    }

    /// Indents the body of a statement that has no braces.
    fn add_blockless_node_indent(&mut self, node: EstreeId) -> Option<()> {
        if self.tree.r#type(node) == "BlockStatement" {
            return None;
        }
        let start = self.span(node).start;
        let last_parent_token =
            self.tokens.find_before(start, |id| !self.tokens.is_kind(id, Kind::LParen))?;
        let mut first = self.first_token(node)?;
        let mut last = self.last_token(node)?;
        while let (Some(before), Some(after)) =
            (self.tokens.previous(first), self.tokens.next(last))
            && self.tokens.is_kind(before, Kind::LParen)
            && self.tokens.is_kind(after, Kind::RParen)
        {
            (first, last) = (before, after);
        }
        let (start, end) = (self.tokens.span(first).start, self.tokens.span(last).end);
        self.set_between(start, end, last_parent_token, 1);
        Some(())
    }

    fn add_function_call_indent(&mut self, node: EstreeId) -> Option<()> {
        let callee = self.child(node, "callee")?;
        let arguments: Vec<_> = self.tree.list(node, "arguments").collect();
        let opening = match arguments.first() {
            Some(first) => self.tokens.find_in(self.between(callee, (*first)?), |id| {
                self.tokens.is_kind(id, Kind::LParen)
            })?,
            None => self.tokens.last_in(self.span(node), 1)?,
        };
        let closing = self.last_token(node)?;
        self.parameter_parens.extend([opening, closing]);

        // `?.(` counts from the callee, the same way as `.name`
        if self.tree.is_true(node, "optional") {
            let callee_end = self.span(callee).end;
            let dot = self
                .tokens
                .find_after(callee_end, |id| self.tokens.is_kind(id, Kind::QuestionDot))?;
            let first_of_callee =
                self.first_token_with_parens(callee, self.tokens.span(dot).start)?;
            let last_of_callee = self.tokens.previous(dot)?;
            let base = if self.tokens.is_on_same_line(last_of_callee, opening) {
                last_of_callee
            } else {
                first_of_callee
            };
            self.offsets.set_token(dot, base, 1);
        }

        let after = if self.tree.r#type(callee) == "TaggedTemplateExpression" {
            self.first_token(self.child(callee, "quasi")?)?
        } else {
            opening
        };
        let base = self.tokens.previous(after)?;
        self.offsets.set_token(opening, base, 0);
        let indent = self.settings.options.call_expression.arguments;
        self.add_element_list_indent(&arguments, opening, closing, indent)
    }

    /// First token of `node`, with as many `(` as `)` stand between it and `end`.
    fn first_token_with_parens(&self, node: EstreeId, end: u32) -> Option<TokenId> {
        let start = self.span(node).end;
        let is_closing = |id| self.tokens.is_kind(id, Kind::RParen);
        match self.tokens.count_in(Span::new(start, end.max(start)), is_closing) {
            0 => self.first_token(node),
            count => self.tokens.before(self.span(node).start, count - 1),
        }
    }

    /// Indents what stands in parentheses that are not a part of other syntax.
    fn add_parens_indent(&mut self) {
        let mut open = vec![];
        let mut pairs = vec![];
        for id in &self.tokens.tokens {
            if self.tokens.is_kind(*id, Kind::LParen) {
                open.push(*id);
            } else if self.tokens.is_kind(*id, Kind::RParen)
                && let Some(left) = open.pop()
            {
                pairs.push((left, *id));
            }
        }
        for (left, right) in pairs.into_iter().rev() {
            if !self.parameter_parens.contains(&left) && !self.parameter_parens.contains(&right) {
                let is_inside = |id: TokenId| id > left && id < right;
                for id in left + 1..right {
                    if self.tokens.get(id).kind.is_some()
                        && !self.offsets.first_dependency(id).is_some_and(|from| {
                            is_inside(from) && self.tokens.get(from).kind.is_some()
                        })
                    {
                        self.offsets.set_token(id, left, 1);
                    }
                }
            }
            self.offsets.set_token(right, left, 0);
        }
    }

    /// Accepts the indentation of an ignored node, and keeps the offsets inside it.
    fn ignore_node(&mut self, span: Span) {
        let all = &self.tokens.all;
        let from = all.partition_point(|token| token.span.start < span.start);
        let to = all.partition_point(|token| token.span.end <= span.end).max(from);
        for id in from..to {
            let dependency = self.offsets.first_dependency(id);
            if dependency.is_some_and(|dependency| (from..to).contains(&dependency)) {
                continue;
            }
            let first = self.tokens.first_token_of_line(id);
            if first == id {
                self.offsets.ignore(id);
            } else {
                self.offsets.set_token(id, first, 0);
            }
        }
    }

    fn is_on_first_line_of_statement(&self, token: TokenId, leaf: EstreeId) -> bool {
        let mut node = self.tree.parent(leaf);
        while let Some(parent) = node {
            let r#type = self.tree.r#type(parent);
            if r#type.ends_with("Statement") || r#type.ends_with("Declaration") {
                let line = self.tokens.source_code.line_of(self.span(parent).start);
                return line == self.tokens.get(token).first_line;
            }
            node = self.tree.parent(parent);
        }
        true
    }

    /// Whether the node is a function that is called right away at the top of the file.
    fn is_outer_iife(&self, node: EstreeId) -> bool {
        let Some(call) = self.tree.parent(node) else { return false };
        if self.tree.r#type(call) != "CallExpression" || self.child(call, "callee") != Some(node) {
            return false;
        }
        let mut statement = self.tree.parent(call);
        while let Some(node) = statement {
            let is_passed = match self.tree.r#type(node) {
                "UnaryExpression" => {
                    matches!(self.tree.string(node, "operator"), "!" | "~" | "+" | "-")
                }
                "AssignmentExpression"
                | "LogicalExpression"
                | "SequenceExpression"
                | "VariableDeclarator" => true,
                _ => false,
            };
            if !is_passed {
                break;
            }
            statement = self.tree.parent(node);
        }
        statement.is_some_and(|statement| {
            matches!(self.tree.r#type(statement), "ExpressionStatement" | "VariableDeclaration")
                && self.tree.parent(statement).is_some_and(|p| self.tree.r#type(p) == "Program")
        })
    }

    // Listeners. They return early where the original would throw, which no valid program reaches.

    fn enter(&mut self, node: EstreeId) -> Option<()> {
        let options = &self.settings.options;
        let tree = self.tree;
        let tokens = self.tokens;
        let span = self.span(node);
        match tree.r#type(node) {
            "ArrayExpression" | "ArrayPattern" => {
                let elements: Vec<_> = tree.list(node, "elements").collect();
                let opening = self.first_token(node)?;
                let end = match elements.iter().rev().flatten().next() {
                    Some(last) => self.span(*last).end,
                    None => tokens.span(opening).end,
                };
                let closing = tokens.find_after(end, |id| tokens.is_kind(id, Kind::RBrack))?;
                self.add_element_list_indent(&elements, opening, closing, options.array_expression)
            }
            "ObjectExpression" | "ObjectPattern" => {
                let properties: Vec<_> = tree.list(node, "properties").collect();
                let opening = self.first_token(node)?;
                let end = match properties.last() {
                    Some(last) => self.span((*last)?).end,
                    None => tokens.span(opening).end,
                };
                let closing = tokens.find_after(end, |id| tokens.is_kind(id, Kind::RCurly))?;
                self.add_element_list_indent(
                    &properties,
                    opening,
                    closing,
                    options.object_expression,
                )
            }
            "ArrowFunctionExpression" => {
                let skip = usize::from(tree.is_true(node, "async"));
                let opening = tokens.first_in(span, skip)?;
                let body = self.child(node, "body")?;
                if tokens.is_kind(opening, Kind::LParen) {
                    let closing = tokens.find_before(self.span(body).start, |id| {
                        tokens.is_kind(id, Kind::RParen)
                    })?;
                    self.parameter_parens.extend([opening, closing]);
                    let parameters: Vec<_> = tree.list(node, "params").collect();
                    let indent = options.function_expression.parameters;
                    let _ = self.add_element_list_indent(&parameters, opening, closing, indent);
                }
                self.add_blockless_node_indent(body)
            }
            "AssignmentExpression" => {
                let left = self.child(node, "left")?;
                let operator = self.operator_between(node, left, self.child(node, "right")?)?;
                let last_of_left = self.last_token(left)?;
                self.set_between(tokens.span(operator).start, span.end, last_of_left, 1);
                self.offsets.ignore(operator);
                self.offsets.ignore(tokens.next(operator)?);
                Some(())
            }
            "BinaryExpression" | "LogicalExpression" => {
                let left = self.child(node, "left")?;
                let operator = self.operator_between(node, left, self.child(node, "right")?)?;
                // The original does not check operands, for compatibility with old versions
                let after = tokens.next(operator)?;
                self.offsets.ignore(operator);
                self.offsets.ignore(after);
                self.offsets.set_token(after, operator, 0);
                Some(())
            }
            "BlockStatement" | "ClassBody" => self.enter_block(node),
            "CallExpression" => self.add_function_call_indent(node),
            "ClassDeclaration" | "ClassExpression" => {
                let super_class = self.child(node, "superClass")?;
                let class = self.first_token(node)?;
                let extends = tokens.find_before(self.span(super_class).start, |id| {
                    !tokens.is_kind(id, Kind::LParen)
                })?;
                let body = self.span(self.child(node, "body")?);
                self.set_between(tokens.span(extends).start, body.start, class, 1);
                Some(())
            }
            "ConditionalExpression" => self.enter_conditional(node),
            "DoWhileStatement" | "WhileStatement" | "ForInStatement" | "ForOfStatement"
            | "WithStatement" => self.add_blockless_node_indent(self.child(node, "body")?),
            "ExportNamedDeclaration" => {
                if self.child(node, "declaration").is_some() {
                    return None;
                }
                let closing = tokens.rfind_in(span, |id| tokens.is_kind(id, Kind::RCurly))?;
                let specifiers: Vec<_> = tree.list(node, "specifiers").collect();
                let opening = tokens.first_in(span, 1)?;
                let _ = self.add_element_list_indent(&specifiers, opening, closing, ONE);
                if self.child(node, "source").is_some() {
                    let first = self.first_token(node)?;
                    self.set_between(tokens.span(closing).end, span.end, first, 1);
                }
                Some(())
            }
            "ForStatement" => {
                let opening = tokens.first_in(span, 1)?;
                for name in ["init", "test", "update"] {
                    if let Some(part) = self.child(node, name) {
                        self.offsets.set_range(self.span(part), Some(opening), 1, false);
                    }
                }
                self.add_blockless_node_indent(self.child(node, "body")?)
            }
            "FunctionDeclaration" | "FunctionExpression" => {
                let body = self.child(node, "body")?;
                let closing = tokens.before(self.span(body).start, 0)?;
                let parameters: Vec<_> = tree.list(node, "params").collect();
                let start = match parameters.first() {
                    Some(first) => self.span((*first)?).start,
                    None => tokens.span(closing).start,
                };
                let opening = tokens.before(start, 0)?;
                self.parameter_parens.extend([opening, closing]);
                let of_function = if tree.r#type(node) == "FunctionDeclaration" {
                    options.function_declaration
                } else {
                    options.function_expression
                };
                self.add_element_list_indent(&parameters, opening, closing, of_function.parameters)
            }
            "IfStatement" => {
                let _ = self.add_blockless_node_indent(self.child(node, "consequent")?);
                self.add_blockless_node_indent(self.child(node, "alternate")?)
            }
            "ImportDeclaration" => self.enter_import(node),
            "ImportExpression" => {
                let opening = tokens.first_in(span, 1)?;
                let closing = self.last_token(node)?;
                self.parameter_parens.extend([opening, closing]);
                self.offsets.set_token(opening, tokens.previous(opening)?, 0);
                let source = [self.child(node, "source")];
                let indent = options.call_expression.arguments;
                self.add_element_list_indent(&source, opening, closing, indent)
            }
            "MemberExpression" | "JSXMemberExpression" => {
                self.enter_member(node, self.child(node, "object")?)
            }
            "MetaProperty" => self.enter_member(node, self.child(node, "meta")?),
            "NewExpression" => {
                // `new Foo` has no parentheses to indent
                let has_parens = tree.list(node, "arguments").next().is_some()
                    || (tokens.is_kind(self.last_token(node)?, Kind::RParen)
                        && tokens.is_kind(tokens.last_in(span, 1)?, Kind::LParen));
                if has_parens { self.add_function_call_indent(node) } else { None }
            }
            "Property" => {
                if tree.is_true(node, "shorthand")
                    || tree.is_true(node, "method")
                    || tree.string(node, "kind") != "init"
                {
                    return None;
                }
                let between = self.between(self.child(node, "key")?, self.child(node, "value")?);
                let colon = tokens.find_in(between, |id| tokens.is_kind(id, Kind::Colon))?;
                self.offsets.ignore(tokens.next(colon)?);
                Some(())
            }
            "PropertyDefinition" => self.enter_property_definition(node),
            "StaticBlock" => {
                let body: Vec<_> = tree.list(node, "body").collect();
                let opening = tokens.first_in(span, 1)?;
                let closing = self.last_token(node)?;
                let indent = ListIndent::Levels(options.static_block.body.0);
                self.add_element_list_indent(&body, opening, closing, indent)
            }
            "SwitchStatement" => {
                let end = self.span(self.child(node, "discriminant")?).end;
                let opening = tokens.find_after(end, |id| tokens.is_kind(id, Kind::LCurly))?;
                let closing = self.last_token(node)?;
                let (start, end) = (tokens.span(opening).end, tokens.span(closing).start);
                self.set_between(start, end, opening, options.switch_case);
                // Comments after the last case can belong to it or to the `switch`
                let last_case = tree.nodes(node, "cases").last()?;
                let from = self.span(last_case).end;
                let first = tokens.all.partition_point(|token| token.span.start < from);
                for id in first..closing {
                    if tokens.get(id).kind.is_none() {
                        self.offsets.ignore(id);
                    }
                }
                Some(())
            }
            "SwitchCase" => {
                let consequent: Vec<_> = tree.nodes(node, "consequent").collect();
                if let [only] = consequent[..]
                    && tree.r#type(only) == "BlockStatement"
                {
                    return None;
                }
                let keyword = self.first_token(node)?;
                let after = tokens.next(self.last_token(node)?)?;
                let (start, end) = (tokens.span(keyword).end, tokens.span(after).start);
                self.set_between(start, end, keyword, 1);
                Some(())
            }
            "TemplateLiteral" => {
                let quasis: Vec<_> = tree.nodes(node, "quasis").collect();
                for pair in quasis.windows(2) {
                    let (previous, next) = (self.span(pair[0]), self.span(pair[1]));
                    let line_of = |offset| tokens.source_code.line_of(offset);
                    // After a line break in the text there is nothing to align with
                    let base = if line_of(previous.start) == line_of(previous.end) {
                        tokens.first_in(previous, 0)
                    } else {
                        None
                    };
                    let between = Span::new(previous.end, next.start.max(previous.end));
                    self.offsets.set_range(between, base, 1, false);
                    let next = tokens.first_in(next, 0)?;
                    self.offsets.set_range(tokens.span(next), base, 0, false);
                }
                Some(())
            }
            "VariableDeclaration" => self.enter_variable_declaration(node),
            "VariableDeclarator" => {
                let init = self.child(node, "init")?;
                let equals = tokens
                    .find_before(self.span(init).start, |id| !tokens.is_kind(id, Kind::LParen))?;
                let after = tokens.next(equals)?;
                self.offsets.ignore(equals);
                self.offsets.ignore(after);
                self.set_between(tokens.span(after).start, span.end, equals, 1);
                let last_of_id = self.last_token(self.child(node, "id")?)?;
                self.offsets.set_token(equals, last_of_id, 0);
                Some(())
            }
            "JSXAttribute" => {
                let (name, value) = (self.child(node, "name")?, self.child(node, "value")?);
                let equals =
                    tokens.find_in(self.between(name, value), |id| tokens.is_kind(id, Kind::Eq))?;
                let first = self.first_token(name)?;
                self.set_between(tokens.span(equals).start, self.span(value).end, first, 1);
                Some(())
            }
            "JSXElement" => {
                let closing = self.first_token(self.child(node, "closingElement")?)?;
                let opening = self.first_token(self.child(node, "openingElement")?)?;
                let children: Vec<_> = tree.list(node, "children").collect();
                self.add_element_list_indent(&children, opening, closing, ONE)
            }
            "JSXOpeningElement" => {
                let first = self.first_token(node)?;
                let closing = if tree.is_true(node, "selfClosing") {
                    let slash = tokens.last_in(span, 1)?;
                    self.offsets.set_token(self.last_token(node)?, slash, 0);
                    slash
                } else {
                    self.last_token(node)?
                };
                let name = self.span(self.child(node, "name")?);
                // The original forgets to pass an offset, which then counts as 0
                self.offsets.set_range(name, Some(first), 0, false);
                let attributes: Vec<_> = tree.list(node, "attributes").collect();
                self.add_element_list_indent(&attributes, first, closing, ONE)
            }
            "JSXClosingElement" => {
                let first = self.first_token(node)?;
                let name = self.span(self.child(node, "name")?);
                self.offsets.set_range(name, Some(first), 1, false);
                Some(())
            }
            "JSXFragment" => {
                let opening = self.first_token(self.child(node, "openingFragment")?)?;
                let closing = self.first_token(self.child(node, "closingFragment")?)?;
                let children: Vec<_> = tree.list(node, "children").collect();
                self.add_element_list_indent(&children, opening, closing, ONE)
            }
            "JSXOpeningFragment" => {
                let first = self.first_token(node)?;
                self.offsets.set_range(span, Some(first), 1, false);
                self.offsets.match_offset_of(first, self.last_token(node)?);
                Some(())
            }
            "JSXClosingFragment" => {
                let first = self.first_token(node)?;
                let slash = tokens.last_in(span, 1)?;
                let closing = self.last_token(node)?;
                let matched = if tokens.is_on_same_line(slash, closing) { slash } else { closing };
                self.offsets.set_range(span, Some(first), 1, false);
                self.offsets.match_offset_of(first, matched);
                Some(())
            }
            "JSXExpressionContainer" | "JSXSpreadAttribute" => {
                let opening = self.first_token(node)?;
                let closing = self.last_token(node)?;
                let (start, end) = (tokens.span(opening).end, tokens.span(closing).start);
                self.set_between(start, end, opening, 1);
                Some(())
            }
            _ => None,
        }
    }

    fn operator_between(&self, node: EstreeId, left: EstreeId, right: EstreeId) -> Option<TokenId> {
        let operator = self.tree.string(node, "operator");
        self.tokens.find_in(self.between(left, right), |id| self.tokens.text(id) == operator)
    }

    fn enter_block(&mut self, node: EstreeId) -> Option<()> {
        let options = &self.settings.options;
        let parent = self.tree.parent(node)?;
        let parent_type = self.tree.r#type(parent);
        let indent = if self.is_outer_iife(parent) {
            match options.outer_iife_body {
                LevelsOrOff::Levels(levels) => ListIndent::Levels(levels),
                LevelsOrOff::Off(_) => OFF,
            }
        } else {
            ListIndent::Levels(match parent_type {
                "FunctionExpression" | "ArrowFunctionExpression" => {
                    options.function_expression.body.0
                }
                "FunctionDeclaration" => options.function_declaration.body.0,
                _ => 1,
            })
        };
        let opening = self.first_token(node)?;
        // The `{` of a block that is not a statement of its own lines up with its parent
        if !matches!(parent_type, "Program" | "BlockStatement" | "StaticBlock" | "SwitchCase") {
            self.offsets.set_token(opening, self.first_token(parent)?, 0);
        }
        let body: Vec<_> = self.tree.list(node, "body").collect();
        self.add_element_list_indent(&body, opening, self.last_token(node)?, indent)
    }

    fn enter_conditional(&mut self, node: EstreeId) -> Option<()> {
        let options = &self.settings.options;
        let tokens = self.tokens;
        let first = self.first_token(node)?;
        let test = self.child(node, "test")?;
        let consequent = self.child(node, "consequent")?;
        let alternate = self.child(node, "alternate")?;
        let line_of = |offset| tokens.source_code.line_of(offset);
        // Flat chains such as `a ? b :\n c ? d : e` keep their lines at the same level
        if options.flat_ternary_expressions
            && line_of(self.span(test).end) == line_of(self.span(consequent).start)
            && !self.is_on_first_line_of_statement(first, node)
        {
            return None;
        }
        let question = tokens
            .find_in(self.between(test, consequent), |id| tokens.is_kind(id, Kind::Question))?;
        let colon = tokens
            .find_in(self.between(consequent, alternate), |id| tokens.is_kind(id, Kind::Colon))?;
        let first_consequent = tokens.next(question)?;
        let last_consequent = tokens.previous(colon)?;
        let first_alternate = tokens.next(colon)?;
        let levels = |id: TokenId| {
            let is_punctuator = tokens.get(id).kind.is_some_and(is_punctuator);
            if is_punctuator && options.offset_ternary_expressions { 2 } else { 1 }
        };
        self.offsets.set_token(question, first, 1);
        self.offsets.set_token(colon, first, 1);
        self.offsets.set_token(first_consequent, first, levels(first_consequent));
        // Both branches line up if they share a line, as in `foo ? (\n bar\n) : (`
        if tokens.is_on_same_line(last_consequent, first_alternate) {
            self.offsets.set_token(first_alternate, first_consequent, 0);
        } else {
            self.offsets.set_token(first_alternate, first, levels(first_alternate));
        }
        Some(())
    }

    fn enter_import(&mut self, node: EstreeId) -> Option<()> {
        let tokens = self.tokens;
        let span = self.span(node);
        let specifiers: Vec<_> = self
            .tree
            .list(node, "specifiers")
            .filter(|node| node.is_some_and(|node| self.tree.r#type(node) == "ImportSpecifier"))
            .collect();
        if !specifiers.is_empty() {
            let opening = tokens.find_in(span, |id| tokens.is_kind(id, Kind::LCurly))?;
            let closing = tokens.rfind_in(span, |id| tokens.is_kind(id, Kind::RCurly))?;
            let indent = self.settings.options.import_declaration;
            let _ = self.add_element_list_indent(&specifiers, opening, closing, indent);
        }
        let from = tokens.rfind_in(span, |id| tokens.is_kind(id, Kind::From))?;
        let source = tokens.rfind_in(span, |id| tokens.is_kind(id, Kind::Str))?;
        let (start, end) = (tokens.span(from).start, tokens.span(source).end);
        self.set_between(start, end, self.first_token(node)?, 1);
        Some(())
    }

    fn enter_member(&mut self, node: EstreeId, object: EstreeId) -> Option<()> {
        let tokens = self.tokens;
        let property = self.child(node, "property")?;
        let is_computed = self.tree.is_true(node, "computed");
        let between = self.between(object, property);
        let first_after_object = tokens.find_in(between, |id| !tokens.is_kind(id, Kind::RParen))?;
        let second_after_object = tokens.next(first_after_object)?;
        let first_of_object = self.first_token_with_parens(object, between.end)?;
        let last_of_object = tokens.previous(first_after_object)?;
        let first_of_property = if is_computed { first_after_object } else { second_after_object };
        if is_computed {
            self.offsets.set_token(self.last_token(node)?, first_after_object, 0);
            self.offsets.set_range(self.span(property), Some(first_after_object), 1, false);
        }
        // A property on the line where its object ends gets no indentation of its own
        let base = if tokens.is_on_same_line(last_of_object, first_of_property) {
            last_of_object
        } else {
            first_of_object
        };
        match self.settings.options.member_expression {
            LevelsOrOff::Levels(levels) => {
                self.offsets.set_token(first_after_object, base, levels);
                let base = if is_computed { first_after_object } else { base };
                self.offsets.set_token(second_after_object, base, levels);
            }
            LevelsOrOff::Off(_) => {
                self.offsets.ignore(first_after_object);
                self.offsets.ignore(second_after_object);
                // The rest of the property depends on the ignored tokens
                self.offsets.set_token(first_after_object, base, 0);
                self.offsets.set_token(second_after_object, first_after_object, 0);
            }
        }
        Some(())
    }

    fn enter_property_definition(&mut self, node: EstreeId) -> Option<()> {
        let tokens = self.tokens;
        let first = self.first_token(node)?;
        let last = self.last_token(node)?;
        let key = self.child(node, "key")?;
        let last_of_key = if self.tree.is_true(node, "computed") {
            let key = self.span(key);
            let opening = tokens.find_before(key.start, |id| tokens.is_kind(id, Kind::LBrack))?;
            let closing = tokens.find_after(key.end, |id| tokens.is_kind(id, Kind::RBrack))?;
            if opening != first {
                self.offsets.set_token(opening, first, 0);
            }
            let (start, end) = (tokens.span(opening).end, tokens.span(closing).start);
            self.set_between(start, end, opening, 1);
            self.offsets.set_token(closing, opening, 0);
            closing
        } else {
            let name = self.first_token(key)?;
            if name != first {
                self.offsets.set_token(name, first, 1);
            }
            name
        };
        let has_semicolon = tokens.is_kind(last, Kind::Semicolon);
        if let Some(value) = self.child(node, "value") {
            let start = self.span(value).start;
            let equals = tokens.find_before(start, |id| tokens.is_kind(id, Kind::Eq))?;
            let first_of_value = tokens.next(equals)?;
            self.offsets.set_token(equals, last_of_key, 1);
            self.offsets.set_token(first_of_value, equals, 1);
            if has_semicolon {
                self.offsets.set_token(last, equals, 1);
            }
        } else if has_semicolon {
            self.offsets.set_token(last, last_of_key, 1);
        }
        Some(())
    }

    fn enter_variable_declaration(&mut self, node: EstreeId) -> Option<()> {
        let span = self.span(node);
        let by_kind = match self.settings.options.variable_declarator {
            // The original looks for `var` in the string `"off"`, and falls back to 1
            VariableIndent::All(OFF) => None,
            VariableIndent::All(indent) => {
                let kind = self.tree.string(node, "kind");
                matches!(kind, "var" | "let" | "const").then_some(indent)
            }
            VariableIndent::ByKind(kinds) => match self.tree.string(node, "kind") {
                "var" => kinds.var,
                "let" => kinds.r#let,
                "const" => kinds.r#const,
                _ => None,
            },
        };
        let declarations: Vec<_> = self.tree.list(node, "declarations").collect();
        let first = self.first_token(node)?;
        let last = self.last_token(node)?;
        let levels = match by_kind {
            Some(FIRST) if declarations.len() > 1 => {
                return self.add_element_list_indent(&declarations, first, last, FIRST);
            }
            None | Some(FIRST) => 1,
            Some(ListIndent::Levels(levels)) => levels,
            // `{ "var": "off" }` ends up as "off" times 4, which repeats the indentation zero times
            Some(OFF) => 0,
        };
        let line_of = |offset| self.tokens.source_code.line_of(offset);
        let last_declaration = self.span((*declarations.last()?)?);
        // With a declarator on a later line, the first declarator is indented like the others:
        //   var foo = {
        //           ok: true,
        //       },
        //       bar = 1;
        let force = line_of(last_declaration.start) > line_of(span.start);
        self.offsets.set_range(span, Some(first), levels, force);
        if self.tokens.is_kind(last, Kind::Semicolon) {
            self.offsets.ignore(last);
        }
        Some(())
    }

    /// Keeps a `;` that opens the line of the next statement from being indented as a body.
    fn exit(&mut self, node: EstreeId) -> Option<()> {
        let bodies = match self.tree.r#type(node) {
            "IfStatement" => [self.child(node, "consequent"), self.child(node, "alternate")],
            "DoWhileStatement" | "ForStatement" | "ForInStatement" | "ForOfStatement"
            | "WhileStatement" | "WithStatement" => [self.child(node, "body"), None],
            _ => return None,
        };
        for body in bodies.into_iter().flatten() {
            let last = self.last_token(body)?;
            if self.tokens.is_kind(last, Kind::Semicolon)
                && let Some(before) = self.tokens.previous(last)
                && let Some(after) = self.tokens.next(last)
                && !self.tokens.is_on_same_line(before, last)
                && self.tokens.is_on_same_line(last, after)
            {
                self.offsets.set_token(last, self.first_token(node)?, 0);
            }
        }
        Some(())
    }

    // Reports

    fn report(&mut self, ctx: &LintContext, source_code: &SourceCode) {
        let tokens = self.tokens;
        for line in 0..source_code.line_count() {
            let Some(first) = tokens.first_of_line.get(line).copied().flatten() else { continue };
            // A token over several lines was already checked where it starts
            if tokens.get(first).first_line != line {
                continue;
            }
            if tokens.get(first).kind.is_none() && self.is_comment_aligned(first) {
                continue;
            }
            let wanted = self.offsets.desired_indent(first);
            let actual = tokens.indent_of(first);
            if self.offsets.is_valid_indent(actual, wanted) {
                continue;
            }
            let mut text = self.offsets.ignored_part(wanted).to_string();
            text.extend(std::iter::repeat_n(self.offsets.indent_char, wanted.width));
            let message = format!(
                "Expected indentation of {} but found {}.",
                self.describe_wanted(text.chars().count()),
                self.describe_actual(actual)
            );
            let start = source_code.line_span(line).start;
            let span = Span::new(start, tokens.span(first).start);
            ctx.diagnostic_with_fix(OxcDiagnostic::warn(message).with_label(span), |fixer| {
                fixer.replace(span, text)
            });
        }
    }

    /// Whether a comment has the indentation of the token before or after it.
    fn is_comment_aligned(&mut self, comment: TokenId) -> bool {
        let tokens = self.tokens;
        let index = tokens.get(comment).token_index;
        let before = index.checked_sub(1).map(|index| tokens.tokens[index]);
        let after = tokens.tokens.get(index).copied();
        // A comment above a line that starts with `;` lines up with that `;`
        if let Some(after) = after
            && tokens.is_kind(after, Kind::Semicolon)
            && !tokens.is_on_same_line(comment, after)
        {
            self.offsets.set_token(comment, after, 0);
        }
        let actual = tokens.indent_of(comment);
        let before = before.filter(|before| !tokens.has_blank_lines_between(*before, comment));
        let after = after.filter(|after| !tokens.has_blank_lines_between(comment, *after));
        [before, after].into_iter().flatten().any(|token| {
            let wanted = self.offsets.desired_indent(token);
            self.offsets.is_valid_indent(actual, wanted)
        })
    }

    fn describe_wanted(&self, amount: usize) -> String {
        let unit = match self.settings.size {
            Size::Spaces(_) => "space",
            Size::Tab(_) => "tab",
        };
        format!("{amount} {unit}{}", if amount == 1 { "" } else { "s" })
    }

    fn describe_actual(&self, indent: &str) -> String {
        let count = |wanted: char| indent.chars().filter(|char| *char == wanted).count();
        let plural = |amount: usize| if amount == 1 { "" } else { "s" };
        let (spaces, tabs) = (count(' '), count('\t'));
        // The message only names the unit if it is not the expected one
        match (spaces, tabs, self.settings.size) {
            (0, 0, _) => "0".to_string(),
            (0, tabs, Size::Tab(_)) => tabs.to_string(),
            (0, tabs, Size::Spaces(_)) => format!("{tabs} tab{}", plural(tabs)),
            (spaces, _, Size::Spaces(_)) => spaces.to_string(),
            (spaces, _, Size::Tab(_)) => format!("{spaces} space{}", plural(spaces)),
        }
    }
}

/// Counts the line breaks after the last character that is not whitespace.
fn count_trailing_line_breaks(text: &str) -> usize {
    let trailing = &text[text.trim_end_matches(is_whitespace).len()..];
    let mut chars = trailing.chars().peekable();
    let mut count = 0;
    while let Some(char) = chars.next() {
        count += usize::from(match char {
            // `\r\n` is one line break
            '\r' => chars.peek() != Some(&'\n'),
            '\n' | '\u{2028}' | '\u{2029}' => true,
            _ => false,
        });
    }
    count
}

/// Whether the original gives the token the type `Punctuator`.
fn is_punctuator(kind: Kind) -> bool {
    !(kind.is_identifier_name()
        || kind.is_number()
        || matches!(
            kind,
            Kind::Str
                | Kind::RegExp
                | Kind::NoSubstitutionTemplate
                | Kind::TemplateHead
                | Kind::TemplateMiddle
                | Kind::TemplateTail
                | Kind::PrivateIdentifier
                | Kind::JSXText
        ))
}

/// Node types that the original can indent. It leaves out TypeScript.
fn is_known(r#type: &str) -> bool {
    matches!(
        r#type,
        "AssignmentExpression"
            | "AssignmentPattern"
            | "ArrayExpression"
            | "ArrayPattern"
            | "ArrowFunctionExpression"
            | "AwaitExpression"
            | "BlockStatement"
            | "BinaryExpression"
            | "BreakStatement"
            | "CallExpression"
            | "CatchClause"
            | "ChainExpression"
            | "ClassBody"
            | "ClassDeclaration"
            | "ClassExpression"
            | "ConditionalExpression"
            | "ContinueStatement"
            | "DoWhileStatement"
            | "DebuggerStatement"
            | "EmptyStatement"
            | "ExpressionStatement"
            | "ForStatement"
            | "ForInStatement"
            | "ForOfStatement"
            | "FunctionDeclaration"
            | "FunctionExpression"
            | "Identifier"
            | "IfStatement"
            | "Literal"
            | "LabeledStatement"
            | "LogicalExpression"
            | "MemberExpression"
            | "MetaProperty"
            | "MethodDefinition"
            | "NewExpression"
            | "ObjectExpression"
            | "ObjectPattern"
            | "PrivateIdentifier"
            | "Program"
            | "Property"
            | "PropertyDefinition"
            | "RestElement"
            | "ReturnStatement"
            | "SequenceExpression"
            | "SpreadElement"
            | "StaticBlock"
            | "Super"
            | "SwitchCase"
            | "SwitchStatement"
            | "TaggedTemplateExpression"
            | "TemplateElement"
            | "TemplateLiteral"
            | "ThisExpression"
            | "ThrowStatement"
            | "TryStatement"
            | "UnaryExpression"
            | "UpdateExpression"
            | "VariableDeclaration"
            | "VariableDeclarator"
            | "WhileStatement"
            | "WithStatement"
            | "YieldExpression"
            | "JSXFragment"
            | "JSXOpeningFragment"
            | "JSXClosingFragment"
            | "JSXIdentifier"
            | "JSXNamespacedName"
            | "JSXMemberExpression"
            | "JSXEmptyExpression"
            | "JSXExpressionContainer"
            | "JSXElement"
            | "JSXClosingElement"
            | "JSXOpeningElement"
            | "JSXAttribute"
            | "JSXSpreadAttribute"
            | "JSXText"
            | "ExportDefaultDeclaration"
            | "ExportNamedDeclaration"
            | "ExportAllDeclaration"
            | "ExportSpecifier"
            | "ImportDeclaration"
            | "ImportSpecifier"
            | "ImportDefaultSpecifier"
            | "ImportNamespaceSpecifier"
            | "ImportExpression"
    )
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<Indent>();
}
