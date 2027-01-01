//! The names that the `lib.*.d.ts` files of TypeScript declare, as typescript-eslint lists them.
//!
//! `scope_manager.rs` has the names of `lib: ["esnext"]`, which typescript-eslint takes by default. This
//! module is for a config that names another `lib`. `tasks/eslint_parity/record-ts-lib.mjs` writes the
//! file with the names.

use std::sync::LazyLock;

use cow_utils::CowUtils;
use rustc_hash::FxHashMap;
use serde_json::Value;

/// Each name, with whether it is a value and whether it is a type.
pub type LibGlobals = FxHashMap<&'static str, (bool, bool)>;

struct Lib {
    /// The libs that this one takes in.
    libs: &'static str,
    /// Both a type and a value, only a type, and only a value, each with spaces between the names.
    names: [&'static str; 3],
}

static LIBS: LazyLock<FxHashMap<&'static str, Lib>> = LazyLock::new(|| {
    let lines = include_str!("ts_lib.txt").lines();
    lines
        .filter_map(|line| {
            let mut parts = line.split('|');
            let (name, libs) = (parts.next()?, parts.next()?);
            Some((name, Lib { libs, names: [parts.next()?, parts.next()?, parts.next()?] }))
        })
        .collect()
});

/// The names of the libs in `parserOptions.lib`.
///
/// `ScopeManager::new` calls it once per file with that option. The original stops at a lib that does
/// not exist, and this leaves it out.
pub fn globals_of(option: &[Value]) -> LibGlobals {
    let mut libs: Vec<String> = option
        .iter()
        .filter_map(Value::as_str)
        .map(|name| name.cow_to_ascii_lowercase().into_owned())
        .collect();
    let mut globals = LibGlobals::default();
    let mut at = 0;
    // Each lib adds the ones that it takes in at the end
    while let Some(name) = libs.get(at) {
        at += 1;
        let Some(lib) = LIBS.get(name.as_str()) else { continue };
        for (names, kind) in lib.names.iter().zip([(true, true), (false, true), (true, false)]) {
            for name in names.split_ascii_whitespace() {
                // The first lib with a name says what it is
                globals.entry(name).or_insert(kind);
            }
        }
        for name in lib.libs.split_ascii_whitespace() {
            if !libs.iter().any(|known| known == name) {
                libs.push(name.to_string());
            }
        }
    }
    globals
}
