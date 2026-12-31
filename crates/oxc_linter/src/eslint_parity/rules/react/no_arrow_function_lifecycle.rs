use oxc_ast::Comment;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;

use crate::{
    context::LintContext,
    eslint_parity::utils::react::{
        INSTANCE_LIFECYCLE_METHODS, Kind, Node, React, STATIC_LIFECYCLE_METHOD,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoArrowFunctionLifecycle;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows arrow functions as lifecycle methods.
    ///
    /// ### Why is this bad?
    ///
    /// An arrow function in a class field is made anew for each instance. A test cannot replace it on the prototype, and a class that extends this one cannot call it with `super`.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// class Hello extends React.Component {
    ///   render = () => {
    ///     return <div />;
    ///   };
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// class Hello extends React.Component {
    ///   render() {
    ///     return <div />;
    ///   }
    /// }
    /// ```
    NoArrowFunctionLifecycle,
    react,
    style,
    fix = fix,
    version = "1.100.0",
    short_description = "Disallow arrow functions as lifecycle methods.",
);

impl Rule for NoArrowFunctionLifecycle {
    fn run_once(&self, ctx: &LintContext) {
        if !ctx.may_have_components() {
            return;
        }
        let react = ctx.react();
        for component in react.components() {
            for member in react.node(component.node).component_properties() {
                let Some(function) =
                    member.get("value").filter(|it| it.is(Kind::ArrowFunctionExpression))
                else {
                    continue;
                };
                let Some(name) = member.key_name() else { continue };
                let is_lifecycle_method = if member.is_true("static") {
                    name == STATIC_LIFECYCLE_METHOD
                } else {
                    INSTANCE_LIFECYCLE_METHODS.contains(&name)
                };
                if !is_lifecycle_method {
                    continue;
                }
                let Some(edits) = to_method(react, member, function) else { continue };
                ctx.diagnostic_with_fix(
                    OxcDiagnostic::warn(format!("{name} is a React lifecycle method, and should not be an arrow function or in a class field. Use an instance method instead."))
                        .with_label(member.span()),
                    |fixer| {
                        let fixer = fixer.for_multifix();
                        let mut fix = fixer.new_fix_with_capacity(edits.len());
                        for (span, text) in edits {
                            fix.push(fixer.replace(span, text));
                        }
                        fix.with_message("Use an instance method")
                    },
                );
            }
        }
    }
}

/// Edits that turn the arrow function of a member into a method.
///
/// The original leaves a closing parenthesis behind for `() => (<div />)`, and so does this.
fn to_method(react: React, member: Node, function: Node) -> Option<Vec<(Span, String)>> {
    let names: Vec<&str> =
        function.nodes("params").map(|it| it.name().unwrap_or_default()).collect();
    let names = names.join(", ");
    let head = match member.kind() {
        Kind::Property => format!(": function({names}) "),
        Kind::PropertyDefinition => format!("({names}) "),
        _ => "null".to_string(),
    };
    let key_end = member.get("key")?.span().end;
    let body = function.get("body")?;
    if body.is(Kind::BlockStatement) {
        return Some(vec![(Span::new(key_end, body.span().start), head)]);
    }
    let before = react.comments_before(body);
    let after = react.comments_after(body);
    let start = before.map_or(body.span().start, |(span, _)| span.start);
    // An object needs parentheses in an arrow function, and the edit takes the closing one along
    let mut end = after.map_or(body.span().end, |(span, _)| span.end)
        + u32::from(body.is(Kind::ObjectExpression));
    let behind_function = &member.text()[(function.span().end - member.span().start) as usize..];
    end += u32::from(function.is_true("expression") && behind_function == ";");
    let text_of = |comments: Option<(Span, &[Comment])>| -> String {
        let comments = comments.into_iter().flat_map(|(_, comments)| comments);
        comments.map(|comment| react.text_of(comment.span)).collect()
    };
    let returned = format!("{{ return {}{}{}; }}", text_of(before), body.text(), text_of(after));
    Some(vec![(Span::new(key_end, start), head), (Span::new(start, end), returned)])
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoArrowFunctionLifecycle>();
}
