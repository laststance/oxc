use oxc_ast::{
    AstKind,
    ast::{
        AssignmentExpression, BinaryOperator, CallExpression, Expression, ForStatementLeft,
        IdentifierReference, MemberExpression, VariableDeclarator,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::{IsGlobalReference, SymbolId};
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    config::GlobalValue,
    context::LintContext,
    eslint_parity::utils::eslint_react_dom_static_value::{Value, static_value},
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
    identifier.is_global_reference(ctx.scoping())
        && ctx
            .get_global_variable_value(&identifier.name)
            .is_some_and(|value| value != GlobalValue::Off)
}

/// Whether the text that the value starts with has no scheme and no `//`.
fn is_relative<'a>(url: &'a Expression<'a>, ctx: &LintContext<'a>) -> bool {
    static_prefix(url, ctx, 0).is_some_and(|prefix| !is_absolute(&prefix))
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
fn static_prefix<'a>(
    expression: &'a Expression<'a>,
    ctx: &LintContext<'a>,
    depth: u32,
) -> Option<String> {
    let expression = expression.without_parentheses();
    if let Some(value) = static_value(expression, ctx) {
        return Some(text_of(&value));
    }
    // `let a = b; let b = a;` overflows the stack of the original
    if depth > 100 {
        return None;
    }
    match expression {
        Expression::TemplateLiteral(template) => template.quasis.first().map(|quasi| {
            quasi
                .value
                .cooked
                .map_or_else(|| quasi.value.raw.to_string(), |cooked| cooked.display().to_string())
        }),
        Expression::BinaryExpression(binary) if binary.operator == BinaryOperator::Addition => {
            static_prefix(&binary.left, ctx, depth + 1)
        }
        Expression::Identifier(identifier) => {
            static_prefix(last_written(identifier, ctx)?, ctx, depth + 1)
        }
        _ => None,
    }
}

/// `String(value)` as far as a scheme can show in it. No other value starts with one.
fn text_of(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Array(items) => items
            .iter()
            .map(|item| match item {
                Value::Undefined | Value::Null => String::new(),
                item => text_of(item),
            })
            .collect::<Vec<_>>()
            .join(","),
        _ => String::new(),
    }
}

/// What was last written to a variable above this use of it.
fn last_written<'a>(
    identifier: &IdentifierReference<'a>,
    ctx: &LintContext<'a>,
) -> Option<&'a Expression<'a>> {
    let scoping = ctx.scoping();
    let symbol = scoping.get_reference(identifier.reference_id()).symbol_id()?;
    let declarations = declarations(symbol, ctx);
    // The last declaration has to be a variable
    let AstKind::VariableDeclarator(declarator) = *declarations.last()? else { return None };
    // Every write above the use, in source order. ESLint counts the initial value of a
    // declaration as one.
    let mut writes: Vec<(u32, &'a Expression<'a>)> = Vec::new();
    for declaration in &declarations {
        if let AstKind::VariableDeclarator(other) = *declaration
            && let Some(init) = &other.init
        {
            writes.push((other.id.span().start, init));
        }
    }
    writes.extend(declarations.iter().filter_map(|declaration| loop_source(*declaration, ctx)));
    for reference in scoping.get_resolved_references(symbol) {
        if reference.is_write()
            && let Some(value) = written_value(reference.node_id(), ctx)
        {
            writes.push((ctx.nodes().kind(reference.node_id()).span().start, value));
        }
    }
    writes.sort_by_key(|&(at, _)| at);
    let init = declarator.init.as_ref();
    writes
        .iter()
        .take_while(|&&(at, _)| at < identifier.span.start)
        .filter(|&&(_, value)| init.is_none_or(|init| !std::ptr::eq(init, value)))
        .last()
        .map(|&(_, value)| value)
        .or(init)
}

/// The nodes that declare a symbol.
fn declarations<'a>(symbol: SymbolId, ctx: &LintContext<'a>) -> Vec<AstKind<'a>> {
    let redeclarations = ctx.scoping().symbol_redeclarations(symbol);
    if redeclarations.is_empty() {
        return vec![ctx.nodes().kind(ctx.scoping().symbol_declaration(symbol))];
    }
    redeclarations.iter().map(|one| ctx.nodes().kind(one.declaration)).collect()
}

/// What `for (const a of b)` and `for (const a in b)` write to `a`: ESLint names `b`.
fn loop_source<'a>(
    declaration: AstKind<'a>,
    ctx: &LintContext<'a>,
) -> Option<(u32, &'a Expression<'a>)> {
    let AstKind::VariableDeclarator(declarator) = declaration else { return None };
    let declarator: &VariableDeclarator<'a> = declarator;
    let list = ctx.nodes().parent_id(declarator.node_id.get());
    let (left, right) = match ctx.nodes().parent_kind(list) {
        AstKind::ForOfStatement(statement) => (&statement.left, &statement.right),
        AstKind::ForInStatement(statement) => (&statement.left, &statement.right),
        _ => return None,
    };
    matches!(left, ForStatementLeft::VariableDeclaration(_))
        .then(|| (declarator.id.span().start, right))
}

/// The expression that a writing reference takes its value from. `x++` has none.
fn written_value<'a>(
    reference: oxc_semantic::NodeId,
    ctx: &LintContext<'a>,
) -> Option<&'a Expression<'a>> {
    for parent in ctx.nodes().ancestor_kinds(reference) {
        match parent {
            AstKind::AssignmentExpression(assignment) => return Some(&assignment.right),
            // The default inside a pattern is the value that ESLint names last
            AstKind::AssignmentTargetWithDefault(_)
            | AstKind::AssignmentTargetPropertyIdentifier(_)
            | AstKind::AssignmentTargetPropertyProperty(_)
            | AstKind::ArrayAssignmentTarget(_)
            | AstKind::ObjectAssignmentTarget(_)
            | AstKind::AssignmentTargetRest(_)
            | AstKind::ParenthesizedExpression(_) => {}
            AstKind::ForOfStatement(statement) => return Some(&statement.right),
            AstKind::ForInStatement(statement) => return Some(&statement.right),
            _ => return None,
        }
    }
    None
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoLocationAssignRelativeDestination>();
}
