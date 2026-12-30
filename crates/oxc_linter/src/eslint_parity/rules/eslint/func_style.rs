use rustc_hash::FxHashSet;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{Declaration, FunctionType, Statement},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::GetSpan;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::estree_nodes::{is_expression, is_function, parent},
    rule::{Rule, TupleRuleConfig},
};

#[derive(Debug, Default, Clone)]
pub struct FuncStyle(Box<Config>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default)]
struct Config(Option<Style>, Option<Options>);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Style {
    /// Write `function f() {}`.
    Declaration,
    /// Write `const f = function () {}`.
    #[default]
    Expression,
}

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct Options {
    /// Leaves arrow functions alone.
    allow_arrow_functions: bool,
    /// Allows an expression for a variable that has a type annotation.
    allow_type_annotation: bool,
    overrides: Overrides,
}

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct Overrides {
    /// Style of named exports, if it differs.
    named_exports: Option<NamedExports>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum NamedExports {
    Declaration,
    Expression,
    Ignore,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires either `function` declarations, or function expressions in variables.
    ///
    /// ### Why is this bad?
    ///
    /// The two behave differently with hoisting. Using one of them is easier to read.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule with the default `"expression"` option:
    /// ```js
    /// function foo() {}
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const foo = function () {};
    /// ```
    FuncStyle,
    eslint,
    style,
    config = Config,
    version = "1.100.0",
    short_description =
        "Enforce the consistent use of either `function` declarations or expressions.",
);

/// Whether the statements declare a TypeScript overload of the name.
fn declares_overload(statements: &[Statement], name: &str, is_exported: bool) -> bool {
    statements.iter().any(|statement| {
        let function = match statement {
            Statement::ExportDeclaration(export) if is_exported => match &export.declaration {
                Declaration::FunctionDeclaration(function) => function,
                _ => return false,
            },
            Statement::FunctionDeclaration(function) if !is_exported => function,
            _ => return false,
        };
        function.r#type == FunctionType::TSDeclareFunction
            && function.id.as_ref().is_some_and(|id| id.name == name)
    })
}

/// Statements of a node that ESTree gives a `body` array.
fn statements_of(kind: AstKind<'_>) -> Option<&[Statement<'_>]> {
    Some(match kind {
        AstKind::Program(program) => &program.body,
        AstKind::BlockStatement(block) => &block.body,
        AstKind::FunctionBody(body) => &body.statements,
        AstKind::TSModuleBlock(block) => &block.body,
        AstKind::StaticBlock(block) => &block.body,
        _ => return None,
    })
}

/// Whether the declaration implements a function that has overloads.
fn is_overloaded(node: &AstNode, ctx: &LintContext) -> bool {
    let AstKind::Function(function) = node.kind() else { return false };
    let Some(id) = &function.id else { return false };
    let around = parent(node.id(), ctx);
    match around.kind() {
        AstKind::ExportDeclaration(_) => statements_of(parent(around.id(), ctx).kind())
            .is_some_and(|statements| declares_overload(statements, &id.name, true)),
        AstKind::SwitchCase(_) => {
            let AstKind::SwitchStatement(switch) = parent(around.id(), ctx).kind() else {
                return false;
            };
            switch.cases.iter().any(|case| declares_overload(&case.consequent, &id.name, false))
        }
        kind => statements_of(kind)
            .is_some_and(|statements| declares_overload(statements, &id.name, false)),
    }
}

/// The variable declarator that the function is the value of.
fn declarator_of<'c, 'a>(node: NodeId, ctx: &'c LintContext<'a>) -> Option<&'c AstNode<'a>> {
    let around = parent(node, ctx);
    match around.kind() {
        AstKind::VariableDeclarator(declarator)
            if declarator.init.as_ref().is_some_and(|init| is_expression(init, node)) =>
        {
            Some(around)
        }
        _ => None,
    }
}

impl Rule for FuncStyle {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<TupleRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run_once(&self, ctx: &LintContext) {
        let Config(style, options) = &*self.0;
        let declarations = *style == Some(Style::Declaration);
        let default_options = Options::default();
        let options = options.as_ref().unwrap_or(&default_options);
        let named_exports = options.overrides.named_exports;
        let users = functions_that_use_this(ctx);
        for node in ctx.nodes() {
            match node.kind() {
                AstKind::Function(function)
                    if function.r#type == FunctionType::FunctionDeclaration =>
                {
                    let around = ctx.nodes().parent_kind(node.id());
                    let is_named_export = matches!(around, AstKind::ExportDeclaration(_));
                    let is_wrong = (!declarations
                        && !matches!(around, AstKind::ExportDefaultDeclaration(_))
                        && (named_exports.is_none() || !is_named_export))
                        || (is_named_export && named_exports == Some(NamedExports::Expression));
                    if is_wrong && !is_overloaded(node, ctx) {
                        ctx.diagnostic(
                            OxcDiagnostic::warn("Expected a function expression.")
                                .with_label(function.span),
                        );
                    }
                }
                AstKind::Function(function)
                    if function.r#type == FunctionType::FunctionExpression =>
                {
                    check_expression(node, declarations, options, ctx);
                }
                AstKind::ArrowFunctionExpression(_)
                    if !options.allow_arrow_functions && !users.contains(&node.id()) =>
                {
                    check_expression(node, declarations, options, ctx);
                }
                _ => {}
            }
        }
    }
}

/// Reports the declarator of a function expression that should be a declaration.
fn check_expression<'a>(
    node: &AstNode<'a>,
    declarations: bool,
    options: &Options,
    ctx: &LintContext<'a>,
) {
    let Some(declarator) = declarator_of(node.id(), ctx) else { return };
    let AstKind::VariableDeclarator(variable) = declarator.kind() else { return };
    if options.allow_type_annotation && variable.type_annotation.is_some() {
        return;
    }
    let declaration = parent(declarator.id(), ctx);
    let is_named_export =
        matches!(parent(declaration.id(), ctx).kind(), AstKind::ExportDeclaration(_));
    let named_exports = options.overrides.named_exports;
    let report = || {
        ctx.diagnostic(
            OxcDiagnostic::warn("Expected a function declaration.").with_label(declarator.span()),
        );
    };
    if declarations && (named_exports.is_none() || !is_named_export) {
        report();
    }
    if is_named_export && named_exports == Some(NamedExports::Declaration) {
        report();
    }
}

/// Functions that have a `this` or `super` of their own, outside of inner functions.
///
/// An arrow function that has one cannot turn into a declaration.
fn functions_that_use_this(ctx: &LintContext) -> FxHashSet<NodeId> {
    let nodes = ctx.nodes();
    nodes
        .iter()
        .filter(|node| match node.kind() {
            AstKind::Super(_) => true,
            // ESTree reads `this` in a JSX name as a name, not as `this`
            AstKind::ThisExpression(_) => !matches!(
                nodes.parent_kind(node.id()),
                AstKind::JSXMemberExpression(_)
                    | AstKind::JSXOpeningElement(_)
                    | AstKind::JSXClosingElement(_)
            ),
            _ => false,
        })
        .filter_map(|node| {
            nodes.ancestors(node.id()).find(|around| is_function(around.kind())).map(AstNode::id)
        })
        .collect()
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<FuncStyle>();
}
