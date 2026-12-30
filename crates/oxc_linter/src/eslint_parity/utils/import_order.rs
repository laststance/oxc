//! Reports and fixes of the `order` rules of the import plugins.
//!
//! `rules/import/order.rs` finds the imports and ranks them. This part compares them.

use std::{cmp::Ordering, sync::LazyLock};

use cow_utils::CowUtils;
use rustc_hash::FxHashMap;

use oxc_ast::{
    AstKind,
    ast::{BindingPattern, Expression, Statement, TSModuleReference},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_parser::Token;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};

use crate::{context::LintContext, eslint_parity::SourceCode};

use super::{
    ecma_regex::EcmaRegex,
    import::{Original, compare_text, sort_like_v8, trim},
    import_comments::{end_of_line_with_comments, end_with_comments, start_of_line_with_comments},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    Import,
    /// `import a = b.c`
    ImportObject,
    Require,
    Export,
}

/// What `node.importKind` or `node.exportKind` holds. Parsers for plain JavaScript leave it out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ModuleKind {
    Unknown,
    Value,
    Type,
}

/// One import, export or name in a list, with its place in the order.
#[derive(Debug, Clone)]
pub struct Entry {
    pub span: Span,
    /// The statement around it, or the name itself in a list.
    pub root: Span,
    pub root_id: NodeId,
    /// The text to sort by.
    pub value: String,
    pub display_name: String,
    pub alias: Option<String>,
    pub kind: EntryKind,
    /// `importKind` of the node.
    pub import_kind: ModuleKind,
    pub is_type_export: bool,
    pub rank: f64,
    pub is_multiline: bool,
    /// `import "a"`
    pub is_unassigned: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Category {
    Named,
    Import,
    Exports,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Direction {
    Before,
    After,
}

impl Direction {
    fn name(self) -> &'static str {
        match self {
            Self::Before => "before",
            Self::After => "after",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SortOrder {
    #[default]
    Ignore,
    Ascending,
    Descending,
}

impl SortOrder {
    /// Reverses the order of a comparison for `desc`.
    fn apply(self, ordering: Ordering) -> Ordering {
        if self == Self::Ascending { ordering } else { ordering.reverse() }
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Alphabetize {
    pub order: SortOrder,
    pub order_import_kind: SortOrder,
    pub case_insensitive: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Newlines {
    #[default]
    Ignore,
    Always,
    AlwaysAndInsideGroups,
    Never,
}

/// How the `order` rule treats the empty lines between imports.
#[derive(Debug, Clone, Copy)]
pub struct NewlineOptions {
    pub between: Newlines,
    pub between_types: Newlines,
    pub distinct_group: bool,
    pub sorts_types: bool,
    pub consolidates_islands: bool,
    /// Leave `import "a"` where it is.
    pub keeps_unassigned: bool,
}

/// Checks the entries of one block or list.
pub struct Reporter<'c, 'a> {
    pub ctx: &'c LintContext<'a>,
    pub original: Original,
    pub source_code: SourceCode<'c>,
    /// `forceFix` of `eslint-plugin-import-x`.
    pub force_fix: bool,
}

/// The items that rank lower than one in front of them.
fn find_out_of_order(entries: &[Entry]) -> Vec<usize> {
    let Some(first) = entries.first() else { return vec![] };
    let mut highest = first.rank;
    let mut found = vec![];
    for (index, entry) in entries.iter().enumerate() {
        if entry.rank < highest {
            found.push(index);
        }
        if highest < entry.rank {
            highest = entry.rank;
        }
    }
    found
}

/// Gives every entry a rank of its own, by group and then by name.
pub fn rank_by_name(entries: &mut [Entry], alphabetize: Alphabetize, original: Original) {
    rank_selected_by_name(entries, |_| true, alphabetize, original);
}

/// The same for the entries that `is_selected` picks. The others keep their rank.
#[expect(clippy::float_cmp, reason = "equal ranks come from the same sum")]
pub fn rank_selected_by_name(
    entries: &mut [Entry],
    is_selected: impl Fn(&Entry) -> bool,
    alphabetize: Alphabetize,
    original: Original,
) {
    let mut groups: Vec<(f64, Vec<usize>)> = vec![];
    for (index, entry) in entries.iter().enumerate().filter(|(_, entry)| is_selected(entry)) {
        match groups.iter_mut().find(|(rank, _)| *rank == entry.rank) {
            Some((_, group)) => group.push(index),
            None => groups.push((entry.rank, vec![index])),
        }
    }
    groups.sort_by(|(a, _), (b, _)| a.total_cmp(b));
    // Two imports of the same name and kind share the rank of the last one
    let mut ranks: FxHashMap<(String, ModuleKind), f64> = FxHashMap::default();
    let mut next = 0.0;
    for (rank, group) in &mut groups {
        sort_like_v8(group, |a, b| compare(&entries[*a], &entries[*b], alphabetize, original));
        let rank = if original == Original::Import { rank.trunc() } else { *rank };
        for index in group {
            let entry = &entries[*index];
            ranks.insert((entry.value.clone(), entry.import_kind), rank + next);
            next += 1.0;
        }
    }
    for entry in entries.iter_mut().filter(|entry| is_selected(entry)) {
        if let Some(rank) = ranks.get(&(entry.value.clone(), entry.import_kind)) {
            entry.rank = *rank;
        }
    }
}

fn compare(a: &Entry, b: &Entry, alphabetize: Alphabetize, original: Original) -> Ordering {
    let normalize = |entry: &Entry| {
        if alphabetize.case_insensitive {
            entry.value.cow_to_lowercase().into_owned()
        } else {
            entry.value.clone()
        }
    };
    let (name_a, name_b) = (normalize(a), normalize(b));
    let ordering = alphabetize.order.apply(compare_paths(&name_a, &name_b, original));
    if ordering != Ordering::Equal || alphabetize.order_import_kind == SortOrder::Ignore {
        return ordering;
    }
    let is_type = |entry: &Entry| entry.import_kind == ModuleKind::Type;
    // `type` comes before `value`
    alphabetize.order_import_kind.apply(is_type(b).cmp(&is_type(a)))
}

/// Compares two paths folder by folder.
fn compare_paths(a: &str, b: &str, original: Original) -> Ordering {
    if !a.contains('/') && !b.contains('/') {
        return compare_text(a, b);
    }
    let parts_a: Vec<&str> = a.split('/').collect();
    let parts_b: Vec<&str> = b.split('/').collect();
    let is_dots = |part: &str| matches!(part, "." | "..");
    for (index, (part_a, part_b)) in parts_a.iter().zip(&parts_b).enumerate() {
        if index == 0 && is_dots(part_a) && is_dots(part_b) {
            if part_a == part_b {
                continue;
            }
            if original == Original::ImportX {
                return compare_text(a, b);
            }
            // Parents and siblings are in different groups most of the time
            break;
        }
        let ordering = compare_text(part_a, part_b);
        if ordering != Ordering::Equal {
            return ordering;
        }
    }
    parts_a.len().cmp(&parts_b.len())
}

/// Whether two entries are one name imported twice, which no order can tell apart.
fn is_same_import(a: &Entry, b: &Entry) -> bool {
    a.display_name == b.display_name && describe(a) == describe(b)
}

fn describe(entry: &Entry) -> &'static str {
    match entry.kind {
        EntryKind::Export if entry.is_type_export => "type export",
        EntryKind::Export => "export",
        _ if entry.import_kind == ModuleKind::Type => "type import",
        _ => "import",
    }
}

/// `require("a")` with one literal argument.
pub fn is_require_expression(expression: &Expression) -> bool {
    let Expression::CallExpression(call) = expression.without_parentheses() else { return false };
    matches!(call.callee.without_parentheses(), Expression::Identifier(name) if name.name == "require")
        && matches!(call.arguments.as_slice(), [argument]
            if argument.as_expression().is_some_and(|it| it.without_parentheses().is_literal()))
}

/// Whether the statement is an import that others can move past.
fn is_movable_import(statement: &Statement) -> bool {
    match statement {
        Statement::ImportDeclaration(import) => {
            import.specifiers.as_ref().is_some_and(|specifiers| !specifiers.is_empty())
        }
        Statement::TSImportEqualsDeclaration(import) => {
            matches!(import.module_reference, TSModuleReference::ExternalModuleReference(_))
        }
        Statement::VariableDeclaration(declaration) => {
            let [declarator] = declaration.declarations.as_slice() else { return false };
            let is_name = matches!(
                declarator.id,
                BindingPattern::BindingIdentifier(_) | BindingPattern::ObjectPattern(_)
            );
            let Some(init) = declarator.init.as_ref().filter(|_| is_name) else { return false };
            if is_require_expression(init) {
                return true;
            }
            // `require("a").b()`
            let Expression::CallExpression(call) = init.without_parentheses() else { return false };
            let callee = call.callee.without_parentheses().as_member_expression();
            callee.is_some_and(|callee| is_require_expression(callee.object()))
        }
        _ => false,
    }
}

/// Statements of the block that directly holds a node.
fn siblings<'c, 'a>(ctx: &'c LintContext<'a>, node: NodeId) -> &'c [Statement<'a>] {
    match ctx.nodes().parent_kind(node) {
        AstKind::Program(program) => &program.body,
        AstKind::TSModuleBlock(block) => &block.body,
        AstKind::BlockStatement(block) => &block.body,
        AstKind::FunctionBody(body) => &body.statements,
        AstKind::StaticBlock(block) => &block.body,
        _ => &[],
    }
}

/// A piece of the file that a fix replaces.
struct Edit {
    start: u32,
    end: u32,
    code: String,
}

/// The lines of an import that a fix moves, and what stays in their place.
struct Moved {
    start: u32,
    end: u32,
    code: String,
    rest: String,
}

impl Reporter<'_, '_> {
    fn text(&self, start: u32, end: u32) -> &str {
        self.source_code.text_of(Span::new(start, end.max(start)))
    }

    fn line_start(&self, entry: &Entry) -> u32 {
        start_of_line_with_comments(
            &self.source_code,
            entry.root,
            self.original == Original::ImportX,
        )
    }

    fn line_end(&self, entry: &Entry) -> u32 {
        end_of_line_with_comments(&self.source_code, entry.root)
    }

    /// Reports the entries that are out of order, from the side that gives fewer reports.
    pub fn check_order(&self, entries: &[Entry], category: Category) {
        let late = find_out_of_order(entries);
        if late.is_empty() {
            return;
        }
        let mut reversed: Vec<Entry> = entries.to_vec();
        reversed.reverse();
        for entry in &mut reversed {
            entry.rank = -entry.rank;
        }
        let early = find_out_of_order(&reversed);
        if early.len() < late.len() {
            self.report(reversed, &early, Direction::After, category);
        } else {
            self.report(entries.to_vec(), &late, Direction::Before, category);
        }
    }

    fn report(
        &self,
        mut entries: Vec<Entry>,
        wrong: &[usize],
        direction: Direction,
        category: Category,
    ) {
        let moves: Vec<(usize, usize)> = wrong
            .iter()
            .filter_map(|&index| {
                let rank = entries[index].rank;
                Some((entries.iter().position(|entry| entry.rank > rank)?, index))
            })
            .collect();
        // `eslint-plugin-import-x` moves all of them with each fix, unless a comment could hide a
        // report
        let is_joint = self.original == Original::ImportX
            && category != Category::Named
            && !self.may_be_disabled();
        let joint_fix =
            if is_joint { self.move_all(&entries, &moves, direction, category) } else { None };
        for &(target, index) in &moves {
            if entries[target].display_name == entries[index].display_name {
                for entry in [target, index] {
                    if let Some(alias) = &entries[entry].alias {
                        entries[entry].display_name =
                            format!("{} as {alias}", entries[entry].display_name);
                    }
                }
            }
            let (first, second) = (&entries[target], &entries[index]);
            if self.original == Original::ImportX && is_same_import(first, second) {
                continue;
            }
            let diagnostic = OxcDiagnostic::warn(format!(
                "`{}` {} should occur {} {} of `{}`",
                second.display_name,
                describe(second),
                direction.name(),
                describe(first),
                first.display_name
            ))
            .with_label(second.span);
            let fix = match (category, self.original) {
                (Category::Named, _) => Some(self.swap_names(first, second, direction)),
                (_, Original::Import) => (category == Category::Exports
                    || self.can_reorder(first, second, category))
                .then(|| self.move_one(first, second, direction)),
                (_, Original::ImportX) => self
                    .can_reorder(first, second, category)
                    .then(|| match &joint_fix {
                        Some(fix) => Some(fix.clone()),
                        None => self.move_all(&entries, &[(target, index)], direction, category),
                    })
                    .flatten(),
            };
            match fix {
                Some((span, code)) => {
                    self.ctx.diagnostic_with_fix(diagnostic, |fixer| fixer.replace(span, code));
                }
                None => self.ctx.diagnostic(diagnostic),
            }
        }
    }

    /// Moves a name in a list such as `{ b, a }`.
    fn swap_names(&self, first: &Entry, second: &Entry, direction: Direction) -> (Span, String) {
        let start_of = |entry: &Entry| {
            self.source_code.token_before(entry.root.start).map_or(entry.root.start, Token::end)
        };
        let end_of = |entry: &Entry| {
            self.source_code.token_after(entry.root.end).map_or(entry.root.end, Token::start)
        };
        let (first_start, first_end) = (start_of(first), end_of(first));
        let (second_start, second_end) = (start_of(second), end_of(second));
        let first_code = self.text(first_start, first.root.end);
        let first_rest = self.text(first.root.end, first_end);
        let second_code = self.text(second_start, second.root.end);
        let second_rest = self.text(second.root.end, second_end);
        match direction {
            Direction::Before => {
                let kept = trim_end(second_rest);
                let gap = self.text(first_end, second_start - 1);
                let spaces = &second_rest[kept.len()..];
                (
                    Span::new(first_start, second_end),
                    format!("{second_code},{kept}{first_code}{first_rest}{gap}{spaces}"),
                )
            }
            Direction::After => {
                let kept = trim_end(first_rest);
                let gap = self.text(second_end + 1, first_start);
                let spaces = &first_rest[kept.len()..];
                (
                    Span::new(second_start, first_end),
                    format!("{gap}{first_code},{kept}{second_code}{spaces}"),
                )
            }
        }
    }

    /// Moves the lines of one import, as `eslint-plugin-import` does.
    fn move_one(&self, first: &Entry, second: &Entry, direction: Direction) -> (Span, String) {
        let (first_start, first_end) = (self.line_start(first), self.line_end(first));
        let (second_start, second_end) = (self.line_start(second), self.line_end(second));
        let mut code = self.text(second_start, second_end).to_string();
        if !code.ends_with('\n') {
            code.push('\n');
        }
        match direction {
            Direction::Before => (
                Span::new(first_start, second_end),
                format!("{code}{}", self.text(first_start, second_start)),
            ),
            Direction::After => (
                Span::new(second_start, first_end),
                format!("{}{code}", self.text(second_end, first_end)),
            ),
        }
    }

    /// Whether only imports lie between two of them, or only exports between two exports.
    fn can_reorder(&self, first: &Entry, second: &Entry, category: Category) -> bool {
        let body = siblings(self.ctx, first.root_id);
        if self.original == Original::ImportX && self.force_fix {
            let is_import = |entry: &Entry| {
                matches!(self.ctx.nodes().kind(entry.root_id), AstKind::ImportDeclaration(_))
            };
            if is_import(first) && is_import(second) && !self.joins_statements(second) {
                return true;
            }
        }
        let position = |entry: &Entry| body.iter().position(|it| it.span() == entry.root);
        let (Some(a), Some(b)) = (position(first), position(second)) else { return false };
        let (from, to) = match self.original {
            // It sorts the two numbers as text, so 10 comes before 2 and nothing lies between
            Original::Import if a.to_string() > b.to_string() => (b, a),
            Original::Import => (a, b),
            Original::ImportX => (a.min(b), a.max(b)),
        };
        if from > to {
            return true;
        }
        body[from..=to].iter().all(|statement| {
            if category == Category::Exports {
                is_named_export_statement(statement, self.ctx)
            } else {
                is_movable_import(statement)
            }
        })
    }

    /// Whether the code around a block of imports would become one statement without them.
    fn joins_statements(&self, entry: &Entry) -> bool {
        let body = siblings(self.ctx, entry.root_id);
        let Some(index) = body.iter().position(|it| it.span() == entry.root) else { return false };
        let is_import =
            |statement: &Statement| matches!(statement, Statement::ImportDeclaration(_));
        let first = body[..index].iter().rposition(|it| !is_import(it)).map_or(0, |at| at + 1);
        let last =
            body[index..].iter().position(|it| !is_import(it)).map_or(body.len(), |at| index + at)
                - 1;
        let before = self.source_code.token_before(body[first].span().start);
        let after = self.source_code.token_after(body[last].span().end);
        let (Some(before), Some(after)) = (before, after) else { return false };
        self.source_code.value(before) != ";"
            && self.source_code.value(after).starts_with(['(', '+', '-', '/', '<', '[', '`'])
    }

    /// Whether a comment could turn the rule off for a part of the file.
    fn may_be_disabled(&self) -> bool {
        static SEPARATOR: LazyLock<EcmaRegex> =
            LazyLock::new(|| EcmaRegex::new(r"\s-{2,}\s", "u").unwrap());
        static DIRECTIVE: LazyLock<EcmaRegex> = LazyLock::new(|| {
            EcmaRegex::new(r"^eslint-disable(?:(?:-next)?-line)?(?:\s|$)", "u").unwrap()
        });
        self.source_code.comments().iter().any(|comment| {
            let value = self.source_code.text_of(comment.content_span());
            if !value.contains("eslint-disable") {
                return false;
            }
            let end = SEPARATOR.find(value).map_or(value.len(), |found| found.start);
            let value = trim(&value[..end]);
            let rules = trim(
                value.trim_start_matches(|char: char| char == '-' || char.is_ascii_lowercase()),
            );
            DIRECTIVE.is_match(value) && (rules.is_empty() || rules.contains("import-x/order"))
        })
    }

    /// Start of the line that holds an offset.
    fn start_of_line(&self, offset: u32) -> u32 {
        let before = &self.source_code.text()[..offset as usize];
        let start = before.rfind('\n').map_or(0, |at| at + 1);
        // The byte order mark is not in the text that ESLint sees
        let start = if start == 0 && before.starts_with('\u{feff}') { 3 } else { start };
        u32::try_from(start).unwrap_or(offset)
    }

    fn has_only_spaces_before(&self, offset: u32) -> bool {
        self.text(self.start_of_line(offset), offset).chars().all(is_blank)
    }

    /// Spaces at the start of the line that holds an offset.
    fn indentation(&self, offset: u32) -> &str {
        let line = &self.source_code.text()[self.start_of_line(offset) as usize..];
        &line[..line.len() - line.trim_start_matches(is_blank).len()]
    }

    fn moved_lines(&self, entry: &Entry) -> Moved {
        let start = self.line_start(entry);
        let mut end = self.line_end(entry);
        let code = self.text(start, end);
        if self.has_only_spaces_before(start) {
            if code.ends_with('\n') {
                return Moved { start, end, code: code.to_string(), rest: String::new() };
            }
            let has_more = (end as usize) < self.source_code.text().len();
            let rest = if has_more { self.indentation(start).to_string() } else { String::new() };
            return Moved { start, end, code: trim_end(code).to_string(), rest };
        }
        let line_break = if code.ends_with("\r\n") {
            "\r\n"
        } else if code.ends_with('\n') {
            "\n"
        } else {
            ""
        };
        end -= u32::try_from(line_break.len()).unwrap_or(0);
        let code =
            format!("{}{}{line_break}", self.indentation(start), trim(self.text(start, end)));
        Moved { start, end, code, rest: String::new() }
    }

    /// Moves several imports with one fix, as `eslint-plugin-import-x` does.
    fn move_all(
        &self,
        entries: &[Entry],
        moves: &[(usize, usize)],
        direction: Direction,
        category: Category,
    ) -> Option<(Span, String)> {
        let text = self.source_code.text();
        let line_break = if text.contains("\r\n") { "\r\n" } else { "\n" };
        let mut insertions: Vec<(u32, Vec<&Entry>)> = vec![];
        let mut edits: Vec<Edit> = vec![];
        for &(target, index) in moves {
            let (target, entry) = (&entries[target], &entries[index]);
            if is_same_import(target, entry) || !self.can_reorder(target, entry, category) {
                continue;
            }
            let at = match direction {
                Direction::After => self.line_end(target),
                Direction::Before => {
                    let start = self.line_start(target);
                    let spaces = self.text(start, target.root.start);
                    if self.has_only_spaces_before(start) {
                        start
                    } else {
                        let length = spaces.len() - spaces.trim_start_matches(is_blank).len();
                        start + u32::try_from(length).unwrap_or(0)
                    }
                }
            };
            match insertions.iter_mut().find(|(other, _)| *other == at) {
                Some((_, moved)) => moved.push(entry),
                None => insertions.push((at, vec![entry])),
            }
            let Moved { start, end, rest, .. } = self.moved_lines(entry);
            edits.push(Edit { start, end, code: rest });
        }
        if edits.is_empty() {
            return None;
        }
        let file_start = if text.starts_with('\u{feff}') { 3 } else { 0 };
        let inserted = insertions.into_iter().map(|(at, mut moved)| {
            moved.sort_by(|a, b| match direction {
                Direction::Before => a.rank.total_cmp(&b.rank),
                Direction::After => b.rank.total_cmp(&a.rank),
            });
            let is_new_line = self.has_only_spaces_before(at);
            let mut code = String::new();
            if direction == Direction::After
                && at > file_start
                && !text[..at as usize].ends_with('\n')
            {
                code.push_str(line_break);
            }
            for (index, entry) in moved.iter().enumerate() {
                let mut line = self.moved_lines(entry).code;
                if !line.ends_with('\n') {
                    line.push_str(line_break);
                }
                if is_new_line || direction == Direction::After {
                    code.push_str(&line);
                    continue;
                }
                if index > 0 {
                    code.push_str(self.indentation(at));
                }
                code.push_str(
                    line.trim_start_matches(crate::eslint_parity::utils::import::is_space),
                );
            }
            if direction == Direction::Before && !is_new_line {
                code.push_str(self.indentation(at));
            }
            Edit { start: at, end: at, code }
        });
        let mut all: Vec<Edit> = inserted.collect();
        all.append(&mut edits);
        all.sort_by_key(|edit| (edit.start, edit.end));

        let start = all.first()?.start;
        let end = all.iter().map(|edit| edit.end).max()?;
        let mut cursor = start;
        let mut code = String::new();
        for edit in &all {
            // Two edits of the same lines leave no way to write one fix
            if edit.start < cursor {
                return None;
            }
            code.push_str(self.text(cursor, edit.start));
            code.push_str(&edit.code);
            cursor = edit.end;
        }
        code.push_str(self.text(cursor, end));
        Some((Span::new(start, end), code))
    }

    /// Reports missing and extra empty lines between imports.
    pub fn check_newlines(&self, entries: &[Entry], options: NewlineOptions) {
        for pair in entries.windows(2) {
            let [previous, current] = pair else { continue };
            self.check_newlines_between(previous, current, options);
        }
    }

    fn count_empty_lines(&self, previous: &Entry, current: &Entry) -> usize {
        let from = self.source_code.line_of(previous.span.end) + 1;
        let to = self.source_code.line_of(current.span.start);
        (from..to)
            .filter(|line| {
                trim(self.source_code.text_of(self.source_code.line_span(*line))).is_empty()
            })
            .count()
    }

    #[expect(clippy::float_cmp, reason = "equal ranks come from the same sum")]
    fn check_newlines_between(&self, previous: &Entry, current: &Entry, options: NewlineOptions) {
        use Newlines::{Always, AlwaysAndInsideGroups, Ignore, Never};
        let is_import_x = self.original == Original::ImportX;
        let empty_lines = self.count_empty_lines(previous, current);
        let starts_group =
            current.rank - 1.0 >= previous.rank && !(is_import_x && current.rank == previous.rank);
        let is_type = |entry: &Entry| entry.import_kind == ModuleKind::Type;
        // A type import next to another one
        let is_border = is_type(current) != is_type(previous) && options.sorts_types;
        let is_type_import = is_type(current) && options.sorts_types;
        let has_island = previous.is_multiline || current.is_multiline;
        let consolidates = options.sorts_types && options.consolidates_islands;
        // Islands win over `never`
        let relax = |newlines: Newlines, applies: bool| {
            if consolidates && applies && newlines == Never {
                AlwaysAndInsideGroups
            } else {
                newlines
            }
        };
        let between = relax(options.between, has_island);
        let between_types = relax(options.between_types, is_border || has_island);
        let own = if is_type_import { between_types } else { between };
        let is_ignored = if is_import_x && is_border { between_types } else { own } == Ignore;
        if is_ignored {
            return;
        }

        let requires = |newlines: Newlines| matches!(newlines, Always | AlwaysAndInsideGroups);
        let relevant = if is_type_import || is_border { between_types } else { between };
        let must_have_line = requires(relevant)
            || (is_import_x && is_border && between_types != Ignore && requires(between));
        let forbids_line_in_group = relevant != AlwaysAndInsideGroups;
        let forbids_line_between = !options.sorts_types
            || !is_border
            || (between_types == Never && !(is_import_x && requires(between)));
        let is_same_group =
            if options.distinct_group { current.rank == previous.rank } else { !starts_group };
        let has_no_fix = is_import_x
            && (previous.root_id == current.root_id
                || (options.keeps_unassigned && (previous.is_unassigned || current.is_unassigned)));
        let report = |message: &'static str, adds_line: bool| {
            let diagnostic = OxcDiagnostic::warn(message).with_label(previous.span);
            let fix = if has_no_fix {
                None
            } else if adds_line {
                Some((Span::empty(end_with_comments(&self.source_code, previous.root)), "\n"))
            } else {
                let gap = Span::new(
                    self.line_end(previous),
                    self.line_start(current).max(self.line_end(previous)),
                );
                let is_empty = self.line_start(current) >= self.line_end(previous)
                    && trim(self.source_code.text_of(gap)).is_empty();
                is_empty.then_some((gap, ""))
            };
            match fix {
                Some((span, text)) => {
                    self.ctx.diagnostic_with_fix(diagnostic, |fixer| fixer.replace(span, text));
                }
                None => self.ctx.diagnostic(diagnostic),
            }
        };

        if must_have_line {
            if current.rank != previous.rank && empty_lines == 0 {
                if options.distinct_group || starts_group {
                    report("There should be at least one empty line between import groups", true);
                    return;
                }
            } else if empty_lines > 0 && forbids_line_in_group && is_same_group {
                report("There should be no empty line within import group", false);
                return;
            }
        } else if empty_lines > 0 && forbids_line_between {
            report("There should be no empty line between import groups", false);
            return;
        }
        if !options.consolidates_islands {
            return;
        }
        if empty_lines == 0 && current.is_multiline {
            report(
                "There should be at least one empty line between this import and the multi-line import that follows it",
                true,
            );
        } else if empty_lines == 0 && previous.is_multiline {
            report(
                "There should be at least one empty line between this multi-line import and the import that follows it",
                true,
            );
        } else if empty_lines > 0 && !has_island && is_same_group {
            report(
                "There should be no empty lines between this single-line import and the single-line import that follows it",
                false,
            );
        }
    }
}

fn is_blank(char: char) -> bool {
    matches!(char, ' ' | '\t')
}

/// `String.prototype.trimEnd`
fn trim_end(text: &str) -> &str {
    text.trim_end_matches(super::import::is_space)
}

/// Whether a statement assigns to a part of `exports` or `module.exports`.
fn is_named_export_statement(statement: &Statement, ctx: &LintContext<'_>) -> bool {
    let Statement::ExpressionStatement(statement) = statement else { return false };
    let Expression::AssignmentExpression(assignment) = statement.expression.without_parentheses()
    else {
        return false;
    };
    assignment
        .left
        .as_member_expression()
        .and_then(|member| super::import_exports::named_cjs_export(member, ctx))
        .is_some_and(|names| !names.is_empty())
}
