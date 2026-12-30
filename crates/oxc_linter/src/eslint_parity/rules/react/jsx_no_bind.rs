use rustc_hash::FxHashMap;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{
        Expression, JSXAttributeName, JSXAttributeValue, JSXElementName, VariableDeclarationKind,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;

use crate::{
    context::LintContext,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct JsxNoBind(Config);

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
struct Config {
    allow_arrow_functions: bool,
    allow_bind: bool,
    allow_functions: bool,
    /// Skip `ref` props.
    ignore_refs: bool,
    /// Skip the props of HTML elements.
    #[serde(rename = "ignoreDOMComponents")]
    ignore_dom_components: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `.bind()` and new functions in JSX props.
    ///
    /// ### Why is this bad?
    ///
    /// A new function on every render changes the prop, so the child renders again.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <Foo onClick={() => go()} />;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <Foo onClick={go} />;
    /// ```
    JsxNoBind,
    react,
    perf,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow `.bind()` and arrow functions in JSX props.",
);

#[derive(Debug, Clone, Copy)]
enum Violation {
    BindCall,
    ArrowFunction,
    Function,
}

impl Violation {
    fn message(self) -> &'static str {
        match self {
            Self::BindCall => "JSX props should not use .bind()",
            Self::ArrowFunction => "JSX props should not use arrow functions",
            Self::Function => "JSX props should not use functions",
        }
    }
}

impl Config {
    /// `getNodeViolationType` for an expression.
    fn violation(self, expression: &Expression) -> Option<Violation> {
        match expression.without_parentheses() {
            Expression::CallExpression(call) => {
                let is_bind = match call.callee.without_parentheses() {
                    Expression::StaticMemberExpression(member) => member.property.name == "bind",
                    // `a[bind]()` counts, as in the original
                    Expression::ComputedMemberExpression(member) => matches!(
                        member.expression.without_parentheses(),
                        Expression::Identifier(identifier) if identifier.name == "bind"
                    ),
                    _ => false,
                };
                // `a?.bind()` is a `ChainExpression` here too, so it never gets this far
                (!self.allow_bind && is_bind).then_some(Violation::BindCall)
            }
            Expression::ConditionalExpression(conditional) => self
                .violation(&conditional.test)
                .or_else(|| self.violation(&conditional.consequent))
                .or_else(|| self.violation(&conditional.alternate)),
            Expression::ArrowFunctionExpression(_) => {
                (!self.allow_arrow_functions).then_some(Violation::ArrowFunction)
            }
            Expression::FunctionExpression(_) => {
                (!self.allow_functions).then_some(Violation::Function)
            }
            _ => None,
        }
    }
}

/// The `BlockStatement`s around a node in ESTree terms, innermost first.
fn blocks<'c>(node: NodeId, ctx: &'c LintContext) -> impl Iterator<Item = NodeId> + 'c {
    let nodes = ctx.nodes();
    nodes.ancestors(node).filter_map(|ancestor| match ancestor.kind() {
        AstKind::BlockStatement(_) => Some(ancestor.id()),
        // The body of an arrow function without braces is no block
        AstKind::FunctionBody(_) => (!matches!(
            nodes.parent_kind(ancestor.id()),
            AstKind::ArrowFunctionExpression(arrow) if arrow.get_expression().is_some()
        ))
        .then_some(ancestor.id()),
        _ => None,
    })
}

impl Rule for JsxNoBind {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn run_once(&self, ctx: &LintContext) {
        let config = self.0;
        // Names of functions that a block declared so far. A use before that goes unnoticed.
        let mut declared: FxHashMap<(NodeId, &str), Violation> = FxHashMap::default();
        for node in ctx.nodes() {
            match node.kind() {
                AstKind::Function(function)
                    if function.is_declaration()
                        && function.body.is_some()
                        && !config.allow_functions =>
                {
                    if let Some(block) = blocks(node.id(), ctx).next()
                        && let Some(id) = &function.id
                    {
                        declared.insert((block, id.name.as_str()), Violation::Function);
                    }
                }
                AstKind::VariableDeclarator(declarator) => {
                    if matches!(
                        ctx.nodes().parent_kind(node.id()),
                        AstKind::VariableDeclaration(declaration)
                            if declaration.kind == VariableDeclarationKind::Const
                    ) && let Some(violation) =
                        declarator.init.as_ref().and_then(|init| config.violation(init))
                        && let Some(block) = blocks(node.id(), ctx).next()
                        && let Some(name) = declarator.id.get_identifier_name()
                    {
                        declared.insert((block, name.as_str()), violation);
                    }
                }
                AstKind::JSXAttribute(attribute) => {
                    let is_ref = config.ignore_refs
                        && matches!(&attribute.name, JSXAttributeName::Identifier(name) if name.name == "ref");
                    let Some(JSXAttributeValue::ExpressionContainer(container)) = &attribute.value
                    else {
                        continue;
                    };
                    if is_ref {
                        continue;
                    }
                    if config.ignore_dom_components
                        && let AstKind::JSXOpeningElement(element) =
                            ctx.nodes().parent_kind(node.id())
                        && is_dom_element(&element.name)
                    {
                        continue;
                    }
                    let Some(expression) = container.expression.as_expression() else {
                        continue;
                    };
                    let violation = match expression.without_parentheses() {
                        Expression::Identifier(identifier) => {
                            blocks(node.id(), ctx).find_map(|block| {
                                declared.get(&(block, identifier.name.as_str())).copied()
                            })
                        }
                        expression => config.violation(expression),
                    };
                    if let Some(violation) = violation {
                        ctx.diagnostic(
                            OxcDiagnostic::warn(violation.message()).with_label(attribute.span),
                        );
                    }
                }
                _ => {}
            }
        }
    }
}

/// `jsxUtil.isDOMComponent`: whether the tag name starts with a lowercase letter.
fn is_dom_element(name: &JSXElementName) -> bool {
    name.to_string().starts_with(|char: char| char.is_ascii_lowercase())
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<JsxNoBind>();
}
