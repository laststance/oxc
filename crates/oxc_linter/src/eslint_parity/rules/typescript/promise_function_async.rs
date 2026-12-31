use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use oxc_ast::{
    AstKind,
    ast::{Decorator, MethodDefinitionKind, ObjectMethodKind},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};
use oxc_type_aware::checker::TypeFlags;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        estree_nodes,
        ts_api_utils::call_signatures,
        type_utils::{contains_all_types_by_name, is_type_flag_set},
        typescript::{FunctionNode, function_head_loc},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct PromiseFunctionAsync(Box<Config>);

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
#[expect(clippy::struct_excessive_bools, reason = "the options of the original")]
pub struct Config {
    /// Whether a function may return `any` or `unknown`.
    allow_any: bool,
    /// More names of types that count as promises.
    allowed_promise_names: Vec<String>,
    /// Whether to check arrow functions.
    check_arrow_functions: bool,
    /// Whether to check function declarations.
    check_function_declarations: bool,
    /// Whether to check function expressions.
    check_function_expressions: bool,
    /// Whether to check the methods of classes.
    check_method_declarations: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            allow_any: true,
            allowed_promise_names: vec![],
            check_arrow_functions: true,
            check_function_declarations: true,
            check_function_expressions: true,
            check_method_declarations: true,
        }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires `async` on a function that returns a promise.
    ///
    /// ### Why is this bad?
    ///
    /// Without `async`, the function can both throw an error and return a rejected promise. Callers
    /// have to handle both.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// function load() {
    ///   return fetch('/data');
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// async function load() {
    ///   return fetch('/data');
    /// }
    /// ```
    PromiseFunctionAsync,
    typescript,
    restriction,
    fix,
    tokens,
    types,
    config = Config,
    version = "1.100.0",
    short_description = "Require any function or method that returns a Promise to be marked async.",
);

impl Rule for PromiseFunctionAsync {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::error::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn to_configuration(&self) -> Option<Result<serde_json::Value, serde_json::Error>> {
        Some(serde_json::to_value(&self.0))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let Some(function) = FunctionNode::of(node.kind()) else { return };
        if function.is_async() {
            return;
        }
        let parent = estree_nodes::parent(node.id(), ctx);
        let method = match (node.kind(), parent.kind()) {
            (AstKind::ArrowFunctionExpression(_), _) => {
                if !self.0.check_arrow_functions {
                    return;
                }
                None
            }
            (AstKind::Function(it), _) if it.body.is_none() => return,
            (AstKind::Function(it), _) if it.is_function_declaration() => {
                if !self.0.check_function_declarations {
                    return;
                }
                None
            }
            (_, AstKind::MethodDefinition(it)) => match it.kind {
                // Getters and setters cannot be async
                MethodDefinitionKind::Get | MethodDefinitionKind::Set => return,
                MethodDefinitionKind::Method if !self.0.check_method_declarations => return,
                MethodDefinitionKind::Constructor if !self.0.check_function_expressions => return,
                _ => Some((it.span, it.decorators.as_slice(), it.key.span())),
            },
            _ if !self.0.check_function_expressions => return,
            (_, AstKind::ObjectMethodProperty(it)) => match it.kind {
                ObjectMethodKind::Get | ObjectMethodKind::Set => return,
                ObjectMethodKind::Method => Some((it.span, &[][..], it.key.span())),
            },
            _ => None,
        };
        let Some(is_hybrid) = self.returns_promise(function, ctx) else { return };
        let head = function_head_loc(ctx.nodes().get_node(function.kind().node_id()), ctx);
        let message = if is_hybrid == Some(true) {
            "Functions that return promises must be async. Consider adding an explicit return type annotation if the function is intended to return a union of promise and non-promise types."
        } else {
            "Functions that return promises must be async."
        };
        let diagnostic = OxcDiagnostic::warn(message).with_label(head);
        if is_hybrid.is_none() {
            ctx.diagnostic(diagnostic);
            return;
        }
        ctx.diagnostic_with_fix(diagnostic, |fixer| match method {
            Some((span, decorators, key)) => {
                let (at, has_space) = async_place(span, decorators, key, ctx);
                fixer.insert_text_before_range(
                    Span::empty(at),
                    if has_space { "async " } else { " async " },
                )
            }
            None => fixer.insert_text_before_range(node.kind().span(), "async "),
        });
    }
}

impl PromiseFunctionAsync {
    /// Whether the function returns a promise.
    ///
    /// @returns `None` if not. `Some(None)` if nobody knows the type. Else whether the type also has
    /// parts that are no promise.
    #[expect(clippy::option_option, reason = "each case has its own report")]
    fn returns_promise<'a>(
        &self,
        function: FunctionNode<'a>,
        ctx: &LintContext<'a>,
    ) -> Option<Option<bool>> {
        let types = ctx.types();
        let ty = types.type_at(function.kind());
        let mut checker = types.checker();
        let returned: Vec<_> = call_signatures(&mut checker, ty)
            .iter()
            .map(|signature| checker.get_return_type_of_signature(*signature))
            .collect();
        if returned.is_empty() {
            return None;
        }
        let is_loose = |ty| is_type_flag_set(ty, TypeFlags::Any | TypeFlags::Unknown);
        if !self.0.allow_any && returned.iter().any(|ty| is_loose(*ty)) {
            return Some(None);
        }
        let mut names = vec!["Promise"];
        names.extend(self.0.allowed_promise_names.iter().map(String::as_str));
        // Without a written type, one part that is a promise is enough
        let is_any_enough = function.return_type().is_none();
        let is_promise = returned
            .iter()
            .all(|ty| contains_all_types_by_name(&mut checker, *ty, true, &names, is_any_enough));
        is_promise.then(|| {
            Some(returned.iter().any(|ty| {
                ty.is_union()
                    && !ty.types().iter().all(|part| {
                        contains_all_types_by_name(&mut checker, *part, true, &names, false)
                    })
            }))
        })
    }
}

/// Where `async` goes in a method, behind words such as `static`, and whether there is a space.
fn async_place(
    method: Span,
    decorators: &[Decorator<'_>],
    key: Span,
    ctx: &LintContext<'_>,
) -> (u32, bool) {
    let source = ctx.source_code();
    let mut token = match decorators.last() {
        Some(decorator) => source.token_after(decorator.span.end),
        None => source.first_token(method),
    };
    while let Some(modifier) = token {
        let is_modifier = matches!(
            source.value(modifier),
            "public" | "private" | "protected" | "static" | "override"
        );
        if !is_modifier || modifier.start() >= key.start {
            break;
        }
        token = source.token_after(modifier.end());
    }
    let Some(token) = token else { return (key.start, true) };
    let has_space = source
        .token_before(token.start())
        .is_none_or(|before| source.is_space_between(before.end(), token.start()));
    (token.start(), has_space)
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<PromiseFunctionAsync>();
}
