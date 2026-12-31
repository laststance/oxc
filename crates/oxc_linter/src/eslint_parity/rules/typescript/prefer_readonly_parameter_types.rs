use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use oxc_ast::{
    AstKind,
    ast::{FormalParameters, TSThisParameter},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        type_readonly::is_type_readonly,
        type_utils::{TypeOrValueSpecifier, is_type_branded_literal_like},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct PreferReadonlyParameterTypes(Box<Config>);

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Config {
    /// Types that are fine, although code can change their values.
    allow: Vec<TypeOrValueSpecifier>,
    /// Whether to check parameters that are also properties of the class.
    check_parameter_properties: bool,
    /// Whether to leave parameters without a written type alone.
    ignore_inferred_types: bool,
    /// Whether methods count as read only.
    treat_methods_as_readonly: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            allow: vec![],
            check_parameter_properties: true,
            ignore_inferred_types: false,
            treat_methods_as_readonly: false,
        }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires parameters with a type that code cannot change.
    ///
    /// ### Why is this bad?
    ///
    /// A function that changes its input surprises the caller, who still uses the value.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// function sum(values: number[]) {
    ///   return values.reduce((a, b) => a + b, 0);
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// function sum(values: readonly number[]) {
    ///   return values.reduce((a, b) => a + b, 0);
    /// }
    /// ```
    PreferReadonlyParameterTypes,
    typescript,
    pedantic,
    types,
    config = Config,
    version = "1.100.0",
    short_description = "Require function parameters to be typed as `readonly` to prevent accidental mutation of inputs.",
);

impl Rule for PreferReadonlyParameterTypes {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::error::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn to_configuration(&self) -> Option<Result<serde_json::Value, serde_json::Error>> {
        Some(serde_json::to_value(&self.0))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let (this, parameters) = match node.kind() {
            AstKind::ArrowFunctionExpression(it) => (None, &it.params),
            AstKind::Function(it) => (it.this_param.as_deref(), &it.params),
            AstKind::TSCallSignatureDeclaration(it) => (it.this_param.as_deref(), &it.params),
            AstKind::TSConstructSignatureDeclaration(it) => (None, &it.params),
            AstKind::TSFunctionType(it) => (it.this_param.as_deref(), &it.params),
            AstKind::TSMethodSignature(it) => (it.this_param.as_deref(), &it.params),
            _ => return,
        };
        self.check(node.kind(), this, parameters, ctx);
    }
}

/// A parameter in the shape of ESTree.
struct Parameter {
    span: Span,
    /// Whether ESTree has the type on the parameter. With a default value, it is on the name.
    has_type: bool,
    is_property: bool,
}

impl PreferReadonlyParameterTypes {
    fn check<'a>(
        &self,
        function: AstKind<'a>,
        this: Option<&TSThisParameter<'a>>,
        parameters: &FormalParameters<'a>,
        ctx: &LintContext<'a>,
    ) {
        let mut all: Vec<Parameter> = vec![];
        all.extend(this.map(|it| Parameter {
            span: it.span,
            has_type: it.type_annotation.is_some(),
            is_property: false,
        }));
        all.extend(parameters.items.iter().map(|it| Parameter {
            span: Span::new(it.pattern.span().start, it.span.end),
            has_type: it.type_annotation.is_some() && it.initializer.is_none(),
            is_property: it.accessibility.is_some() || it.readonly || it.r#override,
        }));
        all.extend(parameters.rest.as_ref().map(|it| Parameter {
            span: Span::new(it.rest.span.start, it.span.end),
            has_type: it.type_annotation.is_some(),
            is_property: false,
        }));
        if all.is_empty() {
            return;
        }
        let types = ctx.types();
        let options = &self.0;
        // TypeScript counts `this` as a parameter, too
        for (parameter, node) in all.iter().zip(types.ts_node(function).parameters()) {
            if parameter.is_property && !options.check_parameter_properties
                || options.ignore_inferred_types && !parameter.has_type
            {
                continue;
            }
            let ty = {
                let mut checker = types.checker();
                // The written type still knows its alias
                match node.type_node().filter(|_| parameter.has_type) {
                    Some(written) => checker.get_type_from_type_node(written),
                    None => checker.get_type_at_location(*node),
                }
            };
            if !is_type_readonly(types, ty, &options.allow, options.treat_methods_as_readonly)
                && !is_type_branded_literal_like(&mut types.checker(), ty)
            {
                let message = "Parameter should be a read only type.";
                ctx.diagnostic(OxcDiagnostic::warn(message).with_label(parameter.span));
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<PreferReadonlyParameterTypes>();
}
