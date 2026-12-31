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
    MarkdownInJsTemplate, ObjectWrap, OperatorPosition, ProgramLayout, ProgramSemicolons,
    QuoteProperties, QuoteStyle, Semicolons, TrailingCommas,
};
use oxc_formatter_core::{
    CoreFormatOptions, DispatchRequest, DispatchResponse, EmbeddedError, EmbeddedIr,
    FormatDispatcher, FormatOptions, FormatSession, Formatted, IndentStyle, IndentWidth, InputKind,
    LineEnding, LineWidth, Printed, SessionServices,
};
use oxc_formatter_css::{CssEmbeddedIn, CssFormatOptions, CssVariant};
use oxc_formatter_graphql::GraphqlFormatOptions;
use oxc_formatter_htmlish::{
    CssInHtmlStyleAttribute, HtmlishEmbeddedIn, HtmlishFormatOptions, HtmlishVariant, JsAsModule,
    JsInAngularTemplate, JsInHtmlEventHandler, WhitespaceSensitivity,
};
use oxc_formatter_json::{JsonFormatOptions, JsonVariant};
use oxc_formatter_markdown::{MarkdownFormatOptions, ProseWrap, XxxInMarkdownCodeBlock};
use oxc_formatter_toml::TomlFormatOptions;
use oxc_formatter_yaml::YamlFormatOptions;
use oxc_parser::Source;
use oxc_span::SourceType;

use super::{js_text::js_trim, prettier_config::Options};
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

/// The parsers of Prettier for JavaScript, and the ones that read TypeScript.
const JAVASCRIPT_PARSERS: [&str; 8] =
    ["babel", "acorn", "espree", "meriyah", "babel-flow", "flow", "oxc", "hermes"];
const TYPESCRIPT_PARSERS: [&str; 3] = ["typescript", "babel-ts", "oxc-ts"];

/// Prettier's options with their values checked.
#[derive(Debug, Clone)]
pub struct FormatSettings {
    js: JsFormatOptions,
    /// `endOfLine: "auto"` takes the first line ending of the file.
    keeps_line_ending: bool,
    whitespace_sensitivity: WhitespaceSensitivity,
    prose_wrap: ProseWrap,
    formats_embedded_languages: bool,
    /// Whether the `parser` option names a parser for TypeScript.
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
        let parser_reads_typescript = match options.get("parser").filter(|it| !it.is_null()) {
            None => None,
            Some(Value::String(name)) if TYPESCRIPT_PARSERS.contains(&&**name) => Some(true),
            Some(Value::String(name)) if JAVASCRIPT_PARSERS.contains(&&**name) => Some(false),
            Some(name) => {
                return Err(format!("the parser {name} does not read JavaScript or TypeScript"));
            }
        };

        let quotes = |is_single| if is_single { QuoteStyle::Single } else { QuoteStyle::Double };
        let mut js = JsFormatOptions {
            quote_style: quotes(flag(options, "singleQuote")? == Some(true)),
            jsx_quote_style: quotes(flag(options, "jsxSingleQuote")? == Some(true)),
            bracket_spacing: BracketSpacing::from(flag(options, "bracketSpacing")? != Some(false)),
            // The second name is the one that Prettier 2.4 replaced, and it still works
            bracket_same_line: flag(options, "bracketSameLine")? == Some(true)
                || flag(options, "jsxBracketSameLine")? == Some(true),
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
            indent_width: u8::try_from(tab_width)
                .ok()
                .and_then(|width| IndentWidth::try_from(width).ok())
                .ok_or_else(|| {
                    format!("a `tabWidth` over {} is not supported", IndentWidth::MAX)
                })?,
            line_width: u16::try_from(print_width)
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
    for plugin in options.get("plugins").and_then(Value::as_array).into_iter().flatten() {
        let name = plugin.as_str().unwrap_or_default();
        if !PLUGINS_FOR_OTHER_LANGUAGES.contains(&name) {
            return Err(format!(
                "the Prettier plugin `{name}` is JavaScript, which Oxlint does not run"
            ));
        }
    }
    Ok(())
}

/// A set option. Prettier takes `null` for one that is not set.
fn value_of<'o>(options: &'o Options, name: &str) -> Option<&'o Value> {
    options.get(name).filter(|value| !value.is_null())
}

fn flag(options: &Options, name: &str) -> Result<Option<bool>, String> {
    let Some(value) = value_of(options, name) else { return Ok(None) };
    let invalid = || format!("the option `{name}` has to be true or false, not {value}");
    value.as_bool().map(Some).ok_or_else(invalid)
}

fn integer(options: &Options, name: &str) -> Result<Option<u64>, String> {
    let Some(value) = value_of(options, name) else { return Ok(None) };
    let invalid = || format!("the option `{name}` has to be a whole number, not {value}");
    value.as_u64().map(Some).ok_or_else(invalid)
}

/// @param `choices` - The values that Prettier knows. The first one is its default.
fn choice<T: Copy>(options: &Options, name: &str, choices: &[(&str, T)]) -> Result<T, String> {
    let Some(value) = value_of(options, name) else { return Ok(choices[0].1) };
    choices.iter().find(|(choice, _)| value == choice).map(|(_, result)| *result).ok_or_else(|| {
        let names = choices.iter().map(|(choice, _)| format!("\"{choice}\"")).collect::<Vec<_>>();
        format!("the option `{name}` has to be one of {}, not {value}", names.join(", "))
    })
}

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
        Some(false) if source_type.is_typescript() => {
            source_type = source_type.with_javascript(true).with_jsx(true);
        }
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
            let parsed = oxc_formatter::parse_for_format(read());
            // The formatter panics on `<a b={} />` and `type A = import(b)`, which have these errors.
            // Prettier formats the first and crashes on the second
            let would_panic = parsed
                .diagnostics
                .iter()
                .any(|error| matches!(error.code.number.as_deref(), Some("17000" | "1141")));
            if parsed.fatal_error
                || would_panic
                || !is_accepted_by_typescript_eslint(&parsed.diagnostics, &parsed.program)
            {
                return Err(error);
            }
            let program = allocator.alloc(parsed.program);
            let formatted = print(oxc_formatter::format_program(&allocator, program, options))?;
            // The tree of such a file can lack a part of the code, and a fix must not delete that
            if has_same_words(source, &formatted) { Ok(Some(formatted)) } else { Err(error) }
        }
    }
}

fn print(formatted: Formatted<'_, JsFormatContext<'_>>) -> Result<String, OxcDiagnostic> {
    formatted
        .print()
        .map(Printed::into_code)
        .map_err(|error| OxcDiagnostic::error(error.to_string()))
}

/// Whether both texts hold the same letters and digits in the same order.
fn has_same_words(first: &str, second: &str) -> bool {
    let words = |text: &str| {
        text.chars()
            .filter(|char| char.is_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect::<String>()
    };
    words(first) == words(second)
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
/// A shorter form of the dispatcher in `apps/oxfmt`. Vue, Astro and Svelte are left out, because no
/// template literal holds them.
fn dispatcher(settings: FormatSettings) -> FormatDispatcher {
    into_dispatcher(move |session, request| {
        let formatted = match request.language {
            "css" | "postcss" => format_css(session, &request, &settings, CssVariant::Css),
            "scss" => format_css(session, &request, &settings, CssVariant::Scss),
            "less" => format_css(session, &request, &settings, CssVariant::Less),
            "graphql" | "gql" => {
                let mut options = GraphqlFormatOptions::default();
                options.apply_core(settings.core());
                options.bracket_spacing = settings.js.bracket_spacing.value().into();
                oxc_formatter_graphql::format_to_ir(session, request.text, options)
                    .map_err(Into::into)
            }
            "html" => format_html(session, &request, &settings, HtmlishVariant::Html),
            "angular" | "angular-html" => {
                format_html(session, &request, &settings, HtmlishVariant::Angular)
            }
            "markdown" | "md" => format_markdown(session, &request, &settings),
            "json" => format_json(session, &request, &settings, JsonVariant::Json),
            "jsonc" => format_json(session, &request, &settings, JsonVariant::Jsonc),
            "json5" => format_json(session, &request, &settings, JsonVariant::Json5),
            "yaml" | "yml" => format_yaml(session, &request, &settings),
            "toml" => {
                let mut options = TomlFormatOptions::default();
                options.apply_core(settings.core());
                oxc_formatter_toml::format_to_ir(session, request.text, options).map_err(Into::into)
            }
            "typescript" => format_js(session, &request, &settings, SourceType::ts()),
            "javascript" => format_js(session, &request, &settings, SourceType::unambiguous()),
            extension => match SourceType::from_extension(extension) {
                Ok(source_type) => format_js(session, &request, &settings, source_type),
                Err(_) => return Ok(DispatchResponse::PreserveOriginal),
            },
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
    } else if request.parent_context_as::<CssInHtmlStyleAttribute>().is_some() {
        (variant, Some(CssEmbeddedIn::HtmlStyleAttribute))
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
        bracket_same_line: settings.js.bracket_same_line,
        single_attribute_per_line: settings.js.single_attribute_per_line,
        jsx_single_quote: settings.js.jsx_quote_style == QuoteStyle::Single,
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
        } else if let Some(handler) = request.parent_context_as::<JsInHtmlEventHandler>() {
            let quote = if handler.single_quoted { QuoteStyle::Single } else { QuoteStyle::Double };
            (
                JsRoot::Program {
                    semicolons: ProgramSemicolons::LoneExpressionOmitted,
                    layout: ProgramLayout::Indented,
                },
                JsEmbeddedIn { html_attribute_quote: Some(quote), ..JsEmbeddedIn::default() },
            )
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

/// An expression in the `template` of an Angular component.
fn js_in_angular(part: JsInAngularTemplate) -> (JsRoot, JsEmbeddedIn) {
    let expression = |layout| ExpressionRoot {
        layout,
        tailwind_classes: false,
        ends_at_double_brace: false,
        reads_as_statements: false,
        sequence: HostSequence::Code,
        in_jsx_braces: false,
        regex_start_in_parens: false,
        host_suffix: 0,
    };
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
