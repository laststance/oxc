//! Describes whether `eslintParity` lets the rules run on a program with an early error, which
//! `accepted_errors.rs` decides.
//!
//! `early-errors.mjs --write-cases` records what ESLint reads. A rule case cannot do
//! this, because a program that Oxlint refuses has no reports to compare.

use serde_json::{Value, json};

use crate::eslint_parity::case::{Outcome, lint};

/// @param `input` - `{"code": "delete x;", "path": "file.ts"}`, or with `ecmaVersion` for JavaScript.
pub(super) fn describe(input: &Value) -> String {
    let case = serde_json::from_value(json!({
        "plugin": "eslint",
        "rule": "no-debugger",
        "code": input["code"],
        "options": [],
        "settings": { "languageOptions": { "ecmaVersion": input["ecmaVersion"] } },
        "path": input["path"],
        "cwd": "/",
        "eslint_parity": true,
    }))
    .expect("the input has code and a path");
    let is_read = !matches!(lint(&case), Outcome::Fatal { .. });
    format!("{}\n", if is_read { "read" } else { "refused" })
}
