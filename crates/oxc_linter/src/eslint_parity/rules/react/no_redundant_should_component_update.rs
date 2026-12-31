use oxc_ast::AstType;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{context::LintContext, eslint_parity::utils::react::Kind, rule::Rule};

#[derive(Debug, Default, Clone)]
pub struct NoRedundantShouldComponentUpdate;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `shouldComponentUpdate` in a class that extends `React.PureComponent`.
    ///
    /// ### Why is this bad?
    ///
    /// `React.PureComponent` already compares props and state before an update. A `shouldComponentUpdate` in the same class replaces that check, so the class gains nothing from `PureComponent`.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// class Foo extends React.PureComponent {
    ///   shouldComponentUpdate() {
    ///     return this.props.a !== this.state.b;
    ///   }
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// class Foo extends React.Component {
    ///   shouldComponentUpdate() {
    ///     return this.props.a !== this.state.b;
    ///   }
    /// }
    /// ```
    NoRedundantShouldComponentUpdate,
    react,
    style,
    version = "1.100.0",
    short_description =
        "Disallow `shouldComponentUpdate` in a class that extends `React.PureComponent`.",
);

impl Rule for NoRedundantShouldComponentUpdate {
    fn run_once(&self, ctx: &LintContext) {
        if !ctx.nodes().contains(AstType::Class) {
            return;
        }
        let react = ctx.react();
        for class in react.nodes_of([Kind::ClassDeclaration, Kind::ClassExpression]) {
            let has_method = class
                .component_properties()
                .any(|member| member.key_name() == Some("shouldComponentUpdate"));
            if !has_method || !react.is_pure_component(class) {
                continue;
            }
            let id = class.get("id").or_else(|| class.parent()?.get("id"));
            let name = id.map_or("", |id| id.name().unwrap_or("undefined"));
            ctx.diagnostic(
                OxcDiagnostic::warn(format!(
                    "{name} does not need shouldComponentUpdate when extending React.PureComponent."
                ))
                .with_label(class.span()),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoRedundantShouldComponentUpdate>();
}
