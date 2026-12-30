//! Runs every parity rule on programs that libFuzzer changes, and stops at the first panic.
//!
//! The first byte picks the file type and the second one a seed of options. `fuzz.mjs` writes the
//! recorded cases to the corpus in that form and starts this target.

#![no_main]

use libfuzzer_sys::fuzz_target;

use oxc_linter::eslint_parity::case::RuleSet;

const FILES: [&str; 6] = ["file.js", "file.mjs", "file.cjs", "file.jsx", "file.ts", "file.tsx"];

thread_local! {
    static RULES: RuleSet = RuleSet::every_parity_rule();
}

fuzz_target!(|data: &[u8]| {
    let [file, options, code @ ..] = data else { return };
    let Ok(code) = std::str::from_utf8(code) else { return };
    RULES.with(|rules| rules.lint(FILES[*file as usize % FILES.len()], code, *options));
});
