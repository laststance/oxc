use lazy_regex::regex_is_match;
use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;

use crate::{
    context::LintContext,
    eslint_parity::utils::eslint_react::{
        ancestors, argument_kind, expression_kind, function_body, hooks, identifier_name,
        qualified_name,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoUnnecessaryUsePrefix;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires a function whose name starts with `use` to call a Hook.
    ///
    /// ### Why is this bad?
    ///
    /// The name `useSomething` tells readers and tools that the rules of Hooks apply. A function that
    /// calls no Hook can run anywhere, for example inside an `if`, but the name forbids it.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// function useSorted(items) {
    ///   return items.toSorted();
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// function getSorted(items) {
    ///   return items.toSorted();
    /// }
    /// ```
    NoUnnecessaryUsePrefix,
    eslint_react,
    pedantic,
    alias = "x-no-unnecessary-use-prefix",
    version = "1.100.0",
    short_description = "Disallow the `use` prefix for functions that call no Hook.",
);

impl Rule for NoUnnecessaryUsePrefix {
    fn run_once(&self, ctx: &LintContext) {
        for hook in hooks(ctx) {
            if hook.has_hook_call {
                continue;
            }
            let is_empty = function_body(hook.node)
                .is_some_and(|body| body.directives.is_empty() && body.statements.is_empty());
            let is_well_known =
                matches!(&*qualified_name(hook.id.node, ctx), "use" | "useMDXComponents");
            if is_empty
                || is_well_known
                || has_hook_in_comment(hook.node, ctx)
                || is_in_test_mock(hook.node, ctx)
            {
                continue;
            }
            ctx.diagnostic(
                OxcDiagnostic::warn("If your function doesn't call any Hooks, avoid the 'use' prefix. Instead, write it as a regular function without the 'use' prefix.")
                    .with_label(hook.id.span),
            );
        }
    }
}

/// Whether a comment in a function mentions a Hook call, such as `// useEffect(() => {})`.
fn has_hook_in_comment(node: AstKind<'_>, ctx: &LintContext<'_>) -> bool {
    ctx.comments_range(node.span().start..node.span().end).any(|comment| {
        comment.span.end <= node.span().end
            && regex_is_match!(
                r"(?s)use(?:[A-Z0-9][A-Za-z0-9_]*)?\(.*?\)",
                ctx.source_range(comment.content_span())
            )
    })
}

/// Whether a function is in the fake module of `vi.mock(path, factory)` or `mock.module(...)`.
fn is_in_test_mock<'a>(node: AstKind<'a>, ctx: &LintContext<'a>) -> bool {
    ancestors(node, ctx).any(|kind| {
        let AstKind::CallExpression(call) = kind else { return false };
        let (object, property) = match expression_kind(&call.callee) {
            AstKind::StaticMemberExpression(it) => (&it.object, it.property.name.as_str()),
            // The original also accepts the variable in `vi[mock]`
            AstKind::ComputedMemberExpression(it) => {
                (&it.object, identifier_name(expression_kind(&it.expression)).unwrap_or_default())
            }
            _ => return false,
        };
        let object = identifier_name(expression_kind(object));
        (matches!((object, property), (Some(_), "mock") | (Some("mock"), "module")))
            && call
                .arguments
                .iter()
                .skip(1)
                .any(|argument| argument_kind(argument).span().contains_inclusive(node.span()))
    })
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUnnecessaryUsePrefix>();
}
