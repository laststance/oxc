use oxc_ast::{
    AstKind,
    ast::{BindingPattern, CallExpression, TSType},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::{ContextHost, LintContext},
    eslint_parity::utils::eslint_react::{
        Param, Settings, argument_kind, expression_kind, function_id, is_api_call, is_from_react,
        is_function, params, unwrap_expression,
    },
    fixer::{RuleFix, RuleFixer},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoForwardRef;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Prefers a `ref` prop over `forwardRef`. The rule needs React 19 or later.
    ///
    /// ### Why is this bad?
    ///
    /// React 19 passes `ref` to a function component like any other prop. `forwardRef` only adds a
    /// wrapper around the component, and it will be deprecated.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// import { forwardRef } from "react";
    ///
    /// const TextInput = forwardRef(function TextInput(props, ref) {
    ///   return <input {...props} ref={ref} />;
    /// });
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// function TextInput({ ref, ...props }) {
    ///   return <input {...props} ref={ref} />;
    /// }
    /// ```
    NoForwardRef,
    eslint_react,
    style,
    suggestion,
    alias = "x-no-forward-ref",
    version = "1.100.0",
    short_description = "Prefer a `ref` prop over `forwardRef`.",
);

impl Rule for NoForwardRef {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::CallExpression(call) = node.kind() else { return };
        if !is_api_call(node.kind(), "forwardRef", ctx) {
            return;
        }
        let settings = Settings::from_context(ctx);
        if settings.is_react_below(19) {
            return;
        }
        let span = function_id(node.kind(), ctx).map_or(call.span, |id| id.span);
        let diagnostic = OxcDiagnostic::warn(
            "In React 19, 'forwardRef' is no longer necessary. Pass 'ref' as a prop instead.",
        )
        .with_label(span);
        let component = call.arguments.first().map(argument_kind).filter(|it| is_function(*it));
        // The original also offers no suggestion if the call takes a variable
        let Some(component) = component.filter(|_| is_react_forward_ref(call, &settings, ctx))
        else {
            ctx.diagnostic(diagnostic);
            return;
        };
        ctx.diagnostic_with_suggestion(diagnostic, |fixer| {
            unwrap_component(call, component, &fixer, ctx)
                .with_message("Replace 'forwardRef' with passing 'ref' as a prop.")
        });
    }

    fn should_run(&self, ctx: &ContextHost) -> bool {
        ctx.source_text().contains("forwardRef")
    }
}

/// Whether the called `forwardRef` comes from the React package.
fn is_react_forward_ref<'a>(
    call: &'a CallExpression<'a>,
    settings: &Settings<'_>,
    ctx: &LintContext<'a>,
) -> bool {
    let object = match unwrap_expression(&call.callee) {
        AstKind::IdentifierReference(it) => it,
        AstKind::StaticMemberExpression(it) => match expression_kind(&it.object) {
            AstKind::IdentifierReference(it) => it,
            _ => return false,
        },
        _ => return false,
    };
    is_from_react(object.name.as_str(), AstKind::CallExpression(call), settings.import_source, ctx)
}

/// Turns `forwardRef((props, ref) => ...)` into `(({ ref, ...props }) => ...)`.
fn unwrap_component<'a>(
    call: &'a CallExpression<'a>,
    component: AstKind<'a>,
    fixer: &RuleFixer<'_, 'a>,
    ctx: &LintContext<'a>,
) -> RuleFix {
    let fixer = fixer.for_multifix();
    let mut fix = fixer.new_fix_with_capacity(5);
    let component_span = component.span();
    fix.push(fixer.replace(Span::new(call.span.start, component_span.start), "("));
    fix.push(fixer.replace(Span::new(component_span.end, call.span.end), ")"));

    let mut type_arguments =
        call.type_arguments.iter().flat_map(|it| &it.params).map(|it| type_text(it, ctx));
    let types = type_arguments.next().zip(type_arguments.next());
    let mut params = params(component);
    let (props, reference) = (params.next(), params.next());

    let Some(props) = props else {
        // A component without parameters only gets one if its type is known
        if let Some((ref_type, props_type)) = types
            && let Some(parenthesis) = first_parenthesis(component, ctx)
        {
            fix.push(fixer.insert_text_after(
                &parenthesis,
                format!("{{ ref }}: {props_type} & {{ ref?: React.RefObject<{ref_type} | null> }}"),
            ));
        }
        return fix;
    };
    let (Some(props_text), Some(ref_text)) = (props_text(props, ctx), ref_text(reference)) else {
        return fix;
    };
    let annotation = types.map_or_else(String::new, |(ref_type, props_type)| {
        format!(": {props_type} & {{ ref?: React.RefObject<{ref_type} | null> }}")
    });
    fix.push(fixer.replace(props.span(), format!("{{ {ref_text}, {props_text} }}{annotation}")));
    if let Some(reference) = reference {
        fix.push(fixer.delete_range(Span::new(props.span().end, reference.span().start)));
        fix.push(fixer.delete_range(reference.span()));
    }
    fix
}

/// Span of the first token `(` in a function.
///
/// The original looks for the token by its text, so one in `<T extends (x) => y>` comes first.
fn first_parenthesis<'a>(function: AstKind<'a>, ctx: &LintContext<'a>) -> Option<Span> {
    let span = function.span();
    let mut start = span.start;
    loop {
        start += ctx.find_next_token_within(start, span.end, "(")?;
        let parenthesis = Span::sized(start, 1);
        // A parenthesis inside of a string type is no token
        let string = ctx.nodes().iter().map(AstNode::kind).find(|kind| {
            matches!(kind, AstKind::StringLiteral(_) | AstKind::TemplateElement(_))
                && kind.span().contains_inclusive(parenthesis)
        });
        match string {
            Some(string) => start = string.span().end,
            None => return Some(parenthesis),
        }
    }
}

/// Text of a type without the parentheses around it, which ESTree does not have.
fn type_text<'a>(mut node: &'a TSType<'a>, ctx: &LintContext<'a>) -> &'a str {
    while let TSType::TSParenthesizedType(it) = node {
        node = &it.type_annotation;
    }
    ctx.source_range(node.span())
}

/// What stands for the old props in the new parameter: `...props`, or each property of a pattern.
fn props_text<'a>(props: Param<'a>, ctx: &LintContext<'a>) -> Option<String> {
    if let Param::This(_) = props {
        return Some("...this".to_string());
    }
    match props.plain_pattern()? {
        BindingPattern::BindingIdentifier(it) => Some(format!("...{}", it.name)),
        BindingPattern::ObjectPattern(it) => {
            let properties = it.properties.iter().map(GetSpan::span);
            let rest = it.rest.iter().map(|rest| rest.span);
            let texts: Vec<_> = properties.chain(rest).map(|span| ctx.source_range(span)).collect();
            Some(texts.join(", "))
        }
        _ => None,
    }
}

/// What stands for the old `ref` parameter in the new one.
fn ref_text(reference: Option<Param<'_>>) -> Option<String> {
    let Some(reference) = reference else { return Some("ref".to_string()) };
    match reference.plain_pattern()? {
        BindingPattern::BindingIdentifier(it) if it.name == "ref" => Some("ref".to_string()),
        BindingPattern::BindingIdentifier(it) => Some(format!("ref: {}", it.name)),
        _ => None,
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoForwardRef>();
}
