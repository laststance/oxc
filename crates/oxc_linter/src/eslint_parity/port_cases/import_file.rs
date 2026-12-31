//! Describes what a rule reports before and after other files change.
//!
//! An editor keeps one process open while the user works. `utils/import_file.rs` and
//! `utils/import_module.rs` keep what they know about a file, and have to notice when it changes. A
//! recorded case of a rule lints only once, so it cannot show that.

use std::{
    fmt::Write as _,
    fs,
    path::Path,
    process,
    sync::atomic::{AtomicUsize, Ordering},
    time::{Duration, SystemTime},
};

use serde_json::{Value, json};

use crate::eslint_parity::case::{Case, Outcome, lint};

/// @param `input` - `{"plugin", "rule", "options", "settings", "path", "code", "runs"}`. Each run
/// holds the files to write in front of it, by path, or `null` to delete one. `earlier` is the path of a
/// file that gets linted after the first of them, which may not change any answer. `$FOLDER` is the temp
/// folder.
///
/// # Returns
/// One line per run, with the place of each report. The texts name the temp folder.
pub(super) fn describe(input: &Value) -> String {
    // The caches know a file by its path, so no two inputs may share a folder
    static COUNT: AtomicUsize = AtomicUsize::new(0);
    let number = COUNT.fetch_add(1, Ordering::Relaxed);
    let folder = std::env::temp_dir().join(format!("import-file-{}-{number}", process::id()));
    fs::create_dir_all(&folder).unwrap();
    let folder = folder.canonicalize().unwrap();
    let input = &input.to_string().replace("$FOLDER", folder.to_str().unwrap());
    let input: Value = serde_json::from_str(input).unwrap();
    let mut case = input.clone();
    for own in ["runs", "earlier"] {
        case.as_object_mut().unwrap().remove(own);
    }
    case["cwd"] = json!(folder);
    case["eslint_parity"] = json!(true);
    let case: Case = serde_json::from_value(case).expect("the input is a case");
    let mut log = String::new();
    for (index, files) in input["runs"].as_array().expect("the input has runs").iter().enumerate() {
        for (path, text) in files.as_object().unwrap() {
            write_file(&folder.join(path), text.as_str(), index);
        }
        if let Some(path) = input["earlier"].as_str().filter(|_| index == 0) {
            let code = fs::read_to_string(folder.join(path)).unwrap();
            lint(&Case { path: path.into(), code, ..case.clone() });
        }
        let Outcome::Reports { reports } = lint(&case) else { panic!("{input} does not lint") };
        let reports = json!(reports);
        let places = reports.as_array().unwrap().iter();
        let places = places.map(|it| format!("{}:{}", it["line"], it["column"]));
        let _ = writeln!(log, "{}", places.collect::<Vec<_>>().join(" "));
    }
    fs::remove_dir_all(folder).unwrap();
    log
}

/// Gives each run another time of change, because two runs can follow within one tick of the clock.
fn write_file(path: &Path, text: Option<&str>, run: usize) {
    let Some(text) = text else {
        fs::remove_file(path).unwrap();
        return;
    };
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
    let time = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000 + run as u64);
    fs::File::options().write(true).open(path).unwrap().set_modified(time).unwrap();
}
