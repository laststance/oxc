//! Describes what a rule reports before and after other files change.
//!
//! An editor keeps one process open while the user works. `utils/import_file.rs` and
//! `utils/import_module.rs` keep what they know about a file, and have to notice when it changes. A
//! recorded case of a rule lints only once, so it cannot show that.

use std::{
    collections::BTreeSet,
    fmt::Write as _,
    fs,
    path::Path,
    process,
    sync::atomic::{AtomicUsize, Ordering},
    time::{Duration, SystemTime},
};

use cow_utils::CowUtils;
use serde_json::{Value, json};

use crate::eslint_parity::{
    case::{Case, Outcome, lint},
    utils::{import::Original, import_settings::ImportSettings},
};

/// @param `input` - `{"plugin", "rule", "options", "settings", "path", "code", "runs"}`. Each run
/// holds the files to write in front of it, by path, or `null` to delete one. `earlier` is the path of a
/// file that gets linted after the first of them, which may not change any answer. With `sameTime`, all
/// files keep the time of now, as two changes within one tick of the clock do. `unlisted` is a folder
/// whose files can be read but whose entries cannot be listed. `$FOLDER` is the temp folder. An input
/// with `paths` is for [`describe_casing`].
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
    let text = input.to_string();
    let text = text.cow_replace("$FOLDER", folder.to_str().unwrap());
    let input: Value = serde_json::from_str(&text).unwrap();
    let log = if input["paths"].is_array() {
        describe_casing(&input, &folder)
    } else {
        describe_reports(&input, &folder)
    };
    fs::remove_dir_all(folder).unwrap();
    log
}

/// Whether each path is written as on disk, on a line per run.
///
/// Linux has files whose names only differ in casing, and there no rule asks for this.
///
/// @param `input` - `{"plugin", "cwd", "isStrict", "lifetime", "paths", "runs"}`. A relative path stands
/// for what the option `paths` of a resolver finds.
fn describe_casing(input: &Value, folder: &Path) -> String {
    let cwd = input["cwd"].as_str().unwrap();
    let original = match input["plugin"].as_str().unwrap() {
        "import" => Original::Import,
        _ => Original::ImportX,
    };
    let cache = json!({ "lifetime": input["lifetime"] });
    let settings = [(format!("{}/cache", original.settings_prefix()), cache)];
    let settings = ImportSettings::read(&settings.into_iter().collect(), cwd, original);
    let is_strict = input["isStrict"].as_bool().unwrap();
    let mut log = String::new();
    for (index, files) in input["runs"].as_array().unwrap().iter().enumerate() {
        write_files(folder, files, time_of_run(index));
        let answers = input["paths"].as_array().unwrap().iter().map(|path| {
            let path = path.as_str().unwrap();
            let path =
                if path.starts_with('/') { path.into() } else { format!("{cwd}/././{path}") };
            settings.check_casing(&path, is_strict, original, true).to_string()
        });
        let _ = writeln!(log, "{}", answers.collect::<Vec<_>>().join(" "));
    }
    log
}

fn describe_reports(input: &Value, folder: &Path) -> String {
    let mut case = input.clone();
    for own in ["runs", "earlier", "sameTime", "unlisted"] {
        case.as_object_mut().unwrap().remove(own);
    }
    case["cwd"] = json!(folder);
    case["eslint_parity"] = json!(true);
    let case: Case = serde_json::from_value(case).expect("the input is a case");
    let unlisted = input["unlisted"].as_str().map(|path| folder.join(path));
    let mut log = String::new();
    let now = input["sameTime"].is_boolean().then(SystemTime::now);
    for (index, files) in input["runs"].as_array().expect("the input has runs").iter().enumerate() {
        write_files(folder, files, now.unwrap_or_else(|| time_of_run(index)));
        if let Some(unlisted) = &unlisted {
            set_mode(unlisted, 0o311);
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
    if let Some(unlisted) = &unlisted {
        set_mode(unlisted, 0o755);
    }
    log
}

#[cfg(unix)]
fn set_mode(folder: &Path, mode: u32) {
    let permissions = std::os::unix::fs::PermissionsExt::from_mode(mode);
    fs::set_permissions(folder, permissions).unwrap();
}

/// Windows has no such folders.
#[cfg(not(unix))]
fn set_mode(_folder: &Path, _mode: u32) {}

/// Gives each run another time of change, because two runs can follow within one tick of the clock.
fn time_of_run(run: usize) -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000 + run as u64)
}

/// Writes the files of a run, or removes the ones with `null`.
fn write_files(root: &Path, files: &Value, time: SystemTime) {
    let mut changed_folders = BTreeSet::new();
    for (path, text) in files.as_object().unwrap() {
        let path = root.join(path);
        let folder = path.parent().unwrap();
        if let Some(text) = text.as_str() {
            fs::create_dir_all(folder).unwrap();
            fs::write(&path, text).unwrap();
            fs::File::options().write(true).open(&path).unwrap().set_modified(time).unwrap();
        } else {
            fs::remove_file(&path).unwrap();
        }
        let folders = folder.ancestors().take_while(|folder| folder.starts_with(root));
        changed_folders.extend(folders.map(Path::to_path_buf));
    }
    for folder in changed_folders {
        // Windows does not open a folder this way
        if let Ok(folder) = fs::File::open(folder) {
            folder.set_modified(time).unwrap();
        }
    }
}
