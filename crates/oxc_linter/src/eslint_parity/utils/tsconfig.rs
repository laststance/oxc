//! Finds the `tsconfig.json` of a file for a rule that reads no types itself.

use std::sync::Arc;

use serde_json::Value;

use oxc_resolver::{ResolveOptions, Resolver, TsConfig, TsconfigDiscovery};

use super::{is_glob::is_glob, scope_manager::language_option};
use crate::context::LintContext;

/// The project that typescript-eslint lints the file with.
///
/// A config says so with `settings.languageOptions.parserOptions`, which holds `project` or
/// `projectService` as it does for ESLint. It reads the files again on each call.
///
/// # Returns
/// `None` if the file is linted without types.
pub fn tsconfig_of(ctx: &LintContext) -> Option<Arc<TsConfig>> {
    let option = |name: &str| language_option(ctx, &format!("/parserOptions/{name}"));
    let is_on = |name: &str| !matches!(option(name), None | Some(Value::Null | Value::Bool(false)));
    if !is_on("project") && !is_on("projectService") {
        return None;
    }
    let project = option("project").and_then(Value::as_str);
    // typescript-eslint refuses a config with both options
    if let Some(project) = project.filter(|it| !is_glob(it)) {
        let root = option("tsconfigRootDir").and_then(|root| root.as_str()).unwrap_or(".");
        let resolver = Resolver::new(ResolveOptions::default());
        return resolver.resolve_tsconfig(ctx.cwd().join(root).join(project)).ok();
    }
    let options =
        ResolveOptions { tsconfig: Some(TsconfigDiscovery::Auto), ..ResolveOptions::default() };
    Resolver::new(options).find_tsconfig(ctx.file_path()).ok().flatten()
}
