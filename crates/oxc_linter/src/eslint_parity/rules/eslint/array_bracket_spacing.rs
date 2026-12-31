use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{
        ArrayAssignmentTargetElement, ArrayExpressionElement, ArrayPatternElement,
        AssignmentTargetMaybeDefault, BindingPattern, Expression,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Kind;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::estree_nodes::estree_span,
    rule::{Rule, TupleRuleConfig},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct ArrayBracketSpacing(Box<Config>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default)]
pub struct Config(Mode, Options);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Mode {
    /// Require a space inside brackets.
    Always,
    /// Disallow spaces inside brackets.
    #[default]
    Never,
}

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
struct Options {
    /// Overrides the setting for arrays with one element.
    single_value: Option<bool>,
    /// Overrides the setting next to an object.
    objects_in_arrays: Option<bool>,
    /// Overrides the setting next to an array.
    arrays_in_arrays: Option<bool>,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires or disallows spaces inside the brackets of arrays and array patterns.
    ///
    /// ### Why is this bad?
    ///
    /// Mixed spacing inside brackets makes code look uneven.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// const list = [ 1, 2 ];
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const list = [1, 2];
    /// ```
    ArrayBracketSpacing,
    eslint,
    style,
    tokens,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Enforce consistent spacing inside array brackets.",
);

/// What an element is, for the options.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Element {
    Object,
    Array,
    Other,
}

fn expression_element(expression: &Expression) -> Element {
    match expression.without_parentheses() {
        Expression::ObjectExpression(_) => Element::Object,
        Expression::ArrayExpression(_) => Element::Array,
        _ => Element::Other,
    }
}

fn binding_element(pattern: &BindingPattern) -> Element {
    match pattern {
        BindingPattern::ObjectPattern(_) => Element::Object,
        BindingPattern::ArrayPattern(_) => Element::Array,
        _ => Element::Other,
    }
}

fn target_element(element: &ArrayAssignmentTargetElement) -> Element {
    match element.as_assignment_target_maybe_default() {
        Some(AssignmentTargetMaybeDefault::ObjectAssignmentTarget(_)) => Element::Object,
        Some(AssignmentTargetMaybeDefault::ArrayAssignmentTarget(_)) => Element::Array,
        _ => Element::Other,
    }
}

impl Rule for ArrayBracketSpacing {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<TupleRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        // The number of elements, the first and the last one
        let (count, first, last) = match node.kind() {
            AstKind::ArrayExpression(array) => {
                let element = |element: &ArrayExpressionElement| {
                    element.as_expression().map_or(Element::Other, expression_element)
                };
                (
                    array.elements.len(),
                    array.elements.first().map(element),
                    array.elements.last().map(element),
                )
            }
            AstKind::ArrayPattern(pattern) => {
                let element = |element: &ArrayPatternElement| {
                    element.as_binding_pattern().map_or(Element::Other, binding_element)
                };
                let rest = pattern.rest.as_ref().map(|_| Element::Other);
                (
                    pattern.elements.len() + usize::from(rest.is_some()),
                    pattern.elements.first().map(element).or(rest),
                    rest.or_else(|| pattern.elements.last().map(element)),
                )
            }
            AstKind::ArrayAssignmentTarget(target) => {
                let rest = target.rest.as_ref().map(|_| Element::Other);
                (
                    target.elements.len() + usize::from(rest.is_some()),
                    target.elements.first().map(target_element).or(rest),
                    rest.or_else(|| target.elements.last().map(target_element)),
                )
            }
            _ => return,
        };
        self.check(node, count, first, last, ctx);
    }
}

impl ArrayBracketSpacing {
    fn check<'a>(
        &self,
        node: &AstNode<'a>,
        count: usize,
        first_element: Option<Element>,
        last_element: Option<Element>,
        ctx: &LintContext<'a>,
    ) {
        let Config(mode, options) = &*self.0;
        let spaced = *mode == Mode::Always;
        if spaced && count == 0 {
            return;
        }
        let is_exception = |option: Option<bool>| option == Some(!spaced);
        let must_be_spaced = |element: Option<Element>| {
            let reversed = (is_exception(options.objects_in_arrays)
                && element == Some(Element::Object))
                || (is_exception(options.arrays_in_arrays) && element == Some(Element::Array))
                || (is_exception(options.single_value) && count == 1);
            spaced != reversed
        };

        let source_code = ctx.source_code();
        let span = node.kind().span();
        let tokens = source_code.tokens_in(span);
        let [first, second, ..] = tokens else { return };
        let annotated_end = match node.kind() {
            AstKind::ArrayPattern(_) => estree_span(ctx, node).end,
            _ => span.end,
        };
        let last = if annotated_end > span.end {
            // The original takes the token before the type annotation
            source_code
                .token_after(span.end)
                .filter(|token| token.kind() == Kind::Question)
                .or_else(|| tokens.last())
        } else {
            tokens.last()
        };
        let Some(last) = last else { return };
        let Some(penultimate) = source_code.token_before(last.start()) else { return };
        let bracket = source_code.value(first);

        if source_code.is_same_line(first.end(), second.start()) {
            let has_space = source_code.is_space_between(first.end(), second.start());
            if must_be_spaced(first_element) {
                if !has_space {
                    ctx.diagnostic_with_fix(
                        OxcDiagnostic::warn(format!("A space is required after '{bracket}'."))
                            .with_label(first.span()),
                        |fixer| fixer.replace(Span::empty(first.end()), " "),
                    );
                }
            } else if has_space {
                let gap = Span::new(first.end(), second.start());
                ctx.diagnostic_with_fix(
                    OxcDiagnostic::warn(format!("There should be no space after '{bracket}'."))
                        .with_label(gap),
                    |fixer| fixer.delete_range(gap),
                );
            }
        }

        let bracket = source_code.value(last);
        // In `[]` the two brackets are neighbors, which the check above covers
        if first.start() != penultimate.start()
            && source_code.is_same_line(penultimate.end(), last.start())
        {
            let has_space = source_code.is_space_between(penultimate.end(), last.start());
            if must_be_spaced(last_element) {
                if !has_space {
                    ctx.diagnostic_with_fix(
                        OxcDiagnostic::warn(format!("A space is required before '{bracket}'."))
                            .with_label(last.span()),
                        |fixer| fixer.replace(Span::empty(last.start()), " "),
                    );
                }
            } else if has_space {
                let gap = Span::new(penultimate.end(), last.start());
                ctx.diagnostic_with_fix(
                    OxcDiagnostic::warn(format!("There should be no space before '{bracket}'."))
                        .with_label(gap),
                    |fixer| fixer.delete_range(gap),
                );
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<ArrayBracketSpacing>();
}
