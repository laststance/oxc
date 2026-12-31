//! The differences between two texts, cut the way `prettier/prettier` reports them.
//!
//! Port of the npm packages `fast-diff` and `prettier-linter-helpers`. Two correct diffs of the same
//! texts can differ in where they cut, and each cut is a report. So the steps are the original's, and
//! texts are UTF-16 as in JavaScript. Only the search for the middle takes a shorter way.
//!
//! `fast-diff` is a changed copy of Diff Match and Patch, Copyright 2006 Google Inc. Both have the
//! Apache License 2.0, and this file is a changed copy again. The texts are in `ESLINT-RULES-LICENSE`.

use std::cmp::Ordering;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Operation {
    Delete,
    Insert,
    Equal,
}

type Edit = (Operation, Vec<u16>);

/// A place where the texts differ. `prettier-linter-helpers` calls it `Difference`.
#[derive(Debug, PartialEq, Eq)]
pub struct Difference {
    /// Where the deleted text starts in the first text, in UTF-16 units.
    pub offset: usize,
    pub delete_text: String,
    /// Length of `delete_text` in UTF-16 units.
    pub delete_len: usize,
    pub insert_text: String,
}

/// `generateDifferences(source, prettierSource)`
///
/// Edits without a line break between them become one difference.
pub fn generate_differences(source: &str, formatted: &str) -> Vec<Difference> {
    let source: Vec<u16> = source.encode_utf16().collect();
    let formatted: Vec<u16> = formatted.encode_utf16().collect();
    let edits = diff(&source, &formatted, true);
    let last = edits.len().saturating_sub(1);
    let mut differences = vec![];
    let mut offset = 0;
    let mut deleted: Vec<u16> = vec![];
    let mut inserted: Vec<u16> = vec![];
    // An equal text stays here until the next edit shows that both belong together
    let mut has_batch = false;
    let mut flush = |deleted: &mut Vec<u16>, inserted: &mut Vec<u16>, offset: &mut usize| {
        if !deleted.is_empty() || !inserted.is_empty() {
            differences.push(Difference {
                offset: *offset,
                delete_text: String::from_utf16_lossy(deleted),
                delete_len: deleted.len(),
                insert_text: String::from_utf16_lossy(inserted),
            });
        }
        *offset += deleted.len();
        deleted.clear();
        inserted.clear();
    };
    for (index, (operation, text)) in edits.iter().enumerate() {
        match operation {
            Operation::Insert => {
                inserted.extend(text);
                has_batch = true;
            }
            Operation::Delete => {
                deleted.extend(text);
                has_batch = true;
            }
            // Nothing follows the last equal text, so it belongs to no difference
            Operation::Equal if index == last => {}
            Operation::Equal if !has_batch => offset += text.len(),
            Operation::Equal if text.iter().any(|unit| is_line_ending(*unit)) => {
                flush(&mut deleted, &mut inserted, &mut offset);
                has_batch = false;
                offset += text.len();
            }
            Operation::Equal => {
                deleted.extend(text);
                inserted.extend(text);
            }
        }
    }
    if has_batch {
        flush(&mut deleted, &mut inserted, &mut offset);
    }
    differences
}

/// `showInvisibles(str)`
pub fn show_invisibles(text: &str) -> String {
    text.chars()
        .map(|char| match char {
            ' ' => '·',
            '\n' => '⏎',
            '\t' => '↹',
            '\r' => '␍',
            other => other,
        })
        .collect()
}

fn is_line_ending(unit: u16) -> bool {
    matches!(unit, 0x0A | 0x0D | 0x2028 | 0x2029)
}

/// `diff_main(text1, text2)`
///
/// @param `fixes_unicode` - Keeps the halves of a surrogate pair together. Only the outermost call
/// does.
fn diff(first: &[u16], second: &[u16], fixes_unicode: bool) -> Vec<Edit> {
    if first == second {
        return if first.is_empty() { vec![] } else { vec![(Operation::Equal, first.to_vec())] };
    }
    let prefix = common_prefix(first, second);
    let (prefix, first) = first.split_at(prefix);
    let second = &second[prefix.len()..];
    let suffix = common_suffix(first, second);
    let (first, suffix) = first.split_at(first.len() - suffix);
    let second = &second[..second.len() - suffix.len()];

    let mut edits = vec![];
    if !prefix.is_empty() {
        edits.push((Operation::Equal, prefix.to_vec()));
    }
    edits.extend(compute(first, second));
    if !suffix.is_empty() {
        edits.push((Operation::Equal, suffix.to_vec()));
    }
    cleanup_merge(&mut edits, fixes_unicode);
    edits
}

/// `diff_compute_(text1, text2)`
fn compute(first: &[u16], second: &[u16]) -> Vec<Edit> {
    if first.is_empty() {
        return vec![(Operation::Insert, second.to_vec())];
    }
    if second.is_empty() {
        return vec![(Operation::Delete, first.to_vec())];
    }
    let is_first_longer = first.len() > second.len();
    let (long, short) = if is_first_longer { (first, second) } else { (second, first) };
    if let Some(at) = find(long, short, 0) {
        let operation = if is_first_longer { Operation::Delete } else { Operation::Insert };
        return vec![
            (operation, long[..at].to_vec()),
            (Operation::Equal, short.to_vec()),
            (operation, long[at + short.len()..].to_vec()),
        ];
    }
    if short.len() == 1 {
        return vec![(Operation::Delete, first.to_vec()), (Operation::Insert, second.to_vec())];
    }
    if let Some(half) = half_match(first, second) {
        let mut edits = diff(half.first.0, half.second.0, false);
        edits.push((Operation::Equal, half.common.to_vec()));
        edits.extend(diff(half.first.1, half.second.1, false));
        return edits;
    }
    bisect(first, second)
}

/// `diff_bisect_(text1, text2)`: splits both texts in the middle of the shortest edit script.
fn bisect(first: &[u16], second: &[u16]) -> Vec<Edit> {
    // Every script has at least as many edits as the lengths differ. Few need many more, because a
    // formatter mostly adds or removes white space. So the search starts small. It has to look at all
    // paths only if the texts have little in common.
    let shortest = first.len().abs_diff(second.len());
    let longest = first.len() + second.len();
    let mut surplus = 64;
    loop {
        let limit = longest.min(shortest + surplus);
        if let Some((x, y)) = find_middle(first, second, limit) {
            return split_at(first, second, x, y);
        }
        if limit == longest {
            return vec![(Operation::Delete, first.to_vec()), (Operation::Insert, second.to_vec())];
        }
        surplus *= 4;
    }
}

/// Finds the place where the paths from both ends meet, after Myers 1986.
///
/// The original looks at every diagonal. This one leaves out those that no script with `limit` edits
/// can pass, which gives the same place: all paths that meet first belong to a shortest script.
///
/// @param `limit` - Highest number of edits to try. It is odd if the total length is.
/// @returns The place in both texts, or `None` if the texts need more edits.
#[expect(clippy::cast_possible_wrap, clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn find_middle(first: &[u16], second: &[u16], limit: usize) -> Option<(usize, usize)> {
    let (first_len, second_len, limit) = (first.len() as i32, second.len() as i32, limit as i32);
    let max = (first_len + second_len + 1) / 2;
    // How far each path got on each diagonal. The first diagonal of the text stands in the middle
    let mut forward = vec![-1; 2 * max as usize + 2];
    let mut backward = forward.clone();
    let at = |diagonal: i32| (max + diagonal) as usize;
    forward[at(1)] = 0;
    backward[at(1)] = 0;
    let delta = first_len - second_len;
    // The paths meet while the forward one moves if the total length is odd
    let meets_forward = delta % 2 != 0;

    for step in 0..max.min((limit + 1) / 2 + 1) {
        let lowest = (-step).max(delta - (limit - step));
        let highest = step.min(delta + (limit - step));
        for is_forward in [true, false] {
            let (path, other) =
                if is_forward { (&mut forward, &backward) } else { (&mut backward, &forward) };
            let mut diagonal = lowest;
            while diagonal <= highest {
                let here = at(diagonal);
                let (below, above) = (path[here - 1], path[here + 1]);
                let is_insertion = diagonal == -step || (diagonal != step && below < above);
                let mut x = if is_insertion { above } else { below + 1 };
                // Behind the end of a text, a path can never meet the other one
                if x <= first_len && x - diagonal <= second_len {
                    let y = (x - diagonal) as usize;
                    let (rest, other_rest) = if is_forward {
                        (&first[x as usize..], &second[y..])
                    } else {
                        (&first[..first.len() - x as usize], &second[..second.len() - y])
                    };
                    x += if is_forward {
                        rest.iter().zip(other_rest).take_while(|(a, b)| a == b).count() as i32
                    } else {
                        let pairs = rest.iter().rev().zip(other_rest.iter().rev());
                        pairs.take_while(|(a, b)| a == b).count() as i32
                    };
                    let met = if is_forward == meets_forward {
                        other.get(at(delta - diagonal)).copied().filter(|x| *x != -1)
                    } else {
                        None
                    };
                    if let Some(other_x) = met
                        && x >= first_len - other_x
                    {
                        // The split is where the forward path stands
                        let (x, diagonal) =
                            if is_forward { (x, diagonal) } else { (other_x, delta - diagonal) };
                        return Some((x as usize, (x - diagonal) as usize));
                    }
                }
                path[here] = x;
                diagonal += 2;
            }
        }
    }
    None
}

/// `diff_bisectSplit_(text1, text2, x, y)`
fn split_at(first: &[u16], second: &[u16], x: usize, y: usize) -> Vec<Edit> {
    let mut edits = diff(&first[..x], &second[..y], false);
    edits.extend(diff(&first[x..], &second[y..], false));
    edits
}

/// `diff_commonPrefix(text1, text2)`, which never ends inside a surrogate pair.
fn common_prefix(first: &[u16], second: &[u16]) -> usize {
    let len = first.iter().zip(second).take_while(|(a, b)| a == b).count();
    if len > 0 && is_pair_start(first[len - 1]) { len - 1 } else { len }
}

/// `diff_commonSuffix(text1, text2)`, which never starts inside a surrogate pair.
fn common_suffix(first: &[u16], second: &[u16]) -> usize {
    let len = first.iter().rev().zip(second.iter().rev()).take_while(|(a, b)| a == b).count();
    if len > 0 && is_pair_end(first[first.len() - len]) { len - 1 } else { len }
}

/// `text.indexOf(pattern, from)`
fn find(text: &[u16], pattern: &[u16], from: usize) -> Option<usize> {
    let Some((head, rest)) = pattern.split_first() else { return Some(from) };
    let last = text.len().checked_sub(pattern.len())?;
    let mut at = from;
    while at <= last {
        at += text[at..=last].iter().position(|unit| unit == head)?;
        if text[at + 1..].starts_with(rest) {
            return Some(at);
        }
        at += 1;
    }
    None
}

/// A text that both sides share, with what stands in front of it and behind it.
struct HalfMatch<'t> {
    first: (&'t [u16], &'t [u16]),
    second: (&'t [u16], &'t [u16]),
    common: &'t [u16],
}

/// `diff_halfMatch_(text1, text2)`: a shared text of at least half the length of the longer one.
fn half_match<'t>(first: &'t [u16], second: &'t [u16]) -> Option<HalfMatch<'t>> {
    let is_first_longer = first.len() > second.len();
    let (long, short) = if is_first_longer { (first, second) } else { (second, first) };
    if long.len() < 4 || short.len() * 2 < long.len() {
        return None;
    }
    let from_second_quarter = half_match_at(long, short, long.len().div_ceil(4));
    let from_third_quarter = half_match_at(long, short, long.len().div_ceil(2));
    let half = match (from_second_quarter, from_third_quarter) {
        (Some(a), Some(b)) => {
            if a.common.len().cmp(&b.common.len()) == Ordering::Greater {
                a
            } else {
                b
            }
        }
        (a, b) => a.or(b)?,
    };
    Some(if is_first_longer {
        half
    } else {
        HalfMatch { first: half.second, second: half.first, common: half.common }
    })
}

/// `diff_halfMatchI_(longtext, shorttext, i)`. `first` of the result is the longer text.
fn half_match_at<'t>(long: &'t [u16], short: &'t [u16], at: usize) -> Option<HalfMatch<'t>> {
    let seed = &long[at..at + long.len() / 4];
    let mut best: Option<HalfMatch<'t>> = None;
    let mut from = 0;
    while let Some(found) = find(short, seed, from) {
        let prefix = common_prefix(&long[at..], &short[found..]);
        let suffix = common_suffix(&long[..at], &short[..found]);
        if best.as_ref().map_or(0, |best| best.common.len()) < prefix + suffix {
            best = Some(HalfMatch {
                first: (&long[..at - suffix], &long[at + prefix..]),
                second: (&short[..found - suffix], &short[found + prefix..]),
                common: &short[found - suffix..found + prefix],
            });
        }
        from = found + 1;
    }
    best.filter(|best| best.common.len() * 2 >= long.len())
}

/// `diff_cleanupMerge(diffs, fix_unicode)`: joins neighbors of the same kind, and moves an edit over
/// an equal text where that removes the equal text.
fn cleanup_merge(edits: &mut Vec<Edit>, fixes_unicode: bool) {
    loop {
        merge_neighbors(edits, fixes_unicode);
        if !shift_edits(edits) {
            return;
        }
    }
}

/// The first pass of `diff_cleanupMerge`.
fn merge_neighbors(edits: &mut Vec<Edit>, fixes_unicode: bool) {
    // The edits in front of the last text have to be merged too
    edits.push((Operation::Equal, vec![]));
    let mut pointer = 0;
    // How many edits stand in front of the pointer since the last equal text, and their texts
    let mut count = 0;
    let mut deleted: Vec<u16> = vec![];
    let mut inserted: Vec<u16> = vec![];
    while pointer < edits.len() {
        if pointer < edits.len() - 1 && edits[pointer].1.is_empty() {
            edits.remove(pointer);
            continue;
        }
        match edits[pointer].0 {
            Operation::Insert => {
                count += 1;
                inserted.extend(&edits[pointer].1);
                pointer += 1;
                continue;
            }
            Operation::Delete => {
                count += 1;
                deleted.extend(&edits[pointer].1);
                pointer += 1;
                continue;
            }
            Operation::Equal => {}
        }
        let mut previous = (pointer - count).checked_sub(1);
        if fixes_unicode {
            if let Some(at) = previous
                && edits[at].1.last().is_some_and(|unit| is_pair_start(*unit))
            {
                let stray = edits[at].1.pop().unwrap();
                deleted.insert(0, stray);
                inserted.insert(0, stray);
                if edits[at].1.is_empty() {
                    // Without its equal text, the edits in front of it belong to this group too
                    edits.remove(at);
                    pointer -= 1;
                    let mut before = at.checked_sub(1);
                    for operation in [Operation::Insert, Operation::Delete] {
                        if let Some(at) = before
                            && edits[at].0 == operation
                        {
                            count += 1;
                            let text = if operation == Operation::Insert {
                                &mut inserted
                            } else {
                                &mut deleted
                            };
                            text.splice(0..0, edits[at].1.iter().copied());
                            before = at.checked_sub(1);
                        }
                    }
                    previous = before;
                }
            }
            if edits[pointer].1.first().is_some_and(|unit| is_pair_end(*unit)) {
                let stray = edits[pointer].1.remove(0);
                deleted.push(stray);
                inserted.push(stray);
            }
        }
        if pointer < edits.len() - 1 && edits[pointer].1.is_empty() {
            edits.remove(pointer);
            continue;
        }
        let has_edit = !deleted.is_empty() || !inserted.is_empty();
        if !deleted.is_empty() && !inserted.is_empty() {
            let shared = common_prefix(&inserted, &deleted);
            if shared > 0 {
                if let Some(at) = previous {
                    edits[at].1.extend(&inserted[..shared]);
                } else {
                    edits.insert(0, (Operation::Equal, inserted[..shared].to_vec()));
                    pointer += 1;
                }
                inserted.drain(..shared);
                deleted.drain(..shared);
            }
            let shared = common_suffix(&inserted, &deleted);
            if shared > 0 {
                let tail = inserted.split_off(inserted.len() - shared);
                deleted.truncate(deleted.len() - shared);
                edits[pointer].1.splice(0..0, tail);
            }
        }
        if has_edit {
            let merged = [(Operation::Delete, &mut deleted), (Operation::Insert, &mut inserted)]
                .into_iter()
                .filter(|(_, text)| !text.is_empty())
                .map(|(operation, text)| (operation, std::mem::take(text)))
                .collect::<Vec<_>>();
            let start = pointer - count;
            let end = pointer;
            pointer = start + merged.len();
            edits.splice(start..end, merged);
        }
        if pointer > 0 && edits[pointer - 1].0 == Operation::Equal {
            let (_, text) = edits.remove(pointer);
            edits[pointer - 1].1.extend(text);
        } else {
            pointer += 1;
        }
        count = 0;
        deleted.clear();
        inserted.clear();
    }
    if edits.last().is_some_and(|(_, text)| text.is_empty()) {
        edits.pop();
    }
}

/// The second pass of `diff_cleanupMerge`, as in `A<ins>BA</ins>C` to `<ins>AB</ins>AC`.
///
/// @returns Whether an edit moved, which can bring neighbors of the same kind together.
fn shift_edits(edits: &mut Vec<Edit>) -> bool {
    let mut has_moved = false;
    let mut pointer = 1;
    while pointer + 1 < edits.len() {
        if edits[pointer - 1].0 == Operation::Equal && edits[pointer + 1].0 == Operation::Equal {
            if edits[pointer].1.ends_with(&edits[pointer - 1].1) {
                let (_, before) = edits.remove(pointer - 1);
                // The edit is one place further left now
                let edit = &mut edits[pointer - 1].1;
                edit.truncate(edit.len() - before.len());
                edit.splice(0..0, before.iter().copied());
                edits[pointer].1.splice(0..0, before);
                has_moved = true;
            } else if edits[pointer].1.starts_with(&edits[pointer + 1].1) {
                let (_, after) = edits.remove(pointer + 1);
                edits[pointer - 1].1.extend(&after);
                let edit = &mut edits[pointer].1;
                edit.drain(..after.len());
                edit.extend(after);
                has_moved = true;
            }
        }
        pointer += 1;
    }
    has_moved
}

fn is_pair_start(unit: u16) -> bool {
    (0xD800..=0xDBFF).contains(&unit)
}

fn is_pair_end(unit: u16) -> bool {
    (0xDC00..=0xDFFF).contains(&unit)
}

#[cfg(test)]
mod test {
    use serde::Deserialize;

    use super::*;

    #[derive(Deserialize)]
    struct Case {
        source: String,
        formatted: String,
        /// Offset, deleted text and inserted text of each difference.
        differences: Vec<(usize, String, String)>,
    }

    /// `tasks/eslint_parity/record-text-diff.mjs` writes what the npm packages say about random texts.
    /// `TEXT_DIFF_CASES` names another file of that form.
    #[test]
    fn differences_match_what_prettier_linter_helpers_finds() {
        // Arrange
        let file = std::env::var("TEXT_DIFF_CASES").unwrap_or_else(|_| {
            format!("{}/eslint_parity_files/text-diff.jsonl", env!("CARGO_MANIFEST_DIR"))
        });
        let cases = std::fs::read_to_string(file).unwrap();
        let cases: Vec<Case> =
            cases.lines().map(|line| serde_json::from_str(line).unwrap()).collect();

        // Act
        let wrong: Vec<String> = cases
            .iter()
            .filter_map(|case| {
                let actual: Vec<_> = generate_differences(&case.source, &case.formatted)
                    .into_iter()
                    .map(|it| (it.offset, it.delete_text, it.insert_text))
                    .collect();
                (actual != case.differences).then(|| {
                    format!(
                        "{:?} to {:?}\n  want {:?}\n  got  {actual:?}",
                        case.source, case.formatted, case.differences
                    )
                })
            })
            .collect();

        // Assert
        assert!(cases.len() > 1000);
        let first = wrong.iter().min_by_key(|text| text.len());
        assert!(wrong.is_empty(), "{} of {} wrong:\n{}", wrong.len(), cases.len(), first.unwrap());
    }

    #[test]
    fn invisible_characters_get_a_visible_form() {
        assert_eq!(show_invisibles("a b\t\r\n"), "a·b↹␍⏎");
    }
}
