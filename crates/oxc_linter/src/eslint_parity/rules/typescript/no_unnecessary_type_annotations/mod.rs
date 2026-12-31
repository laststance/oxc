mod circular_inference;

use std::cell::OnceCell;

use oxc_ast::{AstKind, ast::*};
use oxc_ast_visit::{Visit, walk};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_type_aware::{
    ast::{Kind as TsKind, Node, SymbolFlags},
    checker::{Checker, Signature, Type, TypeFlags, TypePredicateKind},
    core::P,
};

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        scope_manager::{ScopeKind, VariableIndex},
        ts_api_utils::{
            call_signatures, construct_signatures, is_rest_parameter, is_symbol_flag_set,
            is_type_flag_set, union_constituents,
        },
        typescript::{
            FunctionNode, estree_parent_node, is_same_expression, skip_chain_expression,
            unparenthesized,
        },
    },
    rule::Rule,
};

use circular_inference::CircularInference;

#[derive(Debug, Default, Clone)]
pub struct NoUnnecessaryTypeAnnotations;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows a type on a variable or on a parameter of a callback if TypeScript finds the same
    /// type without it.
    ///
    /// ### Why is this bad?
    ///
    /// The type is one more thing to read and to keep up to date, and it tells nothing new.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// declare function getName(): string;
    /// const name: string = getName();
    /// ['a', 'b'].forEach((item: string) => console.log(item));
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// declare function getName(): string;
    /// const name = getName();
    /// const id: string | undefined = getName();
    /// ['a', 'b'].forEach(item => console.log(item));
    /// ```
    NoUnnecessaryTypeAnnotations,
    typescript,
    nursery,
    fix,
    tokens,
    types,
    version = "1.100.0",
    short_description =
        "Disallow type annotations that are the same as the type TypeScript would infer.",
);

const PARAMETER: &str = "This type annotation is unnecessary because it is the same as the type TypeScript infers from how the function is used.";
const VARIABLE: &str = "This type annotation is unnecessary because it is the same as the type TypeScript infers from the variable's value.";

impl Rule for NoUnnecessaryTypeAnnotations {
    fn run_once(&self, ctx: &LintContext<'_>) {
        // Few files have a variable that gets this far
        let circular = OnceCell::new();
        for node in ctx.nodes() {
            match node.kind() {
                AstKind::Function(it) if it.is_expression() && it.this_param.is_none() => {
                    if it.type_parameters.is_none() {
                        check_function(FunctionNode::Function(it), ctx);
                    }
                }
                AstKind::ArrowFunctionExpression(it) if it.type_parameters.is_none() => {
                    check_function(FunctionNode::Arrow(it), ctx);
                }
                AstKind::VariableDeclarator(it) => check_variable(it, &circular, ctx),
                _ => {}
            }
        }
    }
}

/// A type without the parentheses that ESTree does not have.
fn without_parentheses(mut node: P<Node>) -> P<Node> {
    while node.kind() == TsKind::ParenthesizedType {
        let Some(inner) = node.type_node() else { break };
        node = inner;
    }
    node
}

fn has_type_parameters(signature: P<Signature>) -> bool {
    !signature.type_parameters().is_empty()
}

fn has_annotation(parameter: &FormalParameter<'_>) -> bool {
    parameter.type_annotation.is_some()
}

fn report<'a>(annotation: &'a TSTypeAnnotation<'a>, message: &'static str, ctx: &LintContext<'a>) {
    let source = ctx.source_code();
    ctx.diagnostic_with_fix(OxcDiagnostic::warn(message).with_label(annotation.span), |fixer| {
        if source.comments_in(annotation.span).is_empty() {
            return fixer.delete_range(annotation.span);
        }
        // The comments stay
        let fixer = fixer.for_multifix();
        let tokens = source.tokens_in(annotation.span);
        let mut fix = fixer.new_fix_with_capacity(tokens.len());
        for token in tokens {
            fix.push(fixer.delete_range(token.span()));
        }
        fix.with_message("Remove the type annotation.")
    });
}

fn check_function<'a>(function: FunctionNode<'a>, ctx: &LintContext<'a>) {
    let params = function.params();
    let rest_has_annotation =
        params.rest.as_ref().is_some_and(|rest| rest.type_annotation.is_some());
    if !params.items.iter().any(has_annotation) && !rest_has_annotation {
        return;
    }
    let signatures = contextual_signatures(function, ctx);
    if signatures.is_empty() {
        return;
    }
    for (index, parameter) in params.items.iter().enumerate() {
        let Some(annotation) = &parameter.type_annotation else { continue };
        if parameter.initializer.is_some() || parameter.has_modifier() {
            continue;
        }
        let types = ctx.types();
        let node = types.ts_node(AstKind::FormalParameter(parameter));
        let Some(ty) = possibly_unnecessary_type(node, &annotation.type_annotation, ctx) else {
            continue;
        };
        let is_inferred = signatures.iter().all(|signature| {
            signature.is_some_and(|signature| {
                parameter_type(&mut types.checker(), signature, index) == Some(ty)
            })
        });
        let variables = ctx.scope_manager().declared_variables(function.kind().node_id());
        if is_inferred && !is_required_for_control_flow(ty, variables, ctx) {
            report(annotation, PARAMETER, ctx);
        }
    }
}

fn check_variable<'a>(
    declarator: &'a VariableDeclarator<'a>,
    circular: &OnceCell<CircularInference>,
    ctx: &LintContext<'a>,
) {
    let (Some(init), Some(annotation)) = (&declarator.init, &declarator.type_annotation) else {
        return;
    };
    let init = unparenthesized(init);
    let types = ctx.types();
    let scopes = ctx.scope_manager();
    let variables = scopes.declared_variables(declarator.node_id.get());
    let is_module_level = |variable: &VariableIndex| {
        matches!(
            scopes.scopes[scopes.variables[*variable].scope].kind,
            ScopeKind::Global | ScopeKind::Module | ScopeKind::TsModule
        )
    };
    if types.program.options().isolated_declarations.is_true()
        && variables.iter().any(is_module_level)
    {
        return;
    }
    let node = types.ts_node(AstKind::VariableDeclarator(declarator));
    let Some(ty) = possibly_unnecessary_type(node, &annotation.type_annotation, ctx) else {
        return;
    };
    if !is_independent_of_annotation(init, ty, ctx) {
        return;
    }
    let can_change = matches!(ctx.nodes().parent_kind(declarator.node_id.get()),
        AstKind::VariableDeclaration(it)
            if matches!(it.kind, VariableDeclarationKind::Let | VariableDeclarationKind::Var));
    let inferred = {
        let ty = types.type_of(init);
        let is_literal = init.is_literal()
            || match init {
                Expression::TemplateLiteral(_) => true,
                Expression::UnaryExpression(it) => it.operator != UnaryOperator::Typeof,
                _ => false,
            };
        if can_change && is_literal {
            types.checker().get_base_type_of_literal_type(ty)
        } else {
            ty
        }
    };
    if inferred != ty {
        return;
    }
    let base = types.checker().get_base_type_of_literal_type(ty);
    if base != ty && declared_type(init, ctx) != Some(ty) {
        return;
    }
    let references = || {
        variables
            .iter()
            .flat_map(|variable| &scopes.variables[*variable].references)
            .map(|reference| scopes.references[*reference].identifier.node)
    };
    if !can_change
        && can_narrow(init, ty)
        && references().any(|node| is_narrowing_position(node, ty, ctx))
    {
        return;
    }
    if !is_required_for_control_flow(ty, variables, ctx)
        && !circular.get_or_init(|| CircularInference::new(ctx)).is_circular(declarator, ctx)
    {
        report(annotation, VARIABLE, ctx);
    }
}

/// The type of an annotation, or `None` if it matters even where TypeScript infers the same.
///
/// `any` also stands for what could not be resolved, `never` is a check that nothing is left, and
/// `symbol` becomes `unique symbol` without the annotation.
///
/// @param `declaration` - The TypeScript node that holds the annotation.
fn possibly_unnecessary_type<'a>(
    declaration: P<Node>,
    annotation: &TSType<'a>,
    ctx: &LintContext<'a>,
) -> Option<P<Type>> {
    let node = without_parentheses(declaration.type_node()?);
    let ty = ctx.types().checker().get_type_from_type_node(node);
    let flags = TypeFlags::Any
        | TypeFlags::Never
        | TypeFlags::Null
        | TypeFlags::Undefined
        | TypeFlags::ESSymbolLike;
    (!is_type_flag_set(ty, flags) && !is_written_differently(annotation, ctx)).then_some(ty)
}

/// Whether the annotation says more than TypeScript would show, such as `UserId` for
/// `type UserId = string`.
fn is_written_differently<'a>(annotation: &TSType<'a>, ctx: &LintContext<'a>) -> bool {
    struct Finder<'c, 'a> {
        ctx: &'c LintContext<'a>,
        found: bool,
    }
    impl<'a> Visit<'a> for Finder<'_, 'a> {
        fn visit_ts_import_type(&mut self, _: &TSImportType<'a>) {
            self.found = true;
        }
        fn visit_ts_indexed_access_type(&mut self, _: &TSIndexedAccessType<'a>) {
            self.found = true;
        }
        fn visit_ts_type_query(&mut self, _: &TSTypeQuery<'a>) {
            self.found = true;
        }
        fn visit_ts_type_reference(&mut self, it: &TSTypeReference<'a>) {
            let node = self.ctx.types().ts_node_of_span(it.span, TsKind::TypeReference);
            let Some(node) = node else { return walk::walk_ts_type_reference(self, it) };
            let mut checker = self.ctx.types().checker();
            let name = node.as_type_reference_node().type_name;
            if let Some(mut symbol) = checker.get_symbol_at_location_exported(name) {
                if is_symbol_flag_set(symbol, SymbolFlags::Alias) {
                    symbol = checker.get_aliased_symbol(symbol);
                }
                let ty = checker.get_type_from_type_node(node);
                let alias = ty.alias().and_then(|alias| alias.symbol());
                self.found |=
                    is_symbol_flag_set(symbol, SymbolFlags::TypeAlias) && alias != Some(symbol);
            }
            drop(checker);
            walk::walk_ts_type_reference(self, it);
        }
    }
    let mut finder = Finder { ctx, found: false };
    finder.visit_ts_type(annotation);
    finder.found
}

/// Signatures of what `callee(…)` or `new callee(…)` calls.
fn callee_signatures<'a>(
    callee: &'a Expression<'a>,
    is_new: bool,
    ctx: &LintContext<'a>,
) -> &'static [P<Signature>] {
    let ty = ctx.types().type_of(callee);
    let mut checker = ctx.types().checker();
    let ty = checker.get_non_nullable_type(ty);
    if is_new { construct_signatures(&mut checker, ty) } else { call_signatures(&mut checker, ty) }
}

/// Signatures that can give the parameters of a function their types.
///
/// The list is empty if other types would change without the annotations.
fn contextual_signatures<'a>(
    function: FunctionNode<'a>,
    ctx: &LintContext<'a>,
) -> Vec<Option<P<Signature>>> {
    let types = ctx.types();
    let id = function.kind().node_id();
    let (callee, arguments, is_new) = match estree_parent_node(id, ctx).kind() {
        AstKind::VariableDeclarator(it) => {
            let node = types.ts_node(AstKind::VariableDeclarator(it));
            return node
                .type_node()
                .map(|node| {
                    let mut checker = types.checker();
                    let ty = checker.get_type_from_type_node(without_parentheses(node));
                    only_signature(&mut checker, ty)
                })
                .into_iter()
                .collect();
        }
        AstKind::CallExpression(it) => (&it.callee, &it.arguments, false),
        AstKind::NewExpression(it) => (&it.callee, &it.arguments, true),
        _ => return vec![],
    };
    let index = arguments
        .iter()
        .take_while(|argument| !argument.is_spread())
        .position(|it| it.as_expression().is_some_and(|it| is_same_expression(it, id)));
    let Some(index) = index else { return vec![] };
    let signatures = callee_signatures(callee, is_new, ctx);
    let mut generic = signatures.iter().filter(|it| has_type_parameters(**it)).peekable();
    if generic.peek().is_some() {
        let params = function.params();
        let is_complete = params.items.iter().all(has_annotation)
            && params.rest.as_ref().is_none_or(|rest| rest.type_annotation.is_some());
        // TypeScript reads complete functions first to find the type arguments
        if arguments.len() > 1 && is_complete {
            return vec![];
        }
        // A function that calls itself cannot name its own type parameters without the annotation
        let is_around = |declaration: P<Node>| {
            let mut node = Some(types.ts_node(function.kind()));
            while let Some(current) = node {
                if current == declaration {
                    return true;
                }
                node = current.parent();
            }
            false
        };
        if generic.any(|signature| signature.declaration().is_some_and(is_around)) {
            return vec![];
        }
    }
    let mut checker = types.checker();
    signatures
        .iter()
        .map(|signature| {
            let ty = parameter_type(&mut checker, *signature, index)?;
            only_signature(&mut checker, ty)
        })
        .collect()
}

fn only_signature(checker: &mut Checker, ty: P<Type>) -> Option<P<Signature>> {
    let ty = checker.get_non_nullable_type(ty);
    match call_signatures(checker, ty) {
        [signature] if !ty.is_union() && !has_type_parameters(*signature) => Some(*signature),
        _ => None,
    }
}

fn parameter_type(checker: &mut Checker, signature: P<Signature>, index: usize) -> Option<P<Type>> {
    let parameter = *signature.parameters().get(index)?;
    (parameter.value_declaration().is_some() && !is_rest_parameter(parameter))
        .then(|| checker.get_type_of_symbol_exported(parameter))
}

fn is_in_generic_declaration(node: NodeId, ctx: &LintContext<'_>) -> bool {
    ctx.nodes().ancestor_kinds(node).any(|ancestor| match ancestor {
        AstKind::Function(it) => it.body.is_some() && it.type_parameters.is_some(),
        AstKind::ArrowFunctionExpression(it) => it.type_parameters.is_some(),
        AstKind::Class(it) => it.type_parameters.is_some(),
        _ => false,
    })
}

/// The type that an expression was declared with. Its type in this place can be narrower.
fn declared_type<'a>(expression: &'a Expression<'a>, ctx: &LintContext<'a>) -> Option<P<Type>> {
    let types = ctx.types();
    let node = types.ts_expression(expression);
    match expression {
        Expression::CallExpression(_) => {
            let mut checker = types.checker();
            let signature = checker.get_resolved_signature_exported(node);
            Some(checker.get_return_type_of_signature(signature))
        }
        Expression::TSAsExpression(_) | Expression::TSTypeAssertion(_) => {
            let node = without_parentheses(node.type_node()?);
            Some(types.checker().get_type_from_type_node(node))
        }
        expression => declared_type_of_name(AstKind::from_expression(expression), ctx),
    }
}

/// [`declared_type`] of a name or a member expression.
fn declared_type_of_name<'a>(node: AstKind<'a>, ctx: &LintContext<'a>) -> Option<P<Type>> {
    let types = ctx.types();
    let name = match node {
        AstKind::IdentifierReference(_) => types.ts_node(node),
        AstKind::StaticMemberExpression(it) => types.ts_node(AstKind::IdentifierName(&it.property)),
        AstKind::PrivateFieldExpression(it) => types.ts_node(AstKind::PrivateIdentifier(&it.field)),
        AstKind::ComputedMemberExpression(it) if unparenthesized(&it.expression).is_literal() => {
            types.ts_expression(&it.expression)
        }
        _ => return None,
    };
    let mut checker = types.checker();
    let symbol = checker.get_symbol_at_location_exported(name)?;
    Some(checker.get_type_of_symbol_exported(symbol))
}

/// Whether the expression has the same type if nothing expects the annotated one.
fn is_independent_of_annotation<'a>(
    expression: &'a Expression<'a>,
    ty: P<Type>,
    ctx: &LintContext<'a>,
) -> bool {
    let is_independent =
        |it: &'a Expression<'a>| is_independent_of_annotation(unparenthesized(it), ty, ctx);
    let is_plain_call = |callee: &'a Expression<'a>, has_type_arguments: bool, is_new: bool| {
        has_type_arguments
            || !callee_signatures(callee, is_new, ctx).iter().any(|it| has_type_parameters(*it))
    };
    // A type parameter can become what it extends, to match the annotation
    let is_plain_read = |node: AstKind<'a>| {
        !is_in_generic_declaration(node.node_id(), ctx)
            || declared_type_of_name(node, ctx)
                .is_some_and(|declared| declared == ty || !contains_type_variable(declared))
    };
    match expression {
        Expression::AwaitExpression(it) => is_independent(&it.argument),
        Expression::TSNonNullExpression(it) => is_independent(&it.expression),
        Expression::ConditionalExpression(it) => {
            is_independent(&it.consequent) && is_independent(&it.alternate)
        }
        Expression::LogicalExpression(it) => is_independent(&it.left) && is_independent(&it.right),
        Expression::CallExpression(it) => {
            is_plain_call(&it.callee, it.type_arguments.is_some(), false)
        }
        Expression::NewExpression(it) => {
            is_plain_call(&it.callee, it.type_arguments.is_some(), true)
        }
        Expression::TaggedTemplateExpression(it) => {
            is_plain_call(&it.tag, it.type_arguments.is_some(), false)
        }
        Expression::ChainExpression(it) => match &it.expression {
            ChainElement::CallExpression(it) => {
                is_plain_call(&it.callee, it.type_arguments.is_some(), false)
            }
            ChainElement::TSNonNullExpression(it) => is_independent(&it.expression),
            _ => is_plain_read(skip_chain_expression(expression)),
        },
        Expression::Identifier(_)
        | Expression::StaticMemberExpression(_)
        | Expression::ComputedMemberExpression(_)
        | Expression::PrivateFieldExpression(_) => {
            is_plain_read(AstKind::from_expression(expression))
        }
        Expression::BinaryExpression(_)
        | Expression::PrivateInExpression(_)
        | Expression::TemplateLiteral(_)
        | Expression::TSAsExpression(_)
        | Expression::TSTypeAssertion(_)
        | Expression::UnaryExpression(_)
        | Expression::UpdateExpression(_) => true,
        expression => expression.is_literal(),
    }
}

fn contains_type_variable(ty: P<Type>) -> bool {
    if ty.is_union() || ty.is_intersection() {
        return ty.types().iter().any(|part| contains_type_variable(*part));
    }
    is_type_flag_set(ty, TypeFlags::Instantiable)
}

fn is_possibly_boolean(ty: P<Type>) -> bool {
    union_constituents(&ty).iter().any(|part| is_type_flag_set(*part, TypeFlags::BooleanLike))
}

/// Whether a check of the variable can narrow something else. `const isText = typeof x === 'string'`
/// does that for `x`, but only without an annotation.
fn can_narrow(expression: &Expression<'_>, ty: P<Type>) -> bool {
    match expression {
        Expression::BinaryExpression(it) => {
            it.operator.is_equality()
                || matches!(it.operator, BinaryOperator::In | BinaryOperator::Instanceof)
        }
        Expression::TSNonNullExpression(it) => can_narrow(unparenthesized(&it.expression), ty),
        Expression::ChainExpression(it) => match &it.expression {
            ChainElement::CallExpression(_) => is_possibly_boolean(ty),
            ChainElement::TSNonNullExpression(it) => {
                can_narrow(unparenthesized(&it.expression), ty)
            }
            _ => true,
        },
        Expression::PrivateInExpression(_)
        | Expression::Identifier(_)
        | Expression::LogicalExpression(_)
        | Expression::StaticMemberExpression(_)
        | Expression::ComputedMemberExpression(_)
        | Expression::PrivateFieldExpression(_) => true,
        _ => is_possibly_boolean(ty),
    }
}

fn is_narrowing_position(node: NodeId, ty: P<Type>, ctx: &LintContext<'_>) -> bool {
    let parent = estree_parent_node(node, ctx);
    match parent.kind() {
        // TypeScript can infer a type predicate for the function
        AstKind::ReturnStatement(_) => is_possibly_boolean(ty),
        AstKind::BinaryExpression(it) => it.operator.is_equality(),
        AstKind::ConditionalExpression(it) => is_same_expression(&it.test, node),
        AstKind::DoWhileStatement(it) => is_same_expression(&it.test, node),
        AstKind::IfStatement(it) => is_same_expression(&it.test, node),
        AstKind::WhileStatement(it) => is_same_expression(&it.test, node),
        AstKind::ForStatement(it) => {
            it.test.as_ref().is_some_and(|test| is_same_expression(test, node))
        }
        AstKind::LogicalExpression(_) | AstKind::SwitchCase(_) | AstKind::SwitchStatement(_) => {
            true
        }
        AstKind::SequenceExpression(_)
        | AstKind::TSNonNullExpression(_)
        | AstKind::TSSatisfiesExpression(_) => is_narrowing_position(parent.id(), ty, ctx),
        AstKind::UnaryExpression(it) => it.operator == UnaryOperator::LogicalNot,
        AstKind::VariableDeclarator(it) => {
            it.init.as_ref().is_some_and(|init| is_same_expression(init, node))
        }
        _ => false,
    }
}

fn is_assertion(checker: &mut Checker, signature: P<Signature>) -> bool {
    checker.get_type_predicate_of_signature_exported(signature).is_some_and(|predicate| {
        matches!(
            predicate.kind(),
            TypePredicateKind::AssertsIdentifier | TypePredicateKind::AssertsThis
        )
    })
}

fn returns_never(checker: &mut Checker, signature: P<Signature>) -> bool {
    is_type_flag_set(checker.get_return_type_of_signature(signature), TypeFlags::Never)
}

/// Whether TypeScript needs the annotation to follow the flow of the code: a function that asserts
/// or never returns only counts if what it is called on has an annotation (TS2775).
fn is_required_for_control_flow(
    ty: P<Type>,
    variables: &[VariableIndex],
    ctx: &LintContext<'_>,
) -> bool {
    let scopes = ctx.scope_manager();
    let is_used = variables
        .iter()
        .flat_map(|variable| &scopes.variables[*variable].references)
        .any(|it| is_used_for_control_flow(scopes.references[*it].identifier.node, ctx));
    if is_used {
        return true;
    }
    let mut checker = ctx.types().checker();
    let checker = &mut *checker;
    let mut parts = vec![ty];
    for property in checker.get_properties_of_type(ty) {
        parts.push(checker.get_type_of_symbol_exported(*property));
    }
    parts.into_iter().any(|part| {
        call_signatures(checker, part)
            .iter()
            .any(|it| is_assertion(checker, *it) || returns_never(checker, *it))
    })
}

fn is_used_for_control_flow(identifier: NodeId, ctx: &LintContext<'_>) -> bool {
    // The whole chain of members, such as `value.first?.second`
    let mut access = identifier;
    let parent = loop {
        let parent = estree_parent_node(access, ctx);
        let is_part = match parent.kind() {
            AstKind::ChainExpression(_) | AstKind::TSNonNullExpression(_) => true,
            AstKind::StaticMemberExpression(it) => is_same_expression(&it.object, access),
            AstKind::ComputedMemberExpression(it) => is_same_expression(&it.object, access),
            AstKind::PrivateFieldExpression(it) => is_same_expression(&it.object, access),
            _ => false,
        };
        if !is_part {
            break parent;
        }
        access = parent.id();
    };
    if let AstKind::ForOfStatement(it) = parent.kind() {
        let ForStatementLeft::VariableDeclaration(declaration) = &it.left else { return false };
        // Several loops can declare the same `var`
        if declaration.kind == VariableDeclarationKind::Var {
            return true;
        }
        let Some(first) = declaration.declarations.first() else { return false };
        let types = ctx.types();
        let Some(name) = types.ts_node(AstKind::VariableDeclarator(first)).name() else {
            return false;
        };
        let ty = types.checker().get_type_at_location(name);
        let variables: Vec<VariableIndex> = declaration
            .declarations
            .iter()
            .flat_map(|it| ctx.scope_manager().declared_variables(it.node_id.get()))
            .copied()
            .collect();
        return is_required_for_control_flow(ty, &variables, ctx);
    }

    let mut node = ctx.nodes().get_node(identifier);
    loop {
        if FunctionNode::of(node.kind()).is_some() || matches!(node.kind(), AstKind::Program(_)) {
            return false;
        }
        let parent = estree_parent_node(node.id(), ctx);
        if matches!(parent.kind(), AstKind::ExpressionStatement(_)) {
            let call = match node.kind() {
                AstKind::ChainExpression(it) => match &it.expression {
                    ChainElement::CallExpression(it) => it,
                    _ => return false,
                },
                AstKind::CallExpression(it) => it,
                _ => return false,
            };
            let node = ctx.types().ts_node(AstKind::CallExpression(call));
            let mut checker = ctx.types().checker();
            let signature = checker.get_resolved_signature_exported(node);
            return is_assertion(&mut checker, signature)
                || is_same_expression(&call.callee, access)
                    && returns_never(&mut checker, signature);
        }
        node = parent;
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUnnecessaryTypeAnnotations>();
}
