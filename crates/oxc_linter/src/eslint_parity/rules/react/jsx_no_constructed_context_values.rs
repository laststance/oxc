use rustc_hash::{FxHashMap, FxHashSet};
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{
        Expression, JSXAttributeItem, JSXAttributeName, JSXAttributeValue, JSXElementName,
        JSXOpeningElement,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};

use crate::{
    context::LintContext,
    eslint_parity::{
        source_code::is_line_break,
        utils::{
            react::Kind,
            scope_manager::{DefinitionKind, ScopeIndex},
        },
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct JsxNoConstructedContextValues;

/// The original sets `schema: false`, so it accepts any option and reads none.
#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[expect(clippy::empty_structs_with_brackets, reason = "the schema of a unit struct is `null`")]
pub struct Config {}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows a value of a context provider that is new on every render.
    ///
    /// ### Why is this bad?
    ///
    /// Every component that reads the context renders again, even if nothing changed.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// function App() {
    ///   return <Context.Provider value={{ foo: "bar" }} />;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// const value = { foo: "bar" };
    /// function App() {
    ///   return <Context.Provider value={value} />;
    /// }
    /// ```
    JsxNoConstructedContextValues,
    react,
    perf,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow constructed values of context providers.",
);

/// What makes a value new on every render.
struct Construction {
    kind: &'static str,
    /// The expression or function that builds the value.
    node: Span,
    /// Where a name stands for it, and the name.
    usage: Option<(Span, String)>,
}

impl Construction {
    fn new(kind: &'static str, node: Span) -> Self {
        Self { kind, node, usage: None }
    }
}

/// `isConstruction`. Names are only looked up in the scope of the tag.
///
/// @param seen - Names that are being looked up, so that `const a = a;` ends.
fn construction<'a>(
    expression: &Expression<'a>,
    scope: ScopeIndex,
    seen: &mut FxHashSet<&'a str>,
    ctx: &LintContext<'a>,
) -> Option<Construction> {
    let expression = expression.without_parentheses();
    let span = expression.span();
    match expression {
        Expression::RegExpLiteral(_) => Some(Construction::new("regular expression", span)),
        Expression::Identifier(identifier) => {
            let name = identifier.name.as_str();
            let scopes = ctx.scope_manager();
            let variable = scopes.variable_in(scope, name)?;
            let definition = scopes.variables[variable].defs.last()?;
            if !matches!(definition.kind, DefinitionKind::Variable | DefinitionKind::FunctionName) {
                return None;
            }
            let usage = Some((identifier.span, name.to_string()));
            let init = match ctx.nodes().kind(definition.node) {
                AstKind::Function(function)
                    if function.is_declaration() && function.body.is_some() =>
                {
                    return Some(Construction {
                        kind: "function declaration",
                        node: function.span,
                        usage,
                    });
                }
                AstKind::VariableDeclarator(declarator) => declarator.init.as_ref()?,
                _ => return None,
            };
            if !seen.insert(name) {
                return None;
            }
            let found = construction(init, scope, seen, ctx);
            seen.remove(name);
            found.map(|found| Construction { usage, ..found })
        }
        Expression::ObjectExpression(_) => Some(Construction::new("object", span)),
        Expression::ArrayExpression(_) => Some(Construction::new("array", span)),
        Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_) => {
            Some(Construction::new("function expression", span))
        }
        Expression::ClassExpression(_) => Some(Construction::new("class expression", span)),
        Expression::NewExpression(_) => Some(Construction::new("new expression", span)),
        Expression::ConditionalExpression(conditional) => {
            construction(&conditional.consequent, scope, seen, ctx)
                .or_else(|| construction(&conditional.alternate, scope, seen, ctx))
        }
        Expression::LogicalExpression(logical) => construction(&logical.left, scope, seen, ctx)
            .or_else(|| construction(&logical.right, scope, seen, ctx)),
        Expression::StaticMemberExpression(member) => {
            member_construction(&member.object, scope, seen, ctx)
        }
        Expression::ComputedMemberExpression(member) => {
            member_construction(&member.object, scope, seen, ctx)
        }
        Expression::PrivateFieldExpression(member) => {
            member_construction(&member.object, scope, seen, ctx)
        }
        Expression::JSXFragment(_) => Some(Construction::new("JSX fragment", span)),
        Expression::JSXElement(_) => Some(Construction::new("JSX element", span)),
        Expression::AssignmentExpression(assignment) => {
            let found = construction(&assignment.right, scope, seen, ctx)?;
            // An assignment has no name, so the message shows `undefined`
            Some(Construction {
                kind: "assignment expression",
                node: found.node,
                usage: Some((span, "undefined".to_string())),
            })
        }
        Expression::TSAsExpression(expression) => {
            construction(&expression.expression, scope, seen, ctx)
        }
        _ => None,
    }
}

/// A member of something new is new too. The original points at the object.
fn member_construction<'a>(
    object: &Expression<'a>,
    scope: ScopeIndex,
    seen: &mut FxHashSet<&'a str>,
    ctx: &LintContext<'a>,
) -> Option<Construction> {
    let found = construction(object, scope, seen, ctx)?;
    let object = object.without_parentheses();
    let name = match object {
        Expression::Identifier(identifier) => identifier.name.to_string(),
        _ => "undefined".to_string(),
    };
    Some(Construction { usage: Some((object.span(), name)), ..found })
}

/// `isReactContext`: whether a name holds what `createContext` returns.
fn is_context(node: NodeId, name: &str, ctx: &LintContext) -> bool {
    let scopes = ctx.scope_manager();
    let Some(variable) = scopes.variable_by_name(scopes.scope_of(node, ctx), name) else {
        return false;
    };
    let Some(definition) = scopes.variables[variable].defs.first() else { return false };
    let AstKind::VariableDeclarator(declarator) = ctx.nodes().kind(definition.node) else {
        return false;
    };
    let Some(Expression::CallExpression(call)) =
        declarator.init.as_ref().map(Expression::without_parentheses)
    else {
        return false;
    };
    let (object, property) = match call.callee.without_parentheses() {
        Expression::Identifier(callee) => return callee.name == "createContext",
        Expression::StaticMemberExpression(member) => {
            (&member.object, member.property.name.as_str())
        }
        Expression::ComputedMemberExpression(member) => {
            match member.expression.without_parentheses() {
                Expression::Identifier(property) => (&member.object, property.name.as_str()),
                _ => return false,
            }
        }
        _ => return false,
    };
    property == "createContext"
        && matches!(
            object.without_parentheses(),
            Expression::Identifier(object) if object.name == "React"
        )
}

/// What a provider tag passes as `value`, if that is new on every render.
fn constructed_value<'a>(
    node: NodeId,
    element: &JSXOpeningElement<'a>,
    ctx: &LintContext<'a>,
) -> Option<Construction> {
    match &element.name {
        JSXElementName::MemberExpression(member) if member.property.name == "Provider" => {}
        JSXElementName::Identifier(name) if is_context(node, &name.name, ctx) => {}
        JSXElementName::IdentifierReference(name) if is_context(node, &name.name, ctx) => {}
        _ => return None,
    }
    let value = element.attributes.iter().find_map(|item| match item {
        JSXAttributeItem::Attribute(attribute)
            if matches!(
                &attribute.name,
                JSXAttributeName::Identifier(name) if name.name == "value"
            ) =>
        {
            Some(&attribute.value)
        }
        _ => None,
    })?;
    let Some(JSXAttributeValue::ExpressionContainer(container)) = value else { return None };
    let expression = container.expression.as_expression()?;
    let scope = ctx.scope_manager().scope_of(node, ctx);
    construction(expression, scope, &mut FxHashSet::default(), ctx)
}

/// The line of an offset, counted from 1 as ESLint does.
fn line_number(text: &str, offset: u32) -> usize {
    let is_break = |(at, char): &(usize, char)| {
        // `\r\n` is one break
        is_line_break(*char) && !(*char == '\r' && text[at + 1..].starts_with('\n'))
    };
    text[..offset as usize].char_indices().filter(is_break).count() + 1
}

impl Rule for JsxNoConstructedContextValues {
    fn run_once(&self, ctx: &LintContext) {
        // Tags that would be reported if a component is around them, by where they start
        let mut found: FxHashMap<u32, Construction> = ctx
            .nodes()
            .iter()
            .filter_map(|node| {
                let AstKind::JSXOpeningElement(element) = node.kind() else { return None };
                Some((element.span.start, constructed_value(node.id(), element, ctx)?))
            })
            .collect();
        // Finding the components reads the whole file, so only do it for such a tag
        if found.is_empty() {
            return;
        }
        let react = ctx.react();
        let line = |offset: u32| line_number(ctx.source_text(), offset);
        for element in react.nodes().filter(|node| node.is(Kind::JSXElement)) {
            // An element starts where its opening tag does
            let Some(construction) = found.remove(&element.span().start) else { continue };
            let Some(opening) = element.get("openingElement") else { continue };
            if react.parent_component(opening, opening.enter()).is_none() {
                continue;
            }
            let Construction { kind, node, usage } = construction;
            let hook = if matches!(kind, "function expression" | "function declaration") {
                "useCallback"
            } else {
                "useMemo"
            };
            let start = line(node.start);
            let message = match usage {
                Some((usage, name)) => format!(
                    "The '{name}' {kind} (at line {start}) passed as the value prop to the Context provider (at line {}) changes every render. To fix this consider wrapping it in a {hook} hook.",
                    line(usage.start)
                ),
                None => format!(
                    "The {kind} passed as the value prop to the Context provider (at line {start}) changes every render. To fix this consider wrapping it in a {hook} hook."
                ),
            };
            ctx.diagnostic(OxcDiagnostic::warn(message).with_label(node));
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<JsxNoConstructedContextValues>();
}
