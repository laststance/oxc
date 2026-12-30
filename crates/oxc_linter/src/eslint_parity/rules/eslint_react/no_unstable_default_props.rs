use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{BindingPattern, BindingProperty},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;

use crate::{
    context::LintContext,
    eslint_parity::utils::eslint_react::{
        CompilationMode, DEFAULT_COMPONENT_DETECTION_HINT, NamePattern, Settings,
        enclosing_function, expression_kind, function_components, human_readable_kind,
        identifier_name, member_object, object_type, params, unwrap_expression,
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct NoUnstableDefaultProps(Box<Options>);

/// The options in the form that the rule reads.
#[derive(Debug, Default, Clone)]
struct Options {
    safe_default_props: Vec<NamePattern>,
}

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct Config {
    /// Names of constructors, functions and objects whose results are fine as default values.
    /// `/pattern/flags` works too.
    safe_default_props: Vec<String>,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows objects, functions and other references as default values of props.
    ///
    /// ### Why is this bad?
    ///
    /// The default value is a new object on every render. An effect or a memoized child that depends on
    /// the prop then runs again each time, up to an endless loop. Put the value in a variable outside
    /// of the component.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// function List({ items = [] }) {
    ///   return items.map((item) => <li key={item.id}>{item.name}</li>);
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// const emptyItems = [];
    ///
    /// function List({ items = emptyItems }) {
    ///   return items.map((item) => <li key={item.id}>{item.name}</li>);
    /// }
    /// ```
    NoUnstableDefaultProps,
    eslint_react,
    perf,
    config = Config,
    alias = "x-no-unstable-default-props",
    version = "1.100.0",
    short_description = "Disallow default props that change on every render.",
);

impl Rule for NoUnstableDefaultProps {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        let config = serde_json::from_value::<DefaultRuleConfig<Config>>(value)?.into_inner();
        let safe_default_props = config
            .safe_default_props
            .iter()
            .map(|name| NamePattern::new(name))
            .collect::<Result<_, _>>()
            .map_err(serde::de::Error::custom)?;
        Ok(Self(Box::new(Options { safe_default_props })))
    }

    fn run_once(&self, ctx: &LintContext) {
        let compilation_mode = Settings::from_context(ctx).compilation_mode;
        // The React Compiler keeps such values stable
        if matches!(compilation_mode, CompilationMode::Infer | CompilationMode::All)
            || (compilation_mode == CompilationMode::Annotation
                && ctx
                    .nodes()
                    .program()
                    .directives
                    .iter()
                    .any(|directive| directive.directive == "use memo"))
        {
            return;
        }
        let safe_default_props: Vec<_> =
            self.0.safe_default_props.iter().map(NamePattern::matcher).collect();
        for component in function_components(DEFAULT_COMPONENT_DETECTION_HINT, ctx) {
            let Some(props) = params(component.node)
                .next()
                .and_then(crate::eslint_parity::utils::eslint_react::Param::plain_pattern)
            else {
                continue;
            };
            for property in destructured_props(props, component.node, ctx) {
                let BindingPattern::AssignmentPattern(value) = &property.value else { continue };
                let default = expression_kind(&value.right);
                if object_type(default, ctx)
                    .is_none_or(crate::eslint_parity::utils::eslint_react::ObjectType::is_from_hook)
                {
                    continue;
                }
                let is_safe = constructor_name(default).is_some_and(|name| {
                    safe_default_props.iter().any(|pattern| pattern.is_match(name))
                });
                if is_safe {
                    continue;
                }
                let kind = human_readable_kind(default);
                ctx.diagnostic(
                    OxcDiagnostic::warn(format!("A/an '{kind}' as default prop. This could lead to potential infinite render loop in React. Use a variable instead of '{kind}'."))
                        .with_label(default.span()),
                );
            }
        }
    }
}

/// Properties that a component takes from its props, in the parameter or in `const { a } = props`.
fn destructured_props<'a>(
    props: &'a BindingPattern<'a>,
    component: AstKind<'a>,
    ctx: &LintContext<'a>,
) -> Vec<&'a BindingProperty<'a>> {
    match props {
        BindingPattern::ObjectPattern(pattern) => pattern.properties.iter().collect(),
        BindingPattern::BindingIdentifier(name) => ctx
            .nodes()
            .iter()
            .filter_map(|node| {
                let AstKind::VariableDeclarator(declarator) = node.kind() else { return None };
                let BindingPattern::ObjectPattern(pattern) = &declarator.id else { return None };
                let init = expression_kind(declarator.init.as_ref()?);
                // Only the name counts, even if another variable hides the props
                (matches!(init, AstKind::IdentifierReference(it) if it.name == name.name)
                    && enclosing_function(node.kind(), ctx)?.node_id() == component.node_id())
                .then_some(&pattern.properties)
            })
            .flatten()
            .collect(),
        _ => vec![],
    }
}

/// `Name` in `new Name()`, `Name()` and `Name.create()`.
fn constructor_name(node: AstKind<'_>) -> Option<&str> {
    match node {
        AstKind::NewExpression(it) => identifier_name(expression_kind(&it.callee)),
        AstKind::CallExpression(it) => match unwrap_expression(&it.callee) {
            AstKind::IdentifierReference(callee) => Some(callee.name.as_str()),
            callee => identifier_name(expression_kind(member_object(callee)?)),
        },
        _ => None,
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUnstableDefaultProps>();
}
