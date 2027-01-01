//! Lints real files through `oxc_linter` and prints every report with its fix.
//!
//! `compare-targets.mjs` starts it as `eslint_parity_files <config> <folder> [--types]`, with one path
//! per line on stdin. It prints one JSON result per line in the same order. `--types` is for a config
//! with rules that read types. All files then share one run of the checker.

use std::{
    env, fs,
    io::{self, BufRead, Write},
    panic::{AssertUnwindSafe, catch_unwind},
    path::{Path, PathBuf},
};

use cow_utils::CowUtils;
use rayon::prelude::*;
use serde_json::{Value, json};

use oxc_linter::eslint_parity::{
    LINT_THREAD_STACK_SIZE,
    case::{halves_to_json, lint_file, lint_files_with_types},
};

fn main() -> Result<(), String> {
    // A panic is a result to report, not noise to print once per file
    std::panic::set_hook(Box::new(|_| {}));
    // The linter gives its threads this size too, but here the pool exists before the linter
    rayon::ThreadPoolBuilder::new().stack_size(LINT_THREAD_STACK_SIZE).build_global().unwrap();
    let args: Vec<String> = env::args().collect();
    let config: Value = serde_json::from_str(&fs::read_to_string(&args[1]).unwrap()).unwrap();
    let cwd = Path::new(&args[2]);
    let paths: Vec<String> = io::stdin().lock().lines().map_while(Result::ok).collect();
    let read = |path: &String| {
        let bytes = fs::read(path).unwrap();
        // The same decoding as Node's, so an odd byte gives both linters the same text
        let code = String::from_utf8_lossy(&bytes);
        // ESLint does not know these comments
        let code = code.cow_replace("oxlint-disable", "oxlint_disable");
        code.cow_replace("oxlint-enable", "oxlint_enable").into_owned()
    };
    let results: Vec<Value> = if args.get(3).is_some_and(|mode| mode == "--types") {
        let files: Vec<_> =
            paths.par_iter().map(|path| (PathBuf::from(path), read(path))).collect();
        lint_files_with_types(&config, cwd, &files)?
            .into_iter()
            .map(|result| match result {
                Ok(reports) => json!({ "reports": reports }),
                Err(outcome) => json!(outcome),
            })
            .collect()
    } else {
        paths
            .par_iter()
            .map(|path| {
                let code = read(path);
                let lint = || lint_file(&config, cwd, Path::new(path), &code);
                match catch_unwind(AssertUnwindSafe(lint)) {
                    Ok(Ok(reports)) => json!({ "reports": reports }),
                    Ok(Err(outcome)) => json!(outcome),
                    Err(panic) => json!({ "panic": panic.downcast_ref::<String>() }),
                }
            })
            .collect()
    };
    let mut out = io::BufWriter::new(io::stdout().lock());
    for result in results {
        writeln!(out, "{}", halves_to_json(&result.to_string())).unwrap();
    }
    Ok(())
}
