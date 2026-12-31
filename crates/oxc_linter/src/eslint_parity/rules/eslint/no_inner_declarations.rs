use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{AstKind, ast::FunctionType};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::AstNode;
use oxc_span::GetSpan;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        estree_nodes::{is_function, parent},
        scope_manager::ecma_version,
    },
    rule::{Rule, TupleRuleConfig},
};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// Only check functions.
    #[default]
    Functions,
    /// Check functions and `var`.
    Both,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum BlockScopedFunctions {
    #[default]
    Allow,
    Disallow,
}

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Options {
    /// Whether a function in a block of strict code is allowed, which ES2015 gave a meaning.
    block_scoped_functions: BlockScopedFunctions,
}

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default)]
pub struct NoInnerDeclarations(Mode, Options);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `function` declarations, and with `"both"` also `var`, in nested blocks.
    ///
    /// ### Why is this bad?
    ///
    /// Such a name is visible outside of the block, and engines differ on functions there.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// if (test) { function doSomething() {} }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// function doSomething() {}
    /// ```
    NoInnerDeclarations,
    eslint,
    pedantic,
    config = NoInnerDeclarations,
    version = "1.100.0",
    short_description = "Disallow variable or `function` declarations in nested blocks.",
);

/// Reports a declaration that is not at the root of a program, function or static block.
fn check(node: &AstNode, what: &str, ctx: &LintContext) {
    let around = parent(node.id(), ctx);
    match around.kind() {
        AstKind::Program(_)
        | AstKind::StaticBlock(_)
        | AstKind::FunctionBody(_)
        // Oxc's name for `export var a` and `export function a() {}`
        | AstKind::ExportDeclaration(_)
        | AstKind::ExportDefaultDeclaration(_) => return,
        _ => {}
    }
    let body = ctx
        .nodes()
        .ancestor_kinds(node.id())
        .find_map(|kind| match kind {
            AstKind::StaticBlock(_) => Some("class static block body"),
            kind if is_function(kind) => Some("function body"),
            _ => None,
        })
        .unwrap_or("program");
    ctx.diagnostic(
        OxcDiagnostic::warn(format!("Move {what} declaration to {body} root."))
            .with_label(node.span()),
    );
}

impl Rule for NoInnerDeclarations {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<TupleRuleConfig<Self>>(value).map(TupleRuleConfig::into_inner)
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            AstKind::Function(function) if function.r#type == FunctionType::FunctionDeclaration => {
                if self.1.block_scoped_functions == BlockScopedFunctions::Allow
                    && ecma_version(ctx) >= 2015
                {
                    let scopes = ctx.scope_manager();
                    let own = scopes.scope_of(node.id(), ctx);
                    // The scope around the function decides, not its own `"use strict"`
                    if scopes.scopes[own].upper.is_some_and(|upper| scopes.scopes[upper].is_strict)
                    {
                        return;
                    }
                }
                check(node, "function", ctx);
            }
            AstKind::VariableDeclaration(declaration)
                if self.0 == Mode::Both && declaration.kind.is_var() =>
            {
                check(node, "variable", ctx);
            }
            _ => {}
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoInnerDeclarations>();
}
