//! `process.cwd()` for the rules whose original reads it, or `context.cwd`.

use std::path::PathBuf;

use crate::context::LintContext;

/// The folder that the linter runs in. A recorded case runs in a folder of its own, so the builds
/// that run cases take `settings.eslintParityCase.cwd`, which `case.rs` sets. No other build
/// reads it, so that no user config can change where a rule looks.
#[cfg_attr(
    not(any(test, feature = "eslint_parity_cases")),
    expect(unused_variables, reason = "only recorded cases read the settings")
)]
pub fn process_cwd(ctx: &LintContext<'_>) -> PathBuf {
    #[cfg(any(test, feature = "eslint_parity_cases"))]
    if let Some(cwd) = ctx
        .settings()
        .json
        .as_ref()
        .and_then(|json| json.get("eslintParityCase")?.get("cwd")?.as_str())
    {
        return cwd.into();
    }
    std::env::current_dir().unwrap_or_default()
}
