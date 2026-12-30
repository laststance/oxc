//! Reads programs as JSON strings, one per line, and prints the static value of what each one
//! passes to `use(…)`. `static-value.mjs` starts it.

use std::io::{self, BufRead, Write};

use oxc_linter::eslint_parity::case::describe_static_value;

fn main() {
    let mut out = io::stdout().lock();
    for line in io::stdin().lock().lines().map_while(Result::ok) {
        let code: String = serde_json::from_str(&line).unwrap();
        writeln!(out, "{}", serde_json::to_string(&describe_static_value(&code)).unwrap()).unwrap();
    }
}
