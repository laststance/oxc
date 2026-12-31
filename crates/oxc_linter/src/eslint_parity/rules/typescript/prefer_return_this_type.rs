use oxc_ast::{
    AstKind,
    ast::{Class, ClassElement, Expression, TSType, TSTypeName, TSTypeReference},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_type_aware::checker::ObjectFlags;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::typescript::{
        FunctionNode, is_parenthesized, returned_expressions, unparenthesized,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct PreferReturnThisType;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires the return type `this` for a method that always returns `this`.
    ///
    /// ### Why is this bad?
    ///
    /// With the name of the class as the type, a chain of calls on a subclass loses the methods of
    /// the subclass.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// class Animal {
    ///   eat(): Animal {
    ///     return this;
    ///   }
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// class Animal {
    ///   eat(): this {
    ///     return this;
    ///   }
    /// }
    /// ```
    PreferReturnThisType,
    typescript,
    style,
    fix,
    types,
    version = "1.100.0",
    short_description = "Enforce that `this` is used when only `this` type is returned.",
);

impl Rule for PreferReturnThisType {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::Class(class) = node.kind() else { return };
        let Some(name) = &class.id else { return };
        for member in &class.body.body {
            let function = match member {
                ClassElement::MethodDefinition(it) if !it.r#type.is_abstract() => {
                    Some(FunctionNode::Function(&it.value))
                }
                ClassElement::PropertyDefinition(it) if !it.r#type.is_abstract() => {
                    function_of(it.value.as_ref())
                }
                ClassElement::AccessorProperty(it) if !it.r#type.is_abstract() => {
                    function_of(it.value.as_ref())
                }
                _ => None,
            };
            let Some(function) = function else { continue };
            let Some(annotation) = function.return_type() else { continue };
            let Some(reference) = find_name(name.name.as_str(), &annotation.type_annotation) else {
                continue;
            };
            if returns_only_this(function, class, ctx) {
                ctx.diagnostic_with_fix(
                    OxcDiagnostic::warn("Use `this` type instead.").with_label(reference.span),
                    |fixer| fixer.replace(reference.span, "this"),
                );
            }
        }
    }
}

fn function_of<'a>(value: Option<&'a Expression<'a>>) -> Option<FunctionNode<'a>> {
    FunctionNode::from_expression(unparenthesized(value?))
}

/// The name of the class in its own type, also as a part of a union.
fn find_name<'a>(name: &str, ty: &'a TSType<'a>) -> Option<&'a TSTypeReference<'a>> {
    match ty.without_parenthesized() {
        TSType::TSTypeReference(it) => {
            matches!(&it.type_name, TSTypeName::IdentifierReference(id) if id.name == name)
                .then_some(it)
        }
        TSType::TSUnionType(it) => it.types.iter().find_map(|part| find_name(name, part)),
        _ => None,
    }
}

/// Whether every returned value with the type of the class is `this`.
fn returns_only_this<'a>(
    function: FunctionNode<'a>,
    class: &'a Class<'a>,
    ctx: &LintContext<'a>,
) -> bool {
    let mut is_short_arrow = false;
    let returned = match function {
        FunctionNode::Function(it) => {
            if it.this_param.is_some() || it.body.is_none() {
                return false;
            }
            returned_expressions(ctx.nodes().get_node(it.node_id.get()), ctx).0
        }
        FunctionNode::Arrow(it) => match it.body.as_expression() {
            Some(body) => {
                is_short_arrow = true;
                vec![unparenthesized(body)]
            }
            None => returned_expressions(ctx.nodes().get_node(it.node_id.get()), ctx).0,
        },
    };
    let types = ctx.types();
    let class_type = types.type_at(AstKind::Class(class));
    if !class_type.object_flags().intersects(ObjectFlags::ClassOrInterface) {
        return false;
    }
    let this_type = class_type.as_interface_type().this_type();
    let mut has_this = false;
    for expression in returned {
        // Elsewhere, `this` can be something else than an instance of the class
        if let Expression::ThisExpression(it) = expression
            && !is_short_arrow
            && !is_parenthesized(it.node_id.get(), ctx)
        {
            has_this = true;
            continue;
        }
        let ty = types.type_of(expression);
        if ty == class_type || ty.is_union() && ty.types().contains(&class_type) {
            return false;
        }
        has_this |= this_type == Some(ty);
    }
    has_this
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<PreferReturnThisType>();
}
