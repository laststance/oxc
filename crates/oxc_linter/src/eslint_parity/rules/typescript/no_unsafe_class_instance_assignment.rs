use oxc_ast::{
    AstKind,
    ast::{
        Argument, ArrayExpressionElement, AssignmentOperator, Expression, JSXExpression,
        ObjectPropertyKind,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;
use oxc_type_aware::{
    TypeServices,
    checker::{ObjectFlags, Type, TypeFlags},
    core::P,
};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        estree_nodes::default_value,
        ts_api_utils::{
            intersection_constituents, is_object_flag_set, is_object_type, is_type_flag_set,
            is_type_reference,
        },
        type_utils::TypeText,
        typescript::{contextual_type, matches_type_or_base_type, unparenthesized},
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoUnsafeClassInstanceAssignment;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows a value that no constructor made where code expects an instance of a class.
    ///
    /// ### Why is this bad?
    ///
    /// TypeScript only compares the members, but `instanceof` is false for such a value.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// class User {
    ///   name = '';
    /// }
    ///
    /// const user: User = { name: 'Ada' };
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// class User {
    ///   name = '';
    /// }
    ///
    /// const user: User = new User();
    /// ```
    NoUnsafeClassInstanceAssignment,
    typescript,
    suspicious,
    types,
    version = "1.100.0",
    short_description = "Disallow assigning non-instance values to class instance typed locations.",
);

impl Rule for NoUnsafeClassInstanceAssignment {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let check_optional = |value: Option<&'a Expression<'a>>| {
            if let Some(value) = value {
                check(value, ctx);
            }
        };
        let check_arguments = |arguments: &'a [Argument<'a>]| {
            for argument in arguments.iter().filter_map(Argument::as_expression) {
                check(argument, ctx);
            }
        };
        match node.kind() {
            AstKind::ArrayExpression(it) => {
                for element in it.elements.iter().filter_map(ArrayExpressionElement::as_expression)
                {
                    check(element, ctx);
                }
            }
            AstKind::ArrowFunctionExpression(it) => check_optional(it.body.as_expression()),
            AstKind::AssignmentExpression(it)
                if matches!(
                    it.operator,
                    AssignmentOperator::Assign
                        | AssignmentOperator::LogicalAnd
                        | AssignmentOperator::LogicalOr
                        | AssignmentOperator::LogicalNullish
                ) =>
            {
                check(&it.right, ctx);
            }
            AstKind::CallExpression(it) => check_arguments(&it.arguments),
            AstKind::NewExpression(it) => check_arguments(&it.arguments),
            AstKind::ConditionalExpression(it) => {
                check(&it.consequent, ctx);
                check(&it.alternate, ctx);
            }
            AstKind::JSXExpressionContainer(it) => {
                if !matches!(it.expression, JSXExpression::EmptyExpression(_)) {
                    check(it.expression.to_expression(), ctx);
                }
            }
            AstKind::LogicalExpression(it) => {
                check(&it.left, ctx);
                check(&it.right, ctx);
            }
            AstKind::ObjectExpression(it) => {
                for property in &it.properties {
                    if let ObjectPropertyKind::ObjectProperty(it) = property {
                        check(&it.value, ctx);
                    }
                }
            }
            AstKind::PropertyDefinition(it) if !it.r#type.is_abstract() => {
                check_optional(it.value.as_ref());
            }
            AstKind::AccessorProperty(it) if !it.r#type.is_abstract() => {
                check_optional(it.value.as_ref());
            }
            AstKind::ReturnStatement(it) => check_optional(it.argument.as_ref()),
            AstKind::SequenceExpression(it) => check_optional(it.expressions.last()),
            AstKind::TSAsExpression(it) => check(&it.expression, ctx),
            AstKind::TSSatisfiesExpression(it) => check(&it.expression, ctx),
            AstKind::TSTypeAssertion(it) => check(&it.expression, ctx),
            AstKind::VariableDeclarator(it) => check_optional(it.init.as_ref()),
            AstKind::YieldExpression(it) => check_optional(it.argument.as_ref()),
            node => check_optional(default_value(node)),
        }
    }
}

/// Checks a value at a place where code can expect an instance.
fn check<'a>(value: &'a Expression<'a>, ctx: &LintContext<'a>) {
    let value = unparenthesized(value);
    // The parts of these are places of their own
    if matches!(
        value,
        Expression::ArrowFunctionExpression(_)
            | Expression::ConditionalExpression(_)
            | Expression::FunctionExpression(_)
            | Expression::LogicalExpression(_)
            | Expression::SequenceExpression(_)
    ) {
        return;
    }
    let types = ctx.types();
    let Some(expected) = contextual_type(types, value) else { return };
    let is_object = matches!(value, Expression::ObjectExpression(_));
    let is_literal = is_object || matches!(value, Expression::ArrayExpression(_));
    let mut comparison = Comparison { types, active: vec![] };
    let Some(class) = comparison.find_violation(types.type_of(value), expected, is_literal) else {
        return;
    };
    let class = types.checker().type_text(class);
    let message = if is_object {
        format!("This object literal is used where an instance of class `{class}` is expected.")
    } else {
        format!(
            "This value is used where an instance of class `{class}` is expected, but was not created by its constructor."
        )
    };
    ctx.diagnostic(OxcDiagnostic::warn(message).with_label(value.span()));
}

/// The class behind a type, without its type arguments.
fn class_target(ty: P<Type>) -> Option<P<Type>> {
    if !is_object_type(ty) {
        return None;
    }
    let target = if is_type_reference(ty) { ty.target()? } else { ty };
    is_object_flag_set(target, ObjectFlags::Class).then_some(target)
}

/// Looks for a class that the value has no instance of, at any depth of a type.
struct Comparison<'c> {
    types: &'c TypeServices,
    /// Pairs in the middle of a comparison, since a type can contain itself.
    active: Vec<(P<Type>, P<Type>)>,
}

impl Comparison<'_> {
    fn resolve_constraint(&self, ty: P<Type>) -> Option<P<Type>> {
        if is_type_flag_set(ty, TypeFlags::Instantiable) {
            self.types.checker().get_base_constraint_of_type(ty)
        } else {
            Some(ty)
        }
    }

    /// The type itself or the closest type that it extends, if that is a class.
    fn nominal_class(&self, ty: P<Type>) -> Option<P<Type>> {
        let mut found = None;
        matches_type_or_base_type(self.types, ty, &mut |candidate| {
            if class_target(candidate).is_some() {
                found = Some(candidate);
            }
            found.is_some()
        });
        found
    }

    fn contains_class(&self, ty: P<Type>, seen: &mut Vec<P<Type>>) -> bool {
        if seen.contains(&ty) {
            return false;
        }
        seen.push(ty);
        let Some(ty) = self.resolve_constraint(ty) else { return false };
        if ty.is_union() || ty.is_intersection() {
            return ty.types().iter().any(|part| self.contains_class(*part, seen));
        }
        if self.nominal_class(ty).is_some() {
            return true;
        }
        let arguments =
            if is_type_reference(ty) { self.types.checker().get_type_arguments(ty) } else { &[] };
        arguments.iter().any(|argument| self.contains_class(*argument, seen)) || {
            let indexes = self.types.checker().get_index_infos_of_type_exported(ty);
            indexes.iter().any(|index| self.contains_class(index.value_type(), seen))
        }
    }

    fn is_instance_of(&self, source: P<Type>, class: P<Type>) -> bool {
        let class = class_target(class);
        intersection_constituents(&source).iter().any(|part| {
            is_object_type(*part) && is_object_flag_set(*part, ObjectFlags::Mapped)
                || matches_type_or_base_type(self.types, *part, &mut |ty| class_target(ty) == class)
        })
    }

    fn is_assignable(&self, source: P<Type>, target: P<Type>) -> bool {
        self.types.checker().is_type_assignable_to_exported(source, target)
    }

    /// @param `is_shallow` - Whether to leave out type arguments and elements. The parts of a
    /// literal are places of their own.
    /// @returns The class.
    fn find_violation(
        &mut self,
        source: P<Type>,
        target: P<Type>,
        is_shallow: bool,
    ) -> Option<P<Type>> {
        let source = self.resolve_constraint(source)?;
        let target = self.resolve_constraint(target)?;
        let pair = (source, target);
        if source == target
            || is_type_flag_set(source, TypeFlags::Any | TypeFlags::Unknown | TypeFlags::Never)
            || !self.contains_class(target, &mut vec![])
            || self.active.contains(&pair)
        {
            return None;
        }
        self.active.push(pair);
        let found = self.find_resolved_violation(source, target, is_shallow);
        self.active.pop();
        found
    }

    fn find_resolved_violation(
        &mut self,
        source: P<Type>,
        target: P<Type>,
        is_shallow: bool,
    ) -> Option<P<Type>> {
        if source.is_union() {
            return source.types().iter().find_map(|part| {
                self.is_assignable(*part, target)
                    .then(|| self.find_violation(*part, target, is_shallow))
                    .flatten()
            });
        }
        let never = self.types.checker().get_never_type();
        if !is_object_type(source)
            && (!source.is_intersection() || self.is_assignable(source, never))
        {
            return None;
        }
        if target.is_union() {
            let candidates: Vec<P<Type>> = target
                .types()
                .iter()
                .copied()
                .filter(|part| self.is_assignable(source, *part))
                .collect();
            if candidates.iter().any(|candidate| !self.contains_class(*candidate, &mut vec![])) {
                return None;
            }
            // One part that takes the value is enough
            let violations: Option<Vec<P<Type>>> = candidates
                .into_iter()
                .map(|candidate| self.find_violation(source, candidate, is_shallow))
                .collect();
            return violations?.first().copied();
        }
        if target.is_intersection() {
            return target
                .types()
                .iter()
                .find_map(|part| self.find_violation(source, *part, is_shallow));
        }
        if let Some(class) = self.nominal_class(target)
            && !self.is_instance_of(source, class)
        {
            return Some(class);
        }
        if is_shallow {
            return None;
        }
        if is_type_reference(source)
            && is_type_reference(target)
            && source.target() == target.target()
        {
            let (sources, targets) = {
                let mut checker = self.types.checker();
                (checker.get_type_arguments(source), checker.get_type_arguments(target))
            };
            return sources
                .iter()
                .zip(targets)
                .find_map(|(source, target)| self.find_violation(*source, *target, false));
        }
        let keys = {
            let checker = self.types.checker();
            [checker.get_number_type(), checker.get_string_type()]
        };
        keys.into_iter().find_map(|key| {
            let (source, target) = {
                let mut checker = self.types.checker();
                (
                    checker.get_index_type_of_type(source, key),
                    checker.get_index_type_of_type(target, key),
                )
            };
            self.find_violation(source?, target?, false)
        })
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUnsafeClassInstanceAssignment>();
}
