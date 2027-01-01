use oxc_ast::{
    AstKind,
    ast::{Argument, BinaryExpression, BinaryOperator, CallExpression, ChainElement, Expression},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};
use oxc_type_aware::{
    ast::{self, Node},
    core::P,
    scanner,
};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        static_value::{Value, static_value},
        typescript::{
            Anchor, argument_node, constrained_type_at, is_simple_receiver,
            is_static_member_access_of_value, member_property, plain_regex_text, unparenthesized,
        },
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct PreferIncludes;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires `includes` instead of `indexOf` or a simple regular expression, if the code only asks
    /// whether something is there.
    ///
    /// ### Why is this bad?
    ///
    /// `includes` says what the code means, and it also finds `NaN` in an array.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// declare const text: string;
    /// text.indexOf('a') !== -1;
    /// /a/.test(text);
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// declare const text: string;
    /// text.includes('a');
    /// text.indexOf('a') === 2;
    /// ```
    PreferIncludes,
    typescript,
    pedantic,
    fix,
    types,
    version = "1.100.0",
    short_description = "Enforce `includes` method over `indexOf` method.",
);

impl Rule for PreferIncludes {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            AstKind::BinaryExpression(comparison) => {
                let (call, is_chain) = match unparenthesized(&comparison.left) {
                    Expression::CallExpression(call) => (&**call, false),
                    Expression::ChainExpression(chain) => match &chain.expression {
                        ChainElement::CallExpression(call) => (&**call, true),
                        _ => return,
                    },
                    _ => return,
                };
                // The original looks at every member expression in the call, also in an argument
                check_index_of(comparison, call, &call.callee, is_chain, ctx);
                for argument in call.arguments.iter().filter_map(Argument::as_expression) {
                    check_index_of(comparison, call, argument, is_chain, ctx);
                }
            }
            AstKind::CallExpression(call) => check_test(call, ctx),
            _ => {}
        }
    }
}

/// `Some(true)` if the comparison asks whether nothing was found.
fn is_negative_check<'a>(
    comparison: &'a BinaryExpression<'a>,
    ctx: &LintContext<'a>,
) -> Option<bool> {
    use BinaryOperator as Op;
    let (expected, is_negative) = match comparison.operator {
        Op::StrictInequality | Op::Inequality | Op::GreaterThan => (-1.0, false),
        Op::GreaterEqualThan => (0.0, false),
        Op::StrictEquality | Op::Equality | Op::LessEqualThan => (-1.0, true),
        Op::LessThan => (0.0, true),
        _ => return None,
    };
    let value = static_value(&comparison.right, ctx)?;
    value.is_strictly_equal(&Value::Number(expected)).then_some(is_negative)
}

fn check_index_of<'a>(
    comparison: &'a BinaryExpression<'a>,
    call: &'a CallExpression<'a>,
    member: &'a Expression<'a>,
    is_chain: bool,
    ctx: &LintContext<'a>,
) {
    let member = unparenthesized(member);
    let Some(property) = member_property(member) else { return };
    if !is_static_member_access_of_value(member, &["indexOf"], ctx) {
        return;
    }
    let Some(is_negative) = is_negative_check(comparison, ctx) else { return };
    let types = ctx.types();
    let Some(symbol) = types.symbol_at(property) else { return };
    let declarations = symbol.declarations();
    if declarations.is_empty() {
        return;
    }
    // Each type with this `indexOf` also needs an `includes` that takes the same
    let has_includes = declarations.iter().all(|index_of| {
        let Some(owner) = index_of.parent() else { return false };
        let mut checker = types.checker();
        let ty = checker.get_type_at_location(owner);
        checker.get_property_of_type(ty, "includes").is_some_and(|includes| {
            includes.declarations().iter().any(|it| has_same_parameters(*it, *index_of))
        })
    });
    if !has_includes {
        return;
    }
    let diagnostic =
        OxcDiagnostic::warn("Use 'includes()' method instead.").with_label(comparison.span);
    if is_chain {
        ctx.diagnostic(diagnostic);
        return;
    }
    ctx.diagnostic_with_fix(diagnostic, |fixer| {
        let fixer = fixer.for_multifix();
        let mut fix = fixer.new_fix_with_capacity(3);
        if is_negative {
            fix.push(fixer.insert_text_before_range(call.span, "!"));
        }
        fix.push(fixer.replace(property.span(), "includes"));
        fix.push(fixer.delete_range(Span::new(call.span.end, comparison.span.end)));
        fix.with_message("Use `includes()`.")
    });
}

/// Compares the text, so names, types and `?` have to be the same.
fn has_same_parameters(a: P<Node>, b: P<Node>) -> bool {
    if !ast::is_function_like(Some(a)) || !ast::is_function_like(Some(b)) {
        return false;
    }
    let (a, b) = (a.parameters(), b.parameters());
    a.len() == b.len()
        && a.iter()
            .zip(b)
            .all(|(a, b)| scanner::get_text_of_node(*a) == scanner::get_text_of_node(*b))
}

/// Checks `/text/.test(value)`.
fn check_test<'a>(call: &'a CallExpression<'a>, ctx: &LintContext<'a>) {
    let [argument] = call.arguments.as_slice() else { return };
    let (object, is_optional) = match unparenthesized(&call.callee) {
        Expression::StaticMemberExpression(it) if it.property.name == "test" => {
            (&it.object, it.optional)
        }
        Expression::PrivateFieldExpression(it) if it.field.name == "test" => {
            (&it.object, it.optional)
        }
        _ => return,
    };
    let Some(Value::RegExp(pattern, flags, _)) = static_value(object, ctx) else { return };
    let Some(text) = plain_text(&pattern, &flags) else { return };
    let argument = argument_node(argument);
    let ty = constrained_type_at(ctx.types(), argument);
    let has_includes = ctx
        .types()
        .checker()
        .get_property_of_type(ty, "includes")
        .is_some_and(|includes| !includes.declarations().is_empty());
    if !has_includes {
        return;
    }
    let message = "Use `String#includes()` method with a string instead.";
    let diagnostic = OxcDiagnostic::warn(message).with_label(call.span);
    ctx.diagnostic_with_fix(diagnostic, |fixer| {
        let code = ctx.source_range(argument.span());
        let code =
            if is_simple_receiver(argument) { code.to_string() } else { format!("({code})") };
        let access = if is_optional { "?." } else { "." };
        fixer.replace(call.span, format!("{code}{access}includes('{}')", escape_string(&text)))
    });
}

/// The only text that the regular expression matches.
fn plain_text(pattern: &str, flags: &str) -> Option<String> {
    // The source of an empty one is `(?:)`, which is no plain text
    if pattern.is_empty() || flags.contains(['i', 'g']) {
        return None;
    }
    plain_regex_text(pattern, flags, Anchor::None)
}

fn escape_string(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for char in text.chars() {
        match char {
            '\0' => escaped.push_str("\\0"),
            '\t' => escaped.push_str("\\t"),
            '\n' => escaped.push_str("\\n"),
            '\u{b}' => escaped.push_str("\\v"),
            '\u{c}' => escaped.push_str("\\f"),
            '\r' => escaped.push_str("\\r"),
            '\'' => escaped.push_str("\\'"),
            '\\' => escaped.push_str("\\\\"),
            _ => escaped.push(char),
        }
    }
    escaped
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<PreferIncludes>();
}
