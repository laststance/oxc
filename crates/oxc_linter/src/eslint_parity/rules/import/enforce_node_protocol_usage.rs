use schemars::JsonSchema;
use serde::Deserialize;

use nodejs_built_in_modules::is_nodejs_builtin_module;
use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        import::Original, import_file::ImportContext, import_requests::RequestKind,
    },
    rule::Rule,
};

/// The option has no default, so a rule without one reports nothing.
#[derive(Debug, Default, Clone)]
pub struct EnforceNodeProtocolUsage(Option<Mode>);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Mode {
    /// Require `node:fs`.
    Always,
    /// Require `fs`.
    Never,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires the `node:` prefix for modules of Node.js, or disallows it.
    ///
    /// ### Why is this bad?
    ///
    /// Without the prefix, `import fs from "fs"` could also mean an npm package. A code base that
    /// writes it both ways is harder to search.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule with the option `"always"`:
    /// ```js
    /// import fs from "fs";
    /// ```
    ///
    /// Examples of **correct** code for this rule with the option `"always"`:
    /// ```js
    /// import fs from "node:fs";
    /// ```
    EnforceNodeProtocolUsage,
    import,
    style,
    fix,
    config = Mode,
    version = "1.100.0",
    short_description = "Require or disallow the `node:` prefix for modules of Node.js.",
);

impl Rule for EnforceNodeProtocolUsage {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        if value.is_null() {
            return Ok(Self(None));
        }
        serde_json::from_value::<serde_json::Value>(value)
            .and_then(|options| {
                serde_json::from_value(options.get(0).cloned().unwrap_or(serde_json::Value::Null))
            })
            .map(|mode| Self(Some(mode)))
    }

    fn run_once(&self, ctx: &LintContext) {
        let Some(mode) = self.0 else { return };
        let imports = ImportContext::new(ctx, Original::Import);
        let version = imports.settings.node_version.as_deref();
        for request in imports.requests() {
            let is_checked = match request.kind {
                RequestKind::Import | RequestKind::ExportNamed | RequestKind::ImportCall => true,
                RequestKind::Require => {
                    // `require?.("fs")` is left alone
                    matches!(ctx.nodes().kind(request.node), AstKind::CallExpression(call) if !call.optional)
                }
                _ => false,
            };
            if !is_checked {
                continue;
            }
            // The text starts after the quote
            let start = request.source.start + 1;
            let name = request.specifier;
            match mode {
                Mode::Always => {
                    if name.starts_with("node:")
                        || !is_core_module(name, version)
                        || !is_core_module(&format!("node:{name}"), version)
                    {
                        continue;
                    }
                    ctx.diagnostic_with_fix(
                        OxcDiagnostic::warn(format!("Prefer `node:{name}` over `{name}`."))
                            .with_label(request.source),
                        |fixer| fixer.insert_text_before_range(Span::empty(start), "node:"),
                    );
                }
                Mode::Never => {
                    let Some(name) = name.strip_prefix("node:") else { continue };
                    if !is_core_module(name, version) {
                        continue;
                    }
                    ctx.diagnostic_with_fix(
                        OxcDiagnostic::warn(format!("Prefer `{name}` over `node:{name}`."))
                            .with_label(request.source),
                        |fixer| fixer.delete_range(Span::new(start, start + 5)),
                    );
                }
            }
        }
    }
}

/// Whether a version of Node.js has the module. Without a version, a current one counts.
fn is_core_module(name: &str, version: Option<&str>) -> bool {
    let Some(version) = version.filter(|version| !version.is_empty()) else {
        return is_nodejs_builtin_module(name);
    };
    CORE_MODULES
        .iter()
        .find(|(_, names)| names.contains(&name))
        .is_some_and(|(ranges, _)| ranges.iter().any(|range| is_in_range(version, range)))
}

/// Checks a range such as `>= 14.18 && < 15`. An empty one means every version.
fn is_in_range(version: &str, range: &str) -> bool {
    let numbers = |text: &str| -> [u32; 3] {
        let mut parts = text.split('.').map(|part| {
            part.split(|char: char| !char.is_ascii_digit())
                .next()
                .unwrap_or_default()
                .parse()
                .unwrap_or(0)
        });
        std::array::from_fn(|_| parts.next().unwrap_or(0))
    };
    let version = numbers(version);
    range.split(" && ").filter(|part| !part.is_empty()).all(|part| match part.split_once(' ') {
        Some(("<", limit)) => version < numbers(limit),
        Some((_, limit)) => version >= numbers(limit),
        None => false,
    })
}

/// Which versions of Node.js have which module, from the npm package `is-core-module` 2.19.0.
const CORE_MODULES: &[(&[&str], &[&str])] = &[
    (
        &[""],
        &[
            "assert",
            "buffer",
            "child_process",
            "console",
            "constants",
            "crypto",
            "dgram",
            "dns",
            "events",
            "fs",
            "http",
            "https",
            "module",
            "net",
            "os",
            "path",
            "querystring",
            "readline",
            "repl",
            "stream",
            "string_decoder",
            "timers",
            "tls",
            "tty",
            "url",
            "util",
            "vm",
        ],
    ),
    (
        &[">= 14.18 && < 15", ">= 16"],
        &[
            "node:assert",
            "node:async_hooks",
            "node:buffer",
            "node:child_process",
            "node:cluster",
            "node:console",
            "node:constants",
            "node:crypto",
            "node:dgram",
            "node:diagnostics_channel",
            "node:dns",
            "node:domain",
            "node:events",
            "node:fs",
            "node:fs/promises",
            "node:_http_agent",
            "node:_http_client",
            "node:_http_common",
            "node:_http_incoming",
            "node:_http_outgoing",
            "node:_http_server",
            "node:http",
            "node:http2",
            "node:https",
            "node:inspector",
            "node:module",
            "node:net",
            "node:os",
            "node:path",
            "node:perf_hooks",
            "node:process",
            "node:punycode",
            "node:querystring",
            "node:readline",
            "node:repl",
            "node:stream",
            "node:string_decoder",
            "node:sys",
            "node:timers",
            "node:tls",
            "node:trace_events",
            "node:tty",
            "node:url",
            "node:util",
            "node:v8",
            "node:vm",
            "node:worker_threads",
            "node:zlib",
        ],
    ),
    (&[">= 15"], &["assert/strict", "dns/promises", "stream/promises", "timers/promises"]),
    (
        &[">= 16"],
        &[
            "node:assert/strict",
            "node:dns/promises",
            "node:path/posix",
            "node:path/win32",
            "node:stream/promises",
            "node:timers/promises",
            "node:util/types",
        ],
    ),
    (&[">= 8"], &["async_hooks", "inspector"]),
    (&[">= 0.5 && < 0.9.7"], &["buffer_ieee754"]),
    (&[">= 0.5"], &["cluster", "punycode", "zlib"]),
    (&[">= 1 && < 8"], &["_debug_agent"]),
    (&["< 8"], &["_debugger", "_linklist"]),
    (&[">= 14.17 && < 15", ">= 15.1"], &["diagnostics_channel"]),
    (&[">= 0.7.12"], &["domain"]),
    (&[">= 26.9"], &["node:ffi"]),
    (&["< 6"], &["freelist"]),
    (&[">= 10 && < 10.1", ">= 14"], &["fs/promises"]),
    (
        &[">= 0.11.1"],
        &[
            "_http_agent",
            "_http_client",
            "_http_common",
            "_http_incoming",
            "_http_outgoing",
            "_http_server",
        ],
    ),
    (&[">= 8.8"], &["http2"]),
    (&[">= 19"], &["inspector/promises", "node:inspector/promises"]),
    (&[">= 27.0.0-alpha.0"], &["net/promises"]),
    (&[">= 27"], &["node:net/promises", "node:vfs"]),
    (
        &[">= 7.6 && < 12"],
        &[
            "node-inspect/lib/_inspect",
            "node-inspect/lib/internal/inspect_client",
            "node-inspect/lib/internal/inspect_repl",
        ],
    ),
    (&[">= 15.3"], &["path/posix", "path/win32", "util/types"]),
    (&[">= 8.5"], &["perf_hooks"]),
    (&[">= 1"], &["process", "v8"]),
    (&[">= 17"], &["readline/promises", "node:readline/promises"]),
    (&[">= 20.12 && < 21", ">= 21.7"], &["node:sea"]),
    (&[">= 0.11.5 && < 3"], &["smalloc"]),
    (&[">= 22.13 && < 23", ">= 23.4"], &["node:sqlite"]),
    (
        &[">= 0.9.4 && < 26"],
        &[
            "_stream_duplex",
            "_stream_transform",
            "_stream_passthrough",
            "_stream_readable",
            "_stream_writable",
        ],
    ),
    (
        &[">= 14.18 && < 15", ">= 16 && < 26"],
        &[
            "node:_stream_duplex",
            "node:_stream_transform",
            "node:_stream_wrap",
            "node:_stream_passthrough",
            "node:_stream_readable",
            "node:_stream_writable",
        ],
    ),
    (&[">= 1.4.1 && < 26"], &["_stream_wrap"]),
    (&[">= 16.7"], &["stream/consumers", "node:stream/consumers"]),
    (&[">= 16.5"], &["stream/web", "node:stream/web"]),
    (&[">= 0.4 && < 0.7", ">= 0.8"], &["sys"]),
    (&[">= 19.9 && < 20.2"], &["test/reporters"]),
    (&[">= 18.17 && < 19", ">= 19.9", ">= 20"], &["node:test/reporters"]),
    (&[">= 22.3 && < 22.7"], &["test/mock_loader", "node:test/mock_loader"]),
    (&[">= 16.17 && < 17", ">= 18"], &["node:test"]),
    (&[">= 0.11.13 && < 27"], &["_tls_common"]),
    (&[">= 14.18 && < 15", ">= 16 && < 27"], &["node:_tls_common", "node:_tls_wrap"]),
    (&[">= 0.11.3 && < 10"], &["_tls_legacy"]),
    (&[">= 0.11.3 && < 27"], &["_tls_wrap"]),
    (&[">= 10"], &["trace_events"]),
    (&[">= 10 && < 12"], &["v8/tools/arguments"]),
    (
        &[">= 4.4 && < 5", ">= 5.2 && < 12"],
        &[
            "v8/tools/codemap",
            "v8/tools/consarray",
            "v8/tools/csvparser",
            "v8/tools/logreader",
            "v8/tools/profile_view",
            "v8/tools/splaytree",
        ],
    ),
    (&[">= 13.4 && < 13.5", ">= 18.17 && < 19", ">= 20"], &["wasi"]),
    (&[">= 18.17 && < 19", ">= 20"], &["node:wasi"]),
    (&[">= 11.7"], &["worker_threads"]),
];

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<EnforceNodeProtocolUsage>();
}
