use oxc_ast::{
    AstKind,
    ast::{
        AssignmentExpression, BinaryOperator, CallExpression, Expression, IdentifierReference,
        MemberExpression,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        js_text::js_text,
        scope_manager::ScopeManager,
        static_value::{static_value, to_string},
        variables::{references, variable_of, written_expression},
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoLocationAssignRelativeDestination;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `location.assign` and `location.href =` with a destination inside the app.
    ///
    /// ### Why is this bad?
    ///
    /// They load the whole page again. The Next.js router keeps state and only loads what
    /// changes.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// window.location.assign('/about');
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// window.location.assign('https://example.com');
    /// ```
    NoLocationAssignRelativeDestination,
    nextjs,
    correctness,
    version = "1.100.0",
    short_description = "Disallow full page loads for internal Next.js pages.",
);

impl Rule for NoLocationAssignRelativeDestination {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            AstKind::CallExpression(call) => check_call(call, ctx),
            AstKind::AssignmentExpression(assignment) => check_assignment(assignment, ctx),
            _ => {}
        }
    }
}

/// `location.assign('/a')`.
fn check_call<'a>(call: &'a CallExpression<'a>, ctx: &LintContext<'a>) {
    let callee = call.callee.without_parentheses();
    let Some(member) = callee.as_member_expression() else { return };
    if !is_named(member, "assign") || !is_global_location(member.object(), ctx) {
        return;
    }
    // A spread argument is not looked into
    let Some(url) = call.arguments.first().and_then(|argument| argument.as_expression()) else {
        return;
    };
    if is_relative(url, ctx) {
        report(&format!("{}()", ctx.source_range(callee.span())), call.span, ctx);
    }
}

/// `location.href = '/a'`, with any operator.
fn check_assignment<'a>(assignment: &'a AssignmentExpression<'a>, ctx: &LintContext<'a>) {
    let Some(member) =
        assignment.left.as_simple_assignment_target().and_then(|left| left.as_member_expression())
    else {
        return;
    };
    if is_named(member, "href")
        && is_global_location(member.object(), ctx)
        && is_relative(&assignment.right, ctx)
    {
        report(ctx.source_range(member.span()), assignment.span, ctx);
    }
}

fn report(expression: &str, span: Span, ctx: &LintContext<'_>) {
    ctx.diagnostic(
        OxcDiagnostic::warn(format!(
            "Do not use `{expression}` to navigate to internal Next.js pages. Use `redirect()` in the render phase, or `useRouter().push()` in Client Components' event handlers instead. See: https://nextjs.org/docs/messages/no-location-assign-relative-destination"
        ))
        .with_label(span),
    );
}

/// `object.name` or `object['name']`.
fn is_named(member: &MemberExpression<'_>, name: &str) -> bool {
    match member {
        MemberExpression::StaticMemberExpression(member) => member.property.name == name,
        MemberExpression::ComputedMemberExpression(member) => {
            matches!(member.expression.without_parentheses(), Expression::StringLiteral(property)
                if property.value == name)
        }
        MemberExpression::PrivateFieldExpression(_) => false,
    }
}

/// `location`, or `window.location` and its like, where the first name is the global one.
fn is_global_location(object: &Expression<'_>, ctx: &LintContext<'_>) -> bool {
    let object = object.without_parentheses();
    if let Expression::Identifier(identifier) = object {
        return identifier.name == "location" && is_global(identifier, ctx);
    }
    let Some(member) = object.as_member_expression() else { return false };
    let Expression::Identifier(root) = member.object().without_parentheses() else { return false };
    matches!(root.name.as_str(), "window" | "globalThis" | "document" | "self")
        && is_named(member, "location")
        && is_global(root, ctx)
}

/// Whether the name refers to a global that the config or the language declares.
fn is_global(identifier: &IdentifierReference<'_>, ctx: &LintContext<'_>) -> bool {
    let scopes = ctx.scope_manager();
    scopes.variable_in(ScopeManager::GLOBAL, &identifier.name).is_some_and(|variable| {
        let variable = &scopes.variables[variable];
        variable.defs.is_empty()
            && references(variable, ctx).any(|it| it.identifier.node == identifier.node_id())
    })
}

/// Whether the text that the value starts with has no scheme and no `//`.
fn is_relative<'a>(url: &'a Expression<'a>, ctx: &LintContext<'a>) -> bool {
    static_prefix(url, ctx).is_some_and(|prefix| !is_absolute(&prefix))
}

/// `/^(?:[a-z][\d+.a-z-]*:|\/\/)/i`.
fn is_absolute(url: &str) -> bool {
    let is_scheme = url.split_once(':').is_some_and(|(scheme, _)| {
        scheme.starts_with(|c: char| c.is_ascii_alphabetic())
            && scheme.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'))
    });
    is_scheme || url.starts_with("//")
}

/// `getStaticStringPrefix`: the value if it is known, else what it is known to start with.
fn static_prefix<'a>(mut expression: &'a Expression<'a>, ctx: &LintContext<'a>) -> Option<String> {
    // The original calls itself, and overflows the stack where names write each other in a circle
    let mut followed = Vec::new();
    loop {
        expression = expression.without_parentheses();
        if let Some(value) = static_value(expression, ctx) {
            return to_string(&value);
        }
        expression = match expression {
            Expression::TemplateLiteral(template) => {
                return template.quasis.first().map(|quasi| {
                    quasi.value.cooked.map_or_else(
                        || quasi.value.raw.to_string(),
                        |cooked| js_text(cooked).into_owned(),
                    )
                });
            }
            Expression::BinaryExpression(binary) if binary.operator == BinaryOperator::Addition => {
                &binary.left
            }
            Expression::Identifier(identifier) => {
                if followed.contains(&identifier.span.start) {
                    return None;
                }
                followed.push(identifier.span.start);
                last_written(identifier, ctx)?
            }
            _ => return None,
        };
    }
}

/// What was last written to a variable above this use of it.
fn last_written<'a>(
    identifier: &IdentifierReference<'_>,
    ctx: &LintContext<'a>,
) -> Option<&'a Expression<'a>> {
    let variable = variable_of(identifier, ctx)?;
    // The last declaration has to be a variable
    let AstKind::VariableDeclarator(declarator) = ctx.nodes().kind(variable.defs.last()?.node)
    else {
        return None;
    };
    let init = declarator.init.as_ref().map(Expression::without_parentheses);
    references(variable, ctx)
        .take_while(|reference| reference.identifier.span.start < identifier.span.start)
        .filter(|reference| reference.is_write)
        .filter_map(|write| written_expression(write, ctx))
        .filter(|value| init.is_none_or(|init| !std::ptr::eq(init, *value)))
        .last()
        .or(init)
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoLocationAssignRelativeDestination>();
}
