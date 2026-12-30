use std::borrow::Cow;

use cow_utils::CowUtils;
use schemars::JsonSchema;
use serde::Deserialize;
use smallvec::SmallVec;

use oxc_ast::{AstKind, ast::*};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::ScopeId;
use oxc_syntax::symbol::SymbolId;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        browser_security_a::{
            Definition, Member, ModuleBinding, find_declaring_scope, identifier, is_test_file,
            object_key_name, require_binding, resolve_module_binding, scope_of, static_string,
        },
        ecma_regex::EcmaRegex,
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct NoUnsafeDompurifyConfig(Config);

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
struct Config {
    /// Also report form, style, SVG and MathML tags, and two output options.
    strict: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows a DOMPurify config that lets script through again.
    ///
    /// ### Why is this bad?
    ///
    /// The page trusts the sanitizer's output, so a weak config turns into cross-site scripting.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// import DOMPurify from "dompurify";
    /// DOMPurify.sanitize(html, { ADD_TAGS: ["script"] });
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// import DOMPurify from "dompurify";
    /// DOMPurify.sanitize(html, { ADD_TAGS: ["video"] });
    /// ```
    NoUnsafeDompurifyConfig,
    browser_security,
    restriction,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow a DOMPurify config that lets script through.",
);

impl Rule for NoUnsafeDompurifyConfig {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(config.into_inner()))
    }

    fn run_once(&self, ctx: &LintContext<'_>) {
        if is_test_file(ctx) {
            return;
        }
        for node in ctx.nodes().iter() {
            let AstKind::CallExpression(call) = node.kind() else { continue };
            let callee = call.callee.without_parentheses();
            if Member::of(callee)
                .is_some_and(|member| !member.is_named_one_of(&["sanitize", "setConfig"]))
            {
                continue;
            }
            let scope = scope_of(ctx, node.id());
            let Some(path) = purifier_path(ctx, callee, scope, &mut SmallVec::new()) else {
                continue;
            };
            // Where each method takes the config
            let position = match path.as_slice() {
                [method] if method == "sanitize" => 1,
                [method] if method == "setConfig" => 0,
                _ => continue,
            };
            let Some(config) = call
                .arguments
                .get(position)
                .and_then(Argument::as_expression)
                .and_then(|argument| config_object(ctx, argument, scope))
            else {
                continue;
            };
            for property in &config.properties {
                let ObjectPropertyKind::ObjectProperty(property) = property else { continue };
                let Some(option) = object_key_name(&property.key) else { continue };
                let value = property.value.without_parentheses();
                if let Some(problem) = problem_with(&option, value, self.0.strict) {
                    ctx.diagnostic(
                        OxcDiagnostic::warn(format!(
                            "🔒 CWE-79 OWASP:A05-Injection CVSS:6.1 | DOMPurify is configured with {problem}, which lets script run through the sanitizer. | MEDIUM [SOC2,PCI-DSS,GDPR,ISO27001]\n   Fix: Remove the option and rely on the defaults; if some markup must be kept, allow it by tag and attribute without script, event handlers or unknown protocols. | https://github.com/cure53/DOMPurify#can-i-configure-dompurify"
                        ))
                        .with_label(property.span),
                    );
                }
            }
        }
    }
}

/// The object literal that is passed, directly or through a variable that only holds it.
fn config_object<'a>(
    ctx: &LintContext<'a>,
    expression: &'a Expression<'a>,
    scope: ScopeId,
) -> Option<&'a ObjectExpression<'a>> {
    let expression = expression.without_parentheses();
    if let Expression::ObjectExpression(object) = expression {
        return Some(object);
    }
    let name = identifier(expression)?.name.as_str();
    let (variable, _) = find_declaring_scope(ctx, scope, name)?;
    let definitions = variable.definitions(ctx);
    let [Definition::Variable(declarator)] = definitions.as_slice() else { return None };
    let Some(Expression::ObjectExpression(object)) =
        declarator.init.as_ref().map(Expression::without_parentheses)
    else {
        return None;
    };
    variable.writes(ctx).iter().all(|write| write.is_initializer).then_some(&**object)
}

type Path<'a> = Vec<Cow<'a, str>>;

/// The members read from the DOMPurify module to get this value, or `None` if it is not from
/// there. An instance, made by calling the module, counts as the module.
fn purifier_path<'a>(
    ctx: &LintContext<'a>,
    expression: &'a Expression<'a>,
    scope: ScopeId,
    seen: &mut SmallVec<SymbolId, 8>,
) -> Option<Path<'a>> {
    let expression = expression.without_parentheses();
    if let Some(binding) = resolve_module_binding(ctx, expression, scope) {
        return module_path(binding);
    }
    match expression {
        Expression::TSNonNullExpression(wrapper) => {
            purifier_path(ctx, &wrapper.expression, scope, seen)
        }
        Expression::ChainExpression(chain) => match &chain.expression {
            // `require?.("dompurify")` is still the module
            ChainElement::CallExpression(call) => match require_binding(ctx, call, scope) {
                Some(Some(binding)) => module_path(binding),
                _ => instance(ctx, &call.callee, scope, seen),
            },
            ChainElement::TSNonNullExpression(wrapper) => {
                purifier_path(ctx, &wrapper.expression, scope, seen)
            }
            element => member_path(ctx, Member::of_chain_element(element)?, scope, seen),
        },
        Expression::CallExpression(call) => instance(ctx, &call.callee, scope, seen),
        Expression::NewExpression(new) => instance(ctx, &new.callee, scope, seen),
        Expression::Identifier(identifier) => {
            variable_path(ctx, identifier.name.as_str(), scope, seen)
        }
        _ => member_path(ctx, Member::of(expression)?, scope, seen),
    }
}

/// The path inside the module, if the binding is from DOMPurify.
fn module_path(binding: ModuleBinding<'_>) -> Option<Path<'_>> {
    matches!(binding.module.as_ref(), "dompurify" | "isomorphic-dompurify").then_some(binding.path)
}

/// `createDOMPurify(window)` gives the same API as the module.
fn instance<'a>(
    ctx: &LintContext<'a>,
    callee: &'a Expression<'a>,
    scope: ScopeId,
    seen: &mut SmallVec<SymbolId, 8>,
) -> Option<Path<'a>> {
    purifier_path(ctx, callee, scope, seen).filter(|path| path.is_empty())
}

fn member_path<'a>(
    ctx: &LintContext<'a>,
    member: Member<'a>,
    scope: ScopeId,
    seen: &mut SmallVec<SymbolId, 8>,
) -> Option<Path<'a>> {
    let name = member.property_name();
    let mut path = purifier_path(ctx, member.object, scope, seen)?;
    path.push(name?);
    Some(path)
}

fn variable_path<'a>(
    ctx: &LintContext<'a>,
    name: &str,
    scope: ScopeId,
    seen: &mut SmallVec<SymbolId, 8>,
) -> Option<Path<'a>> {
    let (variable, declaring) = find_declaring_scope(ctx, scope, name)?;
    let symbol = variable.symbol()?;
    let definitions = variable.definitions(ctx);
    let [Definition::Variable(declarator)] = definitions.as_slice() else { return None };
    if seen.contains(&symbol) {
        return None;
    }
    seen.push(symbol);
    let writes: SmallVec<_, 2> =
        variable.writes(ctx).into_iter().filter(|write| !write.is_initializer).collect();
    // Declared with a value and never written again, or declared empty and written once
    if writes.len() != usize::from(declarator.init.is_none()) {
        return None;
    }
    let source = match &declarator.init {
        Some(init) => init,
        None => writes.first()?.expression?,
    };
    let mut base = purifier_path(ctx, source, declaring?, seen)?;
    match &declarator.id {
        BindingPattern::BindingIdentifier(_) => Some(base),
        BindingPattern::ObjectPattern(pattern) => {
            let property = pattern.properties.iter().find(|property| {
                matches!(&property.value, BindingPattern::BindingIdentifier(value)
                    if value.name == name)
            })?;
            base.push(object_key_name(&property.key)?);
            Some(base)
        }
        _ => None,
    }
}

/// The strings of an array literal, in lowercase.
fn listed(value: &Expression<'_>) -> Vec<String> {
    let Expression::ArrayExpression(array) = value else { return Vec::new() };
    array
        .elements
        .iter()
        .filter_map(|element| static_string(element.as_expression()?))
        .map(|text| text.cow_to_lowercase().into_owned())
        .collect()
}

/// What the option's value opens up, in the words of the report.
fn problem_with(option: &str, value: &Expression<'_>, strict: bool) -> Option<String> {
    let is = |expected: bool| matches!(value, Expression::BooleanLiteral(literal) if literal.value == expected);
    let found = |wanted: &dyn Fn(&str) -> bool| listed(value).into_iter().find(|item| wanted(item));
    match option {
        "ALLOW_UNKNOWN_PROTOCOLS" => is(true).then(|| format!("{option}: true")),
        "SANITIZE_DOM" | "SAFE_FOR_XML" => is(false).then(|| format!("{option}: false")),
        "WHOLE_DOCUMENT" => (strict && is(true)).then(|| format!("{option}: true")),
        "RETURN_TRUSTED_TYPE" => (strict && is(false)).then(|| format!("{option}: false")),
        "ADD_TAGS" | "ALLOWED_TAGS" => found(&|tag| {
            matches!(tag, "script" | "iframe" | "object" | "embed" | "base" | "meta" | "link")
                || (strict
                    && matches!(
                        tag,
                        "form" | "input" | "textarea" | "select" | "style" | "svg" | "math"
                    ))
        })
        .map(|tag| format!("{option} with <{tag}>")),
        "ADD_ATTR" | "ALLOWED_ATTR" => found(&|attribute| {
            attribute == "srcdoc"
                || attribute
                    .strip_prefix("on")
                    .is_some_and(|rest| rest.starts_with(|char: char| char.is_ascii_lowercase()))
        })
        .map(|attribute| format!("{option} with {attribute}")),
        "ADD_URI_SAFE_ATTR" => found(&|attribute| {
            matches!(attribute, "href" | "src" | "action" | "formaction" | "xlink:href" | "data")
        })
        .map(|attribute| format!("{option} with {attribute}")),
        "ALLOWED_URI_REGEXP" => uri_regexp_problem(value),
        _ => None,
    }
}

fn uri_regexp_problem(value: &Expression<'_>) -> Option<String> {
    let Expression::RegExpLiteral(literal) = value else { return None };
    let pattern = literal.regex.pattern.text.as_str();
    let flags = literal.regex.flags.to_inline_string();
    // A sticky pattern has to match where the test starts, at the first character
    let tested = if flags.contains('y') {
        Cow::Owned(format!("^(?:{pattern})"))
    } else {
        Cow::Borrowed(pattern)
    };
    let accepts_script =
        EcmaRegex::new(&tested, &flags).is_ok_and(|regex| regex.is_match("javascript:alert(1)"));
    if accepts_script {
        return Some("ALLOWED_URI_REGEXP accepts javascript:".to_string());
    }
    (!is_anchored(pattern)).then(|| "an ALLOWED_URI_REGEXP that is not anchored with ^".to_string())
}

/// Splits a pattern at the `|` that no group or class holds.
fn alternatives(pattern: &str) -> Vec<&str> {
    let mut branches = Vec::new();
    let (mut depth, mut in_class, mut start) = (0_i32, false, 0);
    let mut chars = pattern.char_indices();
    while let Some((index, char)) = chars.next() {
        match char {
            '\\' => {
                chars.next();
            }
            _ if in_class => in_class = char != ']',
            '[' => in_class = true,
            '(' => depth += 1,
            ')' => depth -= 1,
            '|' if depth == 0 => {
                branches.push(&pattern[start..index]);
                start = index + 1;
            }
            _ => {}
        }
    }
    branches.push(&pattern[start..]);
    branches
}

/// The inside of a group that opens the branch, and what follows the group.
fn leading_group(branch: &str) -> Option<(&str, &str)> {
    let rest = branch.strip_prefix('(')?;
    let inner = if let Some(inner) = rest.strip_prefix("?:") {
        inner
    } else if let Some(named) = rest.strip_prefix("?<") {
        // `(?<name>`, but not the lookbehind `(?<=`
        let (name, inner) = named.split_once('>')?;
        let mut letters = name.chars();
        let is_name = letters
            .next()
            .is_some_and(|first| first.is_ascii_alphabetic() || matches!(first, '_' | '$'))
            && letters.all(|char| char.is_ascii_alphanumeric() || matches!(char, '_' | '$'));
        if !is_name {
            return None;
        }
        inner
    } else if rest.starts_with('?') {
        return None;
    } else {
        rest
    };
    let (mut depth, mut in_class) = (1_i32, false);
    let mut chars = inner.char_indices();
    while let Some((index, char)) = chars.next() {
        match char {
            '\\' => {
                chars.next();
            }
            _ if in_class => in_class = char != ']',
            '[' => in_class = true,
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return Some((&inner[..index], &inner[index + 1..]));
                }
            }
            _ => {}
        }
    }
    None
}

/// Whether every way through the pattern starts at `^`.
fn is_anchored(pattern: &str) -> bool {
    alternatives(pattern).into_iter().all(|branch| {
        branch.starts_with('^')
            || leading_group(branch).is_some_and(|(inside, after)| {
                // An optional group anchors nothing
                !after.starts_with(['?', '*']) && !after.starts_with("{0") && is_anchored(inside)
            })
    })
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUnsafeDompurifyConfig>();
}
