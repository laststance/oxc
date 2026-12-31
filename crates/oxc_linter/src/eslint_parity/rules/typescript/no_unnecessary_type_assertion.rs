use std::iter::successors;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use oxc_ast::{AstKind, ast::*};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Kind;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};
use oxc_type_aware::{
    TypeServices,
    ast::{self, Kind as TsKind, ModifierFlags, Node, Symbol},
    checker::{Checker, ContextFlags, Signature, Type, TypeFlags},
    compiler::Program,
    core::P,
};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        js_text::to_typescript,
        member_names::static_member_value,
        scope_manager::ScopeIndex,
        ts_api_utils::{
            call_signatures, construct_signatures, get_properties, is_boolean_literal_type,
            is_rest_parameter, is_type_parameter, is_type_reference, number_index_type,
            type_constituents, union_constituents,
        },
        type_utils::{
            get_constrained_type_at_location, get_contextual_type, is_nullable_type,
            is_property_readonly_in_type, is_type_any_type, is_type_flag_set, is_type_literal_type,
        },
        typescript::{
            Callee, estree_parent_node, is_const_type, is_same_expression,
            is_start_of_arrow_function_body_needing_parentheses,
            is_start_of_expression_statement_needing_parentheses, unparenthesized,
        },
        typescript_return_types::is_function_expression,
    },
    fixer::{RuleFix, RuleFixer},
    rule::{DefaultRuleConfig, Rule},
};

/// Types can nest without end, so comparisons stop at this depth.
const MAX_TYPE_DEPTH: usize = 50;

#[derive(Debug, Default, Clone, Deserialize)]
pub struct NoUnnecessaryTypeAssertion(Box<Config>);

#[derive(Debug, Default, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Config {
    /// Whether to check `as const` on a literal.
    pub check_literal_const_assertions: bool,
    /// Types whose assertions are left alone, written as in the code.
    pub types_to_ignore: Vec<String>,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows type assertions that change nothing: the expression has that type already, or the
    /// place it goes to accepts the type it had before. This covers `as`, `<Type>value` and `!`.
    ///
    /// ### Why is this bad?
    ///
    /// Such an assertion only makes the code longer. It also hides an error if the type of the
    /// expression changes later.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// const foo = 3;
    /// const bar = foo!;
    ///
    /// function getText(value: string) {
    ///   return value as string;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// const foo = <number>JSON.parse('3');
    ///
    /// function getText(value: string | undefined) {
    ///   return value!;
    /// }
    /// ```
    NoUnnecessaryTypeAssertion,
    typescript,
    correctness,
    fix,
    tokens,
    types,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow type assertions that do not change the type of an expression.",
);

const CONTEXTUALLY_INFERRED: &str = "The type arguments for this generic call may be inferred from the assertion. Specify them explicitly instead.";
const CONTEXTUALLY_UNNECESSARY: &str =
    "This assertion is unnecessary since the receiver accepts the original type of the expression.";
const UNNECESSARY: &str =
    "This assertion is unnecessary since it does not change the type of the expression.";

impl Rule for NoUnnecessaryTypeAssertion {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::error::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let assertion = match node.kind() {
            AstKind::TSAsExpression(it) => Assertion {
                id: node.id(),
                kind: node.kind(),
                expression: &it.expression,
                annotation: it.type_annotation.without_parenthesized(),
            },
            AstKind::TSTypeAssertion(it) => Assertion {
                id: node.id(),
                kind: node.kind(),
                expression: &it.expression,
                annotation: it.type_annotation.without_parenthesized(),
            },
            AstKind::TSNonNullExpression(it) => return check_non_null(node.id(), it, ctx),
            _ => return,
        };
        Check { assertion, parent: estree_parent_node(node.id(), ctx).kind(), ctx }.run(&self.0);
    }
}

/// `value as Type` or `<Type>value`.
#[derive(Clone, Copy)]
struct Assertion<'a> {
    id: NodeId,
    kind: AstKind<'a>,
    expression: &'a Expression<'a>,
    annotation: &'a TSType<'a>,
}

impl<'a> Assertion<'a> {
    fn span(&self) -> Span {
        self.kind.span()
    }

    /// The asserted expression without parentheses.
    fn inner(&self) -> &'a Expression<'a> {
        unparenthesized(self.expression)
    }

    /// The expression below any number of assertions.
    fn original(&self) -> &'a Expression<'a> {
        let mut current = self.inner();
        loop {
            current = unparenthesized(match current {
                Expression::TSAsExpression(it) => &it.expression,
                Expression::TSTypeAssertion(it) => &it.expression,
                _ => return current,
            });
        }
    }
}

struct Check<'c, 'a> {
    assertion: Assertion<'a>,
    /// Parent of the assertion, without parentheses.
    parent: AstKind<'a>,
    ctx: &'c LintContext<'a>,
}

impl<'a> Check<'_, 'a> {
    fn run(&self, config: &Config) {
        let Self { assertion, ctx, .. } = *self;
        let annotation = ctx.source_range(assertion.annotation.span());
        if config.types_to_ignore.iter().any(|ignored| ignored == annotation) {
            return;
        }
        let types = ctx.types();
        let cast = types.type_at(assertion.kind);
        let cast_is_literal = is_type_literal(cast);
        let is_const = is_const_type(assertion.annotation);
        if !config.check_literal_const_assertions && cast_is_literal && is_const {
            return;
        }

        let uncast = self.uncast_type();
        let is_unchanged = is_type_unchanged(
            &mut types.checker(),
            uncast,
            cast,
            assertion.inner(),
            &mut Comparison::new(types),
        );
        let is_same_inferred = if cast_is_literal {
            self.is_implicitly_narrowed_literal_declaration()
                || is_const && self.is_literal_unaffected_by_const_assertion()
        } else {
            !is_const
        };
        if is_unchanged && is_same_inferred {
            if self.is_generic_call_with_inferred_type_arguments() {
                ctx.diagnostic(
                    OxcDiagnostic::warn(CONTEXTUALLY_INFERRED).with_label(assertion.span()),
                );
            } else {
                self.report(UNNECESSARY);
            }
            return;
        }

        let cast_is_any = is_type_flag_set(cast, TypeFlags::Any) && !self.has_skipped_parent();
        let contextual = if self.should_skip_contextual_type_fallback(cast_is_any) {
            None
        } else {
            let node = types.ts_node(assertion.kind);
            types.checker().get_contextual_type_exported(node, ContextFlags::None)
        };
        if let Some(contextual) = contextual
            && !is_const
            && self.is_contextually_unnecessary(uncast, cast, cast_is_any, contextual)
        {
            self.report(CONTEXTUALLY_UNNECESSARY);
            return;
        }
        self.report_double_assertion(cast, contextual);
    }

    fn report(&self, message: &'static str) {
        let diagnostic = OxcDiagnostic::warn(message).with_label(self.assertion.span());
        self.ctx.diagnostic_with_fix(diagnostic, |fixer| self.remove_assertion(fixer));
    }

    fn is_contextually_unnecessary(
        &self,
        uncast: P<Type>,
        cast: P<Type>,
        cast_is_any: bool,
        contextual: P<Type>,
    ) -> bool {
        let contextual_is_any = is_type_flag_set(contextual, TypeFlags::Any);
        let is_call_argument = argument_index(self.parent, self.assertion.id).is_some();
        let types = self.ctx.types();
        {
            let mut checker = types.checker();
            let checker = &mut *checker;
            if contains_any(checker, uncast) {
                return false;
            }
            let any_is_fine = if contextual_is_any {
                is_call_argument && !contains_any(checker, cast)
            } else {
                !contains_any(checker, contextual)
            };
            if !any_is_fine {
                return false;
            }
        }
        if self.has_phantom_type_argument_mismatch(uncast, contextual) {
            return false;
        }
        let mut checker = types.checker();
        let checker = &mut *checker;
        let is_nullish_to_union = cast.is_union()
            && match self.assertion.inner() {
                Expression::NullLiteral(_) => true,
                Expression::Identifier(it) => it.name == "undefined",
                _ => false,
            };
        (contextual_is_any || checker.is_type_assignable_to_exported(uncast, contextual))
            && (cast_is_any || !generics_mismatch(checker, types.program, uncast, contextual))
            && !is_nullish_to_union
    }

    /// The type of the expression. A function that is called at once gives what it returns.
    fn uncast_type(&self) -> P<Type> {
        let types = self.ctx.types();
        if let Expression::CallExpression(call) = self.assertion.inner() {
            let return_type = match unparenthesized(&call.callee) {
                Expression::ArrowFunctionExpression(it) => Some(it.return_type.is_some()),
                Expression::FunctionExpression(it) => Some(it.return_type.is_some()),
                _ => None,
            };
            if let Some(has_annotation) = return_type {
                let function = types.type_of(&call.callee);
                let mut checker = types.checker();
                if let Some(signature) = call_signatures(&mut checker, function).first() {
                    let ty = checker.get_return_type_of_signature(*signature);
                    // TypeScript infers `undefined` for `() => {}`, which means `void`
                    if !has_annotation && is_type_flag_set(ty, TypeFlags::Undefined) {
                        return checker.get_void_type();
                    }
                    return ty;
                }
            }
        }
        types.type_of(self.assertion.expression)
    }

    /// Whether a `const` variable or a readonly property infers the literal type anyway.
    fn is_implicitly_narrowed_literal_declaration(&self) -> bool {
        // A template with expressions can widen even there
        if is_template_with_expressions(self.assertion.inner()) {
            return false;
        }
        if matches!(self.parent, AstKind::PropertyDefinition(it) if it.readonly) {
            return true;
        }
        let grandparent = estree_parent_node(self.parent.node_id(), self.ctx).kind();
        matches!(grandparent, AstKind::VariableDeclaration(it)
            if it.kind == VariableDeclarationKind::Const)
    }

    /// Whether removing `as const` from a literal cannot change any type.
    fn is_literal_unaffected_by_const_assertion(&self) -> bool {
        let Self { assertion, ctx, .. } = *self;
        if is_template_with_expressions(assertion.inner()) {
            return false;
        }
        // Climb out of the arrays and objects around the literal
        let mut path: Vec<PathKey> = vec![];
        let mut literal = assertion.id;
        let mut parent = estree_parent_node(literal, ctx);
        loop {
            match parent.kind() {
                AstKind::ArrayExpression(array) => {
                    let index = array.elements.iter().position(|element| {
                        element.as_expression().is_some_and(|it| is_same_expression(it, literal))
                    });
                    path.insert(0, PathKey::Index(index.unwrap_or_default()));
                    literal = parent.id();
                }
                AstKind::ObjectProperty(property)
                    if is_same_expression(&property.value, literal) =>
                {
                    let name = static_member_value(&property.key, ctx);
                    // `String(undefined)`
                    let name = name.unwrap_or_else(|| "undefined".to_string());
                    path.insert(0, PathKey::Name(name));
                    literal = estree_parent_node(parent.id(), ctx).id();
                }
                _ => break,
            }
            parent = estree_parent_node(literal, ctx);
        }
        let is_whole = literal == assertion.id;

        if let AstKind::VariableDeclarator(declarator) = parent.kind() {
            // A `let` that is assigned from this variable widens a fresh boolean
            return declarator.type_annotation.is_some()
                && !(is_whole && matches!(assertion.inner(), Expression::BooleanLiteral(_)));
        }

        let Some(call) = Callee::of(parent.kind()) else { return false };
        // The original goes on with index -1 for a callee, and `slice(0, -1)` skips the last argument
        let index = argument_index(parent.kind(), literal);
        let end = index.unwrap_or(call.arguments.len().saturating_sub(1));
        if call.arguments[..end].iter().any(Argument::is_spread)
            // A function that is called at once infers its parameters from the arguments
            || is_function_expression(call.callee)
        {
            return false;
        }
        if call.has_type_arguments {
            return true;
        }
        // Nobody can call a literal, an array or an object, so it has no signature
        let Some(index) = index else { return false };

        let types = ctx.types();
        let callee = types.type_of(call.callee);
        let node = types.ts_node(assertion.kind);
        let call_node = types.ts_node(parent.kind());
        let mut checker = types.checker();
        let checker = &mut *checker;
        let callee = checker.get_non_nullable_type(callee);
        let signatures = if call.is_new {
            construct_signatures(checker, callee)
        } else {
            call_signatures(checker, callee)
        };
        let [signature] = signatures else { return false };

        let parameter = signature.parameters().get(index).copied();
        if parameter.is_some_and(is_rest_parameter) {
            path.insert(0, PathKey::Index(0));
        }
        let mut declared: Vec<Option<P<Type>>> = parameter
            .map(|parameter| Some(checker.get_type_of_symbol_exported(parameter)))
            .into_iter()
            .collect();
        for key in &path {
            declared = declared
                .into_iter()
                .flat_map(|ty| match ty {
                    Some(ty) => get_declared_types(checker, ty, key),
                    None => vec![None],
                })
                .collect();
        }

        // Inference left the place of the literal alone, so nothing was inferred from it
        let contextual = checker.get_contextual_type_exported(node, ContextFlags::None);
        if !declared.is_empty() && declared.iter().all(|ty| *ty == contextual) {
            return true;
        }

        // A type expected of the result can widen the literals inside the arguments
        let type_parameters = signature.type_parameters();
        let result = checker.get_contextual_type_exported(call_node, ContextFlags::None);
        if !is_whole
            && result.is_some_and(|result| !is_type_any_type(result))
            && !type_parameters.iter().all(|it| is_const_type_parameter(*it))
        {
            return false;
        }
        if type_parameters
            .iter()
            .all(|it| is_literal_preserving_type_parameter(checker, *it, is_whole))
        {
            return true;
        }

        // TypeScript also keeps a literal if every type declared for its place allows it
        let ty = checker.get_type_at_location(node);
        let base = checker.get_base_type_of_literal_type(ty);
        !declared.is_empty()
            && declared.iter().all(|ty| {
                ty.is_some_and(|ty| {
                    type_constituents(&ty).iter().any(|part| {
                        is_const_type_parameter(*part)
                            || *part != base
                                && get_constraint_parts(checker, *part)
                                    .into_iter()
                                    .any(|it| checker.get_base_type_of_literal_type(it) == base)
                    })
                })
            })
    }

    fn is_generic_call_with_inferred_type_arguments(&self) -> bool {
        let Some(call) = get_innermost_call(self.assertion.inner()) else { return false };
        if call.type_arguments.is_some() {
            return false;
        }
        let types = self.ctx.types();
        let callee = types.type_of(&call.callee);
        let mut checker = types.checker();
        let callee = checker.get_non_nullable_type(callee);
        has_generic_call_signature(&mut checker, callee)
    }

    fn has_skipped_parent(&self) -> bool {
        matches!(
            self.parent,
            AstKind::TSAsExpression(_)
                | AstKind::TSTypeAssertion(_)
                | AstKind::SpreadElement(_)
                | AstKind::TSSatisfiesExpression(_)
        )
    }

    /// Whether the type of the place says nothing about the need for this assertion.
    fn should_skip_contextual_type_fallback(&self, cast_is_any: bool) -> bool {
        if cast_is_any {
            return matches!(self.parent, AstKind::LogicalExpression(_))
                || self.is_in_generic_context();
        }
        let inner = self.assertion.inner();
        is_template_with_expressions(inner)
            || self.has_skipped_parent()
            || matches!(inner, Expression::ArrayExpression(_))
            || self.is_in_destructuring_declaration()
            || self.is_property_in_problematic_context()
            || self.is_assignment_in_other_context()
            || self.is_argument_to_overloaded_function()
            || self.is_in_generic_context()
                && !is_conceptually_literal(self.assertion.original())
                && !matches!(self.parent, AstKind::ObjectProperty(_))
    }

    fn is_in_destructuring_declaration(&self) -> bool {
        matches!(self.parent, AstKind::VariableDeclarator(it) if matches!(
            it.id,
            BindingPattern::ObjectPattern(_) | BindingPattern::ArrayPattern(_)
        ))
    }

    fn is_property_in_problematic_context(&self) -> bool {
        let AstKind::ObjectProperty(property) = self.parent else { return false };
        let ctx = self.ctx;
        if !is_same_expression(&property.value, self.assertion.id) {
            return false;
        }
        let object = estree_parent_node(property.node_id.get(), ctx);
        let types = ctx.types();
        let object_node = types.ts_node(object.kind());
        let node = types.ts_node(self.assertion.kind);
        let uncast = types.type_of(self.assertion.expression);
        let mut checker = types.checker();
        if checker
            .get_contextual_type_exported(object_node, ContextFlags::None)
            .is_some_and(|ty| ty.is_union())
        {
            let Some(contextual) = checker.get_contextual_type_exported(node, ContextFlags::None)
            else {
                return true;
            };
            let contextual = checker.get_non_nullable_type(contextual);
            return contextual.is_union()
                || !checker.is_type_assignable_to_exported(uncast, contextual);
        }
        let parent = estree_parent_node(object.id(), ctx);
        match parent.kind() {
            AstKind::TSSatisfiesExpression(_) => true,
            AstKind::CallExpression(_) => matches!(
                estree_parent_node(parent.id(), ctx).kind(),
                AstKind::TSSatisfiesExpression(_)
            ),
            _ => false,
        }
    }

    /// Whether the value of the assignment is used, or the assignment depends on the old value.
    fn is_assignment_in_other_context(&self) -> bool {
        let AstKind::AssignmentExpression(it) = self.parent else { return false };
        if !is_same_expression(&it.right, self.assertion.id) {
            return false;
        }
        let parent = estree_parent_node(it.node_id.get(), self.ctx).kind();
        !matches!(parent, AstKind::ExpressionStatement(_)) || it.operator.is_logical()
    }

    fn is_argument_to_overloaded_function(&self) -> bool {
        let Some(call) = Callee::of(self.parent) else { return false };
        let Some(index) = argument_index(self.parent, self.assertion.id) else {
            return false;
        };
        let types = self.ctx.types();
        let callee = types.type_of(call.callee);
        let uncast = types.type_of(self.assertion.expression);
        let mut checker = types.checker();
        let checker = &mut *checker;
        // `foo?.bar` can be undefined, and a union has no call signatures
        let callee = checker.get_non_nullable_type(callee);
        let signatures = call_signatures(checker, callee);
        if signatures.len() <= 1 {
            return false;
        }
        let mut parameters = vec![];
        for signature in signatures {
            let Some(parameter) = signature.parameters().get(index) else { return true };
            let mut ty = checker.get_type_of_symbol_exported(*parameter);
            if is_rest_parameter(*parameter)
                && let Some(element) = get_type_arguments(checker, ty).first()
            {
                ty = *element;
            }
            parameters.push(ty);
        }
        if parameters.iter().all(|ty| *ty == parameters[0]) {
            return false;
        }
        !parameters.iter().all(|ty| checker.is_type_assignable_to_exported(uncast, *ty))
    }

    /// Whether a generic call infers a type argument from this value.
    fn is_in_generic_context(&self) -> bool {
        let ctx = self.ctx;
        let types = ctx.types();
        // Whether the value is returned from the function around it
        let mut seen_return = false;
        // Tells whether the walk came from an argument or from the callee
        let mut previous = self.assertion.id;
        let mut current = estree_parent_node(previous, ctx);
        loop {
            match current.kind() {
                AstKind::Program(_) => return false,
                AstKind::ReturnStatement(_) => seen_return = true,
                AstKind::Function(it) => {
                    // The uses of a declared function are not followed
                    if it.is_function_declaration() || !seen_return {
                        return false;
                    }
                    seen_return = false;
                }
                AstKind::ArrowFunctionExpression(it) => {
                    if matches!(it.body, ArrowFunctionBody::FunctionBody(_)) && !seen_return {
                        return false;
                    }
                    seen_return = false;
                }
                kind => {
                    if let Some(call) = Callee::of(kind) {
                        if !call.has_type_arguments {
                            let callee = types.type_of(call.callee);
                            if has_generic_call_signature(&mut types.checker(), callee) {
                                return true;
                            }
                        }
                        if argument_index(kind, previous).is_some() {
                            return false;
                        }
                    }
                }
            }
            previous = current.id();
            current = estree_parent_node(previous, ctx);
        }
    }

    fn has_phantom_type_argument_mismatch(&self, uncast: P<Type>, contextual: P<Type>) -> bool {
        if !self.is_in_generic_context() {
            return false;
        }
        let types = self.ctx.types();
        let mut checker = types.checker();
        let checker = &mut *checker;
        (has_phantom_type_arguments(checker, types.program, uncast)
            || has_phantom_type_arguments(checker, types.program, contextual))
            && !have_same_type_arguments(checker, uncast, contextual)
    }

    /// Reports `value as unknown as Type` if `value` fits without the two assertions.
    fn report_double_assertion(&self, cast: P<Type>, contextual: Option<P<Type>>) {
        let Self { assertion, ctx, .. } = *self;
        let inner = assertion.inner();
        if !matches!(inner, Expression::TSAsExpression(_) | Expression::TSTypeAssertion(_)) {
            return;
        }
        let types = ctx.types();
        let original = assertion.original();
        let original_type = types.type_of(original);
        let intermediate = types.type_of(inner);
        let message = {
            let mut checker = types.checker();
            if !is_type_flag_set(cast, TypeFlags::Any)
                && is_type_unchanged(
                    &mut checker,
                    original_type,
                    cast,
                    inner,
                    &mut Comparison::new(types),
                )
            {
                UNNECESSARY
            } else if let Some(contextual) = contextual
                && is_type_flag_set(intermediate, TypeFlags::Any | TypeFlags::Unknown)
                && checker.is_type_assignable_to_exported(original_type, contextual)
            {
                CONTEXTUALLY_UNNECESSARY
            } else {
                return;
            }
        };
        let is_arrow_body = matches!(self.parent, AstKind::ArrowFunctionExpression(it)
            if it.body.as_expression().is_some_and(|it| is_same_expression(it, assertion.id)));
        let diagnostic = OxcDiagnostic::warn(message).with_label(assertion.span());
        ctx.diagnostic_with_fix(diagnostic, |fixer| {
            let text = ctx.source_range(original.span());
            let is_object = matches!(original, Expression::ObjectExpression(_));
            let text =
                if is_object && is_arrow_body { format!("({text})") } else { text.to_string() };
            fixer.replace(assertion.span(), text)
        });
    }

    fn remove_assertion(&self, fixer: RuleFixer<'_, 'a>) -> RuleFix {
        let Self { assertion, ctx, .. } = *self;
        let source = ctx.source_code();
        let span = assertion.span();
        if matches!(assertion.kind, AstKind::TSAsExpression(_)) {
            let after = assertion.inner().span().end;
            let Some(keyword) = source.token_after_of(after, Kind::As) else { return fixer.noop() };
            let before = source.token_or_comment_before(keyword.start());
            let start = before.map_or(keyword.start(), |before| before.end);
            return fixer.delete_range(Span::new(start, span.end));
        }
        let annotation = assertion.annotation.span();
        let (Some(open), Some(close)) = (
            source.token_before_of(annotation.start, Kind::LAngle),
            source.token_after_of(annotation.end, Kind::RAngle),
        ) else {
            return fixer.noop();
        };
        let brackets = Span::new(open.start(), close.end());
        let removal = fixer.delete_range(brackets);
        // Without the brackets the operand comes first, where `{` would start a block
        let needs_parens = source.token_after(close.end()).is_some_and(|operand| {
            is_start_of_expression_statement_needing_parentheses(assertion.id, operand, ctx)
                || is_start_of_arrow_function_body_needing_parentheses(assertion.id, operand, ctx)
        });
        if !needs_parens {
            return removal;
        }
        let mut fixes = fixer.for_multifix().new_fix_with_capacity(3);
        fixes.push(fixer.insert_text_before_range(span, "("));
        fixes.push(removal);
        fixes.push(fixer.insert_text_after_range(span, ")"));
        fixes.with_message("Remove the type assertion.")
    }
}

/// Checks `value!`.
fn check_non_null<'a>(id: NodeId, node: &'a TSNonNullExpression<'a>, ctx: &LintContext<'a>) {
    let report = |message: &'static str| {
        ctx.diagnostic_with_fix(OxcDiagnostic::warn(message).with_label(node.span), |fixer| {
            fixer.delete_range(Span::new(node.span.end - 1, node.span.end))
        });
    };
    match estree_parent_node(id, ctx).kind() {
        AstKind::AssignmentExpression(it) if it.operator.is_assign() => {
            // On the right side `!` can change what the code below knows about the variable
            if it.left.span().contains_inclusive(node.span) {
                report(CONTEXTUALLY_UNNECESSARY);
            }
            return;
        }
        _ => {}
    }
    let types = ctx.types();
    let original = types.ts_node(AstKind::TSNonNullExpression(node));
    let expression = types.ts_expression(&node.expression);
    let (constrained, actual, is_nullable) = {
        let mut checker = types.checker();
        let constrained = get_constrained_type_at_location(&mut checker, expression);
        let actual = checker.get_type_at_location(expression);
        let is_nullable = is_nullable_type(constrained)
            || is_nullable_type(actual)
            || checker.get_non_nullable_type(actual) != actual;
        (constrained, actual, is_nullable)
    };
    if !is_nullable {
        if !matches!(unparenthesized(&node.expression), Expression::Identifier(it)
            if is_possibly_used_before_assigned(it, ctx))
        {
            report(UNNECESSARY);
        }
        return;
    }
    // TypeScript may need the assertion for a type parameter whatever it extends
    if constrained != actual {
        return;
    }
    let Some(contextual) = get_contextual_type(&mut types.checker(), original) else { return };
    let accepts = |flag: TypeFlags| {
        !is_type_flag_set(constrained, flag) || is_type_flag_set(contextual, flag)
    };
    // `null` cannot go where only `undefined` is accepted
    if [TypeFlags::Unknown, TypeFlags::Undefined, TypeFlags::Null, TypeFlags::Void]
        .into_iter()
        .all(accepts)
    {
        report(CONTEXTUALLY_UNNECESSARY);
    }
}

/// Whether TypeScript could need `!` because the variable has no value yet.
fn is_possibly_used_before_assigned<'a>(
    identifier: &'a IdentifierReference<'a>,
    ctx: &LintContext<'a>,
) -> bool {
    let types = ctx.types();
    let Some(declaration) = types
        .symbol_at(AstKind::IdentifierReference(identifier))
        .and_then(|symbol| symbol.declarations().first().copied())
    else {
        // Assume the worst about an unknown declaration
        return true;
    };
    let options = types.program.options();
    if !options.get_strict_option_value(options.strict_null_checks)
        || declaration.kind() != TsKind::VariableDeclaration
    {
        return false;
    }
    let list =
        declaration.parent().filter(|parent| parent.kind() == TsKind::VariableDeclarationList);
    // A `var` can be used outside of the block that declares it
    if list.is_some_and(|list| list.flags().is_empty())
        && ast::get_source_file_of_node(declaration) == Some(types.file)
    {
        let scopes = ctx.scope_manager();
        let scope = scopes.scope_of(identifier.node_id.get(), ctx);
        let start = types.start_of(declaration);
        let declarator = ctx.nodes().iter().find(
            |node| matches!(node.kind(), AstKind::VariableDeclarator(it) if it.span.start == start),
        );
        if declarator.is_some_and(|declarator| {
            let upper = |scope: ScopeIndex| scopes.scopes[scope].upper;
            successors(upper(scopes.scope_of(declarator.id(), ctx)), |it| upper(*it))
                .any(|it| it == scope)
        }) {
            return true;
        }
    }
    let variable = declaration.as_variable_declaration();
    if variable.initializer().is_some() || variable.exclamation_token().is_some() {
        return false;
    }
    let Some(annotation) = declaration.type_node() else { return false };
    let node = types.ts_node(AstKind::IdentifierReference(identifier));
    let mut checker = types.checker();
    let declared = checker.get_type_from_type_node(annotation);
    let ty = get_constrained_type_at_location(&mut checker, node);
    // `declare let x: string` has a value from elsewhere
    let is_declared = list.and_then(|list| list.parent()).is_some_and(|statement| {
        statement.kind() == TsKind::VariableStatement
            && statement.modifier_flags().intersects(ModifierFlags::Ambient)
    });
    declared == ty && !is_declared
}

fn is_template_with_expressions(expression: &Expression<'_>) -> bool {
    matches!(expression, Expression::TemplateLiteral(it) if !it.expressions.is_empty())
}

/// Whether the expression is a value written out in the code.
fn is_conceptually_literal(expression: &Expression<'_>) -> bool {
    expression.is_literal()
        || matches!(
            expression,
            Expression::ArrayExpression(_)
                | Expression::ObjectExpression(_)
                | Expression::TemplateLiteral(_)
                | Expression::ClassExpression(_)
                | Expression::FunctionExpression(_)
                | Expression::ArrowFunctionExpression(_)
                | Expression::JSXElement(_)
                | Expression::JSXFragment(_)
        )
}

/// Position of the node among the arguments of its parent.
fn argument_index(parent: AstKind<'_>, node: NodeId) -> Option<usize> {
    Callee::of(parent)?.arguments.iter().position(|argument| {
        argument.as_expression().is_some_and(|it| is_same_expression(it, node))
    })
}

/// The call whose result the expression is.
fn get_innermost_call<'a>(expression: &'a Expression<'a>) -> Option<&'a CallExpression<'a>> {
    match unparenthesized(expression) {
        Expression::AwaitExpression(it) => get_innermost_call(&it.argument),
        Expression::CallExpression(it) => Some(it),
        Expression::ChainExpression(it) => match &it.expression {
            ChainElement::CallExpression(it) => Some(it),
            ChainElement::TSNonNullExpression(it) => get_innermost_call(&it.expression),
            _ => None,
        },
        Expression::TSNonNullExpression(it) => get_innermost_call(&it.expression),
        Expression::SequenceExpression(it) => get_innermost_call(it.expressions.last()?),
        _ => None,
    }
}

/// How to get from a container to the literal inside of it.
enum PathKey {
    Index(usize),
    Name(String),
}

fn get_constraint_parts(checker: &mut Checker, ty: P<Type>) -> Vec<P<Type>> {
    if is_const_type_parameter(ty) {
        return vec![ty];
    }
    let constraint = checker.get_base_constraint_of_type(ty).unwrap_or(ty);
    union_constituents(&constraint).to_vec()
}

/// What each part of a container declares for a key. `None` stands for a part that declares
/// nothing.
fn get_declared_types(
    checker: &mut Checker,
    container: P<Type>,
    key: &PathKey,
) -> Vec<Option<P<Type>>> {
    let mut found = vec![];
    for part in union_constituents(&container) {
        for part in get_constraint_parts(checker, *part) {
            if is_const_type_parameter(part) {
                found.push(Some(part));
                continue;
            }
            if is_primitive_type(part) {
                continue;
            }
            let name = match key {
                PathKey::Index(index) => index.to_string(),
                PathKey::Name(name) => name.clone(),
            };
            if let Some(property) = checker.get_property_of_type(part, &to_typescript(&name)) {
                found.push(Some(checker.get_type_of_symbol_exported(property)));
                continue;
            }
            let element = if matches!(key, PathKey::Index(_)) && !part.is_tuple_type() {
                number_index_type(checker, part)
            } else {
                None
            };
            let declared = element.or_else(|| checker.get_string_index_type(part));
            // TypeScript could use this part alone, unless it is a bare `object` or `{}`
            if declared.is_some() || !checker.get_properties_of_type(part).is_empty() {
                found.push(declared);
            }
        }
    }
    found
}

/// Whether TypeScript keeps the literals that it infers for a type parameter.
fn is_literal_preserving_type_parameter(
    checker: &mut Checker,
    ty: P<Type>,
    is_whole_argument: bool,
) -> bool {
    if is_const_type_parameter(ty) {
        return true;
    }
    let Some(constraint) = checker.get_base_constraint_of_type(ty) else { return false };
    let mut parts = type_constituents(&constraint).iter();
    // A nested literal widens if the constraint also allows the object or array around it
    if is_whole_argument {
        parts.any(|part| is_primitive_type(*part))
    } else {
        parts.all(|part| is_primitive_type(*part))
    }
}

fn is_const_type_parameter(ty: P<Type>) -> bool {
    ty.symbol().is_some_and(|symbol| {
        symbol.declarations().iter().any(|declaration| {
            declaration.kind() == TsKind::TypeParameter
                && declaration.modifier_flags().intersects(ModifierFlags::Const)
        })
    })
}

fn is_primitive_type(ty: P<Type>) -> bool {
    is_type_flag_set(
        ty,
        TypeFlags::StringLike
            | TypeFlags::NumberLike
            | TypeFlags::BigIntLike
            | TypeFlags::BooleanLike
            | TypeFlags::EnumLike
            | TypeFlags::ESSymbolLike
            | TypeFlags::VoidLike
            | TypeFlags::Null
            | TypeFlags::Index,
    )
}

/// What `is_type_equivalent` has to know about the types around the current ones.
struct Comparison {
    program: &'static Program,
    /// The project sets `exactOptionalPropertyTypes`.
    is_exact_optional: bool,
    /// Pairs that are being compared, because a type can contain itself.
    stack: Vec<(P<Type>, P<Type>)>,
}

impl Comparison {
    fn new(types: &TypeServices) -> Self {
        let is_exact_optional = types.program.options().exact_optional_property_types.is_true();
        Self { program: types.program, is_exact_optional, stack: vec![] }
    }
}

/// A string, number, bigint or boolean literal type.
fn is_type_literal(ty: P<Type>) -> bool {
    is_type_literal_type(ty) || is_boolean_literal_type(ty)
}

fn is_type_unchanged(
    checker: &mut Checker,
    uncast: P<Type>,
    cast: P<Type>,
    expression: &Expression<'_>,
    comparison: &mut Comparison,
) -> bool {
    if uncast == cast {
        return true;
    }
    if is_conceptually_literal(expression) {
        let Expression::ObjectExpression(object) = expression else { return false };
        if object.properties.is_empty()
            || get_properties(checker, comparison.program, cast).iter().any(|property| {
                let ty = checker.get_type_of_symbol_exported(*property);
                is_type_literal(ty)
            })
        {
            return false;
        }
    }
    is_type_equivalent(checker, uncast, cast, comparison)
}

fn is_type_equivalent(
    checker: &mut Checker,
    uncast: P<Type>,
    cast: P<Type>,
    comparison: &mut Comparison,
) -> bool {
    if comparison.stack.len() > MAX_TYPE_DEPTH {
        return false;
    }
    if uncast == cast || comparison.stack.contains(&(uncast, cast)) {
        return true;
    }
    if is_type_flag_set(uncast, TypeFlags::Undefined)
        && is_type_flag_set(cast, TypeFlags::Undefined)
        && comparison.is_exact_optional
    {
        let parts = |ty: &P<Type>| -> Vec<P<Type>> {
            union_constituents(ty)
                .iter()
                .copied()
                .filter(|part| !is_type_flag_set(*part, TypeFlags::Undefined))
                .collect()
        };
        let (uncast, cast) = (parts(&uncast), parts(&cast));
        return uncast.len() == cast.len() && cast.iter().all(|part| uncast.contains(part));
    }
    if is_type_flag_set(uncast, TypeFlags::NonPrimitive)
        && !is_type_flag_set(cast, TypeFlags::NonPrimitive)
        || has_index_signature(checker, uncast) != has_index_signature(checker, cast)
        || is_number_to_enum_assertion(uncast, cast)
        || contains_any(checker, uncast)
        || contains_any(checker, cast)
        || contains_type_variable(checker, cast) && !contains_type_variable(checker, uncast)
    {
        return false;
    }
    if cast.is_intersection() && !uncast.is_intersection() {
        // `T & {}` is `T`, unless `T` can be null
        let parts = cast.types();
        let other = parts.iter().copied().find(|part| *part != uncast);
        return is_type_parameter(uncast)
            && parts.len() == 2
            && parts.contains(&uncast)
            && other.is_some_and(|other| {
                is_empty_object_type(checker, comparison.program, other)
                    && !contains_type_variable(checker, other)
            })
            && checker
                .get_base_constraint_of_type(uncast)
                .is_some_and(|constraint| !is_nullable_type(constraint));
    }
    // The order of the parts decides which overload is used
    if uncast.is_intersection()
        && cast.is_intersection()
        && (contains_type_variable(checker, uncast) || contains_type_variable(checker, cast))
    {
        return uncast.types() == cast.types();
    }
    if !have_same_type_arguments(checker, uncast, cast)
        || !has_same_properties(checker, comparison.program, uncast, cast)
    {
        return false;
    }
    comparison.stack.push((uncast, cast));
    let has_same_signatures = has_same_signatures(checker, uncast, cast, comparison);
    comparison.stack.pop();
    has_same_signatures
        && checker.is_type_assignable_to_exported(uncast, cast)
        && checker.is_type_assignable_to_exported(cast, uncast)
}

fn has_index_signature(checker: &mut Checker, ty: P<Type>) -> bool {
    union_constituents(&ty)
        .iter()
        .any(|part| !checker.get_index_infos_of_type_exported(*part).is_empty())
}

/// `number` and a numeric enum accept each other, but they are not the same type.
fn is_number_to_enum_assertion(uncast: P<Type>, cast: P<Type>) -> bool {
    let has_enum = |ty: P<Type>| is_type_flag_set(ty, TypeFlags::EnumLike);
    let has_plain_number = |ty: P<Type>| {
        union_constituents(&ty).iter().any(|part| {
            is_type_flag_set(*part, TypeFlags::NumberLike)
                && !is_type_flag_set(*part, TypeFlags::EnumLike)
        })
    };
    has_enum(cast) && has_plain_number(uncast) || has_enum(uncast) && has_plain_number(cast)
}

/// Type arguments of an alias, or of a class or interface.
fn get_type_arguments(checker: &mut Checker, ty: P<Type>) -> &'static [P<Type>] {
    if let Some(alias) = ty.alias()
        && !alias.type_arguments().is_empty()
    {
        return alias.type_arguments();
    }
    if is_type_reference(ty) { checker.get_type_arguments(ty) } else { &[] }
}

/// Looks for a type inside of a type, also in type arguments and in signatures.
fn type_contains(
    checker: &mut Checker,
    ty: P<Type>,
    predicate: &dyn Fn(P<Type>) -> bool,
    seen: &mut Vec<P<Type>>,
    depth: usize,
) -> bool {
    if depth > MAX_TYPE_DEPTH || seen.contains(&ty) {
        return false;
    }
    seen.push(ty);
    if predicate(ty) {
        return true;
    }
    if ty.is_union() || ty.is_intersection() {
        return ty
            .types()
            .iter()
            .any(|part| type_contains(checker, *part, predicate, seen, depth + 1));
    }
    let mut nested = get_type_arguments(checker, ty).to_vec();
    for signature in call_signatures(checker, ty) {
        nested.push(checker.get_return_type_of_signature(*signature));
        for parameter in signature.parameters() {
            nested.push(checker.get_type_of_symbol_exported(*parameter));
        }
    }
    nested.into_iter().any(|ty| type_contains(checker, ty, predicate, seen, depth + 1))
}

fn contains_any(checker: &mut Checker, ty: P<Type>) -> bool {
    type_contains(checker, ty, &|ty| is_type_flag_set(ty, TypeFlags::Any), &mut vec![], 0)
}

fn contains_type_variable(checker: &mut Checker, ty: P<Type>) -> bool {
    let is_variable = |ty| is_type_flag_set(ty, TypeFlags::TypeVariable | TypeFlags::Index);
    type_contains(checker, ty, &is_variable, &mut vec![], 0)
}

fn has_phantom_type_arguments(checker: &mut Checker, program: &Program, ty: P<Type>) -> bool {
    is_empty_object_type(checker, program, ty) && !get_type_arguments(checker, ty).is_empty()
}

fn has_type_params(signature: P<Signature>) -> bool {
    !signature.type_parameters().is_empty()
}

fn has_generic_call_signature(checker: &mut Checker, ty: P<Type>) -> bool {
    call_signatures(checker, ty).iter().any(|signature| has_type_params(*signature))
}

/// Whether a method has type parameters in the expected type, but not in the actual one.
fn generics_mismatch(
    checker: &mut Checker,
    program: &Program,
    uncast: P<Type>,
    contextual: P<Type>,
) -> bool {
    let is_generic = |checker: &mut Checker, property: P<Symbol>| {
        let ty = checker.get_type_of_symbol_exported(property);
        has_generic_call_signature(checker, ty)
    };
    get_properties(checker, program, contextual).iter().any(|property| {
        is_generic(checker, *property)
            && checker
                .get_property_of_type(uncast, property.name())
                .is_none_or(|property| !is_generic(checker, property))
    })
}

fn has_same_properties(
    checker: &mut Checker,
    program: &Program,
    uncast: P<Type>,
    cast: P<Type>,
) -> bool {
    let uncast_properties = get_properties(checker, program, uncast);
    let cast_properties = get_properties(checker, program, cast);
    uncast_properties.len() == cast_properties.len()
        && uncast_properties.iter().all(|property| {
            cast_properties.iter().find(|it| it.name() == property.name()).is_some_and(|other| {
                is_property_readonly_in_type(checker, program, uncast, *property)
                    == is_property_readonly_in_type(checker, program, cast, *other)
            })
        })
}

fn have_same_type_arguments(checker: &mut Checker, uncast: P<Type>, cast: P<Type>) -> bool {
    get_type_arguments(checker, uncast) == get_type_arguments(checker, cast)
}

fn has_same_signatures(
    checker: &mut Checker,
    uncast: P<Type>,
    cast: P<Type>,
    comparison: &mut Comparison,
) -> bool {
    let mut is_same = |uncast: &[P<Signature>], cast: &[P<Signature>], checker: &mut Checker| {
        uncast.len() == cast.len()
            && uncast
                .iter()
                .zip(cast)
                .all(|(uncast, cast)| is_signature_equivalent(checker, *uncast, *cast, comparison))
    };
    let (uncast_calls, cast_calls) =
        (call_signatures(checker, uncast), call_signatures(checker, cast));
    if !is_same(uncast_calls, cast_calls, checker) {
        return false;
    }
    let (uncast_news, cast_news) =
        (construct_signatures(checker, uncast), construct_signatures(checker, cast));
    is_same(uncast_news, cast_news, checker)
}

fn is_signature_equivalent(
    checker: &mut Checker,
    uncast: P<Signature>,
    cast: P<Signature>,
    comparison: &mut Comparison,
) -> bool {
    // Generic signatures count as different, because their type parameters are hard to match
    if has_type_params(uncast) || has_type_params(cast) {
        return false;
    }
    let (uncast_parameters, cast_parameters) = (uncast.parameters(), cast.parameters());
    if uncast_parameters.len() != cast_parameters.len() {
        return false;
    }
    let have_same_parameters =
        uncast_parameters.iter().zip(cast_parameters).all(|(uncast, cast)| {
            has_same_optionality(*uncast, *cast) && {
                let uncast = checker.get_type_of_symbol_exported(*uncast);
                let cast = checker.get_type_of_symbol_exported(*cast);
                is_type_equivalent(checker, uncast, cast, comparison)
            }
        });
    if !have_same_parameters {
        return false;
    }
    let uncast = checker.get_return_type_of_signature(uncast);
    let cast = checker.get_return_type_of_signature(cast);
    is_type_equivalent(checker, uncast, cast, comparison)
}

fn has_same_optionality(uncast: P<Symbol>, cast: P<Symbol>) -> bool {
    let is_optional = |declaration: P<Node>| {
        declaration.kind() == TsKind::Parameter
            && (declaration.question_token().is_some() || declaration.initializer().is_some())
    };
    match (uncast.value_declaration(), cast.value_declaration()) {
        (Some(uncast), Some(cast)) => is_optional(uncast) == is_optional(cast),
        _ => false,
    }
}

fn is_empty_object_type(checker: &mut Checker, program: &Program, ty: P<Type>) -> bool {
    is_type_flag_set(ty, TypeFlags::NonPrimitive)
        || get_properties(checker, program, ty).is_empty()
            && call_signatures(checker, ty).is_empty()
            && construct_signatures(checker, ty).is_empty()
            && checker.get_string_index_type(ty).is_none()
            && number_index_type(checker, ty).is_none()
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUnnecessaryTypeAssertion>();
}
