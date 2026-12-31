use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;
use oxc_type_aware::{
    checker::{Checker, ObjectFlags, Type},
    core::P,
};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::ts_api_utils::{
        call_signatures, construct_signatures, is_object_flag_set, is_object_type,
        union_constituents,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoGeneratedEmptyObjectType;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows types such as `Omit<…>` whose result is `{}`.
    ///
    /// ### Why is this bad?
    ///
    /// Every value apart from `null` and `undefined` fits `{}`, so the type checks nearly nothing.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// type Nothing = Omit<{ name: string }, 'name'>;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// type Named = Omit<{ name: string; age: number }, 'age'>;
    /// ```
    NoGeneratedEmptyObjectType,
    typescript,
    suspicious,
    types,
    version = "1.100.0",
    short_description = "Disallow type operations that resolve to the \"empty object\" type.",
);

impl Rule for NoGeneratedEmptyObjectType {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            AstKind::TSIntersectionType(_) => {}
            AstKind::TSTypeReference(it) if it.type_arguments.is_some() => {
                // The whole intersection gets the report instead
                let parent = ctx
                    .nodes()
                    .ancestor_kinds(node.id())
                    .find(|ancestor| !matches!(ancestor, AstKind::TSParenthesizedType(_)));
                if matches!(parent, Some(AstKind::TSIntersectionType(_))) {
                    return;
                }
            }
            _ => return,
        }
        let ty = ctx.types().type_at(node.kind());
        let mut checker = ctx.types().checker();
        if union_constituents(&ty).iter().any(|part| is_empty_object(&mut checker, *part)) {
            let message = "This type resolves to `{}`, the empty object type. This was likely not intentional.";
            ctx.diagnostic(OxcDiagnostic::warn(message).with_label(node.kind().span()));
        }
    }
}

fn is_empty_object(checker: &mut Checker, ty: P<Type>) -> bool {
    if !is_object_type(ty)
        || is_object_flag_set(ty, ObjectFlags::Class | ObjectFlags::Interface)
        || !checker.get_properties_of_type(ty).is_empty()
        || !checker.get_index_infos_of_type_exported(ty).is_empty()
        || !call_signatures(checker, ty).is_empty()
        || !construct_signatures(checker, ty).is_empty()
    {
        return false;
    }
    // A type that still waits for its type arguments has no members either, but takes fewer values
    let (number, string) = (checker.get_number_type(), checker.get_string_type());
    checker.is_type_assignable_to_exported(number, ty)
        && checker.is_type_assignable_to_exported(string, ty)
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoGeneratedEmptyObjectType>();
}
