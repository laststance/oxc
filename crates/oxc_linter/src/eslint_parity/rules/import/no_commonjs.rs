use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{CallExpression, Expression},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::GetSpan;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        import::{Original, declared_variable},
        import_exports::is_free,
        import_member::{Member, parent_of},
        scope_manager::{DefinitionKind, ScopeKind},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct NoCommonjs(CommonjsRule);

/// The body of the rule. `rules/import_x/no_commonjs.rs` runs it too.
#[derive(Debug, Default, Clone)]
pub struct CommonjsRule(Options);

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum Config {
    Name(Name),
    Options(Options),
}

impl Default for Config {
    fn default() -> Self {
        Self::Options(Options::default())
    }
}

/// The old form of `{ "allowPrimitiveModules": true }`.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Name {
    AllowPrimitiveModules,
}

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
#[expect(clippy::struct_field_names, reason = "the package has these options")]
pub struct Options {
    /// Allow `module.exports = a`, unless `a` is an object in braces.
    allow_primitive_modules: bool,
    /// Allow `require`.
    allow_require: bool,
    /// Allow `require` in a condition or a `try` block. The default is `true`.
    allow_conditional_require: Option<bool>,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports `require("a")`, `module.exports` and `exports.a`.
    ///
    /// ### Why is this bad?
    ///
    /// Tools can tell from `import` and `export` which parts of a module nobody uses. CommonJS code
    /// can do anything when it runs, so they have to keep all of it.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// const a = require("a");
    /// module.exports = a;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// import a from "a";
    /// export default a;
    /// ```
    NoCommonjs,
    import,
    restriction,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow CommonJS `require` and `module.exports`.",
);

impl Rule for NoCommonjs {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        CommonjsRule::new(value).map(Self)
    }

    fn run_once(&self, ctx: &LintContext) {
        self.0.run(ctx, Original::Import);
    }
}

impl CommonjsRule {
    /// # Errors
    /// Returns an error for options of the wrong type.
    pub fn new(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        let config = serde_json::from_value::<DefaultRuleConfig<Config>>(value)?.into_inner();
        Ok(Self(match config {
            Config::Name(Name::AllowPrimitiveModules) => {
                Options { allow_primitive_modules: true, ..Options::default() }
            }
            Config::Options(options) => options,
        }))
    }

    pub fn run(&self, ctx: &LintContext, original: Original) {
        for node in ctx.nodes().iter() {
            if let AstKind::CallExpression(call) = node.kind() {
                self.check_call(call, node.id(), ctx);
                continue;
            }
            let Some(member) = Member::new(node, ctx) else { continue };
            let Some((object, identifier)) = member.object else { continue };
            let is_exports = match object {
                "module" => member.property == Some("exports") && !self.allows(&member, ctx),
                "exports" => true,
                _ => false,
            };
            let is_global = || match original {
                Original::Import => object == "module" || is_free("exports", node.id(), ctx),
                Original::ImportX => is_common_js_global(identifier, ctx),
            };
            if is_exports && is_global() {
                ctx.diagnostic(
                    OxcDiagnostic::warn("Expected \"export\" or \"export default\"")
                        .with_label(member.span),
                );
            }
        }
    }

    /// Whether `module.exports` gets something that `export default` would not improve.
    fn allows(&self, member: &Member, ctx: &LintContext) -> bool {
        let AstKind::AssignmentExpression(assignment) = parent_of(member.node, ctx).kind() else {
            return false;
        };
        let is_object =
            matches!(assignment.right.without_parentheses(), Expression::ObjectExpression(_));
        self.0.allow_primitive_modules && !is_object
    }

    fn check_call(&self, call: &CallExpression, node: NodeId, ctx: &LintContext) {
        let callee = call.callee.without_parentheses();
        let is_require = matches!(callee, Expression::Identifier(name) if name.name == "require");
        let [argument] = call.arguments.as_slice() else { return };
        let is_text = match argument.as_expression().map(Expression::without_parentheses) {
            Some(Expression::StringLiteral(_)) => true,
            Some(Expression::TemplateLiteral(template)) => template.expressions.is_empty(),
            _ => false,
        };
        if !is_require || !is_text || self.0.allow_require {
            return;
        }
        let manager = ctx.scope_manager();
        let scope = manager.scopes[manager.scope_of(node, ctx)].variable_scope;
        let is_conditional = || {
            ctx.nodes().ancestor_kinds(node).any(|kind| {
                matches!(
                    kind,
                    AstKind::IfStatement(_)
                        | AstKind::TryStatement(_)
                        | AstKind::LogicalExpression(_)
                        | AstKind::ConditionalExpression(_)
                )
            })
        };
        if manager.scopes[scope].kind == ScopeKind::Module
            && (self.0.allow_conditional_require == Some(false) || !is_conditional())
        {
            ctx.diagnostic(
                OxcDiagnostic::warn("Expected \"import\" instead of \"require()\"")
                    .with_label(callee.span()),
            );
        }
    }
}

/// Whether `module` or `exports` is the one of Node.js, which code can also only declare.
fn is_common_js_global(identifier: NodeId, ctx: &LintContext) -> bool {
    let manager = ctx.scope_manager();
    let Some(variable) = declared_variable(ctx, identifier) else { return true };
    let variable = &manager.variables[variable];
    let kind = manager.scopes[variable.scope].kind;
    if kind == ScopeKind::Global && variable.defs.is_empty() {
        return true;
    }
    if !matches!(kind, ScopeKind::Global | ScopeKind::Module) {
        return false;
    }
    let mut values = variable.defs.iter().filter(|it| it.kind != DefinitionKind::Type).peekable();
    values.peek().is_some()
        && values.all(|definition| {
            matches!(ctx.nodes().parent_kind(definition.node), AstKind::VariableDeclaration(it)
                if it.declare)
        })
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoCommonjs>();
}
