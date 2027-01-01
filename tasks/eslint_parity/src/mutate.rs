#![expect(clippy::print_stdout, reason = "`mutants.mjs` reads and prints this output")]
//! Puts every mutant of `cargo mutants` into one build, each behind a switch.
//!
//! `cargo mutants` builds the linter once per mutant, which takes half a minute. The parity rules have
//! tens of thousands of mutants. `mutants.mjs` lists them with `cargo mutants --list`, calls this to
//! rewrite the sources, builds once, and then starts the tests once per mutant with
//! `ESLINT_PARITY_MUTANT=<number>`.
//!
//! Usage: `eslint_parity_mutate <mutants.json> <skip.json> <repository> <pieces.json>`. The numbers of
//! mutants start at 1. `skip.json` lists the ones that do not compile. `pieces.json` gets the place of
//! each mutant in the new sources, so `mutants.mjs` can tell which one a compile error belongs to.

use std::{collections::BTreeMap, env, fs, ops::Range, path::Path};

use rustc_hash::{FxHashMap, FxHashSet};
use serde::Deserialize;
use serde_json::json;
use syn::{
    Arm, BinOp, Block, Expr, ExprBinary, ExprMatch, ExprStruct, ExprUnary, FieldValue, Member, Pat,
    Signature, spanned::Spanned, visit::Visit,
};

#[derive(Deserialize)]
struct Mutant {
    file: String,
    genre: String,
    replacement: String,
    span: TextSpan,
}

#[derive(Deserialize)]
struct TextSpan {
    start: Position,
    end: Position,
}

/// Both count from 1, in characters.
#[derive(Deserialize)]
struct Position {
    line: usize,
    column: usize,
}

/// A part of the text that replaces a node.
enum Piece {
    Text(String),
    /// A range of the source, with the edits inside of it.
    Source(Range<usize>),
    /// Code that only runs when this mutant is on.
    Mutant(usize, Vec<Piece>),
}

/// What `mutants.mjs` can conclude from a compile error in a place.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Place {
    /// Code of one mutant. It is wrong by itself.
    Mutant,
    /// The code around it that turns it on and off.
    Switch,
    /// A whole `match` or function. The compiler blames these for a removed arm and for the value that a
    /// mutant returns.
    Around,
}

struct Edit {
    range: Range<usize>,
    pieces: Vec<Piece>,
    /// Every mutant behind this edit.
    mutants: Vec<usize>,
    place: Place,
}

/// Finds the node of each mutant.
struct Finder<'m> {
    /// Mutants that start at an offset, with their genre and replacement.
    mutants: &'m FxHashMap<Range<usize>, Vec<(usize, &'m Mutant)>>,
    /// Outer nodes come before inner ones, also when both have the same range.
    edits: Vec<Edit>,
    /// Arms that a `match` cannot do without. A switch in their guard would not compile.
    needed_arms: FxHashSet<usize>,
    /// Mutants that no compiler accepts, so there is nothing to test.
    unviable: Vec<usize>,
}

fn text(text: &str) -> Piece {
    Piece::Text(text.to_string())
}

fn is_on(mutant: usize) -> String {
    format!("oxc_type_aware::mutant::is_on({mutant})")
}

/// Whether an expression is made of nothing but named constants, as in `Flags::A | Flags::B`. One
/// look at its value then holds for every run.
fn is_constant(expression: &Expr) -> bool {
    match expression {
        Expr::Path(it) => it.path.segments.last().is_some_and(|last| {
            last.ident.to_string().starts_with(|char: char| char.is_uppercase())
        }),
        Expr::Binary(it) => is_constant(&it.left) && is_constant(&it.right),
        Expr::Paren(it) => is_constant(&it.expr),
        _ => false,
    }
}

/// `a && let Some(b) = c` only stands in a condition, so no other operator can replace this one.
fn has_let(expression: &Expr) -> bool {
    match expression {
        Expr::Let(_) => true,
        Expr::Binary(it) => {
            matches!(it.op, BinOp::And(_)) && (has_let(&it.left) || has_let(&it.right))
        }
        _ => false,
    }
}

impl<'m> Finder<'m> {
    fn at(&self, range: &Range<usize>, genre: &str) -> Vec<(usize, &'m Mutant)> {
        self.mutants
            .get(range)
            .into_iter()
            .flatten()
            .filter(|(_, it)| it.genre == genre)
            .copied()
            .collect()
    }

    /// `left OP right` for each mutant, then for the original operator.
    fn choose(found: &[(usize, &Mutant)], original: &str, left: &str, right: &str) -> Vec<Piece> {
        let mut pieces = vec![];
        for (id, mutant) in found {
            pieces.push(Piece::Text(format!("if {} {{ ", is_on(*id))));
            pieces.push(Piece::Mutant(
                *id,
                vec![Piece::Text(format!("{left} {} {right}", mutant.replacement))],
            ));
            pieces.push(text(" } else "));
        }
        pieces.push(Piece::Text(format!("{{ {left} {original} {right} }}")));
        pieces
    }

    /// Notes a place that changes nothing. It has to come before the edits inside of it.
    fn note_around(&mut self, range: Range<usize>, mutants: Vec<usize>) {
        if !mutants.is_empty() {
            let pieces = vec![Piece::Source(range.clone())];
            self.edits.push(Edit { range, pieces, mutants, place: Place::Around });
        }
    }

    /// Mutant that deletes this arm. Its span can hold the comma behind the arm.
    fn removal_of(&self, arm: &Arm) -> Option<usize> {
        let range = arm.span().byte_range();
        self.mutants
            .iter()
            .filter(|(at, _)| {
                at.start == range.start && at.end >= range.end && at.end <= range.end + 1
            })
            .flat_map(|(_, found)| found)
            .find(|(_, it)| it.genre == "MatchArm")
            .map(|(id, _)| *id)
    }

    /// Mutant that deletes this field, so that its value comes from the `..base` of the struct. Its
    /// span can hold the comma behind the field.
    fn deletion_of(&self, field: &FieldValue) -> Option<usize> {
        let range = field.span().byte_range();
        self.mutants
            .iter()
            .filter(|(at, _)| at.start == range.start && at.end >= range.end)
            .flat_map(|(_, found)| found)
            .find(|(_, it)| it.genre == "StructField")
            .map(|(id, _)| *id)
    }

    fn body(&mut self, signature: &Signature, block: &Block) {
        let (Some(first), Some(last)) = (block.stmts.first(), block.stmts.last()) else { return };
        let range = first.span().byte_range().start..last.span().byte_range().end;
        let found = self.at(&range, "FnValue");
        // `once(Box::leak(…))` gives `&mut T`, and no function here returns an iterator of those
        let (wrong, found): (Vec<_>, Vec<_>) = found.into_iter().partition(|(_, it)| {
            it.replacement.starts_with("::std::iter::once(")
                && it.replacement.contains("Box::leak(")
        });
        self.unviable.extend(wrong.iter().map(|(id, _)| *id));
        if found.is_empty() || signature.constness.is_some() {
            return;
        }
        let whole = signature.span().byte_range().start..block.span().byte_range().end;
        self.note_around(whole, found.iter().map(|(id, _)| *id).collect());
        let mut pieces = vec![];
        if found.iter().all(|(_, it)| it.replacement.starts_with("::std::iter::")) {
            // `impl Iterator` stands for one type, so all of them go into one chain. Only one of its
            // parts has something in it.
            let any = found.iter().map(|(id, _)| is_on(*id)).collect::<Vec<_>>().join(" || ");
            pieces.push(Piece::Text(format!("(if {any} {{ None }} else {{ Some({{ ")));
            pieces.push(Piece::Source(range.clone()));
            pieces.push(text(" }) }).into_iter().flatten()"));
            for (id, mutant) in &found {
                pieces.push(Piece::Text(format!(".chain((if {} {{ Some(", is_on(*id))));
                pieces.push(Piece::Mutant(*id, vec![Piece::Text(mutant.replacement.clone())]));
                pieces.push(text(") } else { None }).into_iter().flatten())"));
            }
        } else {
            for (id, mutant) in &found {
                pieces.push(Piece::Text(format!("if {} {{ return ", is_on(*id))));
                pieces.push(Piece::Mutant(*id, vec![Piece::Text(mutant.replacement.clone())]));
                pieces.push(text("; } "));
            }
            pieces.push(Piece::Source(range.clone()));
        }
        self.edits.push(Edit {
            range,
            pieces,
            mutants: found.iter().map(|(id, _)| *id).collect(),
            place: Place::Switch,
        });
    }
}

impl<'ast> Visit<'ast> for Finder<'_> {
    fn visit_item_fn(&mut self, node: &'ast syn::ItemFn) {
        self.body(&node.sig, &node.block);
        syn::visit::visit_item_fn(self, node);
    }

    fn visit_impl_item_fn(&mut self, node: &'ast syn::ImplItemFn) {
        self.body(&node.sig, &node.block);
        syn::visit::visit_impl_item_fn(self, node);
    }

    fn visit_trait_item_fn(&mut self, node: &'ast syn::TraitItemFn) {
        if let Some(block) = &node.default {
            self.body(&node.sig, block);
        }
        syn::visit::visit_trait_item_fn(self, node);
    }

    fn visit_expr_binary(&mut self, node: &'ast ExprBinary) {
        let found = self.at(&node.op.span().byte_range(), "BinaryOperator");
        if !found.is_empty() {
            let [left, right] = [&node.left, &node.right].map(|side| side.span().byte_range());
            let id = found[0].0;
            let pieces = match &node.op {
                BinOp::And(_) | BinOp::Or(_) if has_let(&node.left) || has_let(&node.right) => {
                    self.unviable.extend(found.iter().map(|(id, _)| *id));
                    None
                }
                // `a && b` is `if a { b } else { a }`. A mutant turns the test around.
                BinOp::And(_) | BinOp::Or(_) => {
                    let test = if matches!(node.op, BinOp::And(_)) { "!=" } else { "==" };
                    Some(vec![
                        text("({ let mutant_left = "),
                        Piece::Source(left),
                        Piece::Text(format!("; if mutant_left {test} {} {{ ", is_on(id))),
                        Piece::Source(right),
                        text(" } else { mutant_left } })"),
                    ])
                }
                BinOp::Eq(_) | BinOp::Ne(_) => Some(vec![
                    text("(("),
                    Piece::Source(left.start..right.end),
                    Piece::Text(format!(") != {})", is_on(id))),
                ]),
                BinOp::Lt(_) | BinOp::Le(_) | BinOp::Gt(_) | BinOp::Ge(_) => {
                    let operator = operator_text(&node.op);
                    let mut pieces = vec![
                        text("(match (&("),
                        Piece::Source(left),
                        text("), &("),
                        Piece::Source(right),
                        text(")) { (mutant_left, mutant_right) => "),
                    ];
                    pieces.extend(Self::choose(&found, operator, "mutant_left", "mutant_right"));
                    pieces.push(text(" })"));
                    Some(pieces)
                }
                BinOp::AddAssign(_)
                | BinOp::SubAssign(_)
                | BinOp::MulAssign(_)
                | BinOp::DivAssign(_)
                | BinOp::RemAssign(_)
                | BinOp::BitXorAssign(_)
                | BinOp::BitAndAssign(_)
                | BinOp::BitOrAssign(_)
                | BinOp::ShlAssign(_)
                | BinOp::ShrAssign(_) => {
                    let mut pieces = vec![text("{ ")];
                    for (id, mutant) in &found {
                        pieces.push(Piece::Text(format!("if {} {{ ", is_on(*id))));
                        pieces.push(Piece::Mutant(
                            *id,
                            vec![
                                Piece::Source(left.clone()),
                                Piece::Text(format!(" {} ", mutant.replacement)),
                                Piece::Source(right.clone()),
                            ],
                        ));
                        pieces.push(text(" } else "));
                    }
                    pieces.extend([text("{ "), Piece::Source(left.start..right.end), text(" } }")]);
                    Some(pieces)
                }
                _ => {
                    let operator = operator_text(&node.op);
                    let mut pieces = vec![
                        text("(match ("),
                        Piece::Source(left),
                        text(", "),
                        Piece::Source(right),
                        text(") { (mutant_left, mutant_right) => { "),
                    ];
                    // `a ^ b` is `a | b` for two constants that share no bit
                    for (id, _) in found.iter().filter(|(_, it)| {
                        it.replacement == "^"
                            && matches!(node.op, BinOp::BitOr(_))
                            && is_constant(&node.left)
                            && is_constant(&node.right)
                    }) {
                        pieces.push(Piece::Text(format!("if mutant_left ^ mutant_right == mutant_left | mutant_right {{ oxc_type_aware::mutant::note_same({id}); }} ")));
                    }
                    pieces.extend(Self::choose(&found, operator, "mutant_left", "mutant_right"));
                    pieces.push(text(" } })"));
                    Some(pieces)
                }
            };
            if let Some(pieces) = pieces {
                let mutants = found.iter().map(|(id, _)| *id).collect();
                self.edits.push(Edit {
                    range: node.span().byte_range(),
                    pieces,
                    mutants,
                    place: Place::Switch,
                });
            }
        }
        syn::visit::visit_expr_binary(self, node);
    }

    fn visit_expr_unary(&mut self, node: &'ast ExprUnary) {
        let operator = node.op.span().byte_range();
        if let Some((id, _)) = self.at(&operator, "UnaryOperator").first() {
            let sign = if matches!(node.op, syn::UnOp::Neg(_)) { "-" } else { "!" };
            self.edits.push(Edit {
                range: node.span().byte_range(),
                pieces: vec![
                    text("(match ("),
                    Piece::Source(node.expr.span().byte_range()),
                    Piece::Text(format!(") {{ mutant_value => if {} {{ ", is_on(*id))),
                    Piece::Mutant(*id, vec![text("mutant_value")]),
                    Piece::Text(format!(" }} else {{ {sign}mutant_value }} }})")),
                ],
                mutants: vec![*id],
                place: Place::Switch,
            });
        }
        syn::visit::visit_expr_unary(self, node);
    }

    fn visit_expr_struct(&mut self, node: &'ast ExprStruct) {
        for field in &node.fields {
            let (Some(id), Some(base)) = (self.deletion_of(field), &node.rest) else { continue };
            let member = match &field.member {
                Member::Named(name) => name.to_string(),
                Member::Unnamed(place) => place.index.to_string(),
            };
            // A call can run twice. The other fields still need what a name stands for
            let from_base = if matches!(**base, Expr::Call(_) | Expr::MethodCall(_)) {
                vec![
                    text("let mutant_base: "),
                    Piece::Source(node.path.span().byte_range()),
                    text(" = "),
                    Piece::Source(base.span().byte_range()),
                    Piece::Text(format!("; mutant_base.{member}")),
                ]
            } else {
                vec![
                    text("Clone::clone(&("),
                    Piece::Source(base.span().byte_range()),
                    Piece::Text(format!(").{member})")),
                ]
            };
            // `Struct { field }` has no value to put the switch around
            let name =
                if field.colon_token.is_none() { format!("{member}: ") } else { String::new() };
            self.edits.push(Edit {
                range: field.expr.span().byte_range(),
                pieces: vec![
                    Piece::Text(format!("{name}if {} {{ ", is_on(id))),
                    Piece::Mutant(id, from_base),
                    text(" } else { "),
                    Piece::Source(field.expr.span().byte_range()),
                    text(" }"),
                ],
                mutants: vec![id],
                place: Place::Switch,
            });
        }
        syn::visit::visit_expr_struct(self, node);
    }

    fn visit_expr_match(&mut self, node: &'ast ExprMatch) {
        // `cargo mutants` also counts `_ if x` as an arm that takes the rest
        let takes_the_rest = |arm: &Arm| match &arm.pat {
            Pat::Wild(_) => true,
            // A name binds the value. `None` and other constants start with a capital letter
            Pat::Ident(it) => it.ident.to_string().starts_with(|char: char| char.is_lowercase()),
            _ => false,
        };
        if !node.arms.iter().any(takes_the_rest) {
            self.needed_arms.extend(node.arms.iter().map(|arm| arm.span().byte_range().start));
        }
        let removals = node.arms.iter().filter_map(|arm| self.removal_of(arm)).collect();
        self.note_around(node.span().byte_range(), removals);
        syn::visit::visit_expr_match(self, node);
    }

    fn visit_arm(&mut self, node: &'ast Arm) {
        let range = node.span().byte_range();
        let removed = self.removal_of(node);
        let is_needed = self.needed_arms.contains(&range.start);
        self.unviable.extend(removed.filter(|_| is_needed));
        let removed = removed.filter(|_| !is_needed);
        let (pattern, guard) = match &node.pat {
            Pat::Guard(it) => (&*it.pat, Some(&*it.guard)),
            pattern => (pattern, None),
        };
        let guard_range = guard.map(|guard| guard.span().byte_range());
        let replaced = guard_range.as_ref().map_or_default(|range| self.at(range, "MatchArmGuard"));
        let may_change_guard = !guard.is_some_and(has_let);
        let mut pieces = vec![];
        let mut mutants = vec![];
        if let Some(id) = removed {
            pieces.push(Piece::Text(format!("!{}", is_on(id))));
            mutants.push(id);
        }
        if let Some(guard_range) = &guard_range {
            if !pieces.is_empty() {
                pieces.push(text(" && "));
            }
            if may_change_guard {
                let mut inner = vec![text("(")];
                for (id, mutant) in &replaced {
                    let test = if mutant.replacement == "true" { "" } else { "!" };
                    let joint = if mutant.replacement == "true" { "||" } else { "&&" };
                    inner.push(Piece::Text(format!("{test}{} {joint} (", is_on(*id))));
                    mutants.push(*id);
                }
                inner.push(Piece::Source(guard_range.clone()));
                inner.extend(replaced.iter().map(|_| text(")")));
                inner.push(text(")"));
                pieces.extend(inner);
            } else {
                pieces.push(Piece::Source(guard_range.clone()));
            }
        }
        if !mutants.is_empty() {
            let after_pattern = pattern.span().byte_range().end;
            pieces.insert(0, text(" if "));
            let end = guard_range.map_or(after_pattern, |range| range.end);
            self.edits.push(Edit {
                range: after_pattern..end,
                pieces,
                mutants,
                place: Place::Switch,
            });
        }
        syn::visit::visit_arm(self, node);
    }
}

fn operator_text(operator: &BinOp) -> &'static str {
    match operator {
        BinOp::Add(_) => "+",
        BinOp::Sub(_) => "-",
        BinOp::Mul(_) => "*",
        BinOp::Div(_) => "/",
        BinOp::Rem(_) => "%",
        BinOp::BitXor(_) => "^",
        BinOp::BitAnd(_) => "&",
        BinOp::BitOr(_) => "|",
        BinOp::Shl(_) => "<<",
        BinOp::Shr(_) => ">>",
        BinOp::Lt(_) => "<",
        BinOp::Le(_) => "<=",
        BinOp::Gt(_) => ">",
        BinOp::Ge(_) => ">=",
        _ => unreachable!("the caller handles the other operators"),
    }
}

/// Writes the new source and notes where the code of each mutant ended up.
struct Writer<'s> {
    source: &'s str,
    edits: &'s [Edit],
    out: String,
    /// Range in `out`, the mutants behind it, and what the range is.
    places: Vec<(Range<usize>, Vec<usize>, Place)>,
}

impl Writer<'_> {
    /// @param `after` - Index of the edit whose pieces this range belongs to. Only later ones are
    /// inside of it.
    fn source(&mut self, range: Range<usize>, after: Option<usize>) {
        // An insertion has an empty range, so the place alone does not tell whether it is done
        let mut first = after.map_or(0, |index| index + 1);
        let mut at = range.start;
        while at < range.end {
            // The outermost edit that comes next. Outer edits have the lower index.
            let next = self.edits[first..]
                .iter()
                .enumerate()
                .filter(|(_, edit)| edit.range.start >= at && edit.range.end <= range.end)
                .min_by_key(|(index, edit)| (edit.range.start, usize::MAX - edit.range.end, *index))
                .map(|(index, _)| index + first);
            let Some(index) = next else { break };
            let edit = &self.edits[index];
            self.out.push_str(&self.source[at..edit.range.start]);
            let start = self.out.len();
            for piece in &edit.pieces {
                self.piece(piece, index);
            }
            self.places.push((start..self.out.len(), edit.mutants.clone(), edit.place));
            at = edit.range.end;
            first = index + 1;
        }
        self.out.push_str(&self.source[at..range.end]);
    }

    fn piece(&mut self, piece: &Piece, edit: usize) {
        match piece {
            Piece::Text(text) => self.out.push_str(text),
            Piece::Source(range) => self.source(range.clone(), Some(edit)),
            Piece::Mutant(id, pieces) => {
                let start = self.out.len();
                for piece in pieces {
                    self.piece(piece, edit);
                }
                self.places.push((start..self.out.len(), vec![*id], Place::Mutant));
            }
        }
    }
}

const SWITCH: &str = "//! Written by `eslint_parity_mutate`. Never commit it.

use std::{
    fs::File,
    io::Write,
    sync::{LazyLock, Mutex, atomic::{AtomicBool, Ordering}},
};

/// The file that `ESLINT_PARITY_REACHED` names.
static REACHED: LazyLock<Option<Mutex<File>>> = LazyLock::new(|| {
    std::env::var(\"ESLINT_PARITY_REACHED\").ok().map(|it| Mutex::new(File::create(it).unwrap()))
});

/// Whether this run tests that mutant.
///
/// `ESLINT_PARITY_REACHED` gets the number of every mutant that asks.
pub fn is_on(mutant: u32) -> bool {
    static ACTIVE: LazyLock<u32> = LazyLock::new(|| {
        std::env::var(\"ESLINT_PARITY_MUTANT\").ok().and_then(|it| it.parse().ok()).unwrap_or(0)
    });
    static ASKED: [AtomicBool; MUTANTS + 1] = [const { AtomicBool::new(false) }; MUTANTS + 1];
    if let Some(file) = &*REACHED
        && !ASKED[mutant as usize].swap(true, Ordering::Relaxed)
    {
        writeln!(file.lock().unwrap(), \"{mutant}\").unwrap();
    }
    *ACTIVE == mutant
}

/// Writes `=<number>` to `ESLINT_PARITY_REACHED` for a mutant that gives the same value as the code.
pub fn note_same(mutant: u32) {
    static NOTED: [AtomicBool; MUTANTS + 1] = [const { AtomicBool::new(false) }; MUTANTS + 1];
    if let Some(file) = &*REACHED
        && !NOTED[mutant as usize].swap(true, Ordering::Relaxed)
    {
        writeln!(file.lock().unwrap(), \"={mutant}\").unwrap();
    }
}
";

fn main() {
    let args: Vec<String> = env::args().collect();
    let read =
        |path: &str| fs::read_to_string(path).unwrap_or_else(|error| panic!("{path}: {error}"));
    let mutants: Vec<Mutant> = serde_json::from_str(&read(&args[1])).unwrap();
    let skipped: FxHashSet<usize> = serde_json::from_str(&read(&args[2])).unwrap();
    let root = Path::new(&args[3]);

    let mut by_file: BTreeMap<&str, Vec<(usize, &Mutant)>> = BTreeMap::new();
    for (index, mutant) in mutants.iter().enumerate() {
        by_file.entry(&mutant.file).or_default().push((index + 1, mutant));
    }
    let mut placed = FxHashSet::default();
    let mut unviable = FxHashSet::default();
    let mut files = serde_json::Map::new();
    for (file, found) in by_file {
        let source = read(&root.join(file).to_string_lossy());
        let line_starts: Vec<usize> =
            std::iter::once(0).chain(source.match_indices('\n').map(|(at, _)| at + 1)).collect();
        let offset = |position: &Position| {
            let start = line_starts[position.line - 1];
            source[start..]
                .char_indices()
                .nth(position.column - 1)
                .map_or(source.len(), |(at, _)| start + at)
        };
        let mut by_range: FxHashMap<Range<usize>, Vec<(usize, &Mutant)>> = FxHashMap::default();
        for (id, mutant) in found {
            if !skipped.contains(&id) {
                let range = offset(&mutant.span.start)..offset(&mutant.span.end);
                by_range.entry(range).or_default().push((id, mutant));
            }
        }
        let syntax = syn::parse_file(&source).unwrap_or_else(|error| panic!("{file}: {error}"));
        let mut finder = Finder {
            mutants: &by_range,
            edits: vec![],
            needed_arms: FxHashSet::default(),
            unviable: vec![],
        };
        finder.visit_file(&syntax);
        unviable.extend(finder.unviable.iter().copied());
        placed.extend(finder.edits.iter().flat_map(|edit| edit.mutants.iter().copied()));
        let mut writer =
            Writer { source: &source, edits: &finder.edits, out: String::new(), places: vec![] };
        writer.source(0..source.len(), None);
        fs::write(root.join(file), &writer.out).unwrap();
        let places: Vec<_> = writer
            .places
            .iter()
            .map(|(range, mutants, place)| json!([range.start, range.end, mutants, *place as u8]))
            .collect();
        files.insert(file.to_string(), places.into());
    }
    // `oxc_linter` also depends on this crate, so one switch serves the mutants of both
    let module = root.join("crates/oxc_type_aware/src");
    let count = format!("\nconst MUTANTS: usize = {};\n", mutants.len());
    fs::write(module.join("mutant.rs"), format!("{SWITCH}{count}")).unwrap();
    let list = module.join("lib.rs");
    let text = read(&list.to_string_lossy());
    if !text.contains("mod mutant;") {
        let switch = "extern crate self as oxc_type_aware;\npub mod mutant;\n";
        fs::write(&list, format!("{text}\n{switch}")).unwrap();
    }
    // The ones without a place are left for `cargo mutants` itself
    let left: Vec<usize> = (1..=mutants.len())
        .filter(|id| ![&placed, &skipped, &unviable].iter().any(|set| set.contains(id)))
        .collect();
    fs::write(
        &args[4],
        json!({ "files": files, "unplaced": left, "unviable": unviable }).to_string(),
    )
    .unwrap();
    println!("{} mutants in the build, {} without a switch", placed.len(), left.len());
}
