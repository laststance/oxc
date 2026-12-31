//! Finds capturing groups in a pattern that `utils/regexpp.rs` has accepted.
//!
//! That parser keeps only the character classes, and rules also ask for groups.

use std::ops::Range;

/// The capturing groups without a name, `(...)`, in the order in which they open.
///
/// @param `pattern` - A valid pattern in UTF-16 units.
///
/// @returns The units of each group, from its `(` to behind its `)`.
pub fn unnamed_groups(pattern: &[u16]) -> Vec<Range<usize>> {
    let unit = |byte: u8| u16::from(byte);
    let mut groups: Vec<Range<usize>> = Vec::new();
    // The groups that are open, with their place in `groups` if they have no name
    let mut open: Vec<Option<usize>> = Vec::new();
    // The `v` flag nests classes, but then a `(` in one has to be escaped
    let mut is_in_class = false;
    let mut index = 0;
    while index < pattern.len() {
        let current = pattern[index];
        if current == unit(b'\\') {
            index += 2;
            continue;
        }
        if current == unit(b'[') {
            is_in_class = true;
        } else if current == unit(b']') {
            is_in_class = false;
        } else if !is_in_class && current == unit(b'(') {
            // Every other group, named or not capturing, starts with `(?`
            let is_unnamed = pattern.get(index + 1) != Some(&unit(b'?'));
            open.push(is_unnamed.then_some(groups.len()));
            if is_unnamed {
                groups.push(index..index);
            }
        } else if !is_in_class
            && current == unit(b')')
            && let Some(Some(group)) = open.pop()
        {
            groups[group].end = index + 1;
        }
        index += 1;
    }
    groups
}

#[test]
fn groups_in_classes_and_behind_escapes_are_text() {
    // Arrange
    let pattern: Vec<u16> = r"\((?:a)([()](?<b>c))[\]()](d)".encode_utf16().collect();

    // Act
    let groups = unnamed_groups(&pattern);

    // Assert
    assert_eq!(groups, [7..20, 26..29]);
}
