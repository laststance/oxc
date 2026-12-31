use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;
use oxc_syntax::operator::UnaryOperator;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        typescript_b::estree_parent,
        typescript_extends_b::{
            MagicNumber, MagicNumberOptions, check_magic_number, outside_unions,
        },
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct NoMagicNumbers(Box<MagicNumberOptions>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
#[expect(clippy::struct_excessive_bools, reason = "these are the options of the original")]
struct Config {
    /// Whether numbers in object properties and member assignments are errors.
    detect_objects: bool,
    /// Whether a number constant has to be declared with `const`.
    enforce_const: bool,
    /// Numbers to allow, a bigint as a string such as `"1n"`.
    ignore: Vec<serde_json::Value>,
    /// Whether numbers that index an array are allowed.
    ignore_array_indexes: bool,
    /// Whether default values are allowed.
    ignore_default_values: bool,
    /// Whether first values of class fields are allowed.
    ignore_class_field_initial_values: bool,
    /// Whether values of enum members are allowed.
    ignore_enums: bool,
    /// Whether numbers in the types of a type alias are allowed.
    ignore_numeric_literal_types: bool,
    /// Whether values of `readonly` class properties are allowed.
    ignore_readonly_class_properties: bool,
    /// Whether numbers that index a type are allowed.
    ignore_type_indexes: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows a number that has no name.
    ///
    /// ### Why is this bad?
    ///
    /// The reader cannot tell what the number means.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// const total = price * 1.25;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// const TAX = 1.25;
    /// const total = price * TAX;
    /// ```
    NoMagicNumbers,
    typescript,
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
        if !matches!(node.kind(), AstKind::NumericLiteral(_) | AstKind::BigIntLiteral(_)) {
            return;
        }
        // typescript-estree drops the default of a rest parameter, `f(...a = 1)`, which does not
        // compile. It keeps that of `[...a = 1]`
        let mut around = ctx.nodes().ancestor_kinds(node.id());
        if matches!(around.next(), Some(AstKind::AssignmentPattern(_)))
            && matches!(around.next(), Some(AstKind::BindingRestElement(_)))
            && matches!(around.next(), Some(AstKind::FormalParameterRest(_)))
        {
            return;
        }
        match self.typescript_choice(node, ctx) {
            Some(true) => {}
            Some(false) => report_typescript(node, ctx),
            None => check_magic_number(node, &self.0, ctx),
        }
    }
}

impl NoMagicNumbers {
    /// What the options of the TypeScript rule say, or `None` if the core rule decides.
    fn typescript_choice(&self, node: &AstNode, ctx: &LintContext) -> Option<bool> {
        let parent = estree_parent(node.id(), ctx);
        let unary = match parent.kind() {
            AstKind::UnaryExpression(unary)
                if matches!(
                    unary.operator,
                    UnaryOperator::UnaryNegation | UnaryOperator::UnaryPlus
                ) =>
            {
                Some(unary.operator)
            }
            _ => None,
        };
        let negate = unary == Some(UnaryOperator::UnaryNegation);
        if self.0.ignore.contains(&MagicNumber::of_literal(node.kind(), negate)?) {
            return Some(true);
        }
        // What holds the number, and its sign if it has one
        let owner = if unary.is_some() { estree_parent(parent.id(), ctx) } else { parent };
        if matches!(owner.kind(), AstKind::TSEnumMember(_)) {
            return Some(self.0.ignore_enums);
        }
        let literal = if negate { owner } else { parent };
        if matches!(literal.kind(), AstKind::TSLiteralType(_)) {
            let mut above = estree_parent(literal.id(), ctx);
            if matches!(above.kind(), AstKind::TSUnionType(_)) {
                above = estree_parent(above.id(), ctx);
            }
            if matches!(above.kind(), AstKind::TSTypeAliasDeclaration(_)) {
                return Some(self.0.ignore_numeric_literal_types);
            }
        }
        if matches!(outside_unions(owner.id(), ctx).kind(), AstKind::TSIndexedAccessType(_)) {
            return Some(self.0.ignore_type_indexes);
        }
        if let AstKind::PropertyDefinition(property) = owner.kind()
            && property.readonly
            && !property.r#type.is_abstract()
        {
            return Some(self.0.ignore_readonly_class_properties);
        }
        None
    }
}

/// The report of the TypeScript rule itself, which only knows a `-` sign.
fn report_typescript(node: &AstNode, ctx: &LintContext) {
    let parent = estree_parent(node.id(), ctx);
    let raw = ctx.source_range(node.span());
    let (span, sign) = match parent.kind() {
        AstKind::UnaryExpression(unary) if unary.operator == UnaryOperator::UnaryNegation => {
            (unary.span, "-")
        }
        _ => (node.span(), ""),
    };
    ctx.diagnostic(OxcDiagnostic::warn(format!("No magic number: {sign}{raw}.")).with_label(span));
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoMagicNumbers>();
}
