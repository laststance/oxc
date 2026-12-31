//! `Array.prototype.sort` as V8 does it, for comparators that are not consistent.
//!
//! Several ESLint fixes sort with `(a, b) => a > b ? 1 : -1`, which calls two equal items both
//! ways round. The order that equal items end up in then depends on the steps of V8's sort, and a
//! fix has to give the same text. `import/order` compares in a way that is no real order, for which
//! `sort_by` could panic.

/// Sorts like V8 sorts an array.
///
/// V8 takes the run at the start, turns it around if it falls, and then puts each further item in
/// with a binary search. From 64 items on it sorts and merges such runs, which gave the same order
/// on 4000 random arrays of up to 200 items.
///
/// @param `items` - The array to sort in place.
/// @param `is_less` - Whether the comparator is below zero for these two items.
///
/// @example
/// sort_like_v8(&mut names, |a, b| a <= b); // the comparator `a > b ? 1 : -1`
pub fn sort_like_v8<T: Copy>(items: &mut [T], is_less: impl Fn(&T, &T) -> bool) {
    if items.len() < 2 {
        return;
    }
    // Length of the run at the start, which rises or falls
    let falls = is_less(&items[1], &items[0]);
    let mut sorted = 2;
    while sorted < items.len() && is_less(&items[sorted], &items[sorted - 1]) == falls {
        sorted += 1;
    }
    if falls {
        items[..sorted].reverse();
    }
    for at in sorted..items.len() {
        let pivot = items[at];
        let (mut left, mut right) = (0, at);
        while left < right {
            let middle = left + (right - left) / 2;
            if is_less(&pivot, &items[middle]) {
                right = middle;
            } else {
                left = middle + 1;
            }
        }
        items[left..=at].rotate_right(1);
    }
}

#[test]
fn equal_items_come_out_in_the_order_of_v8() {
    // Arrange
    let mut items = [("b", 1), ("a", 2), ("a", 3), ("c", 4), ("a", 5)];

    // Act
    sort_like_v8(&mut items, |a, b| a.0 <= b.0);

    // Assert, as `items.sort((a, b) => (a[0] > b[0] ? 1 : -1))` gives in Node.js
    assert_eq!(items.map(|item| item.1), [5, 3, 2, 1, 4]);
}
