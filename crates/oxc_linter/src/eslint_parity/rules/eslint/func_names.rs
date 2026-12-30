use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{AssignmentTarget, BindingPattern, PropertyKey},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};
use oxc_syntax::operator::AssignmentOperator;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        ast_utils::get_function_name_with_kind,
        eslint_a::function_head_span,
        eslint_blocks::is_parenthesised,
        estree_nodes::{default_value, is_expression, parent},
        scope_manager::DefinitionKind,
    },
    rule::{Rule, TupleRuleConfig},
};

#[derive(Debug, Default, Clone)]
pub struct FuncNames(Box<Config>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default)]
struct Config(Option<Mode>, Option<Options>);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
enum Mode {
    /// Every function expression needs a name.
    #[default]
    Always,
    /// Only functions that get no name from where they stand need one.
    AsNeeded,
    /// No function expression may have a name.
    Never,
}

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
struct Options {
    /// Mode for generator functions, if it differs.
    generators: Option<Mode>,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires or disallows names on `function` expressions.
    ///
    /// ### Why is this bad?
    ///
    /// Stack traces of an unnamed function do not say which function failed.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// Foo.prototype.bar = function () {};
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// Foo.prototype.bar = function bar() {};
    /// ```
    FuncNames,
    eslint,
    style,
    tokens,
    config = Config,
    version = "1.100.0",
    short_description = "Require or disallow named `function` expressions.",
);

/// Whether the function is a method, getter or setter.
fn is_object_or_class_method(around: AstKind) -> bool {
    matches!(around, AstKind::MethodDefinition(_) | AstKind::ObjectMethodProperty(_))
}

/// The name that a default value belongs to, `b` in `b = value`.
fn name_with_default(kind: AstKind) -> Option<Span> {
    match kind {
        AstKind::AssignmentPattern(pattern) => match &pattern.left {
            BindingPattern::BindingIdentifier(id) => Some(id.span),
            _ => None,
        },
        AstKind::FormalParameter(parameter) => match &parameter.pattern {
            BindingPattern::BindingIdentifier(id) => Some(id.span),
            _ => None,
        },
        AstKind::AssignmentTargetWithDefault(target) => match &target.binding {
            AssignmentTarget::AssignmentTargetIdentifier(id) => Some(id.span),
            _ => None,
        },
        AstKind::AssignmentTargetPropertyIdentifier(property) => Some(property.binding.span),
        _ => None,
    }
}

/// Whether JavaScript gives the function a name because of where it stands.
fn has_inferred_name(node: &AstNode, ctx: &LintContext) -> bool {
    let around = parent(node.id(), ctx).kind();
    let is_node = |expression| is_expression(expression, node.id());
    let is_unwrapped = |name: Span| !is_parenthesised(&ctx.source_code(), name);
    if default_value(around).is_some_and(is_node) {
        return name_with_default(around).is_some_and(is_unwrapped);
    }
    match around {
        kind if is_object_or_class_method(kind) => true,
        AstKind::VariableDeclarator(declarator) => {
            matches!(declarator.id, BindingPattern::BindingIdentifier(_))
                && declarator.init.as_ref().is_some_and(is_node)
        }
        AstKind::ObjectProperty(property) => {
            // `__proto__: value` sets the prototype, unless the key is computed
            let is_prototype = matches!(
                &property.key,
                PropertyKey::StaticIdentifier(id) if id.name == "__proto__"
            ) || matches!(
                &property.key,
                PropertyKey::StaticStringLiteral(literal) if literal.value == "__proto__"
            );
            is_node(&property.value) && !is_prototype
        }
        AstKind::PropertyDefinition(property) => property.value.as_ref().is_some_and(is_node),
        AstKind::AssignmentExpression(assignment) => {
            matches!(
                assignment.operator,
                AssignmentOperator::Assign
                    | AssignmentOperator::LogicalAnd
                    | AssignmentOperator::LogicalOr
                    | AssignmentOperator::LogicalNullish
            ) && matches!(assignment.left, AssignmentTarget::AssignmentTargetIdentifier(_))
                && is_unwrapped(assignment.left.span())
                && is_node(&assignment.right)
        }
        _ => false,
    }
}

impl Rule for FuncNames {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<TupleRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::Function(function) = node.kind() else { return };
        let is_default_export = function.is_declaration()
            && matches!(ctx.nodes().parent_kind(node.id()), AstKind::ExportDefaultDeclaration(_));
        if function.body.is_none() || !(function.is_expression() || is_default_export) {
            return;
        }
        // A function that calls itself by its name needs it
        if let Some(id) = &function.id {
            let scopes = ctx.scope_manager();
            let is_used = scopes.declared_variables(node.id()).first().is_some_and(|variable| {
                let variable = &scopes.variables[*variable];
                variable.name == id.name
                    && variable
                        .defs
                        .first()
                        .is_some_and(|definition| definition.kind == DefinitionKind::FunctionName)
                    && !variable.references.is_empty()
            });
            if is_used {
                return;
            }
        }
        let Config(mode, options) = &*self.0;
        let generators = options.as_ref().and_then(|options| options.generators);
        let mode =
            generators.filter(|_| function.generator).unwrap_or_else(|| mode.unwrap_or_default());
        let has_name = function.id.is_some();
        let message = match mode {
            Mode::Never if has_name && !function.is_declaration() => "Unexpected named",
            Mode::AsNeeded if !has_name && !has_inferred_name(node, ctx) => "Unexpected unnamed",
            Mode::Always
                if !has_name && !is_object_or_class_method(parent(node.id(), ctx).kind()) =>
            {
                "Unexpected unnamed"
            }
            _ => return,
        };
        let name = get_function_name_with_kind(node, ctx);
        ctx.diagnostic(
            OxcDiagnostic::warn(format!("{message} {name}."))
                .with_label(function_head_span(node, ctx)),
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<FuncNames>();
}
