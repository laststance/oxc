use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;
use schemars::JsonSchema;
use serde::Deserialize;

use crate::{
    context::LintContext,
    eslint_parity::utils::react::{Kind, Node, React, Step},
    rule::{Rule, TupleRuleConfig},
    utils::AlwaysNever,
};

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires destructuring of `props`, `state` and `context`, or forbids it.
    ///
    /// `"always"` is the default. With `"never"`, the rule reports destructuring. The second option has `ignoreClassFields`, and `destructureInSignature: "always"`, which asks for the pattern in the parameters of a function component.
    ///
    /// ### Why is this bad?
    ///
    /// One style in all components makes it easier to see which props a component uses.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// const MyComponent = (props) => {
    ///   return <div id={props.id} />;
    /// };
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// const MyComponent = ({ id }) => {
    ///   return <div id={id} />;
    /// };
    /// ```
    DestructuringAssignment,
    react,
    style,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Require or forbid destructuring of `props`, `state` and `context`.",
);

#[derive(Debug, Default, Clone, Deserialize)]
pub struct DestructuringAssignment(Box<Config>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default)]
pub struct Config(AlwaysNever, Options);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct Options {
    /// Whether class fields may read `this.props.a`.
    ignore_class_fields: bool,
    /// Whether a function component has to destructure its props in its parameters.
    destructure_in_signature: Signature,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Signature {
    Always,
    #[default]
    Ignore,
}

/// Names of the first two parameters of the components around a node.
#[derive(Default)]
struct Parameters<'c>(Vec<[Option<&'c str>; 2]>);

impl<'c> Parameters<'c> {
    /// Name of a parameter in the closest component that gives it one.
    fn name(&self, index: usize) -> Option<&'c str> {
        self.0.iter().rev().find_map(|names| names[index])
    }
}

impl Rule for DestructuringAssignment {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<TupleRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run_once(&self, ctx: &LintContext) {
        if !ctx.may_have_components() {
            return;
        }
        let react = ctx.react();
        let is_always = self.0.0 == AlwaysNever::Always;
        let mut parameters = Parameters::default();
        for step in react.steps_of([
            Kind::FunctionDeclaration,
            Kind::FunctionExpression,
            Kind::ArrowFunctionExpression,
            Kind::MemberExpression,
            Kind::TSQualifiedName,
            Kind::VariableDeclarator,
        ]) {
            let node = match step {
                Step::Enter(node) => node,
                Step::Exit(node) => {
                    if node.kind().is_function_like()
                        && react.component(node, node.exit()).is_some()
                    {
                        parameters.0.pop();
                    }
                    continue;
                }
            };
            match node.kind() {
                kind if kind.is_function_like() => {
                    if react.component(node, node.enter()).is_none() {
                        continue;
                    }
                    let [props, context] = [0, 1].map(|index| node.nodes("params").nth(index));
                    parameters.0.push([props, context].map(|parameter| {
                        parameter.filter(|parameter| parameter.is(Kind::Identifier))?.name()
                    }));
                    let is_pattern = |parameter: Option<Node>| {
                        parameter.is_some_and(|parameter| parameter.is(Kind::ObjectPattern))
                    };
                    if !is_always && is_pattern(props) {
                        report(
                            react,
                            node,
                            "Must never use destructuring props assignment in SFC argument".into(),
                        );
                    } else if !is_always && is_pattern(context) {
                        report(
                            react,
                            node,
                            "Must never use destructuring context assignment in SFC argument"
                                .into(),
                        );
                    }
                }
                Kind::MemberExpression if is_always && !node.is_assignment_target() => {
                    self.check_member(react, node, &parameters);
                }
                // `typeof props.a.b`
                Kind::TSQualifiedName if is_always => {
                    let left = node.get("left").filter(|left| left.is(Kind::Identifier));
                    let name = left.and_then(Node::name);
                    if name.is_some()
                        && name == parameters.name(0)
                        && node.ancestors().any(|node| node.is(Kind::TSTypeQuery))
                        && react.parent_stateless_component(node, node.enter()).is_some()
                    {
                        report(react, node, "Must use destructuring props assignment".into());
                    }
                }
                Kind::VariableDeclarator
                    if node.get("id").is_some_and(|id| id.is(Kind::ObjectPattern)) =>
                {
                    self.check_declarator(react, node);
                }
                _ => {}
            }
        }
    }
}

impl DestructuringAssignment {
    /// `props.a` in a function component and `this.props.a` in any component.
    fn check_member(&self, react: React, node: Node, parameters: &Parameters) {
        let Some(object) = node.get("object") else { return };
        let now = node.enter();
        let use_destructuring =
            |name: &str| report(react, node, format!("Must use destructuring {name} assignment"));
        if let Some(name) = object.name()
            && (Some(name) == parameters.name(0) || Some(name) == parameters.name(1))
            && !node.is_true("optional")
            && react.parent_stateless_component(node, now).is_some()
        {
            use_destructuring(name);
        }
        let is_in_field = || node.ancestors().any(|node| node.is(Kind::PropertyDefinition));
        if let Some(name) = class_input(object)
            && react.parent_component(node, now).is_some()
            && !(self.0.1.ignore_class_fields && is_in_field())
        {
            use_destructuring(name);
        }
    }

    /// `const { a } = props` and `const { a } = this.props`.
    fn check_declarator(&self, react: React, node: Node) {
        let Some(init) = node.get("init") else { return };
        let now = node.enter();
        let block = react.block(react.scope_of(node));
        let component = block.and_then(|block| react.component(block, now));
        let name = init.name().filter(|name| matches!(*name, "props" | "context"));
        if self.0.0 == AlwaysNever::Never {
            let never = |name: &str| {
                report(react, node, format!("Must never use destructuring {name} assignment"));
            };
            if let Some(name) = name.filter(|_| component.is_some()) {
                never(name);
            }
            if let Some(name) = class_input(init)
                && react.parent_component(node, now).is_some()
            {
                never(name);
            }
            return;
        }
        if name != Some("props") || self.0.1.destructure_in_signature != Signature::Always {
            return;
        }
        let Some(component) = component else { return };
        // Another use of `props` needs the variable
        let uses = react.uses_in_scope(node, "props");
        if uses.is_none_or(|uses| uses > 1) {
            return;
        }
        let error = OxcDiagnostic::warn("Must destructure props in the function signature.")
            .with_label(node.span());
        let edits = component.nodes("params").next().and_then(|parameter| {
            let end = parameter
                .get("typeAnnotation")
                .map_or(parameter.span().end, |annotation| annotation.span().start);
            let parameter = Span::new(parameter.span().start, end);
            Some((parameter, node.get("id")?.text().to_string(), node.parent()?.span()))
        });
        let Some((parameter, pattern, declaration)) = edits else {
            react.context().diagnostic(error);
            return;
        };
        react.context().diagnostic_with_fix(error, |fixer| {
            let fixer = fixer.for_multifix();
            let mut fix = fixer.new_fix_with_capacity(2);
            fix.push(fixer.replace(parameter, pattern));
            fix.push(fixer.delete_range(declaration));
            fix.with_message("Destructure props in the function signature")
        });
    }
}

/// `props` in `this.props`, also for `context` and `state`.
fn class_input<'c>(node: Node<'c, '_>) -> Option<&'c str> {
    node.get("object").filter(|object| object.is(Kind::ThisExpression))?;
    node.property_name().filter(|name| matches!(*name, "props" | "context" | "state"))
}

fn report(react: React, node: Node, message: String) {
    react.context().diagnostic(OxcDiagnostic::warn(message).with_label(node.span()));
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<DestructuringAssignment>();
}
