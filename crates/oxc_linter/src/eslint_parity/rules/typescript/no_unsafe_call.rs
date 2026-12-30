use oxc_ast::{AstKind, ast::Expression};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};
use oxc_type_aware::checker::TypeFlags;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        ts_api_utils::{call_signatures, construct_signatures, is_intrinsic_error_type},
        type_utils::{is_builtin_symbol_like, is_type_any_type},
        typescript::{
            constrained_type_of, estree_parent_node, is_any_this, is_same_expression,
            unparenthesized,
        },
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoUnsafeCall;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows calling a value of type `any`, also with `new` or as a template tag. A value of the
    /// type `Function` counts too.
    ///
    /// ### Why is this bad?
    ///
    /// TypeScript cannot check the arguments or the result of such a call. The value may not even be
    /// a function.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// declare const anyVar: any;
    /// anyVar();
    /// new anyVar();
    /// anyVar`foo`;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// declare const typedVar: () => void;
    /// typedVar();
    ///
    /// new Map();
    ///
    /// String.raw`foo`;
    /// ```
    NoUnsafeCall,
    typescript,
    pedantic,
    types,
    version = "1.100.0",
    short_description = "Disallow calling a value with type `any`.",
);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Use {
    Call,
    New,
    TemplateTag,
}

impl Rule for NoUnsafeCall {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        if let AstKind::NewExpression(it) = node.kind() {
            check(&it.callee, it.span, Use::New, ctx);
            // The original looks at a callee when it reaches it, so `new x()()` gives this report last
            let parent = estree_parent_node(node.id(), ctx);
            if let Some((callee, kind)) = used_expression(parent.kind())
                && is_same_expression(callee, node.id())
            {
                check(callee, callee.span(), kind, ctx);
            }
        } else if let Some((callee, kind)) = used_expression(node.kind())
            && !matches!(callee, Expression::NewExpression(_))
        {
            check(callee, callee.span(), kind, ctx);
        }
    }
}

/// What a call or a tagged template calls, without parentheses.
fn used_expression(node: AstKind<'_>) -> Option<(&Expression<'_>, Use)> {
    let (callee, kind) = match node {
        AstKind::CallExpression(it) => (&it.callee, Use::Call),
        AstKind::TaggedTemplateExpression(it) => (&it.tag, Use::TemplateTag),
        _ => return None,
    };
    Some((unparenthesized(callee), kind))
}

fn check<'a>(callee: &'a Expression<'a>, span: Span, kind: Use, ctx: &LintContext<'a>) {
    let types = ctx.types();
    let ty = constrained_type_of(types, callee);
    let unsafe_message = |ty: &str| match kind {
        Use::Call => format!("Unsafe call of {ty} typed value."),
        Use::New => format!("Unsafe construction of {ty} typed value."),
        Use::TemplateTag => format!("Unsafe use of {ty} typed template tag."),
    };
    let message = if is_type_any_type(ty) {
        match (is_any_this(callee, ctx), is_intrinsic_error_type(ty), kind) {
            (true, true, _) => {
                "Unsafe call of a `this` type that could not be resolved.".to_string()
            }
            (true, false, _) => "Unsafe call of an `any` typed value. `this` is typed as an `any`.\nYou can try to fix this by turning on the `noImplicitThis` compiler option, or adding a `this` parameter to the function.".to_string(),
            (false, true, Use::Call) => {
                "Unsafe call of a type that could not be resolved.".to_string()
            }
            (false, true, Use::New) => {
                "Unsafe construction of a type that could not be resolved.".to_string()
            }
            (false, true, Use::TemplateTag) => {
                "Unsafe use of a template tag whose type could not be resolved.".to_string()
            }
            (false, false, _) => unsafe_message("an `any`"),
        }
    } else {
        let mut checker = types.checker();
        if !is_builtin_symbol_like(types.program, &mut checker, ty, &["Function"])
            || !construct_signatures(&mut checker, ty).is_empty()
        {
            return;
        }
        // A subtype of `Function` can add signatures, which make a call safe
        let signatures = call_signatures(&mut checker, ty);
        let is_safe = if kind == Use::New {
            signatures.iter().any(|signature| {
                !checker
                    .get_return_type_of_signature(*signature)
                    .flags()
                    .intersects(TypeFlags::Void)
            })
        } else {
            !signatures.is_empty()
        };
        if is_safe {
            return;
        }
        unsafe_message("a `Function`")
    };
    ctx.diagnostic(OxcDiagnostic::warn(message).with_label(span));
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUnsafeCall>();
}
