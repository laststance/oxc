use cow_utils::CowUtils;
use lazy_regex::regex;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{ArrayPattern, BindingPattern, CallExpression},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        eslint_react::{
            Settings, ancestors, argument_kind, callee_name, climb_type_expressions,
            expression_kind, identifier_name, is_api_call, is_function_or_class, is_hook_name,
        },
        estree_nodes::annotated_span,
    },
    rule::{DefaultRuleConfig, Rule},
};

/// Functions that are cheap enough to call on every render.
const CHEAP_FUNCTIONS: [&str; 3] = ["Boolean", "String", "Number"];

const DESTRUCTURE: &str = "useState should be destructured into a value and setter pair, e.g., const [state, setState] = useState(...).";

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct UseState {
    /// Report calls whose result is not destructured into a value and a setter.
    enforce_assignment: bool,
    /// Report calls and `new` in the initial value. `useState(() => load())` runs them only once.
    enforce_lazy_initialization: bool,
    /// Report a setter that is not named `set` and then the name of the value.
    enforce_setter_name: bool,
}

impl Default for UseState {
    fn default() -> Self {
        Self {
            enforce_assignment: true,
            enforce_lazy_initialization: true,
            enforce_setter_name: true,
        }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Checks calls of `useState`: the result becomes a pair like `[count, setCount]`, both names fit
    /// together, and an expensive initial value comes from a function.
    ///
    /// ### Why is this bad?
    ///
    /// React ignores the initial value after the first render, but the call that makes it still runs
    /// on every render. Names that do not fit together make it hard to see which state a setter
    /// changes.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// function Counter() {
    ///   const [count, update] = useState(readCount());
    ///   return <button onClick={() => update(count + 1)}>{count}</button>;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// function Counter() {
    ///   const [count, setCount] = useState(() => readCount());
    ///   return <button onClick={() => setCount(count + 1)}>{count}</button>;
    /// }
    /// ```
    UseState,
    eslint_react,
    style,
    alias = "x-use-state",
    config = UseState,
    version = "1.100.0",
    short_description = "Enforce correct usage of `useState`.",
);

/// `snakeCase` of the package `string-ts`: the words of a name in lowercase, with `_` in between.
fn snake_case(name: &str) -> String {
    let spaced = regex!(r"[\[\]{}()|/\-\\\s_.]").replace_all(name, " ");
    let spaced = regex!("([a-zA-Z])([0-9])").replace_all(&spaced, "$1 $2");
    let spaced = regex!("([0-9])([a-zA-Z])").replace_all(&spaced, "$1 $2");
    let spaced = regex!(r"([a-zA-Z0-9_\-./])([^a-zA-Z0-9_\-./'])").replace_all(&spaced, "$1 $2");
    let spaced = regex!(r"([^a-zA-Z0-9_\-./'])([a-zA-Z0-9_\-./])").replace_all(&spaced, "$1 $2");
    let spaced = regex!("([a-z])([A-Z])").replace_all(&spaced, "$1 $2");
    let spaced = regex!("([A-Z])([A-Z][a-z])").replace_all(&spaced, "$1 $2");
    spaced.split_whitespace().collect::<Vec<_>>().join("_").cow_to_lowercase().into_owned()
}

/// Item of a pattern, where `None` stands for a hole or for the end of the pattern.
fn element_at<'a>(pattern: &'a ArrayPattern<'a>, index: usize) -> Option<(Span, Option<&'a str>)> {
    if let Some(element) = pattern.elements.get(index) {
        let element = element.as_binding_pattern()?;
        let name = match element {
            BindingPattern::BindingIdentifier(id) => Some(id.name.as_str()),
            _ => None,
        };
        return Some((element.span(), name));
    }
    let rest = pattern.rest.as_ref().filter(|_| pattern.elements.len() == index)?;
    Some((rest.span, None))
}

impl UseState {
    /// Reports calls in the initial value that run again on every render.
    fn check_initial_value<'a>(call: &'a CallExpression<'a>, ctx: &LintContext<'a>) {
        let Some(value) = call.arguments.first().map(argument_kind) else { return };
        for node in ctx.nodes() {
            let kind = node.kind();
            let (callee, is_call) = match kind {
                AstKind::CallExpression(it) => (&it.callee, true),
                AstKind::NewExpression(it) => (&it.callee, false),
                _ => continue,
            };
            if !value.span().contains_inclusive(kind.span()) {
                continue;
            }
            let Some(name) = identifier_name(expression_kind(callee)) else { continue };
            if CHEAP_FUNCTIONS.contains(&name) || is_call && is_hook_name(name) {
                continue;
            }
            // A function inside of the value does not run now
            let is_in_function = is_function_or_class(value)
                || ancestors(kind, ctx)
                    .take_while(|it| value.span().contains_inclusive(it.span()))
                    .any(is_function_or_class);
            if is_in_function || ancestors(kind, ctx).any(|it| is_api_call(it, "use", ctx)) {
                continue;
            }
            ctx.diagnostic(
                OxcDiagnostic::warn("To prevent re-computation, consider using lazy initial state for useState calls that involve function calls. Ex: 'useState(() => getValue())'.")
                    .with_label(kind.span()),
            );
        }
    }

    /// Reports a result that is not a pair of a value and its setter.
    fn check_result<'a>(&self, call: &'a CallExpression<'a>, ctx: &LintContext<'a>) {
        let report_assignment = |span: Span| {
            if self.enforce_assignment {
                ctx.diagnostic(OxcDiagnostic::warn(DESTRUCTURE).with_label(span));
            }
        };
        let (_, parent) = climb_type_expressions(AstKind::CallExpression(call), ctx);
        let declarator = match parent {
            AstKind::ReturnStatement(_) | AstKind::ArrowFunctionExpression(_) => return,
            AstKind::VariableDeclarator(declarator) => declarator,
            _ => return report_assignment(call.span),
        };
        let id_span = annotated_span(&declarator.id, declarator.type_annotation.as_deref());
        let BindingPattern::ArrayPattern(pattern) = &declarator.id else {
            return report_assignment(id_span);
        };
        let Some((value_span, value_name)) = element_at(pattern, 0) else {
            return report_assignment(id_span);
        };
        let Some((setter_span, setter_name)) = element_at(pattern, 1) else { return };
        if !self.enforce_setter_name {
            return;
        }
        let Some(value_name) = value_name else {
            // The original does not ask `enforceAssignment` here
            ctx.diagnostic(OxcDiagnostic::warn(DESTRUCTURE).with_label(value_span));
            return;
        };
        let fits = setter_name.is_some_and(|setter| {
            setter.starts_with("set")
                && snake_case(setter) == format!("set_{}", snake_case(value_name))
        });
        if !fits {
            ctx.diagnostic(
                OxcDiagnostic::warn("The setter should be named 'set' followed by the capitalized state variable name, e.g., 'setState' for 'state'.")
                    .with_label(setter_span),
            );
        }
    }
}

impl Rule for UseState {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::error::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn run_once(&self, ctx: &LintContext<'_>) {
        let settings = Settings::from_context(ctx);
        let additional_state_hooks = settings.additional_state_hooks.matcher();
        for node in ctx.nodes() {
            let AstKind::CallExpression(call) = node.kind() else { continue };
            let is_use_state = callee_name(&call.callee)
                .is_some_and(|name| name == "useState" || additional_state_hooks.is_match(name));
            if !is_use_state {
                continue;
            }
            if self.enforce_lazy_initialization {
                Self::check_initial_value(call, ctx);
            }
            self.check_result(call, ctx);
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<UseState>();
}
