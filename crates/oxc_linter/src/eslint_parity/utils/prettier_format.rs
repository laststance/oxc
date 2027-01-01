//! Formats JavaScript and TypeScript the way Prettier does, with `oxc_formatter`.
//!
//! CSS, GraphQL, HTML and Markdown in template literals go to the formatters of those languages. All of
//! them run in this process. The few options and plugins that `oxc_formatter` lacks give an error.

use std::sync::Arc;

use serde_json::Value;

use oxc_allocator::Allocator;
use oxc_diagnostics::OxcDiagnostic;
use oxc_formatter::{
    ArrowParentheses, BracketSpacing, CssInJsTemplate, ExpressionLayout, ExpressionRoot,
    HostSequence, HtmlInJsTemplate, JsEmbeddedIn, JsFormatContext, JsFormatOptions, JsRoot,
    MarkdownInJsTemplate, ObjectWrap, OperatorPosition, ParamsParens, ProgramLayout,
    ProgramSemicolons, QuoteProperties, QuoteStyle, Semicolons, TrailingCommas,
};
use oxc_formatter_core::{
    CoreFormatOptions, DispatchRequest, DispatchResponse, EmbeddedError, EmbeddedIr,
    FormatDispatcher, FormatOptions, FormatSession, Formatted, IndentStyle, IndentWidth, InputKind,
    LineEnding, LineWidth, Printed, SessionServices,
};
use oxc_formatter_css::{CssEmbeddedIn, CssFormatOptions, CssVariant};
use oxc_formatter_graphql::GraphqlFormatOptions;
use oxc_formatter_htmlish::{
    HtmlishEmbeddedIn, HtmlishFormatOptions, HtmlishVariant, JsAsModule, JsInAngularTemplate,
    JsInVueTemplate, WhitespaceSensitivity,
};
use oxc_formatter_json::{JsonFormatOptions, JsonVariant};
use oxc_formatter_markdown::{MarkdownFormatOptions, ProseWrap, XxxInMarkdownCodeBlock};
use oxc_formatter_yaml::YamlFormatOptions;
use oxc_parser::{ParseOptions, Source};
use oxc_span::SourceType;

use super::{
    js_text::js_trim,
    prettier_config::{Options, is_truthy},
};
use crate::eslint_parity::is_accepted_by_typescript_eslint;

/// Plugins that only add languages other than JavaScript and TypeScript, so they change nothing here.
///
/// Each one registers parsers and printers under names of its own, or `json-stringify`.
const PLUGINS_FOR_OTHER_LANGUAGES: [&str; 13] = [
    "@prettier/plugin-php",
    "@prettier/plugin-pug",
    "@prettier/plugin-xml",
    "prettier-plugin-astro",
    "prettier-plugin-java",
    "prettier-plugin-packagejson",
    "prettier-plugin-pkg",
    "prettier-plugin-prisma",
    "prettier-plugin-properties",
    "prettier-plugin-sh",
    "prettier-plugin-solidity",
    "prettier-plugin-svelte",
    "prettier-plugin-toml",
];

/// The parsers of Prettier for JavaScript, and the ones that read types.
///
/// Types in Flow look much like the ones in TypeScript, and both keep the quotes in `{ "1": a }`.
const JAVASCRIPT_PARSERS: [&str; 5] = ["babel", "acorn", "espree", "meriyah", "oxc"];
const TYPESCRIPT_PARSERS: [&str; 6] =
    ["typescript", "babel-ts", "oxc-ts", "babel-flow", "flow", "hermes"];

/// Prettier's options with their values checked.
#[derive(Debug, Clone)]
pub struct FormatSettings {
    js: JsFormatOptions,
    /// `js.bracket_same_line` also counts `jsxBracketSameLine`.
    html_bracket_same_line: bool,
    /// `endOfLine: "auto"` takes the first line ending of the file.
    keeps_line_ending: bool,
    whitespace_sensitivity: WhitespaceSensitivity,
    prose_wrap: ProseWrap,
    formats_embedded_languages: bool,
    /// Whether the `parser` option names a parser that reads types.
    parser_reads_typescript: Option<bool>,
    requires_pragma: bool,
    checks_ignore_pragma: bool,
}

impl FormatSettings {
    /// # Errors
    /// Returns why the options cannot be used: a value that Prettier refuses, or something that
    /// `oxc_formatter` does not do.
    pub fn new(options: &Options) -> Result<Self, String> {
        reject_plugins(options)?;
        for (name, needs) in [
            ("experimentalTernaries", flag(options, "experimentalTernaries")? == Some(true)),
            ("insertPragma", flag(options, "insertPragma")? == Some(true)),
            ("rangeStart", integer(options, "rangeStart")?.is_some_and(|start| start > 0)),
            ("rangeEnd", integer(options, "rangeEnd")?.is_some()),
        ] {
            if needs {
                return Err(format!("the option `{name}` is not supported"));
            }
        }
        let parser_reads_typescript = match options.get("parser").filter(|name| is_truthy(name)) {
            None => None,
            Some(Value::String(name)) if TYPESCRIPT_PARSERS.contains(&&**name) => Some(true),
            Some(Value::String(name)) if JAVASCRIPT_PARSERS.contains(&&**name) => Some(false),
            Some(name) => {
                return Err(format!("the parser {name} does not read JavaScript or TypeScript"));
            }
        };

        let quotes = |is_single| if is_single { QuoteStyle::Single } else { QuoteStyle::Double };
        let html_bracket_same_line = flag(options, "bracketSameLine")? == Some(true);
        let mut js = JsFormatOptions {
            quote_style: quotes(flag(options, "singleQuote")? == Some(true)),
            jsx_quote_style: quotes(flag(options, "jsxSingleQuote")? == Some(true)),
            bracket_spacing: BracketSpacing::from(flag(options, "bracketSpacing")? != Some(false)),
            // The second name is the one that Prettier 2.4 replaced, and it still works
            bracket_same_line: flag(options, "jsxBracketSameLine")? == Some(true)
                || html_bracket_same_line,
            single_attribute_per_line: flag(options, "singleAttributePerLine")? == Some(true),
            // The style of Prettier 3.9 and later. Oxfmt stays with the one of 3.8
            union_on_next_line: true,
            prettier_exceptions: true,
            ..JsFormatOptions::default()
        };
        if flag(options, "semi")? == Some(false) {
            js.semicolons = Semicolons::AsNeeded;
        }
        let quote_props = [
            ("as-needed", QuoteProperties::AsNeeded),
            ("consistent", QuoteProperties::Consistent),
            ("preserve", QuoteProperties::Preserve),
        ];
        js.quote_properties = choice(options, "quoteProps", &quote_props)?;
        let trailing_comma = [
            ("all", TrailingCommas::All),
            ("es5", TrailingCommas::Es5),
            ("none", TrailingCommas::None),
        ];
        js.trailing_commas = choice(options, "trailingComma", &trailing_comma)?;
        let arrow_parens =
            [("always", ArrowParentheses::Always), ("avoid", ArrowParentheses::AsNeeded)];
        js.arrow_parentheses = choice(options, "arrowParens", &arrow_parens)?;
        let object_wrap = [("preserve", ObjectWrap::Preserve), ("collapse", ObjectWrap::Collapse)];
        js.object_wrap = choice(options, "objectWrap", &object_wrap)?;
        let position = [("end", OperatorPosition::End), ("start", OperatorPosition::Start)];
        js.operator_position = choice(options, "experimentalOperatorPosition", &position)?;
        let sensitivity = [
            ("css", WhitespaceSensitivity::Css),
            ("strict", WhitespaceSensitivity::Strict),
            ("ignore", WhitespaceSensitivity::Ignore),
        ];
        let whitespace_sensitivity = choice(options, "htmlWhitespaceSensitivity", &sensitivity)?;
        js.html_whitespace_sensitivity_ignore =
            matches!(whitespace_sensitivity, WhitespaceSensitivity::Ignore);
        let prose_wrap = [
            ("preserve", ProseWrap::Preserve),
            ("always", ProseWrap::Always),
            ("never", ProseWrap::Never),
        ];

        // Prettier's own defaults, which differ from the ones of the formatter
        let print_width = integer(options, "printWidth")?.unwrap_or(80);
        let tab_width = integer(options, "tabWidth")?.unwrap_or(2);
        let line_endings = [
            ("lf", Some(LineEnding::Lf)),
            ("crlf", Some(LineEnding::Crlf)),
            ("cr", Some(LineEnding::Cr)),
            ("auto", None),
        ];
        let line_ending = choice(options, "endOfLine", &line_endings)?;
        let uses_tabs = flag(options, "useTabs")? == Some(true);
        js.apply_core(CoreFormatOptions {
            indent_style: if uses_tabs { IndentStyle::Tab } else { IndentStyle::Space },
            // Prettier takes 0, but never ends on some templates then. `oxc_formatter` panics on them
            indent_width: u8::try_from(tab_width)
                .ok()
                .filter(|width| *width > 0)
                .and_then(|width| IndentWidth::try_from(width).ok())
                .ok_or_else(|| format!("a `tabWidth` of {tab_width} is not supported"))?,
            line_width: u16::try_from(print_width.max(i64::from(LineWidth::MIN)))
                .ok()
                .and_then(|width| LineWidth::try_from(width).ok())
                .ok_or_else(|| {
                    format!("a `printWidth` over {} is not supported", LineWidth::MAX)
                })?,
            line_ending: line_ending.unwrap_or(LineEnding::Lf),
        });
        let embedded = [("auto", true), ("off", false)];
        Ok(Self {
            js,
            html_bracket_same_line,
            keeps_line_ending: line_ending.is_none(),
            whitespace_sensitivity,
            prose_wrap: choice(options, "proseWrap", &prose_wrap)?,
            formats_embedded_languages: choice(options, "embeddedLanguageFormatting", &embedded)?,
            parser_reads_typescript,
            requires_pragma: flag(options, "requirePragma")? == Some(true),
            checks_ignore_pragma: flag(options, "checkIgnorePragma")? == Some(true),
        })
    }

    fn core(&self) -> CoreFormatOptions {
        CoreFormatOptions {
            indent_style: self.js.indent_style,
            indent_width: self.js.indent_width,
            line_width: self.js.line_width,
            line_ending: self.js.line_ending,
        }
    }

    fn uses_single_quotes(&self) -> bool {
        self.js.quote_style == QuoteStyle::Single
    }
}

/// Refuses options that name a Prettier plugin which could change the result.
///
/// The rule also calls it for `fileInfoOptions`, because Prettier loads those plugins too.
///
/// # Errors
/// Returns a text that names the plugin.
pub fn reject_plugins(options: &Options) -> Result<(), String> {
    let Some(plugins) = options.get("plugins") else { return Ok(()) };
    let Some(plugins) = plugins.as_array() else {
        return Err(format!("the option `plugins` has to be a list, not {plugins}"));
    };
    for plugin in plugins {
        let name = plugin.as_str().unwrap_or_default();
        if !PLUGINS_FOR_OTHER_LANGUAGES.contains(&name) {
            return Err(format!(
                "the Prettier plugin `{name}` is JavaScript, which Oxlint does not run"
            ));
        }
    }
    Ok(())
}

/// A set option. Prettier puts the default in place of `null`, and `jsxBracketSameLine` has none.
fn value_of<'o>(options: &'o Options, name: &str) -> Option<&'o Value> {
    options.get(name).filter(|value| !value.is_null() || name == "jsxBracketSameLine")
}

fn flag(options: &Options, name: &str) -> Result<Option<bool>, String> {
    let Some(value) = value_of(options, name) else { return Ok(None) };
    let invalid = || format!("the option `{name}` has to be true or false, not {value}");
    value.as_bool().map(Some).ok_or_else(invalid)
}

#[expect(clippy::cast_possible_truncation, reason = "no option needs a number that is so large")]
fn integer(options: &Options, name: &str) -> Result<Option<i64>, String> {
    let Some(value) = value_of(options, name) else { return Ok(None) };
    let invalid = || format!("the option `{name}` has to be a whole number, not {value}");
    // JSON and TOML can write it as `2.0`
    value
        .as_f64()
        .filter(|number| number.fract() == 0.0)
        .map(|number| Some(number as i64))
        .ok_or_else(invalid)
}

/// @param `choices` - The values that Prettier knows. The first one is its default.
fn choice<T: Copy>(options: &Options, name: &str, choices: &[(&str, T)]) -> Result<T, String> {
    let Some(value) = value_of(options, name) else { return Ok(choices[0].1) };
    choices.iter().find(|(choice, _)| value == choice).map(|(_, result)| *result).ok_or_else(|| {
        let names = choices.iter().map(|(choice, _)| format!("\"{choice}\"")).collect::<Vec<_>>();
        format!("the option `{name}` has to be one of {}, not {value}", names.join(", "))
    })
}

/// The errors of programs that Prettier formats and `oxc_formatter` cannot, by a part of their text.
///
/// The formatter panics for the first two. For the others, the tree lacks a part of the code or groups
/// it in another way, and a fix must not write that to the file.
const INCOMPLETE_TREES: [&str; 10] = [
    // `<a b={} />`
    "JSX attributes must only be assigned a non-empty 'expression'",
    // `type A = import(b)`, for which Prettier crashes too
    "String literal expected",
    // `accessor a?: b`, `declare accessor a` and `readonly accessor a`
    "An 'accessor' property cannot be declared optional",
    "'accessor' modifier cannot be used with 'declare'",
    "'accessor' modifier cannot be used with 'readonly'",
    // `[a: string, b: string]: c` and `[a?: string]: b`
    "An index signature must have exactly one parameter",
    "An index signature parameter cannot have a question mark",
    // `[a: string]`, which gets the type `intrinsic`
    "An index signature must have a type annotation",
    // `type A = [a: ...b[]]`
    "A labeled tuple element is declared as rest with",
    // `a ?? b || c`
    "Logical expressions and coalesce expressions cannot be mixed",
];

/// `prettier.format(source, options)`
///
/// # Returns
/// `None` if a pragma option leaves the file alone.
///
/// # Errors
/// Returns the first syntax error.
pub fn format(
    source: &str,
    mut source_type: SourceType,
    settings: &FormatSettings,
) -> Result<Option<String>, OxcDiagnostic> {
    if (settings.requires_pragma && !has_pragma(source, ["format", "prettier"]))
        || (settings.checks_ignore_pragma && has_pragma(source, ["noformat", "noprettier"]))
    {
        return Ok(None);
    }
    if js_trim(source).is_empty() {
        return Ok(Some(String::new()));
    }
    // The language decides about details, such as quotes around numbers as keys
    match settings.parser_reads_typescript {
        Some(true) if source_type.is_javascript() => {
            source_type = source_type.with_typescript(true).with_jsx(true);
        }
        Some(false) => source_type = source_type.with_javascript(true).with_jsx(true),
        _ => {}
    }
    let mut settings = settings.clone();
    if settings.keeps_line_ending {
        settings.js.line_ending = match source.split_once('\r') {
            None => LineEnding::Lf,
            Some((_, rest)) if rest.starts_with('\n') => LineEnding::Crlf,
            Some(_) => LineEnding::Cr,
        };
    }
    let options = settings.js.clone();
    let services = SessionServices {
        embedded_languages_off: !settings.formats_embedded_languages,
        dispatcher: Some(dispatcher(settings)),
        ..SessionServices::default()
    };
    let allocator = Allocator::default();
    let session = FormatSession::with_services(&allocator, InputKind::PhysicalFile, services);
    let read = || Source::from_str(source, source_type, &allocator);
    match oxc_formatter::format_with_session(&session, read(), options.clone()).result {
        Ok(formatted) => print(formatted).map(Some),
        // Prettier formats a file with errors that only `tsc` reports. Template literals stay as they
        // are here, because the formatter takes a parsed program without a session.
        Err(error) => {
            let parsed = if source_type.is_typescript() {
                // Without this option the parser stops at `f()! = a`
                let options =
                    ParseOptions { recover_like_typescript: true, ..oxc_formatter::PARSE_OPTIONS };
                read().parse_with_options(options)
            } else {
                oxc_formatter::parse_for_format(read())
            };
            let is_incomplete = |error: &OxcDiagnostic| {
                INCOMPLETE_TREES.iter().any(|part| error.message.contains(part))
            };
            if parsed.fatal_error
                || parsed.diagnostics.iter().any(is_incomplete)
                || !is_accepted_by_typescript_eslint(&parsed.diagnostics, &parsed.program)
            {
                return Err(error);
            }
            let program = allocator.alloc(parsed.program);
            print(oxc_formatter::format_program(&allocator, program, options)).map(Some)
        }
    }
}

fn print(formatted: Formatted<'_, JsFormatContext<'_>>) -> Result<String, OxcDiagnostic> {
    formatted
        .print()
        .map(Printed::into_code)
        .map_err(|error| OxcDiagnostic::error(error.to_string()))
}

/// Whether the first comment of the file holds one of these pragmas, as in `/** @format */`.
fn has_pragma(source: &str, names: [&str; 2]) -> bool {
    let source = match source.strip_prefix("#!") {
        Some(rest) => rest.split_once('\n').map_or("", |(_, rest)| rest),
        None => source,
    };
    let Some(comment) = js_trim(source)
        .strip_prefix("/*")
        .and_then(|rest| rest.split_once("*/"))
        .map(|(comment, _)| comment)
    else {
        return false;
    };
    comment.split(['\n', '\r']).any(|line| {
        let line = line.trim_start().trim_start_matches('*').trim_start();
        line.strip_prefix('@')
            .and_then(|line| line.split_whitespace().next())
            .is_some_and(|name| names.contains(&name))
    })
}

/// Formats a part in another language, for `oxc_formatter` and for the formatters of those languages.
///
/// A shorter form of the dispatcher in `apps/oxfmt`. The names are the ones that Prettier knows, which
/// a code block in Markdown can use: `getSupportInfo` lists them. `mdx`, `handlebars`, `mjml` and `lwc`
/// have no formatter here. `oxc_formatter` itself asks for `angular-html`.
fn dispatcher(settings: FormatSettings) -> FormatDispatcher {
    into_dispatcher(move |session, request| {
        let css = |variant| format_css(session, &request, &settings, variant);
        let html = |variant| format_html(session, &request, &settings, variant);
        let json = |variant| format_json(session, &request, &settings, variant);
        let js = |source_type| format_js(session, &request, &settings, source_type);
        #[rustfmt::skip]
        let formatted = match request.language {
            "css" | "postcss" | "pcss" | "wxss" => css(CssVariant::Css),
            "scss" => css(CssVariant::Scss),
            "less" | "less-css" => css(CssVariant::Less),
            "graphql" | "gql" | "graphqls" => {
                let mut options = GraphqlFormatOptions::default();
                options.apply_core(settings.core());
                options.bracket_spacing = settings.js.bracket_spacing.value().into();
                oxc_formatter_graphql::format_to_ir(session, request.text, options)
                    .map_err(Into::into)
            }
            "html" | "hta" | "htm" | "html.hl" | "inc" | "xht" => html(HtmlishVariant::Html),
            "angular" | "angular-html" | "component.html" | "xhtml" => html(HtmlishVariant::Angular),
            "vue" => html(HtmlishVariant::Vue),
            "markdown" | "md" | "pandoc" | "livemd" | "mdown" | "mdwn" | "mkd" | "mkdn" | "mkdown"
            | "ronn" | "scd" | "workbook" => format_markdown(session, &request, &settings),
            "json.stringify" | "geojson" | "jsonl" | "sarif" | "topojson" | "importmap" => {
                json(JsonVariant::JsonStringify)
            }
            "json" | "4DForm" | "4DProject" | "avsc" | "gltf" | "har" | "ice" | "JSON-tmLanguage"
            | "json.example" | "mcmeta" | "slnlaunch" | "tact" | "tfstate" | "tfstate.backup"
            | "webapp" | "webmanifest" | "yy" | "yyp" => json(JsonVariant::Json),
            "json with comments" | "jsonc" | "code-snippets" | "code-workspace" | "hujson"
            | "sublime-build" | "sublime-color-scheme" | "sublime-commands"
            | "sublime-completions" | "sublime-keymap" | "sublime-macro" | "sublime-menu"
            | "sublime-mousemap" | "sublime-project" | "sublime-settings" | "sublime-theme"
            | "sublime-workspace" | "sublime_metrics" | "sublime_session" => {
                json(JsonVariant::Jsonc)
            }
            "json5" => json(JsonVariant::Json5),
            "yaml" | "yml" | "mir" | "reek" | "rviz" | "sublime-syntax" | "syntax"
            | "yaml-tmlanguage" | "yaml.sed" | "yml.mysql" => {
                format_yaml(session, &request, &settings)
            }
            "javascript" | "js" | "node" | "_js" | "bones" | "cjs" | "es" | "es6" | "gs" | "jake"
            | "jsb" | "jscad" | "jsfl" | "jslib" | "jsm" | "jspre" | "jss" | "mjs" | "njs" | "pac"
            | "sjs" | "ssjs" | "xsjs" | "xsjslib" | "start.frag" | "end.frag" | "wxs" | "jsx" => {
                js(SourceType::unambiguous().with_jsx(true))
            }
            "typescript" | "ts" | "cts" | "mts" => js(SourceType::ts()),
            "tsx" | "typescriptreact" | "flow" | "js.flow" => js(SourceType::tsx()),
            _ => return Ok(DispatchResponse::PreserveOriginal),
        };
        Ok(match formatted {
            Ok(formatted) => DispatchResponse::Formatted(formatted),
            Err(EmbeddedError::Syntax(error)) => DispatchResponse::SyntaxError(error),
            // Prettier leaves a part alone that it cannot format
            Err(EmbeddedError::Unformattable(_)) => DispatchResponse::PreserveOriginal,
        })
    })
}

/// Gives a closure the signature of a `FormatDispatcher`, which Rust does not infer by itself.
fn into_dispatcher<F>(dispatch: F) -> FormatDispatcher
where
    F: for<'a, 'r> Fn(
            &FormatSession<'a>,
            DispatchRequest<'a, 'r>,
        ) -> Result<DispatchResponse<'a>, String>
        + Send
        + Sync
        + 'static,
{
    Arc::new(dispatch)
}

type EmbeddedPart<'a> = Result<EmbeddedIr<'a>, EmbeddedError>;

fn format_css<'a>(
    session: &FormatSession<'a>,
    request: &DispatchRequest<'a, '_>,
    settings: &FormatSettings,
    variant: CssVariant,
) -> EmbeddedPart<'a> {
    let (variant, embedded_in) = if request.parent_context_as::<CssInJsTemplate>().is_some() {
        // Prettier reads the CSS of a template literal as SCSS
        let template = CssEmbeddedIn::CssInJsTemplate(CssInJsTemplate::PLACEHOLDER);
        (CssVariant::Scss, Some(template))
    } else {
        (variant, None)
    };
    let mut options = CssFormatOptions { variant, ..CssFormatOptions::default() };
    options.apply_core(settings.core());
    if settings.uses_single_quotes() {
        options.quote_style = oxc_formatter_css::QuoteStyle::Single;
    }
    options.trailing_commas = if settings.js.trailing_commas.is_none() {
        oxc_formatter_css::TrailingCommas::Never
    } else {
        oxc_formatter_css::TrailingCommas::Always
    };
    oxc_formatter_css::format_to_ir(session, request.text, options, embedded_in).map_err(Into::into)
}

fn format_html<'a>(
    session: &FormatSession<'a>,
    request: &DispatchRequest<'a, '_>,
    settings: &FormatSettings,
    variant: HtmlishVariant,
) -> EmbeddedPart<'a> {
    let embedded_in = if let Some(template) = request.parent_context_as::<HtmlInJsTemplate>() {
        HtmlishEmbeddedIn {
            indent_multiple_roots: template.indent_multiple_roots,
            placeholder: Some(HtmlInJsTemplate::PLACEHOLDER),
        }
    } else if let Some(&parent) = request.parent_context_as::<HtmlishEmbeddedIn>() {
        // A `<script type="text/html">` has the placeholders of its parent
        HtmlishEmbeddedIn { indent_multiple_roots: false, ..parent }
    } else {
        HtmlishEmbeddedIn::default()
    };
    let mut options = HtmlishFormatOptions {
        variant,
        whitespace_sensitivity: settings.whitespace_sensitivity,
        bracket_same_line: settings.html_bracket_same_line,
        single_attribute_per_line: settings.js.single_attribute_per_line,
        ..HtmlishFormatOptions::default()
    };
    options.apply_core(settings.core());
    oxc_formatter_htmlish::format_to_ir(session, request.text, options, Some(embedded_in))
        .map_err(Into::into)
}

fn format_markdown<'a>(
    session: &FormatSession<'a>,
    request: &DispatchRequest<'a, '_>,
    settings: &FormatSettings,
) -> EmbeddedPart<'a> {
    let in_js_template = request.parent_context_as::<MarkdownInJsTemplate>().is_some()
        || request
            .parent_context_as::<XxxInMarkdownCodeBlock>()
            .is_some_and(|parent| parent.in_js_template);
    let mut options = MarkdownFormatOptions::default();
    options.apply_core(settings.core());
    options.prose_wrap = settings.prose_wrap;
    if settings.uses_single_quotes() {
        options.quote_style = oxc_formatter_markdown::QuoteStyle::Single;
    }
    oxc_formatter_markdown::format_to_ir(session, request.text, options, in_js_template)
        .map_err(Into::into)
}

fn format_json<'a>(
    session: &FormatSession<'a>,
    request: &DispatchRequest<'a, '_>,
    settings: &FormatSettings,
    variant: JsonVariant,
) -> EmbeddedPart<'a> {
    use oxc_formatter_json::{ObjectWrap, QuoteProperties, QuoteStyle, TrailingCommas};
    let mut options = JsonFormatOptions { variant, ..JsonFormatOptions::default() };
    options.apply_core(settings.core());
    options.bracket_spacing = settings.js.bracket_spacing.value().into();
    options.trailing_commas = if settings.js.trailing_commas.is_none() {
        TrailingCommas::Never
    } else {
        TrailingCommas::Always
    };
    options.object_wrap = match settings.js.object_wrap {
        oxc_formatter::ObjectWrap::Preserve => ObjectWrap::Preserve,
        oxc_formatter::ObjectWrap::Collapse => ObjectWrap::Collapse,
    };
    options.quote_style =
        if settings.uses_single_quotes() { QuoteStyle::Single } else { QuoteStyle::Double };
    options.quote_properties = match settings.js.quote_properties {
        oxc_formatter::QuoteProperties::AsNeeded => QuoteProperties::AsNeeded,
        oxc_formatter::QuoteProperties::Consistent => QuoteProperties::Consistent,
        oxc_formatter::QuoteProperties::Preserve => QuoteProperties::Preserve,
    };
    oxc_formatter_json::format_to_ir(session, request.text, options).map_err(Into::into)
}

fn format_yaml<'a>(
    session: &FormatSession<'a>,
    request: &DispatchRequest<'a, '_>,
    settings: &FormatSettings,
) -> EmbeddedPart<'a> {
    use oxc_formatter_yaml::{ProseWrap, QuoteStyle, TrailingCommas};
    let mut options = YamlFormatOptions::default();
    options.apply_core(settings.core());
    options.bracket_spacing = settings.js.bracket_spacing.value().into();
    options.prose_wrap = match settings.prose_wrap {
        oxc_formatter_markdown::ProseWrap::Preserve => ProseWrap::Preserve,
        oxc_formatter_markdown::ProseWrap::Always => ProseWrap::Always,
        oxc_formatter_markdown::ProseWrap::Never => ProseWrap::Never,
    };
    options.quote_style =
        if settings.uses_single_quotes() { QuoteStyle::Single } else { QuoteStyle::Double };
    options.trailing_commas = if settings.js.trailing_commas.is_none() {
        TrailingCommas::Never
    } else {
        TrailingCommas::Always
    };
    oxc_formatter_yaml::format_to_ir(session, request.text, options).map_err(Into::into)
}

/// JavaScript in HTML or Markdown that is in a template literal itself.
fn format_js<'a>(
    session: &FormatSession<'a>,
    request: &DispatchRequest<'a, '_>,
    settings: &FormatSettings,
    source_type: SourceType,
) -> EmbeddedPart<'a> {
    let is_module = request.parent_context_as::<JsAsModule>().is_some();
    let source_type = if is_module && source_type.is_unambiguous() {
        source_type.with_module(true)
    } else {
        source_type
    };
    let (root, embedded_in) =
        if let Some(&part) = request.parent_context_as::<JsInAngularTemplate>() {
            js_in_angular(part)
        } else if let Some(&part) = request.parent_context_as::<JsInVueTemplate>() {
            js_in_vue(part)
        } else {
            let semicolons = if request.parent_context_as::<XxxInMarkdownCodeBlock>().is_some() {
                ProgramSemicolons::LoneJsxOmitted
            } else {
                ProgramSemicolons::AsOptions
            };
            (JsRoot::Program { semicolons, layout: ProgramLayout::Bare }, JsEmbeddedIn::default())
        };
    oxc_formatter::format_to_ir(
        session,
        request.text,
        source_type,
        settings.js.clone(),
        root,
        embedded_in,
        request.preformatted,
    )
}

/// An expression in the template of another language.
fn expression(layout: ExpressionLayout) -> ExpressionRoot {
    ExpressionRoot {
        layout,
        tailwind_classes: false,
        ends_at_double_brace: false,
        reads_as_statements: false,
        sequence: HostSequence::Code,
        in_jsx_braces: false,
        regex_start_in_parens: false,
        host_suffix: 0,
    }
}

/// An expression in the `template` of an Angular component.
fn js_in_angular(part: JsInAngularTemplate) -> (JsRoot, JsEmbeddedIn) {
    let root = match part {
        JsInAngularTemplate::Interpolation | JsInAngularTemplate::ValueInterpolation => {
            ExpressionRoot { ends_at_double_brace: true, ..expression(ExpressionLayout::Bare) }
        }
        JsInAngularTemplate::Binding { .. } => ExpressionRoot {
            host_suffix: part.suffix_len(),
            ..expression(ExpressionLayout::Hug { literals: true })
        },
        JsInAngularTemplate::AttributePiece { .. } | JsInAngularTemplate::BlockPiece => {
            expression(ExpressionLayout::Bare)
        }
    };
    let embedded_in = JsEmbeddedIn {
        html_attribute_quote: part.in_html_attribute().then_some(QuoteStyle::Double),
        // Angular has its own grammar for expressions, with pipes and without a trailing comma
        template_expressions_only: true,
        pipes: true,
        ..JsEmbeddedIn::default()
    };
    (JsRoot::Expression(root), embedded_in)
}

/// A part of the `<template>` of a Vue file, which is a code block in Markdown.
///
/// Oxfmt sets more options here, to keep code as it is that Prettier changes the meaning of.
fn js_in_vue(part: JsInVueTemplate) -> (JsRoot, JsEmbeddedIn) {
    let root = match part {
        JsInVueTemplate::Interpolation => JsRoot::Expression(ExpressionRoot {
            ends_at_double_brace: true,
            ..expression(ExpressionLayout::Bare)
        }),
        JsInVueTemplate::Binding { .. } => {
            JsRoot::Expression(expression(ExpressionLayout::Hug { literals: true }))
        }
        JsInVueTemplate::Expression { .. } | JsInVueTemplate::HandlerExpression => {
            JsRoot::Expression(expression(ExpressionLayout::Hug { literals: false }))
        }
        JsInVueTemplate::ForSource => JsRoot::Expression(expression(ExpressionLayout::Group)),
        JsInVueTemplate::Handler => JsRoot::Program {
            semicolons: ProgramSemicolons::MarksStatements,
            layout: ProgramLayout::Indented,
        },
        JsInVueTemplate::ForAlias => JsRoot::FunctionParams { parens: ParamsParens::WhenMany },
        JsInVueTemplate::SlotProps => JsRoot::FunctionParams { parens: ParamsParens::Never },
        JsInVueTemplate::ScriptGeneric => JsRoot::TypeParameters,
    };
    let embedded_in = JsEmbeddedIn {
        html_attribute_quote: (part != JsInVueTemplate::Interpolation)
            .then_some(QuoteStyle::Double),
        ..JsEmbeddedIn::default()
    };
    (root, embedded_in)
}

#[cfg(test)]
mod test {
    use oxc_span::SourceType;

    use super::{FormatSettings, format};

    #[test]
    fn test() {
        crate::eslint_parity::port_cases::test("prettier_format");
    }

    /// No case can hold these, because Prettier formats them. See `not-supported.jsonl`.
    #[test]
    fn leaves_incomplete_trees_alone() {
        let settings = FormatSettings::new(&serde_json::Map::new()).unwrap();
        for source in [
            "const a = <b c={} />;",
            "class A { accessor b?: c }",
            "class A { readonly accessor b }",
            "class A { declare accessor b }",
            "type A = { [a: string, b: string]: c };",
            "type A = { [a?: string]: b };",
            "type A = { [a: string] };",
            "type A = { [] };",
            "type A = [a: ...b[]];",
            "a ?? b || c;",
        ] {
            assert!(format(source, SourceType::tsx(), &settings).is_err(), "{source}");
        }
    }
}
