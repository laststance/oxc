use rustc_hash::FxHashSet;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{AstKind, ast::VariableDeclarationKind};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};

use crate::{
    config::GlobalValue,
    context::LintContext,
    eslint_parity::{
        source_code::{is_line_break, is_whitespace},
        utils::scope_manager::DefinitionKind,
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct NoImplicitGlobals(NoImplicitGlobalsConfig);

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct NoImplicitGlobalsConfig {
    /// Also report `let`, `const` and `class` in the global scope.
    lexical_bindings: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows declarations and assignments that create or change globals by accident.
    ///
    /// ### Why is this bad?
    ///
    /// Scripts share the global scope, so one can overwrite what another declares.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// var foo = 1;
    /// bar = 2;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// window.foo = 1;
    /// (function () { var bar = 2; })();
    /// ```
    NoImplicitGlobals,
    eslint,
    restriction,
    config = NoImplicitGlobalsConfig,
    version = "1.100.0",
    short_description = "Disallow declarations in the global scope.",
);

const REDECLARATION: &str = "Unexpected redeclaration of read-only global variable.";

/// The names that `/* exported a, b */` comments list.
fn exported_names<'a>(ctx: &LintContext<'a>) -> FxHashSet<&'a str> {
    let trim = |text: &'a str| text.trim_matches(|c| is_whitespace(c) || is_line_break(c));
    let mut names = FxHashSet::default();
    for comment in ctx.comments().iter().filter(|comment| comment.is_block()) {
        let text = trim(ctx.source_range(comment.content_span()));
        let Some(list) = text.strip_prefix("exported") else { continue };
        if !list.starts_with(|c| is_whitespace(c) || is_line_break(c)) {
            continue;
        }
        // Text after ` -- ` explains the comment
        let list = list.split_once(" --").map_or(list, |(list, _)| list);
        for name in list.split(',').map(trim) {
            let unquoted = ['\'', '"'].iter().find_map(|quote| {
                name.strip_prefix(*quote).and_then(|rest| rest.strip_suffix(*quote))
            });
            names.insert(unquoted.unwrap_or(name));
        }
    }
    names
}

/// The assignment or `for` statement around an identifier.
fn assignment_of(id: NodeId, ctx: &LintContext) -> Span {
    ctx.nodes()
        .ancestors(id)
        .find(|node| {
            matches!(
                node.kind(),
                AstKind::AssignmentExpression(_)
                    | AstKind::ForInStatement(_)
                    | AstKind::ForOfStatement(_)
            )
        })
        .map_or_else(|| ctx.nodes().get_node(id).span(), GetSpan::span)
}

fn report(message: impl Into<std::borrow::Cow<'static, str>>, span: Span, ctx: &LintContext) {
    ctx.diagnostic(OxcDiagnostic::warn(message.into()).with_label(span));
}

/// `var`, `let` or `const` of a declarator, if the rule looks at it.
fn keyword(declarator: NodeId, ctx: &LintContext) -> Option<&'static str> {
    let AstKind::VariableDeclaration(declaration) = ctx.nodes().parent_kind(declarator) else {
        return None;
    };
    match declaration.kind {
        VariableDeclarationKind::Var => Some("var"),
        VariableDeclarationKind::Let => Some("let"),
        VariableDeclarationKind::Const => Some("const"),
        VariableDeclarationKind::Using | VariableDeclarationKind::AwaitUsing => None,
    }
}

impl Rule for NoImplicitGlobals {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<NoImplicitGlobalsConfig>>(value)
            .map(|config| Self(config.into_inner()))
    }

    fn run_once(&self, ctx: &LintContext) {
        let scopes = ctx.scope_manager();
        let exported = exported_names(ctx);
        let global = scopes.global_scope();
        for variable in &global.variables {
            let variable = &scopes.variables[*variable];
            if variable.global == Some(GlobalValue::Writable) || exported.contains(variable.name) {
                continue;
            }
            let is_readonly = variable.global == Some(GlobalValue::Readonly);
            for definition in &variable.defs {
                let node = ctx.nodes().get_node(definition.node);
                let (kind, is_lexical) = match definition.kind {
                    DefinitionKind::FunctionName => ("function".to_string(), false),
                    DefinitionKind::ClassName => ("class".to_string(), true),
                    DefinitionKind::Variable => {
                        let Some(keyword) = keyword(definition.node, ctx) else { continue };
                        (format!("'{keyword}'"), keyword != "var")
                    }
                    _ => continue,
                };
                if is_lexical && !self.0.lexical_bindings {
                    continue;
                }
                let message = if is_readonly {
                    REDECLARATION.to_string()
                } else if is_lexical {
                    format!(
                        "Unexpected {kind} declaration in the global scope, wrap in a block or in \
                         an IIFE."
                    )
                } else {
                    format!(
                        "Unexpected {kind} declaration in the global scope, wrap in an IIFE for a \
                         local variable, assign as global property for a global variable."
                    )
                };
                report(message, node.span(), ctx);
            }
            if is_readonly && variable.defs.is_empty() {
                for reference in &variable.references {
                    let reference = &scopes.references[*reference];
                    if reference.is_write && !reference.is_read {
                        report(
                            "Unexpected assignment to read-only global variable.",
                            assignment_of(reference.identifier.node, ctx),
                            ctx,
                        );
                    }
                }
            }
        }

        // What nothing declares becomes a global when sloppy code assigns it
        for reference in &global.through {
            let reference = &scopes.references[*reference];
            let is_strict = scopes.scopes[reference.from].is_strict;
            if reference.is_write && !reference.is_read && !is_strict {
                report(
                    "Global variable leak, declare the variable if it is intended to be local.",
                    assignment_of(reference.identifier.node, ctx),
                    ctx,
                );
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoImplicitGlobals>();
}
