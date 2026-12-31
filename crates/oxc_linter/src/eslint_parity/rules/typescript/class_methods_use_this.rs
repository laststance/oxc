use rustc_hash::FxHashSet;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{MethodDefinitionKind, PropertyKey, TSAccessibility},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        member_names::static_member_value,
        typescript::{eslint_utils_function_name, function_head_loc},
        typescript_extends::member_functions_without_this,
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct ClassMethodsUseThis(Box<Config>);

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
enum PublicFields {
    PublicFields,
}

/// `true` for all classes that implement an interface, or `"public-fields"`.
#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(untagged)]
enum IgnoreImplements {
    All(bool),
    PublicFields(PublicFields),
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Config {
    /// Enforces that functions used as instance field initializers utilize `this`.
    enforce_for_class_fields: bool,
    /// Allows specified method names to be ignored with this rule.
    except_methods: FxHashSet<String>,
    /// Whether to ignore class members of a class that `implements` a type.
    ignore_classes_that_implement_an_interface: IgnoreImplements,
    /// Whether to ignore members marked with the `override` modifier.
    ignore_override_methods: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            enforce_for_class_fields: true,
            except_methods: FxHashSet::default(),
            ignore_classes_that_implement_an_interface: IgnoreImplements::All(false),
            ignore_override_methods: false,
        }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires methods of classes to use `this`.
    ///
    /// ### Why is this bad?
    ///
    /// A method that does not use `this` can be static, or a function outside of the class.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// class A {
    ///   foo() {
    ///     console.log("Hello World");
    ///   }
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// class A {
    ///   foo() {
    ///     this.bar = "Hello World";
    ///   }
    /// }
    /// ```
    ClassMethodsUseThis,
    typescript,
    restriction,
    tokens,
    config = Config,
    version = "1.100.0",
    short_description = "Enforce that class methods utilize `this`.",
);

impl Rule for ClassMethodsUseThis {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run_once(&self, ctx: &LintContext) {
        for (function, member) in
            member_functions_without_this(ctx, self.0.enforce_for_class_fields)
        {
            if self.is_included(member, ctx) {
                let name = eslint_utils_function_name(function, ctx);
                ctx.diagnostic(
                    OxcDiagnostic::warn(format!("Expected 'this' to be used by class {name}."))
                        .with_label(function_head_loc(function, ctx)),
                );
            }
        }
    }
}

impl ClassMethodsUseThis {
    /// Whether the options ask this member to use `this`.
    fn is_included<'a>(&self, member: &AstNode<'a>, ctx: &LintContext<'a>) -> bool {
        let config = &self.0;
        let (key, is_static, is_override, accessibility, is_field) = match member.kind() {
            AstKind::MethodDefinition(method) => {
                if method.kind == MethodDefinitionKind::Constructor {
                    return false;
                }
                (&method.key, method.r#static, method.r#override, method.accessibility, false)
            }
            AstKind::PropertyDefinition(property) => (
                &property.key,
                property.r#static,
                property.r#override,
                property.accessibility,
                true,
            ),
            AstKind::AccessorProperty(property) => (
                &property.key,
                property.r#static,
                property.r#override,
                property.accessibility,
                true,
            ),
            _ => return false,
        };
        if is_static
            || is_field && !config.enforce_for_class_fields
            || config.ignore_override_methods && is_override
        {
            return false;
        }
        let implements = matches!(
            ctx.nodes().ancestor_kinds(member.id()).nth(1),
            Some(AstKind::Class(class)) if !class.implements.is_empty()
        );
        if implements {
            let is_public = matches!(accessibility, None | Some(TSAccessibility::Public));
            match config.ignore_classes_that_implement_an_interface {
                IgnoreImplements::All(true) => return false,
                IgnoreImplements::PublicFields(_) if is_public => return false,
                _ => {}
            }
        }
        if key.is_computed() || config.except_methods.is_empty() {
            return true;
        }
        let hash = if matches!(key, PropertyKey::PrivateIdentifier(_)) { "#" } else { "" };
        static_member_value(key, ctx)
            .is_none_or(|name| !config.except_methods.contains(&format!("{hash}{name}")))
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<ClassMethodsUseThis>();
}
