use oxc_ast::{AstKind, ast::PropertyKey};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_syntax::operator::UnaryOperator;
use schemars::JsonSchema;
use serde::{Deserialize, de::Error};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        ecma_regex::EcmaRegex,
        estree_nodes::{is_expression, is_function, parent},
        scope_manager::DefinitionKind,
        variables::references,
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct NoParamReassign(Box<Options>);

#[derive(Debug, Default, Clone)]
struct Options {
    config: NoParamReassignConfig,
    ignored_patterns: Vec<EcmaRegex>,
}

#[derive(Debug, Default, Clone, JsonSchema, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct NoParamReassignConfig {
    /// Whether changes to the properties of a parameter count too.
    props: bool,
    /// Names of parameters whose properties may change.
    ignore_property_modifications_for: Vec<String>,
    /// Regular expressions for such names.
    ignore_property_modifications_for_regex: Vec<String>,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows new values for the parameters of a function.
    ///
    /// ### Why is this bad?
    ///
    /// A reader expects a parameter to hold what the caller gave. In code without strict mode, a
    /// new value also changes `arguments`.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// function double(value) {
    ///   value = value * 2;
    ///   return value;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// function double(value) {
    ///   const result = value * 2;
    ///   return result;
    /// }
    /// ```
    NoParamReassign,
    eslint,
    restriction,
    config = NoParamReassignConfig,
    version = "1.100.0",
    short_description = "Disallow reassigning function parameters.",
);

/// `stopNodePattern` of the original: a node whose type ends in `Statement`, `Declaration`,
/// `Function`, `FunctionExpression` or `Program`.
fn ends_search(kind: AstKind) -> bool {
    match kind {
        AstKind::Class(class) => class.is_declaration(),
        AstKind::Function(_)
        | AstKind::ArrowFunctionExpression(_)
        | AstKind::TSTypeParameterDeclaration(_)
        | AstKind::Program(_) => true,
        kind => kind.is_statement(),
    }
}

/// Whether the code around a name changes a property of it. The original calls this
/// `isModifyingProp`.
fn is_modifying_property(identifier: NodeId, ctx: &LintContext) -> bool {
    let mut child = identifier;
    loop {
        let around = parent(child, ctx);
        match around.kind() {
            // `foo.a = 0`
            AstKind::AssignmentExpression(it) => return !is_expression(&it.right, child),
            // `++foo.a`
            AstKind::UpdateExpression(_) => return true,
            // `delete foo.a`
            AstKind::UnaryExpression(it) if it.operator == UnaryOperator::Delete => return true,
            // `for (foo.a in b)`
            AstKind::ForInStatement(it) => return !is_expression(&it.right, child),
            AstKind::ForOfStatement(it) => return !is_expression(&it.right, child),
            // Not `cache.get(foo.a).b = 0`
            AstKind::CallExpression(it) if !is_expression(&it.callee, child) => return false,
            // Not `cache[foo.a] = 0`
            AstKind::ComputedMemberExpression(it) if is_expression(&it.expression, child) => {
                return false;
            }
            // Not `({ [foo]: a } = bar)`
            AstKind::ObjectProperty(it) if is_key(&it.key, child) => return false,
            // Its value is a function, which ends the search. So this comes from the key
            AstKind::ObjectMethodProperty(_) => return false,
            AstKind::AssignmentTargetPropertyProperty(it) if is_key(&it.name, child) => {
                return false;
            }
            // Not `(foo ? a : b).c = bar`
            AstKind::ConditionalExpression(it) if is_expression(&it.test, child) => return false,
            kind if ends_search(kind) => return false,
            _ => child = around.id(),
        }
    }
}

fn is_key(key: &PropertyKey, node: NodeId) -> bool {
    key.as_expression().is_some_and(|key| is_expression(key, node))
}

impl Options {
    fn is_ignored(&self, name: &str) -> bool {
        self.config.ignore_property_modifications_for.iter().any(|ignored| ignored == name)
            || self.ignored_patterns.iter().any(|pattern| pattern.is_match(name))
    }
}

impl Rule for NoParamReassign {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        let config = DefaultRuleConfig::<NoParamReassignConfig>::from_value(value)?.into_inner();
        let ignored_patterns = config
            .ignore_property_modifications_for_regex
            .iter()
            .map(|pattern| EcmaRegex::new(pattern, "u").map_err(serde_json::Error::custom))
            .collect::<Result<_, _>>()?;
        Ok(Self(Box::new(Options { config, ignored_patterns })))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            AstKind::Function(_) | AstKind::ArrowFunctionExpression(_) => {}
            _ => return,
        }
        // `declare function` and a method without a body are other nodes in ESTree
        if !is_function(node.kind()) {
            return;
        }
        let manager = ctx.scope_manager();
        for variable in manager.declared_variables(node.id()) {
            let variable = &manager.variables[*variable];
            if variable.defs[0].kind != DefinitionKind::Parameter {
                continue;
            }
            let mut previous = None;
            for reference in references(variable, ctx) {
                let identifier = reference.identifier;
                // `[foo = 1] = bar` writes to the same place twice
                let is_same = previous.replace(identifier.node) == Some(identifier.node);
                if is_same || reference.is_init {
                    continue;
                }
                let kind = if reference.is_write {
                    "function parameter"
                } else if self.0.config.props
                    && is_modifying_property(identifier.node, ctx)
                    && !self.0.is_ignored(identifier.name)
                {
                    "property of function parameter"
                } else {
                    continue;
                };
                ctx.diagnostic(
                    OxcDiagnostic::warn(format!("Assignment to {kind} '{}'.", identifier.name))
                        .with_label(identifier.span),
                );
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoParamReassign>();
}
