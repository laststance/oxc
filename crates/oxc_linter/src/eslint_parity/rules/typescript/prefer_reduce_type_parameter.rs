use oxc_ast::{
    AstKind,
    ast::{Argument, Expression},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};
use oxc_type_aware::{
    checker::{Checker, Type},
    core::P,
};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        ts_api_utils::{intersection_constituents, union_constituents},
        typescript::{
            constrained_type_of, is_static_member_access_of_value, member_object, unparenthesized,
        },
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct PreferReduceTypeParameter;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires a type argument for `reduce` instead of a cast on its first value.
    ///
    /// ### Why is this bad?
    ///
    /// The cast hides a first value that does not fit the type.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// ['a', 'b'].reduce((names, name) => names.concat(name), [] as string[]);
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// ['a', 'b'].reduce<string[]>((names, name) => names.concat(name), []);
    /// ```
    PreferReduceTypeParameter,
    typescript,
    style,
    fix,
    types,
    version = "1.100.0",
    short_description = "Enforce using type parameter when calling `Array#reduce` instead of using a type assertion.",
);

impl Rule for PreferReduceTypeParameter {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::CallExpression(call) = node.kind() else { return };
        let Some(initial) = call.arguments.get(1).and_then(Argument::as_expression) else { return };
        let initial = unparenthesized(initial);
        let (expression, asserted) = match initial {
            Expression::TSAsExpression(it) => (&it.expression, &it.type_annotation),
            Expression::TSTypeAssertion(it) => (&it.expression, &it.type_annotation),
            _ => return,
        };
        let callee = unparenthesized(&call.callee);
        let Some(object) = member_object(callee) else { return };
        if !is_static_member_access_of_value(callee, &["reduce"], ctx) {
            return;
        }
        let types = ctx.types();
        let Some(asserted_node) = types.ts_expression(initial).type_node() else { return };
        let is_needed = {
            let ty = types.type_of(expression);
            let mut checker = types.checker();
            let asserted = checker.get_type_at_location(asserted_node);
            !checker.is_type_assignable_to_exported(ty, asserted)
        };
        // Without the cast, the code would not compile
        let array = constrained_type_of(types, object);
        if is_needed || !is_array(&types.checker(), array) {
            return;
        }
        let message =
            "Unnecessary assertion: Array#reduce accepts a type parameter for the default value.";
        let diagnostic = OxcDiagnostic::warn(message).with_label(initial.span());
        ctx.diagnostic_with_fix(diagnostic, |fixer| {
            let (outer, inner) = (initial.span(), unparenthesized(expression).span());
            let fixer = fixer.for_multifix();
            let mut fix = fixer.new_fix_with_capacity(3);
            fix.push(fixer.delete_range(Span::new(outer.start, inner.start)));
            fix.push(fixer.delete_range(Span::new(inner.end, outer.end)));
            if call.type_arguments.is_none() {
                let ty = ctx.source_range(asserted.without_parenthesized().span());
                fix.push(fixer.insert_text_after_range(callee.span(), format!("<{ty}>")));
            }
            fix.with_message("Use a type argument.")
        });
    }
}

fn is_array(checker: &Checker, ty: P<Type>) -> bool {
    union_constituents(&ty)
        .iter()
        .flat_map(intersection_constituents)
        .all(|part| checker.is_array_type(*part) || part.is_tuple_type())
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<PreferReduceTypeParameter>();
}
