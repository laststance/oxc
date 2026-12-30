use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{BindingPattern, VariableDeclarationKind},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::estree_nodes::parent,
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

/// Whether the declaration sits inside of `declare namespace`, `declare module` or `declare global`.
///
/// The original keeps one flag that the end of an inner `declare` block clears. Oxc refuses
/// `declare` inside of such a block, so no program that gets here has one.
fn is_in_declared_namespace(node: &AstNode, ctx: &LintContext) -> bool {
    ctx.nodes().ancestors(node.id()).any(|node| match node.kind() {
        AstKind::TSNamespaceDeclaration(it) => it.declare,
        AstKind::TSExternalModuleDeclaration(it) => it.declare,
        AstKind::TSGlobalDeclaration(it) => it.declare,
        _ => false,
    })
}

impl Rule for InitDeclarations {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<TupleRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::VariableDeclaration(declaration) = node.kind() else { return };
        if declaration.declare
            || (ctx.source_type().is_typescript() && is_in_declared_namespace(node, ctx))
        {
            return;
        }
        let Config(mode, options) = &*self.0;
        let mode = mode.unwrap_or_default();
        let around = parent(node.id(), ctx).kind();
        // In a loop, only the place before the first `;`, or before `in` and `of`, is a value
        let loop_value: Option<Span> = match around {
            AstKind::ForStatement(statement) => {
                Some(statement.init.as_ref().map_or_default(GetSpan::span))
            }
            AstKind::ForInStatement(statement) => Some(statement.left.span()),
            AstKind::ForOfStatement(statement) => Some(statement.left.span()),
            _ => None,
        };
        let is_constant = matches!(
            declaration.kind,
            VariableDeclarationKind::Const
                | VariableDeclarationKind::Using
                | VariableDeclarationKind::AwaitUsing
        );
        let is_ignored = loop_value.is_some()
            && options.as_ref().is_some_and(|options| options.ignore_for_loop_init);
        for declarator in &declaration.declarations {
            let BindingPattern::BindingIdentifier(id) = &declarator.id else { continue };
            let is_initialized = match loop_value {
                Some(value) => value == declaration.span,
                None => declarator.init.is_some(),
            };
            let message = match mode {
                Mode::Always if !is_initialized => "should",
                Mode::Never if !is_constant && is_initialized && !is_ignored => "should not",
                _ => continue,
            };
            ctx.diagnostic(
                OxcDiagnostic::warn(format!(
                    "Variable '{}' {message} be initialized on declaration.",
                    id.name
                ))
                .with_label(declarator.span),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<InitDeclarations>();
}
