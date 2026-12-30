use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::nextjs::{
        element_name, find_attribute, first_import_before, string_value,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoUnwantedPolyfillio;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows loading features from Polyfill.io that Next.js already ships.
    ///
    /// ### Why is this bad?
    ///
    /// The page loads the same code twice.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <script src="https://polyfill.io/v3/polyfill.min.js?features=Array.from" />
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <script src="https://polyfill.io/v3/polyfill.min.js?features=IntersectionObserver" />
    /// ```
    NoUnwantedPolyfillio,
    nextjs,
    correctness,
    version = "1.100.0",
    short_description = "Disallow duplicate polyfills from Polyfill.io.",
);

const PREFIXES: [&str; 5] = [
    "https://cdn.polyfill.io/v2/",
    "https://polyfill.io/v3/",
    "https://polyfill-fastly.net/",
    "https://polyfill-fastly.io/",
    "https://cdnjs.cloudflare.com/polyfill/",
];

/// What Next.js ships, as in the original.
const POLYFILLED: [&str; 64] = [
    "Array.prototype.@@iterator",
    "Array.prototype.at",
    "Array.prototype.copyWithin",
    "Array.prototype.fill",
    "Array.prototype.find",
    "Array.prototype.findIndex",
    "Array.prototype.flatMap",
    "Array.prototype.flat",
    "Array.from",
    "Array.prototype.includes",
    "Array.of",
    "Function.prototype.name",
    "fetch",
    "Map",
    "Number.EPSILON",
    "Number.Epsilon",
    "Number.isFinite",
    "Number.isNaN",
    "Number.isInteger",
    "Number.isSafeInteger",
    "Number.MAX_SAFE_INTEGER",
    "Number.MIN_SAFE_INTEGER",
    "Number.parseFloat",
    "Number.parseInt",
    "Object.assign",
    "Object.entries",
    "Object.fromEntries",
    "Object.getOwnPropertyDescriptor",
    "Object.getOwnPropertyDescriptors",
    "Object.hasOwn",
    "Object.is",
    "Object.keys",
    "Object.values",
    "Reflect",
    "Set",
    "Symbol",
    "Symbol.asyncIterator",
    "String.prototype.codePointAt",
    "String.prototype.endsWith",
    "String.fromCodePoint",
    "String.prototype.includes",
    "String.prototype.@@iterator",
    "String.prototype.padEnd",
    "String.prototype.padStart",
    "String.prototype.repeat",
    "String.raw",
    "String.prototype.startsWith",
    "String.prototype.trimEnd",
    "String.prototype.trimStart",
    "URL",
    "URL.prototype.toJSON",
    "URLSearchParams",
    "WeakMap",
    "WeakSet",
    "Promise",
    "Promise.prototype.finally",
    "es2015",
    "es2016",
    "es2017",
    "es2018",
    "es2019",
    "es5",
    "es6",
    "es7",
];

impl Rule for NoUnwantedPolyfillio {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXOpeningElement(element) = node.kind() else { return };
        let Some(source) = find_attribute(element, "src").and_then(|src| string_value(src, ctx))
        else {
            return;
        };
        if !PREFIXES.iter().any(|prefix| source.starts_with(prefix)) {
            return;
        }
        let name = element_name(&element.name);
        // Also the element named after the default export of `next/script`
        if name != Some("script")
            && (name.is_none()
                || name
                    != first_import_before(
                        ctx.nodes().program(),
                        "next/script",
                        element.span.start,
                    ))
        {
            return;
        }
        let Ok(url) = url::Url::parse(&source) else { return };
        let Some((_, features)) = url.query_pairs().find(|(key, _)| key == "features") else {
            return;
        };
        let unwanted: Vec<&str> =
            features.split(',').filter(|feature| POLYFILLED.contains(feature)).collect();
        if unwanted.is_empty() {
            return;
        }
        ctx.diagnostic(
            OxcDiagnostic::warn(format!(
                "No duplicate polyfills from Polyfill.io are allowed. {} {} already shipped with Next.js. See: https://nextjs.org/docs/messages/no-unwanted-polyfillio",
                unwanted.join(", "),
                if unwanted.len() > 1 { "are" } else { "is" }
            ))
            .with_label(element.span),
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUnwantedPolyfillio>();
}
