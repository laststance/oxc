use rustc_hash::FxHashSet;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{BindingPattern, Expression, FunctionType, PropertyKey},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_syntax::operator::UnaryOperator;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        estree_nodes,
        typescript::function_head_loc,
        typescript_return_types::{
            ancestor_has_return_type, is_typed_function_expression, is_valid_function_return_type,
            returns_const_assertion,
        },
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct ExplicitFunctionReturnType(Box<Config>);

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
#[expect(clippy::struct_excessive_bools, reason = "the options of the original")]
pub struct Config {
    allow_concise_arrow_function_expressions_starting_with_void: bool,
    allow_direct_const_assertion_in_arrow_functions: bool,
    allowed_names: FxHashSet<String>,
    allow_expressions: bool,
    allow_functions_without_type_parameters: bool,
    allow_higher_order_functions: bool,
    #[serde(rename = "allowIIFEs")]
    allow_iifes: bool,
    allow_typed_function_expressions: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            allow_concise_arrow_function_expressions_starting_with_void: false,
            allow_direct_const_assertion_in_arrow_functions: true,
            allowed_names: FxHashSet::default(),
            allow_expressions: false,
            allow_functions_without_type_parameters: false,
            allow_higher_order_functions: true,
            allow_iifes: false,
            allow_typed_function_expressions: true,
        }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires functions and methods to declare their return type.
    ///
    /// ### Why is this bad?
    ///
    /// A written return type documents the function, and keeps a change of its body from
    /// changing what callers get.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// function test() {
    ///   return;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// function test(): void {
    ///   return;
    /// }
    /// ```
    ExplicitFunctionReturnType,
    typescript,
    restriction,
    tokens,
    config = Config,
    version = "1.100.0",
    short_description = "Require explicit return types on functions and class methods.",
);

impl Rule for ExplicitFunctionReturnType {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let config = &self.0;
        // Signatures without a body are other nodes in ESTree, which the rule leaves alone
        let (has_type_parameters, has_return_type, is_declaration) = match node.kind() {
            AstKind::ArrowFunctionExpression(arrow) => {
                if config.allow_concise_arrow_function_expressions_starting_with_void
                    && matches!(
                        arrow.body.as_expression().map(Expression::without_parentheses),
                        Some(Expression::UnaryExpression(unary))
                            if unary.operator == UnaryOperator::Void
                    )
                {
                    return;
                }
                (arrow.type_parameters.is_some(), arrow.return_type.is_some(), false)
            }
            AstKind::Function(function)
                if matches!(
                    function.r#type,
                    FunctionType::FunctionDeclaration | FunctionType::FunctionExpression
                ) =>
            {
                (
                    function.type_parameters.is_some(),
                    function.return_type.is_some(),
                    function.r#type == FunctionType::FunctionDeclaration,
                )
            }
            _ => return,
        };
        if config.allow_functions_without_type_parameters && !has_type_parameters
            || self.is_allowed(node, is_declaration, ctx)
        {
            return;
        }
        if config.allow_typed_function_expressions {
            if is_declaration {
                if has_return_type {
                    return;
                }
            } else if is_typed_function_expression(node, ctx)
                || self.is_valid_expression(node, ctx)
                || ancestor_has_return_type(node, ctx)
            {
                return;
            }
        }
        if is_valid_function_return_type(node, config.allow_higher_order_functions, ctx) {
            return;
        }
        ctx.diagnostic(
            OxcDiagnostic::warn("Missing return type on function.")
                .with_label(function_head_loc(node, ctx)),
        );
    }
}

impl ExplicitFunctionReturnType {
    /// Whether `allowIIFEs` or `allowedNames` let a function pass.
    fn is_allowed(&self, node: &AstNode, is_declaration: bool, ctx: &LintContext) -> bool {
        let config = &self.0;
        let parent = estree_nodes::parent(node.id(), ctx);
        // The original takes every argument of a call for a function that is called right away
        if config.allow_iifes && matches!(parent.kind(), AstKind::CallExpression(_)) {
            return true;
        }
        if config.allowed_names.is_empty() {
            return false;
        }
        let own = match node.kind() {
            AstKind::Function(function) => function.id.as_ref().map(|id| id.name.as_str()),
            _ => None,
        };
        let name = own.or_else(|| {
            if is_declaration {
                return None;
            }
            match parent.kind() {
                AstKind::VariableDeclarator(declarator) => match &declarator.id {
                    BindingPattern::BindingIdentifier(id) => Some(id.name.as_str()),
                    _ => None,
                },
                AstKind::MethodDefinition(method) => identifier_key(&method.key),
                AstKind::PropertyDefinition(property) => identifier_key(&property.key),
                AstKind::ObjectProperty(property) => identifier_key(&property.key),
                AstKind::ObjectMethodProperty(method) => identifier_key(&method.key),
                _ => None,
            }
        });
        name.is_some_and(|name| config.allowed_names.contains(name))
    }

    /// The parts of `isValidFunctionExpressionReturnType` that are not about types around it.
    fn is_valid_expression(&self, node: &AstNode, ctx: &LintContext) -> bool {
        let config = &self.0;
        if config.allow_expressions
            && !matches!(
                estree_nodes::parent(node.id(), ctx).kind(),
                AstKind::VariableDeclarator(_)
                    | AstKind::MethodDefinition(_)
                    | AstKind::ExportDefaultDeclaration(_)
                    | AstKind::PropertyDefinition(_)
            )
        {
            return true;
        }
        config.allow_direct_const_assertion_in_arrow_functions && returns_const_assertion(node)
    }
}

/// Name of a key that is an identifier and not computed.
fn identifier_key<'a>(key: &PropertyKey<'a>) -> Option<&'a str> {
    match key {
        PropertyKey::StaticIdentifier(name) => Some(name.name.as_str()),
        _ => None,
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<ExplicitFunctionReturnType>();
}
