use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{
        AccessorPropertyType, ClassElement, MethodDefinitionKind, MethodDefinitionType,
        PropertyDefinitionType,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct NoExtraneousClass {
    allow_constructor_only: bool,
    allow_empty: bool,
    allow_static_only: bool,
    allow_with_decorator: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows classes that are only used as namespaces.
    ///
    /// ### Why is this bad?
    ///
    /// A module does the same with less code.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// class Utils {
    ///   static format(value: string) {}
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// export function format(value: string) {}
    /// ```
    NoExtraneousClass,
    typescript,
    suspicious,
    config = NoExtraneousClass,
    version = "1.100.0",
    short_description = "Disallow classes used as namespaces.",
);

impl Rule for NoExtraneousClass {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::Class(class) = node.kind() else { return };
        if class.heritage.is_some() || self.allow_with_decorator && !class.decorators.is_empty() {
            return;
        }
        let span = match &class.id {
            Some(id) if class.is_declaration() => id.span,
            _ => class.span,
        };
        let report = |message: &'static str| {
            ctx.diagnostic(OxcDiagnostic::warn(message).with_label(span));
        };
        if class.body.body.is_empty() {
            if !self.allow_empty {
                report("Unexpected empty class.");
            }
            return;
        }
        let mut only_static = true;
        let mut only_constructor = true;
        for element in &class.body.body {
            if let ClassElement::MethodDefinition(method) = element
                && method.r#type == MethodDefinitionType::MethodDefinition
                && method.kind == MethodDefinitionKind::Constructor
            {
                // A parameter property makes a field, which is no static one
                let declares_field = method.value.params.items.iter().any(|param| {
                    param.accessibility.is_some() || param.readonly || param.r#override
                });
                if declares_field {
                    only_constructor = false;
                    only_static = false;
                }
                continue;
            }
            only_constructor = false;
            let is_of_instance = match element {
                ClassElement::PropertyDefinition(property) => {
                    property.r#type == PropertyDefinitionType::TSAbstractPropertyDefinition
                        || !property.r#static
                }
                ClassElement::MethodDefinition(method) => {
                    method.r#type == MethodDefinitionType::TSAbstractMethodDefinition
                        || !method.r#static
                }
                ClassElement::AccessorProperty(property) => {
                    property.r#type == AccessorPropertyType::TSAbstractAccessorProperty
                        || !property.r#static
                }
                ClassElement::TSIndexSignature(_) => true,
                ClassElement::StaticBlock(_) => false,
            };
            if is_of_instance {
                only_static = false;
            }
        }
        if only_constructor {
            if !self.allow_constructor_only {
                report("Unexpected class with only a constructor.");
            }
        } else if only_static && !self.allow_static_only {
            report("Unexpected class with only static properties.");
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoExtraneousClass>();
}
