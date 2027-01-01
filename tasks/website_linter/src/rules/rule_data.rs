//! Print every rule as JSON, one line per rule.
//!
//! `tasks/eslint_parity/rule-data.mjs` reads it, adds what only the published ESLint originals
//! know, and writes the file that the site in `website/laststance/` shows.

use oxc_linter::{
    LintPlugins, Oxlintrc,
    eslint_parity::{find_upstream_rule, needs_types},
    rules::{ESLINT_PARITY_RULES, RULES, RuleEnum},
};
use schemars::{SchemaGenerator, r#gen::SchemaSettings, schema::Schema};
use serde_json::json;

use super::doc_page::{Context, rule_source_path, upstream_docs_url};

/// Print the upstream rules first, then the rules that match their ESLint original.
///
/// A rule with both versions gets two lines. `cargo run -p website_linter rule-data` calls this.
#[expect(clippy::print_stdout)]
pub fn print_rule_data() {
    let mut generator = SchemaGenerator::new(SchemaSettings::default());
    let rules = RULES
        .iter()
        .map(|rule| (rule, false))
        .chain(ESLINT_PARITY_RULES.iter().map(|rule| (rule, true)))
        .map(|(rule, eslint_parity)| (rule, eslint_parity, rule.schema(&mut generator)))
        .collect::<Vec<_>>();
    let context = Context::new::<Oxlintrc>(generator);

    for (rule, eslint_parity, schema) in rules {
        let options_docs = schema.as_ref().map(|schema| context.render_options(schema));
        println!("{}", rule_data(rule, eslint_parity, options_docs.as_deref()));
    }
}

fn rule_data(
    rule: &RuleEnum,
    eslint_parity: bool,
    options_docs: Option<&str>,
) -> serde_json::Value {
    let name = rule.name();
    let plugin_flag = LintPlugins::from_config_name(rule.plugin_name()).unwrap_or_default();
    // `react_perf` in code is `react-perf` in a config. ESLint core has no flag, so no name either.
    // `import-x` shares the flag of `import`, but its rules follow another original.
    let plugin: &str = match rule.plugin_name() {
        name if plugin_flag.is_empty() || name == "import-x" => name,
        _ => plugin_flag.into(),
    };
    json!({
        "plugin": plugin,
        "name": name,
        "pluginOnByDefault": LintPlugins::default().contains(plugin_flag),
        "eslintParity": eslint_parity,
        "inOxlint": find_upstream_rule(rule.plugin_name(), name).is_some(),
        "description": rule.short_description(),
        "docs": rule.documentation(),
        "category": rule.category().to_string(),
        "fix": rule.fix().to_string(),
        "typeAware": rule.is_tsgolint_rule() || needs_types(rule),
        "recommended": rule.is_recommended(),
        "version": rule.version(),
        "options": options_schema(rule),
        "optionsDocs": options_docs,
        "source": rule_source_path(rule.plugin_name(), name, eslint_parity),
        "docsUrl": upstream_docs_url(rule.plugin_name(), name),
    })
}

/// Build a schema that needs no lookup in the schema of another rule.
fn options_schema(rule: &RuleEnum) -> Option<Schema> {
    let settings = SchemaSettings::default().with(|settings| settings.inline_subschemas = true);
    let mut generator = SchemaGenerator::new(settings);
    let schema = rule.schema(&mut generator)?;
    Some(generator.dereference(&schema).cloned().unwrap_or(schema))
}
