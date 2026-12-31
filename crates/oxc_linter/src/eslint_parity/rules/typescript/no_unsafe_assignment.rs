use std::borrow::Cow;

use rustc_hash::FxHashMap;

use oxc_ast::{AstKind, ast::*};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};
use oxc_syntax::number::ToJsString;
use oxc_type_aware::{ast::Node, checker::Type, core::P};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        js_text::js_text,
        ts_api_utils::{get_properties, is_intrinsic_error_type},
        type_utils::{
            TypeText, get_contextual_type, is_type_any_array_type, is_type_any_type,
            is_type_unknown_type, is_unsafe_assignment, symbol_name,
        },
        typescript::{assignment_target_node, is_any_this, property_key_node, unparenthesized},
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoUnsafeAssignment;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows assigning a value of type `any` to a variable, a property or a parameter. It also
    /// looks into destructuring, array spread, and type arguments such as `Set<any>`.
    ///
    /// ### Why is this bad?
    ///
    /// TypeScript does not check what the code does with the variable afterwards. One `any` can
    /// spread this way through a whole file.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// const x = 1 as any;
    /// const [first] = 1 as any;
    /// const names: Set<string> = new Set<any>();
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// const x = 1;
    /// const [first] = [1];
    /// const names: Set<string> = new Set<string>();
    ///
    /// // `unknown` makes the code check the value
    /// const parsed: unknown = JSON.parse('{}');
    /// ```
    NoUnsafeAssignment,
    typescript,
    pedantic,
    types,
    version = "1.100.0",
    short_description = "Disallow assigning a value with type `any` to variables and properties.",
);

/// Which type the value is compared with.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Comparison {
    /// The variable takes the type of the value, so only `any` itself is wrong.
    None,
    /// The type of the variable.
    Basic,
    /// The type that the surrounding object or element expects.
    Contextual,
}

impl Comparison {
    fn with_annotation(annotation: Option<&TSTypeAnnotation<'_>>) -> Self {
        if annotation.is_some() { Self::Basic } else { Self::None }
    }
}

impl Rule for NoUnsafeAssignment {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let types = ctx.types();
        match node.kind() {
            AstKind::VariableDeclarator(it) => {
                let Some(init) = &it.init else { return };
                let comparison = Comparison::with_annotation(it.type_annotation.as_deref());
                let pattern =
                    Pattern::of_binding(&it.id).with_annotation(it.type_annotation.as_deref());
                check_pattern(it.span, &pattern, init, comparison, ctx);
            }
            AstKind::AssignmentExpression(it) if it.operator.is_assign() => {
                let pattern = Pattern::of_target(&it.left);
                check_pattern(it.span, &pattern, &it.right, Comparison::Basic, ctx);
            }
            // The next four are an `AssignmentPattern` in ESTree
            AstKind::AssignmentPattern(it) => {
                let pattern = Pattern::of_binding(&it.left);
                check_pattern(it.span, &pattern, &it.right, Comparison::Basic, ctx);
            }
            AstKind::FormalParameter(it) => {
                let Some(init) = &it.initializer else { return };
                let pattern =
                    Pattern::of_binding(&it.pattern).with_annotation(it.type_annotation.as_deref());
                let span = Span::new(it.pattern.span().start, init.span().end);
                check_pattern(span, &pattern, init, Comparison::Basic, ctx);
            }
            AstKind::AssignmentTargetWithDefault(it) => {
                let pattern = Pattern::of_target(&it.binding);
                check_pattern(it.span, &pattern, &it.init, Comparison::Basic, ctx);
            }
            AstKind::AssignmentTargetPropertyIdentifier(it) => {
                let Some(init) = &it.init else { return };
                let node = AstKind::IdentifierReference(&it.binding);
                check_assignment(node, init, it.span, Comparison::Basic, ctx);
            }
            AstKind::PropertyDefinition(it) => {
                let Some(value) = &it.value else { return };
                let comparison = Comparison::with_annotation(it.type_annotation.as_deref());
                check_assignment(property_key_node(&it.key), value, it.span, comparison, ctx);
            }
            AstKind::AccessorProperty(it) => {
                let Some(value) = &it.value else { return };
                let comparison = Comparison::with_annotation(it.type_annotation.as_deref());
                check_assignment(property_key_node(&it.key), value, it.span, comparison, ctx);
            }
            AstKind::ObjectProperty(it) => {
                let key = property_key_node(&it.key);
                check_assignment(key, &it.value, it.span, Comparison::Contextual, ctx);
            }
            // The value of a getter has the type that it returns, the one of a setter that of its parameter
            AstKind::ObjectMethodProperty(it) => {
                let ty = ctx.types().type_at(AstKind::Function(&it.value));
                let key = property_key_node(&it.key);
                check_type(key, ty, None, it.span, Comparison::Contextual, ctx);
            }
            AstKind::JSXAttribute(it) => {
                let Some(JSXAttributeValue::ExpressionContainer(container)) = &it.value else {
                    return;
                };
                let Some(value) = container.expression.as_expression() else { return };
                let name = match &it.name {
                    JSXAttributeName::Identifier(it) => AstKind::JSXIdentifier(it),
                    JSXAttributeName::NamespacedName(it) => AstKind::JSXNamespacedName(it),
                };
                let span = unparenthesized(value).span();
                check_assignment(name, value, span, Comparison::Contextual, ctx);
            }
            AstKind::ArrayExpression(it) => {
                for element in &it.elements {
                    let ArrayExpressionElement::SpreadElement(spread) = element else { continue };
                    let ty = types.type_of(&spread.argument);
                    if is_type_any_type(ty) || is_type_any_array_type(&mut types.checker(), ty) {
                        let message =
                            format!("Unsafe spread of an {} value in an array.", name_of(ty));
                        report(ctx, spread.span, message);
                    }
                }
            }
            _ => {}
        }
    }
}

fn report(ctx: &LintContext<'_>, span: Span, message: String) {
    ctx.diagnostic(OxcDiagnostic::warn(message).with_label(span));
}

fn name_of(ty: P<Type>) -> &'static str {
    if is_intrinsic_error_type(ty) { "error typed" } else { "`any`" }
}

/// The left side of an assignment, in a form that is the same for `const` and for `=`.
struct Pattern<'a> {
    node: AstKind<'a>,
    span: Span,
    shape: Shape<'a>,
}

enum Shape<'a> {
    Array(Vec<Option<Pattern<'a>>>),
    /// Only properties whose name is known.
    Object(Vec<(String, Pattern<'a>)>),
    /// A name, a member expression, or a pattern with a default value.
    Other,
}

impl<'a> Pattern<'a> {
    fn new(node: AstKind<'a>, shape: Shape<'a>) -> Self {
        Self { node, span: node.span(), shape }
    }

    /// ESTree counts the annotation as a part of the pattern.
    fn with_annotation(mut self, annotation: Option<&TSTypeAnnotation<'_>>) -> Self {
        if let Some(annotation) = annotation {
            self.span.end = annotation.span.end;
        }
        self
    }

    fn of_binding(pattern: &'a BindingPattern<'a>) -> Self {
        match pattern {
            BindingPattern::BindingIdentifier(it) => {
                Self::new(AstKind::BindingIdentifier(it), Shape::Other)
            }
            BindingPattern::AssignmentPattern(it) => {
                Self::new(AstKind::AssignmentPattern(it), Shape::Other)
            }
            BindingPattern::ArrayPattern(it) => {
                let elements = it
                    .elements
                    .iter()
                    .map(|element| element.as_binding_pattern().map(Self::of_binding))
                    .collect();
                Self::new(AstKind::ArrayPattern(it), Shape::Array(elements))
            }
            BindingPattern::ObjectPattern(it) => {
                let properties = it
                    .properties
                    .iter()
                    .filter_map(|it| Some((known_key(&it.key)?, Self::of_binding(&it.value))))
                    .collect();
                Self::new(AstKind::ObjectPattern(it), Shape::Object(properties))
            }
        }
    }

    fn of_target(target: &'a AssignmentTarget<'a>) -> Self {
        match target {
            AssignmentTarget::ArrayAssignmentTarget(it) => {
                let elements = it
                    .elements
                    .iter()
                    .map(|element| {
                        element.as_assignment_target_maybe_default().map(Self::of_maybe_default)
                    })
                    .collect();
                Self::new(AstKind::ArrayAssignmentTarget(it), Shape::Array(elements))
            }
            AssignmentTarget::ObjectAssignmentTarget(it) => {
                let properties = it
                    .properties
                    .iter()
                    .filter_map(|property| match property {
                        AssignmentTargetProperty::AssignmentTargetPropertyIdentifier(it) => {
                            let mut pattern =
                                Self::new(AstKind::IdentifierReference(&it.binding), Shape::Other);
                            pattern.span = it.span;
                            Some((it.binding.name.to_string(), pattern))
                        }
                        AssignmentTargetProperty::AssignmentTargetPropertyProperty(it) => {
                            Some((known_key(&it.name)?, Self::of_maybe_default(&it.binding)))
                        }
                    })
                    .collect();
                Self::new(AstKind::ObjectAssignmentTarget(it), Shape::Object(properties))
            }
            target => Self::new(assignment_target_node(target), Shape::Other),
        }
    }

    fn of_maybe_default(target: &'a AssignmentTargetMaybeDefault<'a>) -> Self {
        match target {
            AssignmentTargetMaybeDefault::AssignmentTargetWithDefault(it) => {
                Self::new(AstKind::AssignmentTargetWithDefault(it), Shape::Other)
            }
            target => Self::of_target(target.to_assignment_target()),
        }
    }
}

/// Name of a property that can be read from the code.
fn known_key(key: &PropertyKey<'_>) -> Option<String> {
    Some(match key {
        PropertyKey::StaticIdentifier(it) => it.name.to_string(),
        PropertyKey::StaticStringLiteral(it) => js_text(it.value).into_owned(),
        PropertyKey::StaticNumericLiteral(it) => it.value.to_js_string(),
        PropertyKey::StaticBigIntLiteral(it) => it.value.to_string(),
        key => match unparenthesized(key.as_expression()?) {
            Expression::StringLiteral(it) => js_text(it.value).into_owned(),
            Expression::NumericLiteral(it) => it.value.to_js_string(),
            Expression::BigIntLiteral(it) => it.value.to_string(),
            Expression::BooleanLiteral(it) => it.value.to_string(),
            Expression::NullLiteral(_) => "null".to_string(),
            Expression::TemplateLiteral(it) if it.quasis.len() == 1 => {
                js_text(it.quasis[0].value.cooked?).into_owned()
            }
            _ => return None,
        },
    })
}

fn check_pattern<'a>(
    span: Span,
    pattern: &Pattern<'a>,
    sender: &'a Expression<'a>,
    comparison: Comparison,
    ctx: &LintContext<'a>,
) {
    let types = ctx.types();
    // The original asks for the type of the pattern first. In `const { a } = b ? {} : c`, the checker then
    // knows the type of `c` before it makes the one of `{}`, and `get_properties` follows that order
    if matches!(pattern.shape, Shape::Object(_)) {
        types.type_at(pattern.node);
    }
    if check_assignment(pattern.node, sender, span, comparison, ctx) {
        return;
    }
    if matches!(pattern.shape, Shape::Other) {
        return;
    }
    let node = types.ts_expression(sender);
    check_destructure(pattern, types.type_of(sender), node, ctx);
}

/// Compares each part of a pattern with the part of the value that goes there.
fn check_destructure<'a>(
    pattern: &Pattern<'a>,
    sender: P<Type>,
    node: P<Node>,
    ctx: &LintContext<'a>,
) {
    let types = ctx.types();
    match &pattern.shape {
        Shape::Array(elements) => {
            if is_type_any_array_type(&mut types.checker(), sender) {
                let name = name_of(sender);
                let message = format!("Unsafe array destructuring of an {name} array value.");
                return report(ctx, pattern.span, message);
            }
            if !sender.is_tuple_type() {
                return;
            }
            let senders = types.checker().get_type_arguments(sender);
            for (element, sender) in elements.iter().zip(senders) {
                let Some(element) = element else { continue };
                if is_type_any_type(*sender) {
                    let name = name_of(*sender);
                    let message = format!(
                        "Unsafe array destructuring of a tuple element with an {name} value."
                    );
                    report(ctx, element.span, message);
                } else {
                    check_destructure(element, *sender, node, ctx);
                }
            }
        }
        Shape::Object(properties) => {
            let senders: FxHashMap<Cow<str>, P<Type>> = {
                let mut checker = types.checker();
                get_properties(&mut checker, types.program, sender)
                    .iter()
                    .filter_map(|property| {
                        let ty = checker.get_type_of_symbol_at_location(*property, Some(node))?;
                        Some((symbol_name(*property), ty))
                    })
                    .collect()
            };
            for (key, property) in properties {
                let Some(sender) = senders.get(key.as_str()) else { continue };
                if is_type_any_type(*sender) {
                    let name = name_of(*sender);
                    let message =
                        format!("Unsafe object destructuring of a property with an {name} value.");
                    report(ctx, property.span, message);
                } else {
                    check_destructure(property, *sender, node, ctx);
                }
            }
        }
        Shape::Other => {}
    }
}

/// # Returns
/// Whether it reported the assignment.
fn check_assignment<'a>(
    receiver: AstKind<'a>,
    sender: &'a Expression<'a>,
    span: Span,
    comparison: Comparison,
    ctx: &LintContext<'a>,
) -> bool {
    check_type(receiver, ctx.types().type_of(sender), Some(sender), span, comparison, ctx)
}

/// [`check_assignment`] of a value whose type is known. A getter or a method is a value without an expression.
fn check_type<'a>(
    receiver: AstKind<'a>,
    sender_type: P<Type>,
    sender: Option<&'a Expression<'a>>,
    span: Span,
    comparison: Comparison,
    ctx: &LintContext<'a>,
) -> bool {
    let types = ctx.types();
    let is_any = is_type_any_type(sender_type);
    if !is_any && comparison == Comparison::None {
        return false;
    }
    let receiver = types.ts_node(receiver);
    let mut guard = types.checker();
    let checker = &mut *guard;
    let contextual = (comparison == Comparison::Contextual)
        .then(|| get_contextual_type(checker, receiver))
        .flatten();
    let receiver_type = contextual.unwrap_or_else(|| checker.get_type_at_location(receiver));
    if !is_any {
        let sender = sender.map(unparenthesized);
        let Some((sender, receiver)) =
            is_unsafe_assignment(checker, sender_type, receiver_type, sender)
        else {
            return false;
        };
        let sender = checker.type_text(sender);
        let receiver = checker.type_text(receiver);
        let message =
            format!("Unsafe assignment of type `{sender}` to a variable of type `{receiver}`.");
        report(ctx, span, message);
        return true;
    }
    if is_type_unknown_type(receiver_type) {
        return false;
    }
    drop(guard);
    let name = name_of(sender_type);
    let mut message = format!("Unsafe assignment of an {name} value.");
    if sender.is_some_and(|sender| is_any_this(sender, ctx)) {
        message += " `this` is typed as `any`.\nYou can try to fix this by turning on the `noImplicitThis` compiler option, or adding a `this` parameter to the function.";
    }
    report(ctx, span, message);
    true
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUnsafeAssignment>();
}
