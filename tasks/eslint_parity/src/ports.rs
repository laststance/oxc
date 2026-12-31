//! Says what the ports of libraries answer, for `library-ports.mjs`.
//!
//! Reads one `{"port", "input"}` per line, and prints the description of each as a JSON string. A
//! panic of a port gives `panic`. Each answer is printed at once, so the script knows where a mutant
//! hangs.

mod limit;

use std::io::{self, BufRead, Write};

use serde_json::Value;

use oxc_linter::eslint_parity::{LINT_THREAD_STACK_SIZE, port_cases::describe};

fn main() {
    std::panic::set_hook(Box::new(|_| {}));
    let run = || {
        let mut out = io::stdout().lock();
        for line in io::stdin().lock().lines().map_while(Result::ok) {
            let case: Value = serde_json::from_str(&line).unwrap();
            let port = case["port"].as_str().expect("a line names a port");
            let answer = std::panic::catch_unwind(|| describe(port, &case["input"]))
                .unwrap_or_else(|_| "panic".to_string());
            writeln!(out, "{}", Value::String(answer)).unwrap();
            out.flush().unwrap();
        }
    };
    // Some ports walk the tree by recursion
    std::thread::Builder::new()
        .stack_size(LINT_THREAD_STACK_SIZE)
        .spawn(run)
        .unwrap()
        .join()
        .unwrap();
}
