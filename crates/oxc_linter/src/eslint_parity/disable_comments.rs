//! Finds out whether a comment turns a report off, exactly like ESLint does.
//!
//! Oxlint has its own answer for its own rules. It hides a report that only reaches into a disabled
//! part, ends a disabled line before the line break, and does not look at the plugin of a rule name.

use oxc_ast::ast::Comment;
use oxc_syntax::line_terminator::is_line_terminator;

use super::find_import_x_rule;

/// What `eslint-disable`, `eslint-enable`, `eslint-disable-line` and `eslint-disable-next-line`
/// comments of a file say. The same words with `oxlint` count as well.
///
/// `DisableDirectives` holds one if the config sets `eslintParity`.
#[derive(Debug, Clone, Default)]
pub struct DisableComments {
    /// From comments that count until another one ends them.
    blocks: Vec<Directive>,
    /// From comments for one line. Each has a second directive that ends it.
    lines: Vec<Directive>,
}

#[derive(Debug, Clone)]
struct Directive {
    /// Reports from here on are concerned.
    from: u32,
    is_disable: bool,
    rule: RuleName,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum RuleName {
    All,
    /// A name as a config for ESLint writes it.
    Eslint(String),
    /// A name in an `oxlint-` comment. It may stand without its plugin.
    Oxlint(String),
}

impl DisableComments {
    /// @param `respects_eslint` - Whether comments that start with `eslint-` count.
    pub fn new(source_text: &str, comments: &[Comment], respects_eslint: bool) -> Self {
        let mut result = Self::default();
        for comment in comments {
            let text = comment.content_span().source_text(source_text);
            // Most comments are none of these, so this comes first
            let Some((is_oxlint, kind, names)) = parse(text) else { continue };
            if !is_oxlint && !respects_eslint {
                continue;
            }
            let span = comment.span;
            let is_for_line = matches!(kind, "disable-line" | "disable-next-line");
            let has_break = span.source_text(source_text).contains(is_line_terminator);
            // ESLint reads `// eslint-disable` as plain text, and reports a long `eslint-disable-line`
            if (comment.is_line() && !is_for_line) || (kind == "disable-line" && has_break) {
                continue;
            }
            for rule in rule_names(names, is_oxlint) {
                if !is_for_line {
                    let is_disable = kind == "disable";
                    result.blocks.push(Directive { from: span.start, is_disable, rule });
                    continue;
                }
                let line = if kind == "disable-line" {
                    Some(line_start(source_text, span.start))
                } else {
                    next_line_start(source_text, span.end)
                };
                let Some(line) = line else { continue };
                result.lines.push(Directive { from: line, is_disable: true, rule: rule.clone() });
                if let Some(next) = next_line_start(source_text, line) {
                    result.lines.push(Directive { from: next, is_disable: false, rule });
                }
            }
        }
        // The end of one line comes before the start of a disabled next line
        result.lines.sort_by_key(|directive| (directive.from, directive.is_disable));
        result
    }

    /// Whether a comment turns off a report of `rule` that starts at `start`.
    ///
    /// @param `plugin` - Name of the plugin in a config or in a diagnostic.
    pub fn contains(&self, plugin: &str, rule: &str, start: u32) -> bool {
        let is_off = |directives: &[Directive]| {
            directives
                .iter()
                .rfind(|directive| directive.from <= start && directive.rule.is(plugin, rule))
                .is_some_and(|directive| directive.is_disable)
        };
        is_off(&self.blocks) || is_off(&self.lines)
    }
}

impl RuleName {
    fn is(&self, plugin: &str, rule: &str) -> bool {
        match self {
            Self::All => true,
            Self::Oxlint(name) => {
                name.rsplit_once('/').map_or(name.as_str(), |(_, name)| name) == rule
            }
            Self::Eslint(name) => {
                let Some((prefix, name)) = name.rsplit_once('/') else {
                    // Only rules of ESLint itself have no plugin
                    return name == rule && plugin == "eslint";
                };
                // The tests of the originals give every plugin this name
                name == rule
                    && (prefix == "rule-to-test"
                        || known_plugin(prefix).map_or(plugin != "eslint", |known| {
                            known == known_plugin(plugin).unwrap_or(plugin)
                                || (known == "import-x" && is_import_x_fallback(plugin, rule))
                        }))
            }
        }
    }
}

/// The plugin that a name stands for. A config for ESLint can give a plugin any name, so an unknown
/// one says nothing.
fn known_plugin(name: &str) -> Option<&'static str> {
    Some(match name {
        "@typescript-eslint" | "typescript-eslint" | "typescript" => "typescript",
        "@next/next" | "nextjs" => "nextjs",
        "react" | "react-hooks" | "react-refresh" => "react",
        "import" => "import",
        // A fork with the same rule names, which report different things
        "import-x" => "import-x",
        "jsx-a11y" | "jsx_a11y" => "jsx-a11y",
        "@eslint-react" => "@eslint-react",
        "@laststance/react-next" => "@laststance/react-next",
        "browser-security" => "browser-security",
        "expo" => "expo",
        "prettier" => "prettier",
        "react-you-might-not-need-an-effect" => "react-you-might-not-need-an-effect",
        "sort-keys-custom-order" => "sort-keys-custom-order",
        "sort-keys-fix" => "sort-keys-fix",
        "storybook" => "storybook",
        _ => return None,
    })
}

/// Whether the config loader runs this rule for `import-x/<rule>`, because that has no version of its
/// own.
fn is_import_x_fallback(plugin: &str, rule: &str) -> bool {
    plugin == "import"
        && find_import_x_rule(rule, true).is_some_and(|found| found.plugin_name() == "import")
}

/// Splits a comment into who it talks to, what it wants, and the list of rules.
fn parse(text: &str) -> Option<(bool, &str, &str)> {
    let text = without_description(text).trim();
    let (is_oxlint, rest) = match text.strip_prefix("eslint-") {
        Some(rest) => (false, rest),
        None => (true, text.strip_prefix("oxlint-")?),
    };
    let (kind, names) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
    matches!(kind, "disable" | "enable" | "disable-line" | "disable-next-line")
        .then_some((is_oxlint, kind, names))
}

/// Cuts ` -- the reason` off.
fn without_description(text: &str) -> &str {
    let mut from = 0;
    while let Some(at) = text[from..].find("--").map(|at| at + from) {
        let end = at + text[at..].bytes().take_while(|byte| *byte == b'-').count();
        if text[..at].ends_with(char::is_whitespace) && text[end..].starts_with(char::is_whitespace)
        {
            return &text[..at];
        }
        from = end;
    }
    text
}

fn rule_names(list: &str, is_oxlint: bool) -> Vec<RuleName> {
    let mut names: Vec<RuleName> =
        list
            // Oxlint also takes a list without commas
            .split(|char: char| char == ',' || (is_oxlint && char.is_whitespace()))
            .map(|name| {
                let name = name.trim();
                ['\'', '"']
                    .iter()
                    .find_map(|quote| name.strip_prefix(*quote)?.strip_suffix(*quote))
                    .unwrap_or(name)
            })
            .filter(|name| !name.is_empty())
            .map(|name| {
                if is_oxlint {
                    RuleName::Oxlint(name.into())
                } else {
                    RuleName::Eslint(name.into())
                }
            })
            .collect();
    if names.is_empty() {
        names.push(RuleName::All);
    }
    names
}

#[expect(clippy::cast_possible_truncation, reason = "files are under 4 GiB")]
fn line_start(source_text: &str, offset: u32) -> u32 {
    let before = &source_text[..offset as usize];
    before
        .rfind(is_line_terminator)
        .map_or(0, |at| (at + before[at..].chars().next().map_or(1, char::len_utf8)) as u32)
}

/// `None` on the last line.
#[expect(clippy::cast_possible_truncation, reason = "files are under 4 GiB")]
fn next_line_start(source_text: &str, offset: u32) -> Option<u32> {
    let after = &source_text[offset as usize..];
    let at = after.find(is_line_terminator)?;
    let length = if after[at..].starts_with("\r\n") {
        2
    } else {
        after[at..].chars().next().map_or(1, char::len_utf8)
    };
    Some(offset + (at + length) as u32)
}
