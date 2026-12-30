use std::path::Path;

use convert_case::{Case, Casing};

/// Represents a lint rule entry in the `declare_all_lint_rules!` macro.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct RuleEntry<'e> {
    /// The module name of the rule's plugin, like `eslint` in `eslint::no_debugger::NoDebugger`.
    pub plugin_module_name: &'e str,
    /// The rule's module name, like `no_debugger` in `eslint::no_debugger:NoDebugger`.
    pub rule_module_name: &'e str,
    /// Whether the rule overrides `Rule::from_configuration`.
    pub has_custom_from_configuration: bool,
    /// Whether the rule overrides `Rule::to_configuration`.
    pub has_custom_to_configuration: bool,
    /// Whether the rule lives in `src/eslint_parity/rules/` instead of `src/rules/`.
    pub is_eslint_parity: bool,
    /// Set on the entry that lists a rule under its second name, like `x-no-debugger`.
    ///
    /// The struct and its module stay those of the rule, so both names run the same code.
    pub alias: Option<String>,
}

impl RuleEntry<'_> {
    /// Name that the enum variant and the ID constant are made from.
    pub fn variant_base_name(&self) -> &str {
        self.alias.as_deref().unwrap_or(self.rule_module_name)
    }

    /// Get the rule's struct name, like `NoDebugger` in `eslint::no_debugger::NoDebugger`.
    pub fn rule_struct_name(&self) -> String {
        self.rule_module_name.to_case(Case::Pascal)
    }

    /// Path segments of the module that holds every plugin module of this kind.
    pub fn root_module(&self) -> &'static str {
        if self.is_eslint_parity { "eslint_parity::rules" } else { "rules" }
    }
}

/// Lists `(plugin module, rule module)` for every file in `src/eslint_parity/rules/<plugin>/`.
///
/// Reading the folder keeps two branches that each add a rule free of merge conflicts.
///
/// # Errors
/// Returns `io::Error` if a folder cannot be read.
pub fn find_eslint_parity_rules(root: &Path) -> std::io::Result<Vec<(String, String)>> {
    let rules_path = root.join("crates/oxc_linter/src/eslint_parity/rules");
    let mut found = Vec::new();
    for plugin in std::fs::read_dir(&rules_path)? {
        let plugin = plugin?;
        if !plugin.file_type()?.is_dir() {
            continue;
        }
        for rule in std::fs::read_dir(plugin.path())? {
            let rule = rule?.path();
            // A rule is `<rule>.rs`, or a folder with its own `mod.rs`
            let is_rule = rule.extension().is_some_and(|extension| extension == "rs")
                || rule.join("mod.rs").exists();
            if is_rule && let Some(stem) = rule.file_stem() {
                found.push((
                    plugin.file_name().to_string_lossy().into_owned(),
                    stem.to_string_lossy().into_owned(),
                ));
            }
        }
    }
    found.sort_unstable();
    Ok(found)
}

/// Parses `crates/oxc_linter/src/rules.rs` to extract all lint rule declarations into a list
/// of `RuleEntry` by scanning the module declarations.
pub fn get_all_rules(contents: &str) -> Vec<RuleEntry<'_>> {
    let mut rule_entries = Vec::new();
    let mut current_plugin: Option<&str> = None;

    for line in contents.lines() {
        let line = line.trim();

        // Detect plugin module start: `pub(crate) mod eslint {` or `pub(crate) mod typescript {`
        if let Some(module_name) = line.strip_circumfix("pub(crate) mod ", " {") {
            current_plugin = Some(module_name);
            continue;
        }

        // Detect end of plugin module
        if line == "}" {
            current_plugin = None;
            continue;
        }

        // Inside a plugin module, detect rule module: `pub mod no_debugger;`
        if let Some(plugin) = current_plugin
            && plugin != "shared"
            && let Some(rule_name) = line.strip_circumfix("pub mod ", ';')
        {
            rule_entries.push(RuleEntry {
                plugin_module_name: plugin,
                rule_module_name: rule_name,
                // Preserve the existing generated behavior unless codegen confirms that the rule
                // uses the default implementation.
                has_custom_from_configuration: true,
                has_custom_to_configuration: true,
                is_eslint_parity: false,
                alias: None,
            });
        }
    }

    // Preserve declaration order - do not sort
    rule_entries
}

/// Given a rule entry, attempt to find its corresponding source file path
pub fn find_rule_source_file(root: &Path, rule: &RuleEntry) -> Option<std::path::PathBuf> {
    // A rule path corresponds to:
    // 1) `crates/oxc_linter/src/rules/<plugin>/<rule>.rs`
    // 2) `crates/oxc_linter/src/rules/<plugin>/<rule>/mod.rs`
    let rules_path = root
        .join("crates/oxc_linter/src")
        .join(rule.root_module().replace("::", "/"))
        .join(rule.plugin_module_name);

    let direct_path = rules_path.join(format!("{}.rs", rule.rule_module_name));
    if direct_path.exists() {
        return Some(direct_path);
    }

    let mod_path = rules_path.join(rule.rule_module_name).join("mod.rs");
    if mod_path.exists() {
        return Some(mod_path);
    }

    None
}
