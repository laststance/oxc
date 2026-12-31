use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::AstKind;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;

use crate::{
    context::LintContext,
    eslint_parity::utils::typescript_extends::check_init_declarations,
    rule::{Rule, TupleRuleConfig},
};

#[derive(Debug, Default, Clone)]
pub struct InitDeclarations(Box<Config>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default)]
struct Config(Option<Mode>, Option<Options>);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Mode {
    /// Every variable gets a value where it is declared.
    #[default]
    Always,
    /// No variable gets a value where it is declared.
    Never,
}

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct Options {
    /// Lets `for` loops declare with a value.
    ignore_for_loop_init: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires or disallows a value in variable declarations.
    ///
    /// ### Why is this bad?
    ///
    /// Using one of the two styles everywhere makes it clear where a variable gets its first value.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule with the default `"always"` option:
    /// ```js
    /// let foo;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// let foo = null;
    /// ```
    InitDeclarations,
    eslint,
    style,
    config = Config,
    version = "1.100.0",
    short_description = "Require or disallow initialization in variable declarations.",
);

/// Where the original sets and clears its flag for `declare namespace`, `declare module` and
/// `declare global`, in source order.
///
/// It keeps one flag, so the end of an inner `declare` block clears it for the outer one too.
fn declare_flags(ctx: &LintContext) -> Vec<(u32, bool)> {
    let mut flags = vec![];
    // Only TypeScript has these blocks
    if ctx.source_type().is_typescript() {
        for node in ctx.nodes() {
            let is_declared = match node.kind() {
                AstKind::TSNamespaceDeclaration(it) => it.declare,
                AstKind::TSExternalModuleDeclaration(it) => it.declare,
                AstKind::TSGlobalDeclaration(it) => it.declare,
                _ => false,
            };
            if is_declared {
                let span = node.span();
                flags.extend([(span.start, true), (span.end, false)]);
            }
        }
        // A block that ends where the next one starts clears the flag first
        flags.sort_unstable();
    }
    flags
}

impl Rule for InitDeclarations {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<TupleRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run_once(&self, ctx: &LintContext) {
        let Config(mode, options) = &*self.0;
        let is_always = mode.unwrap_or_default() == Mode::Always;
        let ignores_loops = options.as_ref().is_some_and(|options| options.ignore_for_loop_init);
        let flags = declare_flags(ctx);
        for node in ctx.nodes() {
            let AstKind::VariableDeclaration(declaration) = node.kind() else { continue };
            let last = flags.partition_point(|(offset, _)| *offset <= declaration.span.start);
            if !declaration.declare && !last.checked_sub(1).is_some_and(|last| flags[last].1) {
                check_init_declarations(node, is_always, ignores_loops, ctx, GetSpan::span);
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<InitDeclarations>();
}
