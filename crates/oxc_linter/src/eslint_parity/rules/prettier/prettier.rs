use std::{ffi::OsStr, path::PathBuf, sync::Arc};

use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::Value;

use oxc_diagnostics::{LabeledSpan, OxcDiagnostic};
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        prettier_config::{Options, PrettierConfigs},
        prettier_format::{FormatSettings, format, reject_plugins},
        text_diff::{generate_differences, show_invisibles},
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct Prettier(Box<Config>);

#[derive(Debug, Default, Clone)]
struct Config {
    /// Options of Prettier, which win over the ones in its config file.
    options: Options,
    settings: RuleSettings,
    configs: Arc<PrettierConfigs>,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct RuleSettings {
    /// Whether to read the config files of Prettier and `.editorconfig`.
    use_prettierrc: bool,
    /// Options of Prettier's `getFileInfo`, such as `ignorePath` and `withNodeModules`.
    file_info_options: Options,
}

impl Default for RuleSettings {
    fn default() -> Self {
        Self { use_prettierrc: true, file_info_options: Options::new() }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports code that Prettier would format in another way, and fixes it.
    ///
    /// The options come from the same files that Prettier reads: `.prettierrc` and its other names
    /// in JSON, YAML, TOML or JSON5, `package.json`, `.editorconfig` and `.prettierignore`. The
    /// first option of the rule holds Prettier options that win over them.
    ///
    /// ### Why is this bad?
    ///
    /// Code in one style is easier to read, and changes to it hold no noise. With this rule, the
    /// linter shows the format problems next to all others.
    ///
    /// Oxlint formats with `oxc_formatter`, a formatter in Rust that follows Prettier. It cannot run
    /// JavaScript, so a config in JavaScript and most Prettier plugins, such as
    /// `prettier-plugin-tailwindcss`, do not work. The rule reports that in each file instead of
    /// checking its format. To check everything but the work of the plugins, leave them out with
    /// `["error", { "plugins": [] }, { "fileInfoOptions": { "plugins": [] } }]`.
    ///
    /// The result is the one of Prettier 3.9 and later. Some code with comments in unusual places and
    /// some templates with CSS or HTML inside differ from it.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// <!-- oxfmt-ignore-start -->
    /// ```js
    /// const name='Oxc'
    /// ```
    /// <!-- oxfmt-ignore-end -->
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const name = "Oxc";
    /// ```
    Prettier,
    prettier,
    style,
    fix,
    config = RuleSettings,
    version = "1.100.0",
    short_description = "Report code that Prettier would format in another way.",
);

impl Rule for Prettier {
    fn from_configuration(value: Value) -> Result<Self, serde_json::Error> {
        let mut entries = match value {
            Value::Array(entries) => entries.into_iter(),
            _ => vec![].into_iter(),
        };
        let options = entries.next().map(serde_json::from_value).transpose()?.unwrap_or_default();
        let settings = entries.next().map(serde_json::from_value).transpose()?.unwrap_or_default();
        Ok(Self(Box::new(Config { options, settings, configs: Arc::default() })))
    }

    fn run_once(&self, ctx: &LintContext) {
        // Oxlint only sees the scripts of these files, and Prettier formats them as a whole
        let has_other_language = ctx
            .file_extension()
            .and_then(OsStr::to_str)
            .is_some_and(|extension| matches!(extension, "vue" | "svelte" | "astro"));
        if has_other_language {
            return;
        }
        // Tells the user why the format is not checked. Without it, a clean result would look the same.
        let settings = match self.settings_for(ctx) {
            Ok(Some(settings)) => settings,
            Ok(None) => return,
            Err(reason) => {
                let message = format!("Cannot check the format: {reason}.");
                ctx.diagnostic(OxcDiagnostic::warn(message).with_label(Span::empty(0)));
                return;
            }
        };
        let text = ctx.source_text();
        // ESLint takes the byte order mark away before a rule sees the text
        let source = text.strip_prefix('\u{feff}').unwrap_or(text);
        let start = text.len() - source.len();
        match format(source, *ctx.source_type(), &settings) {
            Ok(Some(formatted)) if formatted != source => {
                report_differences(source, &formatted, start, ctx);
            }
            Ok(_) => {}
            Err(error) => {
                let span = error.labels.first().map_or(Span::empty(0), LabeledSpan::span);
                let start = u32::try_from(start).unwrap_or(0);
                let message = format!("Parsing error: {}", error.message);
                ctx.diagnostic(OxcDiagnostic::warn(message).with_label(span.move_right(start)));
            }
        }
    }
}

impl Prettier {
    /// Finds the options for the file, as the `worker.mjs` of the original does.
    ///
    /// # Returns
    /// `None` if `.prettierignore` or a similar setting leaves the file out.
    ///
    /// # Errors
    /// Returns the reason if Oxlint cannot format as the config asks.
    fn settings_for(&self, ctx: &LintContext) -> Result<Option<FormatSettings>, Arc<str>> {
        let Config { options, settings, configs } = &*self.0;
        let cwd = ctx.cwd();
        // The command line can name a file as `./src/a.js`, and configs above it count too
        let file = &cwd.join(ctx.file_path()).components().collect::<PathBuf>();
        let mut merged =
            if settings.use_prettierrc { configs.resolve(file)? } else { Options::new() };
        // The config file can also hold options of `getFileInfo`
        let mut file_info = merged.clone();
        file_info.extend(settings.file_info_options.clone());
        if configs.is_ignored(file, cwd, &file_info)? {
            return Ok(None);
        }
        // Prettier loads these to find the parser, also if the options of the rule name others
        reject_plugins(&file_info)?;
        merged.extend(options.clone());
        Ok(Some(FormatSettings::new(&merged)?))
    }
}

/// Reports each difference with a fix, as `reportDifference` of the original does.
///
/// @param `start` - Where `source` starts in the file, in bytes.
fn report_differences(source: &str, formatted: &str, start: usize, ctx: &LintContext) {
    // The differences count UTF-16 units and come in order, so one walk finds all byte offsets
    let mut chars = source.chars();
    let mut units = 0;
    let mut offset_of = |target: usize| {
        while units < target
            && let Some(char) = chars.next()
        {
            units += char.len_utf16();
        }
        u32::try_from(start + source.len() - chars.as_str().len()).unwrap_or(u32::MAX)
    };
    for difference in generate_differences(source, formatted) {
        let deleted = show_invisibles(&difference.delete_text);
        let inserted = show_invisibles(&difference.insert_text);
        let message = match (deleted.is_empty(), inserted.is_empty()) {
            (true, _) => format!("Insert `{inserted}`"),
            (_, true) => format!("Delete `{deleted}`"),
            _ => format!("Replace `{deleted}` with `{inserted}`"),
        };
        let from = offset_of(difference.offset);
        let span = Span::new(from, offset_of(difference.offset + difference.delete_len));
        ctx.diagnostic_with_fix(OxcDiagnostic::warn(message).with_label(span), |fixer| {
            fixer.replace(span, difference.insert_text)
        });
    }
}

#[cfg(test)]
mod test {
    use serde_json::{Value, json};

    use super::Prettier;
    use crate::eslint_parity::case::{Outcome, lint};

    #[test]
    fn test() {
        crate::eslint_parity::tests::test_recorded_cases::<Prettier>();
    }

    /// Messages of the rule for a file of the recorded cases.
    fn messages_for(path: &str, code: &str, options: &Value) -> Vec<String> {
        let case = serde_json::from_value(json!({
            "plugin": "prettier", "rule": "prettier", "eslint_parity": true,
            "files": "eslint-plugin-prettier", "path": path, "code": code, "options": options,
        }));
        match lint(&case.unwrap()) {
            Outcome::Reports { reports } => reports.into_iter().map(|it| it.message).collect(),
            other => panic!("{other:?}"),
        }
    }

    /// Without a report, a file that was never checked would look like one with the right format.
    #[test]
    fn options_that_oxlint_cannot_follow_are_reported() {
        // Arrange
        let refused = [
            (
                json!([{ "plugins": ["prettier-plugin-tailwindcss"] }]),
                "the Prettier plugin `prettier-plugin-tailwindcss` is JavaScript, which Oxlint does not run",
            ),
            (
                json!([{}, { "fileInfoOptions": { "plugins": ["./plugin.js"] } }]),
                "the Prettier plugin `./plugin.js` is JavaScript, which Oxlint does not run",
            ),
            (
                json!([{ "experimentalTernaries": true }]),
                "the option `experimentalTernaries` is not supported",
            ),
            (json!([{ "printWidth": 400 }]), "a `printWidth` over 320 is not supported"),
            (json!([{ "semi": "no" }]), "the option `semi` has to be true or false, not \"no\""),
            (
                json!([{ "arrowParens": "never" }]),
                "the option `arrowParens` has to be one of \"always\", \"avoid\", not \"never\"",
            ),
            (
                json!([{ "parser": "css" }]),
                "the parser \"css\" does not read JavaScript or TypeScript",
            ),
        ];

        for (options, reason) in refused {
            // Act
            let messages = messages_for("a.js", "a  ()", &options);

            // Assert
            assert_eq!(messages, [format!("Cannot check the format: {reason}.")]);
        }
    }

    #[test]
    fn config_in_javascript_is_reported() {
        // Arrange
        let beside_the_config = "test/fixtures/invalid-prettierrc/test.js";

        // Act
        let with_config = messages_for(beside_the_config, "a  ()", &json!([]));
        let without_config =
            messages_for(beside_the_config, "a();\n", &json!([{}, { "usePrettierrc": false }]));

        // Assert
        assert_eq!(
            with_config,
            [
                "Cannot check the format: `/recorded-files/test/fixtures/invalid-prettierrc/.prettierrc.cjs` is JavaScript, which Oxlint does not run. Write it as JSON, YAML or TOML."
            ]
        );
        assert_eq!(without_config.len(), 0);
    }

    /// Prettier formats such a file. An empty attribute and an `import()` type without a string stay
    /// errors, because the formatter panics, which ends all of Oxlint.
    #[test]
    fn file_with_an_error_that_only_tsc_reports_is_formatted() {
        // Arrange
        let twice = "class A { b() {} b() {} }";
        let empty_attribute = "const a = <b c={} />;";
        let import_without_string = "type A = import(b);";

        // Act, Assert
        assert_eq!(
            messages_for("a.ts", twice, &json!([])),
            ["Replace `·b()·{}·b()·{}·}` with `⏎··b()·{}⏎··b()·{}⏎}⏎`"]
        );
        assert_eq!(
            messages_for("a.tsx", empty_attribute, &json!([])),
            ["Parsing error: JSX attributes must only be assigned a non-empty 'expression'."]
        );
        assert_eq!(
            messages_for("a.ts", import_without_string, &json!([])),
            ["Parsing error: String literal expected."]
        );
    }
}
