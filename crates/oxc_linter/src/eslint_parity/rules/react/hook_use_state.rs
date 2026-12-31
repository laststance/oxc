use cow_utils::CowUtils;
use lazy_regex::{regex_captures, regex_is_match};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use schemars::JsonSchema;
use serde::Deserialize;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        react::{Kind, Node, React, is_object_method},
        react_presence::may_name,
        scope_manager::DefinitionKind,
    },
    fixer::{RuleFix, RuleFixer},
    rule::{DefaultRuleConfig, Rule},
};

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires that the result of `useState` goes into a value and a setter with matching names.
    ///
    /// The option `allowDestructuredState` allows `const [{ foo }, setState] = useState()`.
    ///
    /// ### Why is this bad?
    ///
    /// With names such as `color` and `setColor`, a reader sees which setter changes which value.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// import React from "react";
    /// export default function useColor() {
    ///   const useStateResult = React.useState();
    ///   const [color, updateColor] = React.useState();
    ///   return [useStateResult, color, updateColor];
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// import React from "react";
    /// export default function useColor() {
    ///   const [color, setColor] = React.useState();
    ///   return [color, setColor];
    /// }
    /// ```
    HookUseState,
    react,
    style,
    suggestion,
    config = HookUseState,
    version = "1.100.0",
    short_description = "Require a value and a setter with matching names for `useState`.",
);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct HookUseState {
    /// Whether the value may be an object or array pattern.
    allow_destructured_state: bool,
}

const MESSAGE: &str = "useState call is not destructured into value + setter pair";

impl Rule for HookUseState {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        DefaultRuleConfig::<Self>::from_value(value).map(DefaultRuleConfig::into_inner)
    }

    fn run_once(&self, ctx: &LintContext) {
        if !may_name("useState", ctx) {
            return;
        }
        let react = ctx.react();
        let mut imports = Imports::default();
        for node in react.nodes_of([Kind::ImportDeclaration, Kind::CallExpression]) {
            match node.kind() {
                Kind::ImportDeclaration => imports.add(node),
                Kind::CallExpression if imports.is_use_state(node, react) => {
                    self.check(node, &imports, ctx);
                }
                _ => {}
            }
        }
    }
}

impl HookUseState {
    /// Checks one call of `useState`.
    fn check<'c, 'a>(&self, call: Node<'c, 'a>, imports: &Imports<'c, 'a>, ctx: &LintContext) {
        let Some(parent) = call.parent().filter(|parent| !parent.is(Kind::ReturnStatement)) else {
            return;
        };
        let pattern = parent
            .get("id")
            .filter(|id| parent.is(Kind::VariableDeclarator) && id.is(Kind::ArrayPattern));
        let Some(pattern) = pattern else {
            ctx.diagnostic(OxcDiagnostic::warn(MESSAGE).with_label(call.span()));
            return;
        };
        let elements: Vec<_> = pattern.list("elements").collect();
        let element = |index: usize| elements.get(index).copied().flatten();
        let (value, setter) = (element(0), element(1));
        let is_pattern = |node: Option<Node>| {
            node.is_some_and(|node| matches!(node.kind(), Kind::ArrayPattern | Kind::ObjectPattern))
        };
        let is_value_destructured = is_pattern(value) && !is_pattern(setter);
        if self.allow_destructured_state && is_value_destructured {
            return;
        }
        let name = value.and_then(Node::name);
        let setter_names = name.and_then(setter_names);
        let is_pair = elements.len() == 2
            && setter_names.as_ref().is_some_and(|names| {
                setter
                    .and_then(Node::name)
                    .is_some_and(|setter| names.iter().any(|name| name == setter))
            });
        if is_pair {
            return;
        }
        if is_value_destructured {
            ctx.diagnostic(
                OxcDiagnostic::warn(format!("{MESSAGE} (you can allow destructuring by enabling \"allowDestructuredState\" option)"))
                    .with_label(pattern.span()),
            );
            return;
        }
        let use_memo = (value.is_some() && elements.len() == 1 && call.count("arguments") == 1)
            .then(|| imports.replace_with_use_memo(call, pattern, name, ctx));
        let use_pair = name.zip(setter_names).map(|(name, [setter, _])| {
            RuleFixer::new(FixKind::Suggestion, ctx)
                .replace(pattern.span(), format!("[{name}, {setter}]"))
                .with_message("Destructure useState call into value + setter pair")
        });
        ctx.diagnostic_with_suggestions(
            OxcDiagnostic::warn(MESSAGE).with_label(pattern.span()),
            use_memo.into_iter().chain(use_pair),
        );
    }
}

/// Names that fit a value: `setIoBuffer` and `setIOBuffer` for `ioBuffer`.
///
/// @returns `None` if the value does not start with a lower-case letter.
fn setter_names(value: &str) -> Option<[String; 2]> {
    let (_, prefix, suffix) = regex_captures!("^([a-z]+)(.*)", value)?;
    let (first, rest) = prefix.split_at(1);
    Some([
        format!("set{}{rest}{suffix}", first.cow_to_ascii_uppercase()),
        format!("set{}{suffix}", prefix.cow_to_ascii_uppercase()),
    ])
}

/// What the file has imported from `react` so far.
#[derive(Default)]
struct Imports<'c, 'a> {
    /// Name of the first default import.
    default: Option<&'c str>,
    /// Specifiers such as `useState` and `useState as useReactState`.
    named: Vec<Node<'c, 'a>>,
}

impl<'c, 'a> Imports<'c, 'a> {
    fn add(&mut self, declaration: Node<'c, 'a>) {
        if declaration.get("source").is_none_or(|source| source.value().as_str() != Some("react")) {
            return;
        }
        for specifier in declaration.nodes("specifiers") {
            match specifier.kind() {
                Kind::ImportDefaultSpecifier => {
                    self.default = self.default.or(local_name(specifier));
                }
                Kind::ImportSpecifier => self.named.push(specifier),
                _ => {}
            }
        }
    }

    /// The first specifier for an export of `react`.
    fn named(&self, imported: &str) -> Option<Node<'c, 'a>> {
        self.named.iter().copied().find(|specifier| imported_name(*specifier) == Some(imported))
    }

    /// The hook that a local name stands for. The last import of a name counts.
    fn hook(&self, local: &str) -> Option<&'c str> {
        self.named
            .iter()
            .rfind(|specifier| {
                local_name(**specifier) == Some(local)
                    && imported_name(**specifier).is_some_and(is_hook_name)
            })
            .and_then(|specifier| imported_name(*specifier))
    }

    /// `isReactHookCall(node, ['useState'])`, with its quirk that one use of an imported hook in
    /// the scope is enough to take `useState()` for the hook, imported or not.
    fn is_use_state(&self, call: Node, react: React) -> bool {
        let Some(callee) = call.get("callee") else { return false };
        // The first use of a name in the scope of the call. Returns what the name is, and whether
        // something else than an import declares it.
        let find_use = |is_wanted: &dyn Fn(&str) -> bool| {
            let scopes = react.context().scope_manager();
            let scope = &scopes.scopes[react.scope_of(call)];
            let mut references = scope.references.iter().map(|index| &scopes.references[*index]);
            let reference = references.find(|reference| is_wanted(reference.identifier.name))?;
            let variable = &scopes.variables[reference.resolved?];
            let is_shadowed = variable
                .defs
                .iter()
                .any(|definition| definition.kind != DefinitionKind::ImportBinding);
            Some((variable.name, is_shadowed))
        };
        let name = if callee.is(Kind::MemberExpression) {
            // `React.useState()`
            let object = callee.get("object").filter(|object| object.is(Kind::Identifier));
            let object = object.and_then(Node::name).filter(|name| Some(*name) == self.default);
            let property = callee.get("property").filter(|property| property.is(Kind::Identifier));
            let Some((object, name)) = object.zip(property.and_then(Node::name)) else {
                return false;
            };
            if !is_hook_name(name) || find_use(&|name| name == object).is_none_or(|(_, is)| is) {
                return false;
            }
            name
        } else {
            // `useState()`
            let Some(name) = callee.name().filter(|name| is_hook_name(name)) else { return false };
            if self.named.is_empty() {
                return false;
            }
            let hook = find_use(&|name| self.hook(name).is_some() || is_object_method(name));
            if hook.is_none_or(|(hook, is_shadowed)| is_shadowed && hook == name) {
                return false;
            }
            name
        };
        self.hook(name).unwrap_or(name) == "useState"
    }

    /// Changes `const [a] = useState(b)` to `const a = useMemo(() => b, [])`.
    fn replace_with_use_memo(
        &self,
        call: Node,
        pattern: Node,
        name: Option<&str>,
        ctx: &LintContext,
    ) -> RuleFix {
        let imported = self.named("useMemo");
        let use_memo = match (imported.and_then(local_name), self.default) {
            (Some(local), _) => local.to_string(),
            (None, Some(default)) => format!("{default}.useMemo"),
            (None, None) => "useMemo".to_string(),
        };
        let fixer = RuleFixer::new(FixKind::Suggestion, ctx).for_multifix();
        let mut fix = fixer.new_fix_with_capacity(3);
        if let Some(use_state) = self.named("useState")
            && (imported.is_none() || self.default.is_some())
        {
            fix.push(fixer.insert_text_after_range(use_state.span(), ", useMemo"));
        }
        // The original writes `undefined` for a pattern such as `[a = 1]`
        fix.push(fixer.replace(pattern.span(), name.unwrap_or("undefined").to_string()));
        let argument = call.nodes("arguments").next().map_or("", Node::text);
        fix.push(fixer.replace(call.span(), format!("{use_memo}(() => {argument}, [])")));
        fix.with_message("Replace useState call with useMemo")
    }
}

fn is_hook_name(name: &str) -> bool {
    regex_is_match!("^use[A-Z]", name)
}

fn local_name<'c>(specifier: Node<'c, '_>) -> Option<&'c str> {
    specifier.get("local")?.name()
}

fn imported_name<'c>(specifier: Node<'c, '_>) -> Option<&'c str> {
    specifier.get("imported")?.name()
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<HookUseState>();
}
