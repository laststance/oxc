use oxc_ast::{
    AstKind,
    ast::{
        ClassElement, FormalParameter, FormalParameters, MethodDefinitionKind,
        TSMethodSignatureKind, TSSignature, TSTypeAnnotation,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{member_names::name_from_member, type_utils::node_of_parameter},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct RelatedGetterSetterPairs;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires that the setter takes what the getter of the same name gives.
    ///
    /// ### Why is this bad?
    ///
    /// People expect that `a.value = a.value` works.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// interface Box {
    ///   get value(): string;
    ///   set value(newValue: number);
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// interface Box {
    ///   get value(): string;
    ///   set value(newValue: string | number);
    /// }
    /// ```
    RelatedGetterSetterPairs,
    typescript,
    pedantic,
    types,
    version = "1.100.0",
    short_description =
        "Enforce that `get()` types should be assignable to their equivalent `set()` type.",
);

/// One accessor, with what the rule needs from it.
enum Accessor<'a> {
    Getter(AstKind<'a>, &'a TSTypeAnnotation<'a>),
    Setter(&'a FormalParameter<'a>),
}

impl Rule for RelatedGetterSetterPairs {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let accessors: Vec<(String, Accessor<'a>)> = match node.kind() {
            AstKind::ClassBody(it) => {
                it.body.iter().filter_map(|member| class_accessor(member, ctx)).collect()
            }
            AstKind::TSInterfaceBody(it) => {
                it.body.iter().filter_map(|member| signature_accessor(member, ctx)).collect()
            }
            AstKind::TSTypeLiteral(it) => {
                it.members.iter().filter_map(|member| signature_accessor(member, ctx)).collect()
            }
            _ => return,
        };
        for (index, (name, accessor)) in accessors.iter().enumerate() {
            let Accessor::Getter(getter, return_type) = accessor else { continue };
            // Of several with the same name, the last one counts
            let is_replaced = accessors[index + 1..]
                .iter()
                .any(|(other, it)| other == name && matches!(it, Accessor::Getter(..)));
            let setter = accessors.iter().rev().find_map(|(other, it)| match it {
                Accessor::Setter(parameter) if other == name => Some(*parameter),
                _ => None,
            });
            let Some(parameter) = setter.filter(|_| !is_replaced) else { continue };
            let types = ctx.types();
            let given = types.type_at(*getter);
            let parameter = types.ts_node(AstKind::FormalParameter(parameter));
            let mut checker = types.checker();
            let taken = checker.get_type_at_location(node_of_parameter(parameter));
            if !checker.is_type_assignable_to_exported(given, taken) {
                let span = return_type.type_annotation.without_parenthesized().span();
                let message = "`get()` type should be assignable to its equivalent `set()` type.";
                ctx.diagnostic(OxcDiagnostic::warn(message).with_label(span));
            }
        }
    }
}

fn class_accessor<'a>(
    member: &'a ClassElement<'a>,
    ctx: &LintContext<'a>,
) -> Option<(String, Accessor<'a>)> {
    let ClassElement::MethodDefinition(method) = member else { return None };
    if method.r#type.is_abstract() {
        return None;
    }
    let function = &method.value;
    let accessor = match method.kind {
        MethodDefinitionKind::Get => {
            let node = AstKind::MethodDefinition(method);
            Accessor::Getter(node, function.return_type.as_deref()?)
        }
        MethodDefinitionKind::Set => Accessor::Setter(only_parameter(&function.params)?),
        _ => return None,
    };
    Some((name_from_member(&method.key, ctx).0.into_owned(), accessor))
}

fn signature_accessor<'a>(
    member: &'a TSSignature<'a>,
    ctx: &LintContext<'a>,
) -> Option<(String, Accessor<'a>)> {
    let TSSignature::TSMethodSignature(method) = member else { return None };
    let accessor = match method.kind {
        TSMethodSignatureKind::Get => {
            let node = AstKind::TSMethodSignature(method);
            Accessor::Getter(node, method.return_type.as_deref()?)
        }
        TSMethodSignatureKind::Set => Accessor::Setter(only_parameter(&method.params)?),
        TSMethodSignatureKind::Method => return None,
    };
    Some((name_from_member(&method.key, ctx).0.into_owned(), accessor))
}

fn only_parameter<'a>(parameters: &'a FormalParameters<'a>) -> Option<&'a FormalParameter<'a>> {
    match parameters.items.as_slice() {
        [parameter] if parameters.rest.is_none() => Some(parameter),
        _ => None,
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<RelatedGetterSetterPairs>();
}
