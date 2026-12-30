use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{AssignmentTarget, BindingPattern, Expression},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::typescript_b::with_annotation,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct NoThisAlias(Box<Config>);

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
struct Config {
    /// Whether to ignore destructurings, such as `const { props, state } = this`.
    allow_destructuring: bool,
    /// Names to ignore, such as `["self"]` for `const self = this;`.
    allowed_names: Vec<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self { allow_destructuring: true, allowed_names: vec![] }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows giving `this` a second name.
    ///
    /// ### Why is this bad?
    ///
    /// Arrow functions keep `this`, so the second name is not needed.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// const self = this;
    /// setTimeout(function () {
    ///   self.doWork();
    /// });
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// setTimeout(() => {
    ///   this.doWork();
    /// });
    /// ```
    NoThisAlias,
    typescript,
    correctness,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow aliasing `this`.",
);

impl Rule for NoThisAlias {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let is_this = |value: &Expression| {
            matches!(value.without_parentheses(), Expression::ThisExpression(_))
        };
        // The span of the target, and its name if it is a plain identifier
        let (span, name) = match node.kind() {
            AstKind::VariableDeclarator(declarator)
                if declarator.init.as_ref().is_some_and(is_this) =>
            {
                let annotation = declarator.type_annotation.as_ref().map(|it| it.span);
                let name = match &declarator.id {
                    BindingPattern::BindingIdentifier(id) => Some(id.name.as_str()),
                    _ => None,
                };
                (with_annotation(declarator.id.span(), annotation), name)
            }
            AstKind::AssignmentExpression(assignment) if is_this(&assignment.right) => {
                let name = match &assignment.left {
                    AssignmentTarget::AssignmentTargetIdentifier(id) => Some(id.name.as_str()),
                    _ => None,
                };
                (assignment.left.span(), name)
            }
            _ => return,
        };
        self.report(ctx, span, name);
    }
}

impl NoThisAlias {
    fn report(&self, ctx: &LintContext, span: Span, name: Option<&str>) {
        let message = match name {
            None if self.0.allow_destructuring => return,
            None => "Unexpected aliasing of members of 'this' to local variables.",
            Some(name) if self.0.allowed_names.iter().any(|allowed| allowed == name) => return,
            Some(_) => "Unexpected aliasing of 'this' to local variable.",
        };
        ctx.diagnostic(OxcDiagnostic::warn(message).with_label(span));
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoThisAlias>();
}
