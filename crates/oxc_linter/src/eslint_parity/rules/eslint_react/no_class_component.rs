use oxc_ast::{AstKind, ast::Class};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{
    context::{ContextHost, LintContext},
    eslint_parity::utils::eslint_react::{
        class_components, class_id, class_member_kind, is_lifecycle_method,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoClassComponent;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows class components. Error boundaries are fine, because React has no other way to write
    /// them.
    ///
    /// ### Why is this bad?
    ///
    /// Function components with Hooks are shorter, and the React Compiler only optimizes those. New
    /// React features do not come to classes.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// class Greeting extends React.Component {
    ///   render() {
    ///     return <h1>Hello, {this.props.name}</h1>;
    ///   }
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// function Greeting({ name }) {
    ///   return <h1>Hello, {name}</h1>;
    /// }
    ///
    /// class ErrorBoundary extends React.Component {
    ///   static getDerivedStateFromError() {
    ///     return { hasError: true };
    ///   }
    ///   render() {
    ///     return this.state.hasError ? <p>Error</p> : this.props.children;
    ///   }
    /// }
    /// ```
    NoClassComponent,
    eslint_react,
    restriction,
    alias = "x-no-class-component",
    version = "1.100.0",
    short_description = "Disallow class components except for error boundaries.",
);

impl Rule for NoClassComponent {
    fn run_once(&self, ctx: &LintContext) {
        for class in class_components(ctx) {
            let is_error_boundary =
                class.body.body.iter().filter_map(class_member_kind).any(|member| {
                    is_lifecycle_method(member, "componentDidCatch", false)
                        || is_lifecycle_method(member, "getDerivedStateFromError", true)
                });
            if is_error_boundary {
                continue;
            }
            let span = class_id(class, ctx).map_or_else(|| class_keyword(class, ctx), |id| id.span);
            ctx.diagnostic(
                OxcDiagnostic::warn(
                    "Avoid using class components. Use function components instead.",
                )
                .with_label(span),
            );
        }
    }

    fn should_run(&self, ctx: &ContextHost) -> bool {
        ctx.source_text().contains("Component")
    }
}

/// Span of the first token `class` in a class without a name.
///
/// Decorators come before the keyword and can hold a `class` token of their own.
fn class_keyword<'a>(class: &Class<'a>, ctx: &LintContext<'a>) -> Span {
    let decorators_end =
        class.decorators.last().map_or(class.span.start, |decorator| decorator.span.end);
    let in_decorators = ctx
        .nodes()
        .iter()
        .filter(|node| {
            !class.decorators.is_empty()
                && class.span.start <= node.span().start
                && node.span().end <= decorators_end
        })
        .filter_map(|node| match node.kind() {
            AstKind::Class(it) => Some(class_keyword(it, ctx)),
            AstKind::IdentifierName(it) if it.name == "class" => Some(it.span),
            _ => None,
        })
        .min_by_key(|span| span.start);
    in_decorators.unwrap_or_else(|| {
        ctx.find_next_token_within(decorators_end, class.body.span.start, "class")
            .map_or(class.span, |offset| Span::sized(decorators_end + offset, 5))
    })
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoClassComponent>();
}
