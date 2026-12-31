use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use oxc_ast::{
    AstKind,
    ast::{ArrayExpressionElement, Expression, FormalParameter, ObjectPropertyKind, PropertyKey},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};
use oxc_syntax::number::ToJsString;
use oxc_type_aware::{
    ast::SymbolFlags,
    checker::{Type, TypeFlags},
    core::P,
};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        ts_api_utils::{
            call_signatures, is_rest_parameter, is_symbol_flag_set, is_type_parameter,
            number_index_type,
        },
        type_utils::{is_type_any_type, is_type_flag_set, is_type_unknown_type},
        typescript::{
            FunctionNode, constrained_type_of, contextual_type_at, get_literal_property_names,
            is_strict_null_checks, report_no_strict_null_checks, unparenthesized,
        },
    },
    fixer::RuleFixer,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct NoUselessDefaultAssignment(Config);

#[derive(Debug, Default, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Config {
    /// Whether to run without the compiler option `strictNullChecks`. The rule misses code then.
    allow_rule_to_run_without_strict_null_checks_i_know_what_i_am_doing: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows a default value that no code can ever use.
    ///
    /// ### Why is this bad?
    ///
    /// A reader takes it as a sign that the value can be missing.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// function greet({ name = 'you' }: { name: string }) {
    ///   return `Hello ${name}`;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// function greet({ name = 'you' }: { name?: string }) {
    ///   return `Hello ${name}`;
    /// }
    /// ```
    NoUselessDefaultAssignment,
    typescript,
    correctness,
    suggestion,
    types,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow default values that will never be used.",
);

/// `a = b`, where `b` is the default value.
struct DefaultValue<'a> {
    value: &'a Expression<'a>,
    /// End of `a`, with its type.
    target_end: u32,
    end: u32,
    /// End of the name, if `a` is one.
    name_end: Option<u32>,
}

impl Rule for NoUselessDefaultAssignment {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::error::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn to_configuration(&self) -> Option<Result<serde_json::Value, serde_json::Error>> {
        Some(serde_json::to_value(&self.0))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        if matches!(node.kind(), AstKind::Program(_)) {
            if !self.0.allow_rule_to_run_without_strict_null_checks_i_know_what_i_am_doing
                && !is_strict_null_checks(ctx.types())
            {
                report_no_strict_null_checks(ctx);
            }
            return;
        }
        let Some(default) = default_of(node.kind()) else { return };
        let parent = ctx.nodes().parent_kind(node.id());
        let is_property = !matches!(node.kind(), AstKind::FormalParameter(_));
        let kind = if is_property { "property" } else { "parameter" };
        if matches!(default.value, Expression::Identifier(it) if it.name == "undefined") {
            if let AstKind::FormalParameter(_) = node.kind()
                && takes_undefined(node, ctx)
            {
                report_optional_syntax(&default, ctx);
                return;
            }
            let message = format!(
                "Default value is useless because it is undefined. Optional {kind}s are already undefined by default."
            );
            report(message, &default, ctx);
            return;
        }
        let is_useless = match (node.kind(), parent) {
            (AstKind::FormalParameter(it), _) => is_useless_parameter(node.id(), it, ctx),
            (_, AstKind::BindingProperty(it)) => {
                // A key in brackets can stand for several properties
                let names = static_name(&it.key).filter(|name| !name.is_empty()).map_or_else(
                    || {
                        let key = it.key.as_expression()?;
                        get_literal_property_names(constrained_type_of(ctx.types(), key))
                    },
                    |name| Some(vec![name]),
                );
                let pattern = ctx.nodes().parent_node(ctx.nodes().parent_node(node.id()).id());
                names.is_some_and(|names| {
                    names.iter().all(|name| {
                        Patterns { ctx }
                            .property_type(pattern.id(), name)
                            .is_some_and(|ty| !can_be_undefined(ty))
                    })
                })
            }
            (_, AstKind::ArrayPattern(_)) => is_useless_element(node.id(), ctx),
            _ => false,
        };
        if is_useless {
            let message = format!("Default value is useless because the {kind} is not optional.");
            report(message, &default, ctx);
        }
    }
}

fn default_of(node: AstKind<'_>) -> Option<DefaultValue<'_>> {
    Some(match node {
        AstKind::AssignmentPattern(it) => DefaultValue {
            value: unparenthesized(&it.right),
            target_end: it.left.span().end,
            end: it.span.end,
            name_end: None,
        },
        AstKind::FormalParameter(it) => {
            let name = it.pattern.span().end;
            DefaultValue {
                value: unparenthesized(it.initializer.as_deref()?),
                target_end: it.type_annotation.as_ref().map_or(name, |it| it.span.end),
                end: it.span.end,
                name_end: it.pattern.get_binding_identifier().map(|_| name),
            }
        }
        AstKind::AssignmentTargetWithDefault(it) => DefaultValue {
            value: unparenthesized(&it.init),
            target_end: it.binding.span().end,
            end: it.span.end,
            name_end: None,
        },
        AstKind::AssignmentTargetPropertyIdentifier(it) => DefaultValue {
            value: unparenthesized(it.init.as_ref()?),
            target_end: it.binding.span.end,
            end: it.span.end,
            name_end: None,
        },
        _ => return None,
    })
}

fn report(message: String, default: &DefaultValue<'_>, ctx: &LintContext<'_>) {
    let diagnostic = OxcDiagnostic::warn(message).with_label(default.value.span());
    ctx.diagnostic_with_suggestion(diagnostic, |fixer| {
        fixer
            .delete_range(Span::new(default.target_end, default.end))
            .with_message("Remove the default value.")
    });
}

fn report_optional_syntax<'a>(default: &DefaultValue<'a>, ctx: &LintContext<'a>) {
    let message =
        "Using `= undefined` to make a parameter optional adds unnecessary runtime logic.";
    let diagnostic = OxcDiagnostic::warn(message).with_label(default.value.span());
    ctx.diagnostic_with_suggestion(diagnostic, |fixer: RuleFixer<'_, 'a>| {
        let fixer = fixer.for_multifix();
        let mut fix = fixer.new_fix_with_capacity(2);
        if let Some(end) = default.name_end {
            fix.push(fixer.insert_text_after_range(Span::empty(end), "?"));
        }
        fix.push(fixer.delete_range(Span::new(default.target_end, default.end)));
        fix.with_message("Use the `?` optional syntax instead.")
    });
}

fn can_be_undefined(ty: P<Type>) -> bool {
    is_type_any_type(ty) || is_type_unknown_type(ty) || is_type_flag_set(ty, TypeFlags::Undefined)
}

/// Whether the written type of the parameter has `undefined`.
fn takes_undefined(node: &AstNode<'_>, ctx: &LintContext<'_>) -> bool {
    let types = ctx.types();
    types
        .ts_node(node.kind())
        .type_node()
        .is_some_and(|ty| can_be_undefined(types.checker().get_type_from_type_node(ty)))
}

/// The function of a parameter, and the index that TypeScript gives the parameter.
fn function_of<'a>(
    node: NodeId,
    parameter: &FormalParameter<'a>,
    ctx: &LintContext<'a>,
) -> Option<(FunctionNode<'a>, usize)> {
    // Such a parameter is a node of its own in ESTree
    if parameter.accessibility.is_some() || parameter.readonly || parameter.r#override {
        return None;
    }
    let function = ctx.nodes().parent_kind(ctx.nodes().parent_node(node).id());
    let function = FunctionNode::of(function)?;
    let index = function.params().items.iter().position(|it| it.span == parameter.span)?;
    Some((function, index))
}

/// Whether every caller of a function that is passed on gives this argument.
fn is_useless_parameter<'a>(
    node: NodeId,
    parameter: &'a FormalParameter<'a>,
    ctx: &LintContext<'a>,
) -> bool {
    let Some((function, index)) = function_of(node, parameter, ctx) else { return false };
    if matches!(function.kind(), AstKind::Function(it) if it.is_function_declaration()) {
        return false;
    }
    let types = ctx.types();
    let function_node = types.ts_node(function.kind());
    let Some(expected) = contextual_type_at(types, function_node) else { return false };
    // The original counts `this` as a parameter on one side only
    let has_this = matches!(function, FunctionNode::Function(it) if it.this_param.is_some());
    let index = index + usize::from(has_this);
    let mut checker = types.checker();
    let signatures = call_signatures(&mut checker, expected);
    if signatures.first().is_none_or(|first| first.declaration() == Some(function_node)) {
        return false;
    }
    !signatures.iter().any(|signature| {
        signature.parameters().get(index).is_none_or(|parameter| {
            if is_rest_parameter(*parameter)
                || is_symbol_flag_set(*parameter, SymbolFlags::Optional)
            {
                return true;
            }
            let ty = checker.get_type_of_symbol(*parameter);
            is_type_parameter(ty) || can_be_undefined(ty)
        })
    })
}

/// Whether the tuple that the pattern takes apart always has the element.
fn is_useless_element(node: NodeId, ctx: &LintContext<'_>) -> bool {
    let pattern = ctx.nodes().parent_node(node);
    let Some(index) = element_index(pattern.kind(), node) else { return false };
    let Some(ty) = (Patterns { ctx }).source_type(pattern.id()) else { return false };
    if !ty.is_tuple_type() {
        return false;
    }
    let Some(target) = ty.target() else { return false };
    let tuple = target.as_tuple_type();
    let elements = ctx.types().checker().get_type_arguments(ty);
    if index >= elements.len() || index >= tuple.min_length() {
        return false;
    }
    let fixed = tuple.fixed_length();
    let elements = if index < fixed { &elements[index..=index] } else { &elements[fixed..] };
    !elements.iter().any(|element| can_be_undefined(*element))
}

fn element_index(pattern: AstKind<'_>, element: NodeId) -> Option<usize> {
    let AstKind::ArrayPattern(pattern) = pattern else { return None };
    pattern
        .elements
        .iter()
        .position(|it| it.as_binding_pattern().is_some_and(|pattern| pattern.node_id() == element))
}

/// A key that the code writes down. The original leaves out names and values in `[…]`.
fn static_name(key: &PropertyKey<'_>) -> Option<String> {
    Some(match key {
        PropertyKey::StaticIdentifier(it) => it.name.to_string(),
        PropertyKey::StaticStringLiteral(it) => it.value.display().to_string(),
        PropertyKey::StaticNumericLiteral(it) => it.value.to_js_string(),
        PropertyKey::StaticBigIntLiteral(it) => it.value.to_string(),
        key => match unparenthesized(key.as_expression()?) {
            Expression::StringLiteral(it) => it.value.display().to_string(),
            Expression::NumericLiteral(it) => it.value.to_js_string(),
            Expression::BigIntLiteral(it) => it.value.to_string(),
            Expression::BooleanLiteral(it) => it.value.to_string(),
            Expression::NullLiteral(_) => "null".to_string(),
            Expression::TemplateLiteral(it) => it.single_quasi()?.display().to_string(),
            _ => return None,
        },
    })
}

/// One step from a pattern into the value that it takes apart.
enum Step {
    Property(String),
    Element(usize),
}

/// Finds the type of what a pattern takes apart.
#[derive(Clone, Copy)]
struct Patterns<'c, 'a> {
    ctx: &'c LintContext<'a>,
}

impl<'a> Patterns<'_, 'a> {
    fn source_type(self, pattern: NodeId) -> Option<P<Type>> {
        let nodes = self.ctx.nodes();
        let parent = nodes.parent_node(pattern);
        let types = self.ctx.types();
        match parent.kind() {
            AstKind::VariableDeclarator(it) => Some(types.type_of(it.init.as_ref()?)),
            AstKind::FormalParameter(it) => {
                let (function, index) = function_of(parent.id(), it, self.ctx)?;
                if matches!(function, FunctionNode::Function(it) if it.body.is_none()) {
                    return None;
                }
                let node = types.ts_node(function.kind());
                let mut checker = types.checker();
                let signature = checker.get_signature_from_declaration_exported(node);
                Some(checker.get_type_of_symbol(*signature.parameters().get(index)?))
            }
            AstKind::AssignmentPattern(_) => self.source_type(parent.id()),
            AstKind::BindingProperty(it) => {
                let name = static_name(&it.key).filter(|name| !name.is_empty())?;
                self.property_type(nodes.parent_node(parent.id()).id(), &name)
            }
            AstKind::ArrayPattern(_) => {
                let ty = self.source_type(parent.id())?;
                let index = element_index(parent.kind(), pattern);
                let mut checker = types.checker();
                if ty.is_tuple_type()
                    && let Some(element) =
                        index.and_then(|index| checker.get_type_arguments(ty).get(index))
                {
                    return Some(*element);
                }
                number_index_type(&mut checker, ty)
            }
            _ => None,
        }
    }

    /// Type of a property of what an object pattern takes apart, if the property is always there.
    fn property_type(self, pattern: NodeId, name: &str) -> Option<P<Type>> {
        let source = self.source_type(pattern)?;
        let symbol = self.ctx.types().checker().get_property_of_type(source, name)?;
        if is_symbol_flag_set(symbol, SymbolFlags::Optional)
            && !self.has_property_in_all_branches(pattern, name)
        {
            return None;
        }
        Some(self.ctx.types().checker().get_type_of_symbol(symbol))
    }

    /// Whether every object that the code can take apart here has the property.
    ///
    /// TypeScript makes a property optional if only one side of a ternary has it.
    fn has_property_in_all_branches(self, pattern: NodeId, name: &str) -> bool {
        let nodes = self.ctx.nodes();
        let mut steps = vec![Step::Property(name.to_string())];
        let mut current = pattern;
        loop {
            let parent = nodes.parent_node(current);
            let is_complete = |value: &Expression<'a>| {
                !has_conditional(value, &steps) || has_property(value, &steps)
            };
            match parent.kind() {
                AstKind::BindingProperty(it) => {
                    let Some(name) = static_name(&it.key) else { return true };
                    steps.insert(0, Step::Property(name));
                    current = nodes.parent_node(parent.id()).id();
                }
                AstKind::ArrayPattern(_) => {
                    let index = element_index(parent.kind(), current).unwrap_or(usize::MAX);
                    steps.insert(0, Step::Element(index));
                    current = parent.id();
                }
                AstKind::AssignmentPattern(it) => {
                    if !is_complete(&it.right) {
                        return false;
                    }
                    current = parent.id();
                }
                AstKind::FormalParameter(it) => {
                    return it.initializer.as_deref().is_none_or(is_complete);
                }
                AstKind::VariableDeclarator(it) => return it.init.as_ref().is_none_or(is_complete),
                _ => return true,
            }
        }
    }
}

/// The value one step further inside of an object or array literal.
fn values_at<'e, 'a>(
    expression: &'e Expression<'a>,
    step: &Step,
) -> Vec<Option<&'e Expression<'a>>> {
    match (expression, step) {
        (Expression::ObjectExpression(it), Step::Property(name)) => it
            .properties
            .iter()
            .filter_map(|property| match property {
                ObjectPropertyKind::ObjectProperty(it) => {
                    (static_name(&it.key).as_ref() == Some(name)).then_some(Some(&it.value))
                }
                // A method has the name, but nothing to look into
                ObjectPropertyKind::MethodProperty(it) => {
                    (static_name(&it.key).as_ref() == Some(name)).then_some(None)
                }
                ObjectPropertyKind::SpreadProperty(_) => None,
            })
            .collect(),
        (Expression::ArrayExpression(it), Step::Element(index)) => it
            .elements
            .get(*index)
            .and_then(ArrayExpressionElement::as_expression)
            .map(Some)
            .into_iter()
            .collect(),
        _ => vec![],
    }
}

/// Whether `&&`, `||`, `??` or a ternary decides about a value on the way to the property.
fn has_conditional(expression: &Expression<'_>, steps: &[Step]) -> bool {
    let expression = unparenthesized(expression);
    if matches!(expression, Expression::ConditionalExpression(_) | Expression::LogicalExpression(_))
    {
        return true;
    }
    match steps {
        [step, rest @ ..] if !rest.is_empty() => values_at(expression, step)
            .into_iter()
            .flatten()
            .any(|value| has_conditional(value, rest)),
        _ => false,
    }
}

fn has_property(expression: &Expression<'_>, steps: &[Step]) -> bool {
    let expression = unparenthesized(expression);
    if let Expression::ConditionalExpression(it) = expression {
        return has_property(&it.consequent, steps) && has_property(&it.alternate, steps);
    }
    let [step, rest @ ..] = steps else { return false };
    values_at(expression, step)
        .into_iter()
        .any(|value| rest.is_empty() || value.is_some_and(|value| has_property(value, rest)))
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUselessDefaultAssignment>();
}
