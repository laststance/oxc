use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{Expression, MethodDefinitionKind, ObjectMethodKind, PropertyKey, ReturnStatement},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::AstNode;
use oxc_span::{GetSpan, Span};
use oxc_syntax::operator::UnaryOperator;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        ast_utils::{first_token_span, get_function_name_with_kind, is_es5_constructor},
        code_path::{CodePathRule, CurrentPath, analyze_code_paths},
        estree_nodes::{identifier_name, is_function, parent},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct ConsistentReturn {
    /// Treat `return undefined` and `return void 0` like `return`.
    treat_undefined_as_unspecified: bool,
}

/// What the checker knows about the function it is in.
struct FunctionInfo<'a> {
    node: AstKind<'a>,
    /// Whether the first `return` has a value. `None` until there is one.
    has_return_value: Option<bool>,
}

/// What a rule that extends this one makes of a `return`.
pub enum Reading {
    AsWritten,
    WithoutValue,
    /// The rule does not look at it.
    Skip,
}

/// Decides about a `return` in the given function.
type Reader<'c, 'a> = &'c dyn Fn(&'a ReturnStatement<'a>, AstKind<'a>) -> Reading;

struct Checker<'c, 'a> {
    treat_undefined_as_unspecified: bool,
    read: Reader<'c, 'a>,
    functions: Vec<FunctionInfo<'a>>,
    ctx: &'c LintContext<'a>,
}

impl<'a> CodePathRule<'a> for Checker<'_, 'a> {
    fn on_code_path_start(&mut self, node: AstKind<'a>) {
        self.functions.push(FunctionInfo { node, has_return_value: None });
    }

    fn on_code_path_end(&mut self) {
        self.functions.pop();
    }

    fn enter_node(&mut self, node: AstKind<'a>, _path: &CurrentPath<'_>) {
        if let AstKind::ReturnStatement(statement) = node {
            self.check_return(statement);
        }
    }

    fn leave_node(&mut self, node: AstKind<'a>, path: &CurrentPath<'_>) {
        if (is_function(node) || matches!(node, AstKind::Program(_))) && path.is_reachable() {
            self.check_end(node);
        }
    }
}

impl<'a> Checker<'_, 'a> {
    fn check_return(&mut self, statement: &'a ReturnStatement<'a>) {
        let reading = (self.read)(statement, self.functions.last().unwrap().node);
        let has_value = match &statement.argument {
            _ if matches!(reading, Reading::Skip) => return,
            _ if matches!(reading, Reading::WithoutValue) => false,
            Some(argument) if self.treat_undefined_as_unspecified => {
                identifier_name(argument) != Some("undefined")
                    && !matches!(
                        argument.without_parentheses(),
                        Expression::UnaryExpression(unary) if unary.operator == UnaryOperator::Void
                    )
            }
            argument => argument.is_some(),
        };
        let function = self.functions.last_mut().unwrap();
        // The first `return` decides what the others have to look like
        let expects_value = *function.has_return_value.get_or_insert(has_value);
        if expects_value == has_value {
            return;
        }
        let name = match function.node {
            AstKind::Program(_) => "Program".to_string(),
            node => {
                let name = get_function_name_with_kind(self.node(node), self.ctx);
                let mut chars = name.chars();
                chars.next().into_iter().flat_map(char::to_uppercase).chain(chars).collect()
            }
        };
        let expected = if expects_value { "a" } else { "no" };
        self.ctx.diagnostic(
            OxcDiagnostic::warn(format!("{name} expected {expected} return value."))
                .with_label(statement.span),
        );
    }

    /// Reports a function whose end is reachable, although a `return` in it has a value.
    fn check_end(&self, node: AstKind<'a>) {
        if self.functions.last().unwrap().has_return_value != Some(true) {
            return;
        }
        let (name, span) = if matches!(node, AstKind::Program(_)) {
            ("program".to_string(), Span::empty(0))
        } else {
            let node = self.node(node);
            let around = parent(node.id(), self.ctx).kind();
            // A constructor returns the new object by itself
            let is_constructor = match (node.kind(), around) {
                (_, AstKind::MethodDefinition(method))
                    if method.kind == MethodDefinitionKind::Constructor =>
                {
                    true
                }
                (AstKind::Function(function), _) => is_es5_constructor(function),
                _ => false,
            };
            if is_constructor {
                return;
            }
            (get_function_name_with_kind(node, self.ctx), self.head_span(node, around))
        };
        self.ctx.diagnostic(
            OxcDiagnostic::warn(format!("Expected to return a value at the end of {name}."))
                .with_label(span),
        );
    }

    /// The `=>`, the method name, the function name, or the `function` keyword.
    fn head_span(&self, node: &AstNode<'a>, around: AstKind<'a>) -> Span {
        if let AstKind::ArrowFunctionExpression(arrow) = node.kind() {
            let (start, end) = (arrow.params.span.end, arrow.body.span().start);
            let arrow = self.ctx.find_prev_token_within(start, end, "=>").unwrap_or_default();
            return Span::sized(start + arrow, 2);
        }
        let key = match around {
            AstKind::MethodDefinition(method) => Some(&method.key),
            AstKind::ObjectMethodProperty(method) if method.kind == ObjectMethodKind::Method => {
                Some(&method.key)
            }
            _ => None,
        };
        match (key, node.kind()) {
            (Some(PropertyKey::ParenthesizedExpression(key)), _) => {
                key.expression.without_parentheses().span()
            }
            (Some(key), _) => key.span(),
            (None, AstKind::Function(function)) if function.id.is_some() => {
                function.id.as_ref().unwrap().span
            }
            _ => first_token_span(node, self.ctx),
        }
    }

    fn node(&self, kind: AstKind<'a>) -> &AstNode<'a> {
        self.ctx.nodes().get_node(kind.node_id())
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires every `return` of a function to give a value, or none of them.
    ///
    /// ### Why is this bad?
    ///
    /// A function that returns a value on one path and nothing on another gives `undefined` where
    /// the caller may not expect it. Often a `return` is missing.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// function doSomething(condition) {
    ///   if (condition) {
    ///     return true;
    ///   } else {
    ///     return;
    ///   }
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// function doSomething(condition) {
    ///   if (condition) {
    ///     return true;
    ///   } else {
    ///     return false;
    ///   }
    /// }
    /// ```
    ConsistentReturn,
    eslint,
    suspicious,
    config = ConsistentReturn,
    version = "1.100.0",
    short_description = "Require `return` statements to either always or never specify values.",
);

impl Rule for ConsistentReturn {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn run_once(&self, ctx: &LintContext) {
        check_returns(self.treat_undefined_as_unspecified, &|_, _| Reading::AsWritten, ctx);
    }
}

/// Checks all functions of the file. The rule of `typescript` calls it with its own `read`.
pub fn check_returns<'a>(
    treat_undefined_as_unspecified: bool,
    read: Reader<'_, 'a>,
    ctx: &LintContext<'a>,
) {
    let has_value = |node: &AstNode| matches!(node.kind(), AstKind::ReturnStatement(statement) if statement.argument.is_some());
    // Without a value in any `return`, all of them agree
    if !ctx.nodes().iter().any(has_value) {
        return;
    }
    let mut checker = Checker { treat_undefined_as_unspecified, read, functions: vec![], ctx };
    analyze_code_paths(ctx.nodes().program(), &mut checker);
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<ConsistentReturn>();
}
