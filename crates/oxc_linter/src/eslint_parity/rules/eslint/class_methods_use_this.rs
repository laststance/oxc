use rustc_hash::FxHashSet;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{
        AccessorPropertyType, MethodDefinitionKind, MethodDefinitionType, PropertyDefinitionType,
        PropertyKey, TSAccessibility,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        ast_utils::{function_head_span, get_function_name_with_kind, get_static_property_name},
        estree_nodes::parent,
        typescript_extends::member_functions_without_this,
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct ClassMethodsUseThis(Box<Config>);

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct Config {
    /// Names of methods that are not checked. Private ones start with `#`.
    except_methods: FxHashSet<String>,
    /// Also checks arrow functions that are the value of a class field.
    enforce_for_class_fields: bool,
    /// Skips members with `override`.
    ignore_override_methods: bool,
    /// Skips members of classes with `implements`.
    ignore_classes_with_implements: Option<IgnoreImplements>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            except_methods: FxHashSet::default(),
            enforce_for_class_fields: true,
            ignore_override_methods: false,
            ignore_classes_with_implements: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
enum IgnoreImplements {
    /// Every member.
    All,
    /// Only the public ones.
    PublicFields,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires instance methods of a class to use `this`.
    ///
    /// ### Why is this bad?
    ///
    /// A method without `this` does not depend on the object, so it can be `static` or a plain
    /// function.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// class A {
    ///   foo() {
    ///     console.log("Hello World");
    ///   }
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// class A {
    ///   foo() {
    ///     this.bar = "Hello World";
    ///   }
    /// }
    /// ```
    ClassMethodsUseThis,
    eslint,
    restriction,
    tokens,
    config = Config,
    version = "1.100.0",
    short_description = "Enforce that class methods utilize `this`.",
);

/// What the original knows about the class member that holds a function.
struct Member<'c, 'a> {
    is_static: bool,
    is_override: bool,
    accessibility: Option<TSAccessibility>,
    key: &'c PropertyKey<'a>,
}

impl Config {
    /// Whether the node is an instance member that gets checked.
    fn is_checked_member<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) -> bool {
        let member = match node.kind() {
            AstKind::MethodDefinition(method)
                if method.r#type == MethodDefinitionType::MethodDefinition
                    && method.kind != MethodDefinitionKind::Constructor =>
            {
                Member {
                    is_static: method.r#static,
                    is_override: method.r#override,
                    accessibility: method.accessibility,
                    key: &method.key,
                }
            }
            AstKind::PropertyDefinition(property)
                if property.r#type == PropertyDefinitionType::PropertyDefinition
                    && self.enforce_for_class_fields =>
            {
                Member {
                    is_static: property.r#static,
                    is_override: property.r#override,
                    accessibility: property.accessibility,
                    key: &property.key,
                }
            }
            AstKind::AccessorProperty(property)
                if property.r#type == AccessorPropertyType::AccessorProperty
                    && self.enforce_for_class_fields =>
            {
                Member {
                    is_static: property.r#static,
                    is_override: property.r#override,
                    accessibility: property.accessibility,
                    key: &property.key,
                }
            }
            _ => return false,
        };
        if member.is_static || (self.ignore_override_methods && member.is_override) {
            return false;
        }
        let is_private = matches!(member.key, PropertyKey::PrivateIdentifier(_));
        if let Some(ignored) = self.ignore_classes_with_implements {
            let class = parent(parent(node.id(), ctx).id(), ctx).kind();
            let has_implements =
                matches!(class, AstKind::Class(class) if !class.implements.is_empty());
            let is_public = matches!(member.accessibility, None | Some(TSAccessibility::Public));
            if has_implements && (ignored == IgnoreImplements::All || (!is_private && is_public)) {
                return false;
            }
        }
        let name = match member.key {
            PropertyKey::StaticIdentifier(id) => id.name.to_string(),
            PropertyKey::PrivateIdentifier(id) => format!("#{}", id.name),
            PropertyKey::StaticStringLiteral(_)
            | PropertyKey::StaticNumericLiteral(_)
            | PropertyKey::StaticBigIntLiteral(_) => {
                get_static_property_name(member.key).unwrap_or_default()
            }
            // A computed name is never one of the excepted ones
            _ => return true,
        };
        !self.except_methods.contains(&name)
    }
}

impl Rule for ClassMethodsUseThis {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run_once(&self, ctx: &LintContext) {
        let config = &*self.0;
        for (function, member) in
            member_functions_without_this(ctx, config.enforce_for_class_fields)
        {
            if config.is_checked_member(member, ctx) {
                let name = get_function_name_with_kind(function, ctx);
                ctx.diagnostic(
                    OxcDiagnostic::warn(format!("Expected 'this' to be used by class {name}."))
                        .with_label(function_head_span(function, ctx)),
                );
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<ClassMethodsUseThis>();
}
