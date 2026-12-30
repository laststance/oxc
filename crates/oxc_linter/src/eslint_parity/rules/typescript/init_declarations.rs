use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{AstKind, ast::BindingPattern};
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::typescript_extends::check_init_declarations,
    rule::{Rule, TupleRuleConfig},
};

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default)]
pub struct InitDeclarations(Option<Mode>, ForLoop);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Mode {
    /// Variables have to be initialized.
    Always,
    /// Variables must not be initialized.
    Never,
}

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct ForLoop {
    /// Allows the initialization in the head of a `for` loop, for the `"never"` mode.
    ignore_for_loop_init: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires or forbids initial values in variable declarations.
    ///
    /// ### Why is this bad?
    ///
    /// A mix of the two styles makes it harder to see where a variable gets its first value.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// let foo: number;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// let foo: number = 1;
    /// ```
    InitDeclarations,
    typescript,
    style,
    tokens,
    config = InitDeclarations,
    version = "1.100.0",
    short_description = "Require or disallow initialization in variable declarations.",
);

impl Rule for InitDeclarations {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<TupleRuleConfig<Self>>(value).map(TupleRuleConfig::into_inner)
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::VariableDeclaration(declaration) = node.kind() else { return };
        // The original hands its options to the core rule without a default, so without a mode it
        // reports nothing
        let Some(mode) = self.0 else { return };
        let is_always = mode == Mode::Always;
        // An ambient declaration cannot have a value
        if is_always
            && (declaration.declare
                || ctx.nodes().ancestor_kinds(node.id()).any(|kind| match kind {
                    AstKind::TSNamespaceDeclaration(module) => module.declare,
                    AstKind::TSExternalModuleDeclaration(module) => module.declare,
                    AstKind::TSGlobalDeclaration(module) => module.declare,
                    _ => false,
                }))
        {
            return;
        }
        if declaration.declare {
            return;
        }
        check_init_declarations(node, is_always, self.1.ignore_for_loop_init, ctx, |declarator| {
            // The extension points at the name alone, and leaves the type out
            match &declarator.id {
                BindingPattern::BindingIdentifier(id) if declarator.init.is_none() => {
                    let length = id.name.encode_utf16().count();
                    Span::new(
                        declarator.span.start,
                        ctx.source_code().offset_after(declarator.span.start, length),
                    )
                }
                _ => declarator.span(),
            }
        });
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<InitDeclarations>();
}
