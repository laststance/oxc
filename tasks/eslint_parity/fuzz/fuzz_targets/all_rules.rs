//! Runs every parity rule on programs that libFuzzer changes, and stops at the first panic.
//!
//! The first byte picks the file type and the second one a seed of options. `fuzz.mjs` writes the
//! recorded cases to the corpus in that form and starts this target.
//!
//! A panic in a crate of upstream does not stop it. `CLAUDE.md` forbids a change there, and many of them are
//! `debug_assert!`, which the package does not have. `fuzz.mjs` prints where they were.

#![no_main]

use std::{
    fs::OpenOptions,
    io::Write,
    panic::{AssertUnwindSafe, catch_unwind, set_hook, take_hook},
    sync::Once,
};

use libfuzzer_sys::fuzz_target;

use oxc_linter::eslint_parity::case::RuleSet;

const FILES: [&str; 6] = ["file.js", "file.mjs", "file.cjs", "file.jsx", "file.ts", "file.tsx"];

thread_local! {
    static RULES: RuleSet = RuleSet::every_parity_rule();
}

/// Whether a source file belongs to a crate that `npm/laststance-oxlint/check-core.sh` compares with upstream.
fn is_core(file: &str) -> bool {
    let ours = ["/oxc_linter/", "/oxc_type_aware/", "/unicode-id-start/"];
    file.contains("crates/") && !ours.iter().any(|name| file.contains(name))
}

/// Writes down a panic of upstream, and leaves every other one to libFuzzer, which stops.
fn expect_panics_of_upstream() {
    let stop = take_hook();
    set_hook(Box::new(move |info| match info.location() {
        Some(place) if is_core(place.file()) => {
            let Some(list) = std::env::var_os("CORE_PANICS") else { return };
            if let Ok(mut list) = OpenOptions::new().append(true).create(true).open(list) {
                let _ = writeln!(list, "{}:{}", place.file(), place.line());
            }
        }
        _ => stop(info),
    }));
}

static HOOK: Once = Once::new();

fuzz_target!(|data: &[u8]| {
    HOOK.call_once(expect_panics_of_upstream);
    let [file, options, code @ ..] = data else { return };
    let Ok(code) = std::str::from_utf8(code) else { return };
    let file = FILES[*file as usize % FILES.len()];
    let lint = || RULES.with(|rules| rules.lint(file, code, *options));
    // Only a panic of upstream gets here
    let _ = catch_unwind(AssertUnwindSafe(lint));
});
