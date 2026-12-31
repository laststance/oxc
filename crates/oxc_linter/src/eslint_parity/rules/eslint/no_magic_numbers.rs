use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::AstKind;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::typescript_extends_b::{
        MagicNumber, MagicNumberOptions, check_magic_number,
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct NoMagicNumbers(Box<MagicNumberOptions>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
#[expect(clippy::struct_excessive_bools, reason = "these are the options of the original")]
struct Config {
    /// Whether to check numbers in objects too.
    detect_objects: bool,
    /// Whether a variable for a number has to be a `const`.
    enforce_const: bool,
    /// Numbers that are allowed. A bigint is a string such as `"1n"`.
    ignore: Vec<serde_json::Value>,
    /// Whether to ignore the index in `list[2]`.
    ignore_array_indexes: bool,
    /// Whether to ignore default values.
    ignore_default_values: bool,
    /// Whether to ignore the first value of a class field.
    ignore_class_field_initial_values: bool,
    /// Whether to ignore members of an enum.
    ignore_enums: bool,
    /// Whether to ignore numbers in a type alias.
    ignore_numeric_literal_types: bool,
    /// Whether to ignore `readonly` class fields.
    ignore_readonly_class_properties: bool,
    /// Whether to ignore the index in the type `List[2]`.
    ignore_type_indexes: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports numbers that stand in the code without a name.
    ///
    /// ### Why is this bad?
    ///
    /// A reader has to guess what the number means. A constant says it, and holds the value in one
    /// place.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// const total = price * 1.1;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const TAX = 1.1;
    /// const total = price * TAX;
    /// ```
    NoMagicNumbers,
    eslint,
    style,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow magic numbers.",
);

impl Rule for NoMagicNumbers {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        let config = serde_json::from_value::<DefaultRuleConfig<Config>>(value)?.into_inner();
        Ok(Self(Box::new(MagicNumberOptions {
            detect_objects: config.detect_objects,
            enforce_const: config.enforce_const,
            ignore: config.ignore.iter().filter_map(MagicNumber::from_option).collect(),
            ignore_array_indexes: config.ignore_array_indexes,
            ignore_default_values: config.ignore_default_values,
            ignore_class_field_initial_values: config.ignore_class_field_initial_values,
            ignore_enums: config.ignore_enums,
            ignore_numeric_literal_types: config.ignore_numeric_literal_types,
            ignore_readonly_class_properties: config.ignore_readonly_class_properties,
            ignore_type_indexes: config.ignore_type_indexes,
        })))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        if matches!(node.kind(), AstKind::NumericLiteral(_) | AstKind::BigIntLiteral(_)) {
            check_magic_number(node, &self.0, ctx);
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoMagicNumbers>();
}
