use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{Expression, MethodDefinitionType, PropertyDefinitionType, PropertyKey},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Kind;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::eslint_tokens::can_tokens_be_adjacent,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct NoUselessComputedKey(Config);

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct Config {
    /// Whether to check members of classes too.
    enforce_for_class_members: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self { enforce_for_class_members: true }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows a string or a number in the brackets of a computed key.
    ///
    /// ### Why is this bad?
    ///
    /// `{ ["a"]: 1 }` and `{ "a": 1 }` mean the same, and the second one is easier to read.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// const point = { ["x"]: 1 };
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const point = { x: 1, [name]: 2 };
    /// ```
    NoUselessComputedKey,
    eslint,
    style,
    tokens,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow unnecessary computed property keys in objects and classes.",
);

/// Whether the key means something else without the brackets.
#[derive(Clone, Copy)]
enum Place {
    Object,
    Pattern,
    Method { is_static: bool },
    Field { is_static: bool },
}

impl Place {
    fn is_special(self, name: &str) -> bool {
        match self {
            // `{ "__proto__": value }` sets the prototype
            Self::Object => name == "__proto__",
            Self::Pattern => false,
            Self::Method { is_static: true } => name == "prototype",
            Self::Method { is_static: false } | Self::Field { is_static: false } => {
                name == "constructor"
            }
            Self::Field { is_static: true } => matches!(name, "constructor" | "prototype"),
        }
    }
}

impl NoUselessComputedKey {
    /// The property that the node is, with its key.
    fn property<'a>(&self, node: &AstNode<'a>) -> Option<(&'a PropertyKey<'a>, Place)> {
        let checks_classes = self.0.enforce_for_class_members;
        Some(match node.kind() {
            AstKind::ObjectProperty(property) => (&property.key, Place::Object),
            AstKind::ObjectMethodProperty(method) => (&method.key, Place::Object),
            AstKind::BindingProperty(property) => (&property.key, Place::Pattern),
            AstKind::AssignmentTargetPropertyProperty(property) => (&property.name, Place::Pattern),
            AstKind::MethodDefinition(method)
                if checks_classes && method.r#type == MethodDefinitionType::MethodDefinition =>
            {
                (&method.key, Place::Method { is_static: method.r#static })
            }
            AstKind::PropertyDefinition(property)
                if checks_classes
                    && property.r#type == PropertyDefinitionType::PropertyDefinition =>
            {
                (&property.key, Place::Field { is_static: property.r#static })
            }
            _ => return None,
        })
    }
}

impl Rule for NoUselessComputedKey {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(config.into_inner()))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        if !matches!(
            node.kind(),
            AstKind::ObjectProperty(_)
                | AstKind::ObjectMethodProperty(_)
                | AstKind::BindingProperty(_)
                | AstKind::AssignmentTargetPropertyProperty(_)
                | AstKind::MethodDefinition(_)
                | AstKind::PropertyDefinition(_)
        ) {
            return;
        }
        let Some((key, place)) = self.property(node) else { return };
        // Only a computed key is an expression
        let key = match key.as_expression().map(Expression::without_parentheses) {
            Some(Expression::StringLiteral(literal))
                if !literal.value.as_str().is_some_and(|name| place.is_special(name)) =>
            {
                literal.span
            }
            Some(Expression::NumericLiteral(literal)) => literal.span,
            _ => return,
        };
        let text = ctx.source_range(key);
        let diagnostic =
            OxcDiagnostic::warn(format!("Unnecessarily computed property [{text}] found."))
                .with_label(node.span());
        let source_code = ctx.source_code();
        let brackets = source_code
            .token_before_of(key.start, Kind::LBrack)
            .zip(source_code.token_after_of(key.end, Kind::RBrack))
            .map(|(left, right)| Span::new(left.start(), right.end()))
            .filter(|span| !source_code.comments_exist_between(span.start, span.end));
        let Some(brackets) = brackets else {
            ctx.diagnostic(diagnostic);
            return;
        };
        // `get[2]() {}` would turn into `get2() {}`
        let needs_space = source_code.token_before(brackets.start).is_some_and(|before| {
            before.end() == brackets.start
                && source_code.first_token(key).is_some_and(|first| {
                    !can_tokens_be_adjacent(before.kind(), Some(first.kind()), text)
                })
        });
        ctx.diagnostic_with_fix(diagnostic, |fixer| {
            fixer.replace(brackets, if needs_space { format!(" {text}") } else { text.to_string() })
        });
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUselessComputedKey>();
}
