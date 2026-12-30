use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{AstNode, context::LintContext, rule::Rule};

#[derive(Debug, Default, Clone)]
pub struct NoRendererPackages;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows importing a Storybook renderer package, such as `@storybook/react`.
    ///
    /// ### Why is this bad?
    ///
    /// The framework package, such as `@storybook/react-vite`, is what matches the project's
    /// build setup.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// import { Meta } from '@storybook/react';
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// import { Meta } from '@storybook/react-vite';
    /// ```
    NoRendererPackages,
    storybook,
    correctness,
    version = "1.100.0",
    short_description = "Disallow importing renderer packages in stories.",
);

impl Rule for NoRendererPackages {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::ImportDeclaration(import) = node.kind() else { return };
        let Some(package) = import.source.value.as_str() else { return };
        let Some(frameworks) = frameworks_of(package) else { return };
        ctx.diagnostic(
            OxcDiagnostic::warn(format!(
                "Do not import renderer package \"{package}\" directly. Use a framework package instead (e.g. {frameworks})."
            ))
            .with_label(import.span),
        );
    }
}

/// The framework packages that replace a renderer package.
fn frameworks_of(renderer: &str) -> Option<&'static str> {
    Some(match renderer {
        "@storybook/html" => "@storybook/html-vite, @storybook/html-webpack5",
        "@storybook/preact" => "@storybook/preact-vite, @storybook/preact-webpack5",
        "@storybook/react" => {
            "@storybook/nextjs, @storybook/react-vite, @storybook/nextjs-vite, @storybook/react-webpack5, @storybook/react-native-web-vite"
        }
        "@storybook/server" => "@storybook/server-webpack5",
        "@storybook/svelte" => {
            "@storybook/svelte-vite, @storybook/svelte-webpack5, @storybook/sveltekit"
        }
        "@storybook/vue3" => "@storybook/vue3-vite, @storybook/vue3-webpack5",
        "@storybook/web-components" => {
            "@storybook/web-components-vite, @storybook/web-components-webpack5"
        }
        _ => return None,
    })
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoRendererPackages>();
}
