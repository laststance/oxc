use rustc_hash::FxHashSet;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{Expression, MemberExpression},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        ecma_regex::{EcmaRegex, deserialize_pattern},
        eslint_a::{is_global_reference, skip_chain_to_member, static_member_name},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct NewCap(Box<Config>);

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct Config {
    /// Requires `new` for names that start in lower case to be reported.
    new_is_cap: bool,
    /// Reports calls without `new` of names that start in upper case.
    cap_is_new: bool,
    /// Lower case names that `new` may be used with.
    new_is_cap_exceptions: FxHashSet<String>,
    /// A regular expression for more of them.
    #[serde(deserialize_with = "deserialize_pattern")]
    #[schemars(with = "Option<String>")]
    new_is_cap_exception_pattern: Option<EcmaRegex>,
    /// Upper case names that may be called without `new`.
    cap_is_new_exceptions: FxHashSet<String>,
    /// A regular expression for more of them.
    #[serde(deserialize_with = "deserialize_pattern")]
    #[schemars(with = "Option<String>")]
    cap_is_new_exception_pattern: Option<EcmaRegex>,
    /// Also checks properties.
    properties: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            new_is_cap: true,
            cap_is_new: true,
            new_is_cap_exceptions: FxHashSet::default(),
            new_is_cap_exception_pattern: None,
            cap_is_new_exceptions: FxHashSet::default(),
            cap_is_new_exception_pattern: None,
            properties: true,
        }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires names of constructors to start with a capital letter, and functions with such a
    /// name to be called with `new`.
    ///
    /// ### Why is this bad?
    ///
    /// The capital letter is how JavaScript code tells constructors from other functions.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// const friend = new person();
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const friend = new Person();
    /// ```
    NewCap,
    eslint,
    style,
    config = Config,
    version = "1.100.0",
    short_description = "Require constructor names to begin with a capital letter.",
);

#[derive(PartialEq, Eq)]
enum Case {
    Upper,
    Lower,
    Neither,
}

/// The case of the first character, `getCap` in the original.
fn case_of(name: &str) -> Case {
    let Some(first) = name.chars().next() else { return Case::Neither };
    if first.to_lowercase().eq(first.to_uppercase()) {
        Case::Neither
    } else if first.to_lowercase().eq([first]) {
        Case::Lower
    } else {
        Case::Upper
    }
}

/// The name that decides the case: the identifier, or the property of a member.
fn callee_name(callee: &Expression) -> Option<String> {
    match callee.without_parentheses() {
        Expression::Identifier(id) => Some(id.name.to_string()),
        callee => skip_chain_to_member(callee).and_then(static_member_name),
    }
}

/// Whether the expression is a built-in object, also as a property of `window` or `globalThis`.
fn is_global_built_in(expression: &Expression, name: &str, ctx: &LintContext) -> bool {
    let is_global = |id: &oxc_ast::ast::IdentifierReference| {
        is_global_reference(ctx.scope_manager(), &id.name, id.node_id())
    };
    if let Some(member) = skip_chain_to_member(expression) {
        let Expression::Identifier(object) = member.object().without_parentheses() else {
            return false;
        };
        return static_member_name(member).is_some_and(|property| property == name)
            && matches!(object.name.as_str(), "global" | "globalThis" | "self" | "window")
            && is_global(object);
    }
    matches!(
        expression.without_parentheses(),
        Expression::Identifier(id) if id.name == name && is_global(id)
    )
}

impl Config {
    /// Whether an exception covers the callee.
    fn is_allowed(
        &self,
        names: &FxHashSet<String>,
        pattern: Option<&EcmaRegex>,
        callee: &Expression,
        name: &str,
        ctx: &LintContext,
    ) -> bool {
        let text = ctx.source_range(callee.without_parentheses().span());
        if names.contains(name)
            || names.contains(text)
            || pattern.is_some_and(|pattern| pattern.is_match(text))
        {
            return true;
        }
        let Some(member) = skip_chain_to_member(callee) else { return false };
        // `Date.UTC` is the one built-in method with a capital name
        !self.properties || (name == "UTC" && is_global_built_in(member.object(), "Date", ctx))
    }
}

/// The span that the report points at: the property, or the callee.
fn name_span(callee: &Expression) -> Span {
    match skip_chain_to_member(callee) {
        Some(MemberExpression::ComputedMemberExpression(member)) => {
            member.expression.without_parentheses().span()
        }
        Some(MemberExpression::StaticMemberExpression(member)) => member.property.span,
        Some(MemberExpression::PrivateFieldExpression(member)) => member.field.span,
        None => callee.without_parentheses().span(),
    }
}

impl Rule for NewCap {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let config = &*self.0;
        match node.kind() {
            AstKind::NewExpression(expression) if config.new_is_cap => {
                let callee = &expression.callee;
                let Some(name) = callee_name(callee) else { return };
                if case_of(&name) != Case::Lower
                    || config.is_allowed(
                        &config.new_is_cap_exceptions,
                        config.new_is_cap_exception_pattern.as_ref(),
                        callee,
                        &name,
                        ctx,
                    )
                {
                    return;
                }
                ctx.diagnostic(
                    OxcDiagnostic::warn(
                        "A constructor name should not start with a lowercase letter.",
                    )
                    .with_label(name_span(callee)),
                );
            }
            AstKind::CallExpression(expression) if config.cap_is_new => {
                let callee = &expression.callee;
                let Some(name) = callee_name(callee) else { return };
                if case_of(&name) != Case::Upper
                    || config.is_allowed(
                        &config.cap_is_new_exceptions,
                        config.cap_is_new_exception_pattern.as_ref(),
                        callee,
                        &name,
                        ctx,
                    )
                {
                    return;
                }
                // These built-ins work without `new`
                if matches!(
                    name.as_str(),
                    "Array"
                        | "BigInt"
                        | "Boolean"
                        | "Date"
                        | "Error"
                        | "Function"
                        | "Number"
                        | "Object"
                        | "RegExp"
                        | "String"
                        | "Symbol"
                ) && is_global_built_in(callee, &name, ctx)
                {
                    return;
                }
                ctx.diagnostic(
                    OxcDiagnostic::warn(
                        "A function with a name starting with an uppercase letter should only be \
                         used as a constructor.",
                    )
                    .with_label(name_span(callee)),
                );
            }
            _ => {}
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NewCap>();
}
