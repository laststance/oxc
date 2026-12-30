//! Helpers of `@typescript-eslint/eslint-plugin`, from its `src/util/` folder.
//!
//! Function names follow the original, so a rule reads the same in both languages.

use std::cmp::Ordering;

use oxc_allocator::Allocator;
use oxc_ast::{AstKind, ast::*};
use oxc_ast_visit::{Visit, walk};
use oxc_diagnostics::OxcDiagnostic;
use oxc_parser::{Kind, Token};
use oxc_regular_expression::{LiteralParser, Options, ast::Term};
use oxc_semantic::{NodeId, ScopeFlags};
use oxc_span::{GetSpan, Span};
use oxc_syntax::{
    identifier::{is_identifier_part, is_identifier_start},
    number::ToJsString,
};
use oxc_type_aware::{
    TypeServices,
    ast::Node,
    checker::{Checker, ContextFlags, ObjectFlags, Type, TypeFlags, TypePredicateKind},
    core::P,
};

/// `node.parent` of a rule of this plugin. Helpers here call other nodes `parent` too.
pub use super::estree_nodes::parent as estree_parent_node;
use super::{
    eslint_react_dom_static_value::{Value, static_value},
    ts_api_utils::{
        intersection_constituents, is_object_flag_set, is_object_type, is_thenable_type,
        is_type_parameter, is_type_reference, literal_text, union_constituents,
    },
    type_utils::{
        get_constrained_type_at_location, is_promise_constructor_like, is_type_any_type,
        is_type_flag_set,
    },
};
use crate::{context::LintContext, eslint_parity::SourceCode};

/// The expression without its parentheses. ESTree has no node for them.
pub fn unparenthesized<'a, 'e>(mut expression: &'e Expression<'a>) -> &'e Expression<'a> {
    while let Expression::ParenthesizedExpression(it) = expression {
        expression = &it.expression;
    }
    expression
}

/// Whether the expression is this node, once its parentheses are gone.
pub fn is_same_expression(expression: &Expression<'_>, node: NodeId) -> bool {
    AstKind::from_expression(unparenthesized(expression)).node_id() == node
}

/// The parts that a call and `new` have in common.
#[expect(clippy::struct_field_names, reason = "ESTree has these names")]
pub struct Callee<'a> {
    pub callee: &'a Expression<'a>,
    pub arguments: &'a [Argument<'a>],
    pub has_type_arguments: bool,
    pub is_new: bool,
}

impl<'a> Callee<'a> {
    pub fn of(node: AstKind<'a>) -> Option<Self> {
        Some(match node {
            AstKind::CallExpression(it) => Self {
                callee: &it.callee,
                arguments: &it.arguments,
                has_type_arguments: it.type_arguments.is_some(),
                is_new: false,
            },
            AstKind::NewExpression(it) => Self {
                callee: &it.callee,
                arguments: &it.arguments,
                has_type_arguments: it.type_arguments.is_some(),
                is_new: true,
            },
            _ => return None,
        })
    }
}

/// Whether parentheses that belong to no other syntax surround the node.
pub fn is_parenthesized(node: NodeId, ctx: &LintContext<'_>) -> bool {
    matches!(ctx.nodes().parent_kind(node), AstKind::ParenthesizedExpression(_))
}

/// An expression with the parts of an optional chain, without the `ChainExpression` around it.
pub fn skip_chain_expression<'a>(expression: &'a Expression<'a>) -> AstKind<'a> {
    match unparenthesized(expression) {
        Expression::ChainExpression(chain) => match &chain.expression {
            ChainElement::CallExpression(it) => AstKind::CallExpression(it),
            ChainElement::TSNonNullExpression(it) => AstKind::TSNonNullExpression(it),
            ChainElement::ComputedMemberExpression(it) => AstKind::ComputedMemberExpression(it),
            ChainElement::StaticMemberExpression(it) => AstKind::StaticMemberExpression(it),
            ChainElement::PrivateFieldExpression(it) => AstKind::PrivateFieldExpression(it),
        },
        expression => AstKind::from_expression(expression),
    }
}

/// Text of the property that a member expression reads, if it is known without running the code.
pub fn get_static_member_access_value<'a>(
    member: &'a Expression<'a>,
    ctx: &LintContext<'a>,
) -> Option<String> {
    get_static_member_access_value_of(AstKind::from_expression(unparenthesized(member)), ctx)
}

/// [`get_static_member_access_value`] for a member expression inside a `ChainExpression`.
pub fn get_static_member_access_value_of<'a>(
    member: AstKind<'a>,
    ctx: &LintContext<'a>,
) -> Option<String> {
    match member {
        AstKind::StaticMemberExpression(it) => Some(it.property.name.to_string()),
        AstKind::PrivateFieldExpression(it) => Some(it.field.name.to_string()),
        AstKind::ComputedMemberExpression(it) => {
            static_value(&it.expression, ctx).as_ref().and_then(value_to_string)
        }
        _ => None,
    }
}

/// `getStaticMemberAccessValue` of an object property or a class member.
pub fn get_static_property_name<'a>(
    key: &'a PropertyKey<'a>,
    ctx: &LintContext<'a>,
) -> Option<String> {
    match key {
        PropertyKey::StaticIdentifier(it) => Some(it.name.to_string()),
        PropertyKey::PrivateIdentifier(it) => Some(it.name.to_string()),
        PropertyKey::StaticStringLiteral(it) => Some(it.value.display().to_string()),
        PropertyKey::StaticNumericLiteral(it) => Some(it.value.to_js_string()),
        PropertyKey::StaticBigIntLiteral(it) => Some(it.value.to_string()),
        key => static_value(key.as_expression()?, ctx).as_ref().and_then(value_to_string),
    }
}

/// The ESTree node of a property name.
pub fn property_key_node<'a>(key: &'a PropertyKey<'a>) -> AstKind<'a> {
    match key {
        PropertyKey::StaticIdentifier(it) => AstKind::IdentifierName(it),
        PropertyKey::PrivateIdentifier(it) => AstKind::PrivateIdentifier(it),
        PropertyKey::StaticStringLiteral(it) => AstKind::StringLiteral(it),
        PropertyKey::StaticNumericLiteral(it) => AstKind::NumericLiteral(it),
        PropertyKey::StaticBigIntLiteral(it) => AstKind::BigIntLiteral(it),
        key => AstKind::from_expression(unparenthesized(key.to_expression())),
    }
}

/// The node of a simple assignment target, such as the left side of `a.b = c`.
pub fn assignment_target_node<'a>(target: &'a AssignmentTarget<'a>) -> AstKind<'a> {
    match target {
        AssignmentTarget::AssignmentTargetIdentifier(it) => AstKind::IdentifierReference(it),
        AssignmentTarget::TSAsExpression(it) => AstKind::TSAsExpression(it),
        AssignmentTarget::TSSatisfiesExpression(it) => AstKind::TSSatisfiesExpression(it),
        AssignmentTarget::TSNonNullExpression(it) => AstKind::TSNonNullExpression(it),
        AssignmentTarget::TSTypeAssertion(it) => AstKind::TSTypeAssertion(it),
        AssignmentTarget::ComputedMemberExpression(it) => AstKind::ComputedMemberExpression(it),
        AssignmentTarget::StaticMemberExpression(it) => AstKind::StaticMemberExpression(it),
        AssignmentTarget::PrivateFieldExpression(it) => AstKind::PrivateFieldExpression(it),
        AssignmentTarget::ArrayAssignmentTarget(it) => AstKind::ArrayAssignmentTarget(it),
        AssignmentTarget::ObjectAssignmentTarget(it) => AstKind::ObjectAssignmentTarget(it),
    }
}

/// Text that a computed key turns into, if it is known without running the code.
pub fn get_static_string<'a>(key: &'a Expression<'a>, ctx: &LintContext<'a>) -> Option<String> {
    static_value(key, ctx).as_ref().and_then(value_to_string)
}

/// `String(value)`.
fn value_to_string(value: &Value) -> Option<String> {
    crate::eslint_parity::utils::eslint_react_dom_static_value::to_string(value)
}

/// `getStaticName` of a type or value specifier. It knows names and string literals.
pub fn get_static_name<'a>(expression: &Expression<'a>) -> Option<&'a str> {
    match unparenthesized(expression) {
        Expression::Identifier(it) => Some(it.name.as_str()),
        Expression::StringLiteral(it) => it.value.as_str(),
        _ => None,
    }
}

/// `node.object` of a member expression.
pub fn member_object<'a>(member: &'a Expression<'a>) -> Option<&'a Expression<'a>> {
    unparenthesized(member).as_member_expression().map(MemberExpression::object)
}

/// Whether the call is `Promise.all`, `allSettled`, `any` or `race`.
pub fn is_promise_aggregator_method<'a>(
    call: &'a CallExpression<'a>,
    ctx: &LintContext<'a>,
) -> bool {
    let Some(object) = member_object(&call.callee) else { return false };
    if !get_static_member_access_value(&call.callee, ctx)
        .is_some_and(|name| ["all", "allSettled", "race", "any"].contains(&name.as_str()))
    {
        return false;
    }
    let types = ctx.types();
    let object = types.ts_expression(object);
    let mut checker = types.checker();
    let ty = get_constrained_type_at_location(&mut checker, object);
    is_promise_constructor_like(types.program, &mut checker, ty)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Awaitable {
    Always,
    Never,
    May,
}

/// Whether `await` makes a difference for a value of this type.
pub fn needs_to_be_awaited(checker: &mut Checker, node: P<Node>, ty: P<Type>) -> Awaitable {
    let constraint =
        if is_type_parameter(ty) { checker.get_base_constraint_of_type(ty) } else { Some(ty) };
    // A type parameter without a constraint can be anything
    let Some(constraint) = constraint else { return Awaitable::May };
    if is_type_flag_set(constraint, TypeFlags::Any | TypeFlags::Unknown) {
        Awaitable::May
    } else if is_thenable_type(checker, node, constraint) {
        Awaitable::Always
    } else {
        Awaitable::Never
    }
}

/// The first token of the node that is this keyword or sign.
pub fn first_token_of<'c>(source: &SourceCode<'c>, span: Span, kind: Kind) -> Option<&'c Token> {
    source.tokens_in(span).iter().find(|token| token.kind() == kind)
}

/// Range from the `await` token up to the next token or comment.
pub fn get_await_token_removal_range(source: &SourceCode<'_>, token: &Token) -> Span {
    let end = source.token_or_comment_after(token.end()).map_or(token.end(), |next| next.start);
    Span::new(token.start(), end)
}

/// Whether text that starts with `{` would become a block, as the body of an arrow function.
pub fn is_start_of_arrow_function_body_needing_parentheses(
    node: NodeId,
    first_token: &Token,
    ctx: &LintContext<'_>,
) -> bool {
    if first_token.kind() != Kind::LCurly {
        return false;
    }
    let mut current = node;
    loop {
        let start = ctx.nodes().kind(current).span().start;
        let parent = ctx.nodes().parent_node(current);
        match parent.kind() {
            AstKind::ParenthesizedExpression(_) | AstKind::Program(_) => return false,
            // The body is the only part of an arrow function that can hold the node at its start
            AstKind::ArrowFunctionExpression(it) if it.body.span().start == start => return true,
            parent if parent.span().start != start => return false,
            _ => current = parent.id(),
        }
    }
}

/// Whether text that starts with this token would become a declaration or a block.
pub fn is_start_of_expression_statement_needing_parentheses(
    node: NodeId,
    first_token: &Token,
    ctx: &LintContext<'_>,
) -> bool {
    matches!(first_token.kind(), Kind::LCurly | Kind::Class | Kind::Function)
        && is_start_of_expression_statement(node, ctx)
}

/// Whether nothing stands between the start of a statement and the node.
pub fn is_start_of_expression_statement(node: NodeId, ctx: &LintContext<'_>) -> bool {
    let start = ctx.nodes().kind(node).span().start;
    ctx.nodes()
        .ancestors(node)
        .take_while(|ancestor| ancestor.kind().span().start == start)
        .any(|ancestor| matches!(ancestor.kind(), AstKind::ExpressionStatement(_)))
}

/// Location of `for (... of ...)` up to the closing parenthesis.
pub fn get_for_statement_head_loc(source: &SourceCode<'_>, statement: Span, body: Span) -> Span {
    let paren = source.token_before_of(body.start, Kind::RParen);
    Span::new(statement.start, paren.map_or(body.start, Token::end))
}

/// The parts of `promise.then(a, b)`, `promise.catch(a)` or `promise.finally(a)`.
pub struct PromiseCall<'a> {
    pub object: &'a Expression<'a>,
    /// Arguments up to the first spread, whose length is not known.
    pub arguments: Vec<&'a Expression<'a>>,
}

/// Reads a call such as `promise.then()`. It does not check the type of `promise`.
pub fn parse_promise_call<'a>(
    call: &'a CallExpression<'a>,
    method: &str,
    ctx: &LintContext<'a>,
) -> Option<PromiseCall<'a>> {
    let object = member_object(&call.callee)?;
    if get_static_member_access_value(&call.callee, ctx)? != method {
        return None;
    }
    let arguments = call.arguments.iter().map_while(Argument::as_expression).collect();
    Some(PromiseCall { object, arguments })
}

/// `OperatorPrecedence` of the original, from loose to tight.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum OperatorPrecedence {
    /// The original forgot this operator.
    Invalid,
    Comma,
    Spread,
    Yield,
    Assignment,
    /// `a ? b : c` and `??`.
    Conditional,
    LogicalOr,
    LogicalAnd,
    BitwiseOr,
    BitwiseXor,
    BitwiseAnd,
    Equality,
    Relational,
    Shift,
    Additive,
    Multiplicative,
    Exponentiation,
    Unary,
    Update,
    LeftHandSide,
    Member,
    Primary,
}

#[expect(clippy::match_same_arms, reason = "the arms are in the order of the original")]
pub fn get_operator_precedence_for_node(node: AstKind<'_>) -> OperatorPrecedence {
    use OperatorPrecedence as P;
    match node {
        AstKind::SpreadElement(_) => P::Spread,
        AstKind::YieldExpression(_) | AstKind::ArrowFunctionExpression(_) => P::Yield,
        AstKind::ConditionalExpression(_) => P::Conditional,
        AstKind::SequenceExpression(_) => P::Comma,
        // The original lists `==` where it means `=`, which leaves `=` without a precedence
        AstKind::AssignmentExpression(it) if it.operator.is_assign() => P::Invalid,
        AstKind::AssignmentExpression(_) => P::Assignment,
        AstKind::LogicalExpression(it) => match it.operator {
            // The original gives `??` the rank of a ternary, and calls that wrong itself
            LogicalOperator::Coalesce => P::Conditional,
            LogicalOperator::Or => P::LogicalOr,
            LogicalOperator::And => P::LogicalAnd,
        },
        AstKind::PrivateInExpression(_) => P::Relational,
        AstKind::BinaryExpression(it) => match it.operator {
            BinaryOperator::BitwiseOR => P::BitwiseOr,
            BinaryOperator::BitwiseXOR => P::BitwiseXor,
            BinaryOperator::BitwiseAnd => P::BitwiseAnd,
            BinaryOperator::Equality => P::Assignment,
            BinaryOperator::Inequality
            | BinaryOperator::StrictEquality
            | BinaryOperator::StrictInequality => P::Equality,
            BinaryOperator::LessThan
            | BinaryOperator::LessEqualThan
            | BinaryOperator::GreaterThan
            | BinaryOperator::GreaterEqualThan
            | BinaryOperator::Instanceof
            | BinaryOperator::In => P::Relational,
            BinaryOperator::ShiftLeft
            | BinaryOperator::ShiftRight
            | BinaryOperator::ShiftRightZeroFill => P::Shift,
            BinaryOperator::Addition | BinaryOperator::Subtraction => P::Additive,
            BinaryOperator::Multiplication
            | BinaryOperator::Division
            | BinaryOperator::Remainder => P::Multiplicative,
            BinaryOperator::Exponential => P::Exponentiation,
        },
        AstKind::TSTypeAssertion(_)
        | AstKind::TSNonNullExpression(_)
        | AstKind::UnaryExpression(_)
        | AstKind::AwaitExpression(_) => P::Unary,
        AstKind::UpdateExpression(it) => {
            if it.prefix {
                P::Unary
            } else {
                P::Update
            }
        }
        AstKind::ChainExpression(it) => match &it.expression {
            ChainElement::CallExpression(_) => P::LeftHandSide,
            ChainElement::TSNonNullExpression(_) => P::Unary,
            _ => P::Member,
        },
        AstKind::CallExpression(_) => P::LeftHandSide,
        AstKind::NewExpression(it) => {
            if it.arguments.is_empty() {
                P::LeftHandSide
            } else {
                P::Member
            }
        }
        AstKind::TaggedTemplateExpression(_)
        | AstKind::StaticMemberExpression(_)
        | AstKind::ComputedMemberExpression(_)
        | AstKind::PrivateFieldExpression(_)
        | AstKind::ImportMeta(_)
        | AstKind::NewTarget(_) => P::Member,
        AstKind::TSAsExpression(_) => P::Relational,
        AstKind::ThisExpression(_)
        | AstKind::Super(_)
        | AstKind::IdentifierReference(_)
        | AstKind::IdentifierName(_)
        | AstKind::PrivateIdentifier(_)
        | AstKind::BooleanLiteral(_)
        | AstKind::NullLiteral(_)
        | AstKind::NumericLiteral(_)
        | AstKind::BigIntLiteral(_)
        | AstKind::StringLiteral(_)
        | AstKind::RegExpLiteral(_)
        | AstKind::ArrayExpression(_)
        | AstKind::ObjectExpression(_)
        | AstKind::Function(_)
        | AstKind::Class(_)
        | AstKind::TemplateLiteral(_)
        | AstKind::JSXElement(_)
        | AstKind::JSXFragment(_) => P::Primary,
        _ => P::Invalid,
    }
}

/// `getConstrainedTypeAtLocation` of a node.
pub fn constrained_type_at(types: &TypeServices, node: AstKind<'_>) -> P<Type> {
    let node = types.ts_node(node);
    get_constrained_type_at_location(&mut types.checker(), node)
}

/// Type of an expression, or what a type parameter there extends.
pub fn constrained_type_of<'a>(types: &TypeServices, expression: &'a Expression<'a>) -> P<Type> {
    let node = types.ts_expression(expression);
    get_constrained_type_at_location(&mut types.checker(), node)
}

/// A function that can stand in an expression or a statement.
#[derive(Clone, Copy)]
pub enum FunctionNode<'a> {
    Function(&'a Function<'a>),
    Arrow(&'a ArrowFunctionExpression<'a>),
}

impl<'a> FunctionNode<'a> {
    /// `isFunction(node)`. A function without a body is not one.
    pub fn of(node: AstKind<'a>) -> Option<Self> {
        match node {
            AstKind::Function(it) if it.body.is_some() => Some(Self::Function(it)),
            AstKind::ArrowFunctionExpression(it) => Some(Self::Arrow(it)),
            _ => None,
        }
    }

    pub fn from_expression(expression: &'a Expression<'a>) -> Option<Self> {
        Self::of(AstKind::from_expression(expression))
    }

    pub fn return_type(self) -> Option<&'a TSTypeAnnotation<'a>> {
        match self {
            Self::Function(it) => it.return_type.as_deref(),
            Self::Arrow(it) => it.return_type.as_deref(),
        }
    }

    pub fn is_async(self) -> bool {
        match self {
            Self::Function(it) => it.r#async,
            Self::Arrow(it) => it.r#async,
        }
    }

    pub fn is_generator(self) -> bool {
        matches!(self, Self::Function(it) if it.generator)
    }

    pub fn params(self) -> &'a FormalParameters<'a> {
        match self {
            Self::Function(it) => &it.params,
            Self::Arrow(it) => &it.params,
        }
    }

    pub fn kind(self) -> AstKind<'a> {
        match self {
            Self::Function(it) => AstKind::Function(it),
            Self::Arrow(it) => AstKind::ArrowFunctionExpression(it),
        }
    }
}

/// Location of a function up to its parameters, or of the `=>` of an arrow function.
pub fn get_function_head_loc<'a>(function: FunctionNode<'a>, ctx: &LintContext<'a>) -> Span {
    let source = ctx.source_code();
    let span = function.kind().span();
    let params = function.params();
    let paren = match function {
        // The only parameter of an arrow function needs no parentheses
        FunctionNode::Arrow(_) if params.parameters_count() == 1 => {
            let first = params.items.first().map(GetSpan::span);
            let first = first.or_else(|| params.rest.as_ref().map(|rest| rest.span));
            let start = first.map_or(params.span.start, |first| first.start);
            source
                .token_before(start)
                .filter(|token| token.kind() == Kind::LParen)
                .map_or(start, Token::start)
        }
        _ => {
            let after = match function {
                FunctionNode::Function(it) => it.id.as_ref().map(|id| id.span.end),
                FunctionNode::Arrow(_) => None,
            };
            source
                .token_after_of(after.unwrap_or(span.start), Kind::LParen)
                .map_or(params.span.start, Token::start)
        }
    };
    let start = match estree_parent_node(function.kind().node_id(), ctx).kind() {
        AstKind::MethodDefinition(it) => member_start(&source, it.span, &it.decorators),
        AstKind::PropertyDefinition(it) => member_start(&source, it.span, &it.decorators),
        AstKind::ObjectProperty(it) => it.span.start,
        AstKind::ObjectMethodProperty(it) => it.span.start,
        _ => match function {
            FunctionNode::Function(_) => span.start,
            FunctionNode::Arrow(it) => {
                return source
                    .token_before_of(it.body.span().start, Kind::Arrow)
                    .map_or(span, Token::span);
            }
        },
    };
    Span::new(start, paren)
}

/// Start of a class member without its decorators.
fn member_start(source: &SourceCode<'_>, span: Span, decorators: &[Decorator<'_>]) -> u32 {
    decorators
        .last()
        .and_then(|last| source.token_after(last.span.end))
        .map_or(span.start, Token::start)
}

/// Whether the call is an array method such as `filter`, which asks its callback yes or no.
pub fn is_array_method_call_with_predicate<'a>(
    call: &'a CallExpression<'a>,
    ctx: &LintContext<'a>,
) -> bool {
    const METHODS: [&str; 7] =
        ["every", "filter", "find", "findIndex", "findLast", "findLastIndex", "some"];
    let Some(object) = member_object(&call.callee) else { return false };
    if !get_static_member_access_value(&call.callee, ctx)
        .is_some_and(|name| METHODS.contains(&name.as_str()))
    {
        return false;
    }
    let types = ctx.types();
    let ty = constrained_type_of(types, object);
    let checker = types.checker();
    union_constituents(&ty)
        .iter()
        .flat_map(intersection_constituents)
        .any(|part| checker.is_array_type(*part) || part.is_tuple_type())
}

/// The `this` that a chain of calls and member accesses starts with.
pub fn get_this_expression<'a>(mut expression: &'a Expression<'a>) -> Option<&'a Expression<'a>> {
    loop {
        expression = match unparenthesized(expression) {
            Expression::CallExpression(it) => &it.callee,
            it @ Expression::ThisExpression(_) => return Some(it),
            Expression::ChainExpression(it) => match &it.expression {
                ChainElement::CallExpression(it) => &it.callee,
                ChainElement::TSNonNullExpression(_) => return None,
                element => element.to_member_expression().object(),
            },
            it => it.as_member_expression()?.object(),
        };
    }
}

/// Whether the value starts with a `this` that has the type `any`.
///
/// Only projects without the `noImplicitThis` compiler option get such a `this`.
pub fn is_any_this<'a>(expression: &'a Expression<'a>, ctx: &LintContext<'a>) -> bool {
    any_this_type(expression, ctx).is_some()
}

/// Type of the `this` that the value starts with, if it is `any`.
pub fn any_this_type<'a>(expression: &'a Expression<'a>, ctx: &LintContext<'a>) -> Option<P<Type>> {
    let types = ctx.types();
    let options = types.program.options();
    if options.get_strict_option_value(options.no_implicit_this) {
        return None;
    }
    let ty = constrained_type_of(types, get_this_expression(expression)?);
    is_type_any_type(ty).then_some(ty)
}

/// The nearest function around a node.
pub fn get_parent_function_node<'a>(
    node: NodeId,
    ctx: &LintContext<'a>,
) -> Option<FunctionNode<'a>> {
    ctx.nodes().ancestor_kinds(node).find_map(FunctionNode::of)
}

/// Whether `matches` says yes for the type or for one that it extends.
pub fn matches_type_or_base_type(
    types: &TypeServices,
    ty: P<Type>,
    matches: &mut dyn FnMut(P<Type>) -> bool,
) -> bool {
    fn worker(
        types: &TypeServices,
        ty: P<Type>,
        matches: &mut dyn FnMut(P<Type>) -> bool,
        seen: &mut Vec<P<Type>>,
    ) -> bool {
        if seen.contains(&ty) {
            return false;
        }
        seen.push(ty);
        if matches(ty) {
            return true;
        }
        if !is_object_type(ty) {
            return false;
        }
        let target = if is_type_reference(ty) { ty.target().unwrap_or(ty) } else { ty };
        if !is_object_flag_set(target, ObjectFlags::Interface | ObjectFlags::Class) {
            return false;
        }
        let bases = types.checker().get_base_types(target);
        bases.iter().any(|base| worker(types, *base, matches, seen))
    }
    worker(types, ty, matches, &mut vec![])
}

/// Whether an opening parenthesis or bracket at the start of this node would join the line before.
pub fn needs_preceding_semicolon(node: Span, ctx: &LintContext<'_>) -> bool {
    let source = ctx.source_code();
    let Some(token) = source.token_before(node.start) else { return false };
    if matches!(
        token.kind(),
        Kind::Minus2 | Kind::Semicolon | Kind::Colon | Kind::LCurly | Kind::Plus2 | Kind::Arrow
    ) {
        return false;
    }
    // `getNodeByRangeIndex`: nodes come in the order of the code, so the last match is the deepest
    let Some(before) = ctx
        .nodes()
        .iter()
        .filter(|node| {
            let span = node.kind().span();
            span.start <= token.start() && token.start() < span.end
        })
        .last()
    else {
        return false;
    };
    let parent = ctx.nodes().parent_node(before.id());
    match token.kind() {
        // `if (a)` and the like need no semicolon, a call does
        Kind::RParen => !matches!(
            before.kind(),
            AstKind::DoWhileStatement(_)
                | AstKind::ForInStatement(_)
                | AstKind::ForOfStatement(_)
                | AstKind::ForStatement(_)
                | AstKind::IfStatement(_)
                | AstKind::WhileStatement(_)
                | AstKind::WithStatement(_)
        ),
        Kind::RCurly => match before.kind() {
            AstKind::FunctionBody(_) => match parent.kind() {
                AstKind::Function(it) => {
                    it.is_expression()
                        && !matches!(
                            ctx.nodes().parent_kind(parent.id()),
                            AstKind::MethodDefinition(_)
                        )
                }
                _ => false,
            },
            AstKind::ClassBody(_) => {
                matches!(parent.kind(), AstKind::Class(it) if it.is_expression())
            }
            AstKind::ObjectExpression(_) => true,
            _ => false,
        },
        Kind::Str => !matches!(
            parent.kind(),
            AstKind::ExportAllDeclaration(_)
                | AstKind::ExportFromDeclaration(_)
                | AstKind::ExportNamedDeclaration(_)
                | AstKind::ImportDeclaration(_)
        ),
        kind if kind.is_identifier_name() => {
            if matches!(parent.kind(), AstKind::BreakStatement(_) | AstKind::ContinueStatement(_)) {
                return false;
            }
            !match kind {
                Kind::Break => matches!(before.kind(), AstKind::BreakStatement(_)),
                Kind::Continue => matches!(before.kind(), AstKind::ContinueStatement(_)),
                Kind::Debugger => matches!(before.kind(), AstKind::DebuggerStatement(_)),
                Kind::Do => matches!(before.kind(), AstKind::DoWhileStatement(_)),
                Kind::Else => matches!(before.kind(), AstKind::IfStatement(_)),
                Kind::Return => matches!(before.kind(), AstKind::ReturnStatement(_)),
                Kind::Yield => matches!(before.kind(), AstKind::YieldExpression(_)),
                _ => false,
            }
        }
        _ => !matches!(before.kind(), AstKind::Program(_)),
    }
}

pub fn upper_case_first(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |first| first.to_uppercase().chain(chars).collect())
}

/// Describes a function for a message, for example `async arrow function 'foo'`.
///
/// It stands in for the function of the same name in `@eslint-community/eslint-utils`, called
/// without the source code.
pub fn get_function_name_with_kind<'a>(
    function: FunctionNode<'a>,
    ctx: &LintContext<'a>,
) -> String {
    let parent = estree_parent_node(function.kind().node_id(), ctx).kind();
    // The member that holds the function: its key, and whether it is static
    let (key, is_static, kind) = match parent {
        AstKind::MethodDefinition(it) => {
            let kind = match it.kind {
                MethodDefinitionKind::Constructor => return "constructor".to_string(),
                MethodDefinitionKind::Get => "getter",
                MethodDefinitionKind::Set => "setter",
                MethodDefinitionKind::Method => "method",
            };
            (Some(&it.key), it.r#static, kind)
        }
        AstKind::PropertyDefinition(it) => (Some(&it.key), it.r#static, "method"),
        AstKind::ObjectMethodProperty(it) => {
            let kind = match it.kind {
                ObjectMethodKind::Get => "getter",
                ObjectMethodKind::Set => "setter",
                ObjectMethodKind::Method => "method",
            };
            (Some(&it.key), false, kind)
        }
        AstKind::ObjectProperty(it) if is_same_expression(&it.value, function.kind().node_id()) => {
            (Some(&it.key), false, "method")
        }
        _ => (None, false, "function"),
    };
    let is_class_member =
        matches!(parent, AstKind::MethodDefinition(_) | AstKind::PropertyDefinition(_));
    let mut words: Vec<String> = vec![];
    let mut add = |word: &str| words.push(word.to_string());
    if is_static {
        add("static");
    }
    if is_class_member && matches!(key, Some(PropertyKey::PrivateIdentifier(_))) {
        add("private");
    }
    if function.is_async() {
        add("async");
    }
    if function.is_generator() {
        add("generator");
    }
    if key.is_none() && matches!(function, FunctionNode::Arrow(_)) {
        add("arrow");
    }
    add(kind);
    let id = match function {
        FunctionNode::Function(it) => it.id.as_ref().map(|id| id.name.to_string()),
        FunctionNode::Arrow(_) => None,
    };
    let name = match (key, parent) {
        (Some(PropertyKey::PrivateIdentifier(it)), _) => {
            add(&format!("#{}", it.name));
            None
        }
        (Some(key), _) => static_key_without_scope(key, ctx).filter(|name| !name.is_empty()),
        _ if id.is_some() => id,
        (None, AstKind::VariableDeclarator(it)) => {
            it.id.get_binding_identifier().map(|id| id.name.to_string())
        }
        (None, AstKind::AssignmentExpression(it)) => match &it.left {
            AssignmentTarget::AssignmentTargetIdentifier(it) => Some(it.name.to_string()),
            _ => None,
        },
        (None, AstKind::AssignmentPattern(it)) => {
            it.left.get_binding_identifier().map(|id| id.name.to_string())
        }
        (None, AstKind::FormalParameter(it)) => {
            it.pattern.get_binding_identifier().map(|id| id.name.to_string())
        }
        (None, AstKind::AssignmentTargetWithDefault(it)) => match &it.binding {
            AssignmentTarget::AssignmentTargetIdentifier(it) => Some(it.name.to_string()),
            _ => None,
        },
        (None, AstKind::AssignmentTargetPropertyIdentifier(it)) => {
            Some(it.binding.name.to_string())
        }
        (None, AstKind::ExportDefaultDeclaration(_)) => Some("default".to_string()),
        _ => None,
    };
    if let Some(name) = name {
        add(&format!("'{name}'"));
    }
    words.join(" ")
}

/// `getPropertyName(node)` without a scope, so a variable in the key has no known value.
fn static_key_without_scope<'a>(key: &'a PropertyKey<'a>, ctx: &LintContext<'a>) -> Option<String> {
    struct FindReference(bool);
    impl<'a> Visit<'a> for FindReference {
        fn visit_identifier_reference(&mut self, _: &IdentifierReference<'a>) {
            self.0 = true;
        }
    }
    if let Some(expression) = key.as_expression() {
        let mut found = FindReference(false);
        found.visit_expression(expression);
        if found.0 {
            return None;
        }
    }
    get_static_property_name(key, ctx)
}

/// Arguments of a call up to the first spread, whose position in the parameter list is known.
fn arguments_before_spread<'a>(
    call: &'a CallExpression<'a>,
) -> impl Iterator<Item = &'a Expression<'a>> {
    call.arguments.iter().map_while(Argument::as_expression)
}

/// What a function promises about one of its arguments, for example `asserts x is string`.
struct Asserted<'a> {
    argument: &'a Expression<'a>,
    asserts: bool,
    ty: Option<P<Type>>,
}

fn find_asserted_argument<'a>(
    call: &'a CallExpression<'a>,
    ctx: &LintContext<'a>,
) -> Option<Asserted<'a>> {
    // Without arguments the original does not ask for the signature
    arguments_before_spread(call).next()?;
    let types = ctx.types();
    let node = types.ts_node(AstKind::CallExpression(call));
    let mut checker = types.checker();
    let signature = checker.get_resolved_signature_exported(node);
    let predicate = checker.get_type_predicate_of_signature_exported(signature)?;
    let asserts = match predicate.kind() {
        TypePredicateKind::AssertsIdentifier => true,
        TypePredicateKind::Identifier => false,
        TypePredicateKind::This | TypePredicateKind::AssertsThis => return None,
    };
    let argument = arguments_before_spread(call).nth(predicate.parameter_index()?)?;
    Some(Asserted { argument, asserts, ty: predicate.type_() })
}

/// The argument that has to be truthy after a call of a function with `asserts x`.
pub fn find_truthiness_asserted_argument<'a>(
    call: &'a CallExpression<'a>,
    ctx: &LintContext<'a>,
) -> Option<&'a Expression<'a>> {
    find_asserted_argument(call, ctx)
        .filter(|found| found.asserts && found.ty.is_none())
        .map(|found| found.argument)
}

/// An argument that a function with `x is T` or `asserts x is T` looks at.
pub struct TypeGuardArgument<'a> {
    pub argument: &'a Expression<'a>,
    pub asserts: bool,
    pub ty: P<Type>,
}

pub fn find_type_guard_asserted_argument<'a>(
    call: &'a CallExpression<'a>,
    ctx: &LintContext<'a>,
) -> Option<TypeGuardArgument<'a>> {
    let Asserted { argument, asserts, ty } = find_asserted_argument(call, ctx)?;
    Some(TypeGuardArgument { argument, asserts, ty: ty? })
}

/// Whether the project has `strictNullChecks` on. TypeScript 6 turns it on by itself.
pub fn is_strict_null_checks(types: &TypeServices) -> bool {
    let options = types.program.options();
    options.get_strict_option_value(options.strict_null_checks)
}

/// The report of the rules that need `strictNullChecks`. The original puts it before the first line.
pub fn report_no_strict_null_checks(ctx: &LintContext<'_>) {
    ctx.diagnostic(
        OxcDiagnostic::warn("This rule requires the `strictNullChecks` compiler option to be turned on to function correctly.")
            .with_label(Span::empty(0)),
    );
}

/// Property names that a key of this type can have, or `None` if one of them is not known.
pub fn get_literal_property_names(ty: P<Type>) -> Option<Vec<String>> {
    union_constituents(&ty).iter().map(|part| literal_text(*part)).collect()
}

/// Whether the project has `noUncheckedIndexedAccess` on. It only works with `strictNullChecks`.
pub fn is_no_unchecked_indexed_access(types: &TypeServices) -> bool {
    types.program.options().no_unchecked_indexed_access.is_true() && is_strict_null_checks(types)
}

/// The node of a target such as `a.b` in `a.b++`.
pub fn simple_assignment_target_node<'a>(target: &'a SimpleAssignmentTarget<'a>) -> AstKind<'a> {
    match target {
        SimpleAssignmentTarget::AssignmentTargetIdentifier(it) => AstKind::IdentifierReference(it),
        SimpleAssignmentTarget::TSAsExpression(it) => AstKind::TSAsExpression(it),
        SimpleAssignmentTarget::TSSatisfiesExpression(it) => AstKind::TSSatisfiesExpression(it),
        SimpleAssignmentTarget::TSNonNullExpression(it) => AstKind::TSNonNullExpression(it),
        SimpleAssignmentTarget::TSTypeAssertion(it) => AstKind::TSTypeAssertion(it),
        SimpleAssignmentTarget::ComputedMemberExpression(it) => {
            AstKind::ComputedMemberExpression(it)
        }
        SimpleAssignmentTarget::StaticMemberExpression(it) => AstKind::StaticMemberExpression(it),
        SimpleAssignmentTarget::PrivateFieldExpression(it) => AstKind::PrivateFieldExpression(it),
    }
}

/// Operator and operands of an expression that calculates with numbers or compares their size.
///
/// `+` is not here, because other rules check it, and unary `+` is a conversion that someone asked
/// for.
pub fn get_checked_operands(node: AstKind<'_>) -> Option<(&'static str, Vec<AstKind<'_>>)> {
    fn without_parentheses<'a>(expression: &'a Expression<'a>) -> AstKind<'a> {
        AstKind::from_expression(unparenthesized(expression))
    }
    match node {
        AstKind::BinaryExpression(it) => {
            let operator = it.operator;
            let is_checked = operator.is_arithmetic() && operator != BinaryOperator::Addition
                || operator.is_bitwise()
                || operator.is_compare();
            let operands = vec![without_parentheses(&it.left), without_parentheses(&it.right)];
            is_checked.then(|| (operator.as_str(), operands))
        }
        AstKind::AssignmentExpression(it) => {
            let operator = it.operator;
            let is_checked = operator.is_arithmetic() && operator != AssignmentOperator::Addition
                || operator.is_bitwise();
            let operands = vec![assignment_target_node(&it.left), without_parentheses(&it.right)];
            is_checked.then(|| (operator.as_str(), operands))
        }
        AstKind::UnaryExpression(it) => {
            matches!(it.operator, UnaryOperator::UnaryNegation | UnaryOperator::BitwiseNot)
                .then(|| (it.operator.as_str(), vec![without_parentheses(&it.argument)]))
        }
        AstKind::UpdateExpression(it) => {
            Some((it.operator.as_str(), vec![simple_assignment_target_node(&it.argument)]))
        }
        _ => None,
    }
}

/// Whether running the expression can change something. Getters do not count.
pub fn has_side_effect(expression: &Expression<'_>) -> bool {
    struct FindSideEffect(bool);
    impl<'a> Visit<'a> for FindSideEffect {
        fn visit_function(&mut self, _: &Function<'a>, _: ScopeFlags) {}
        fn visit_arrow_function_expression(&mut self, _: &ArrowFunctionExpression<'a>) {}

        fn visit_assignment_expression(&mut self, _: &AssignmentExpression<'a>) {
            self.0 = true;
        }
        fn visit_await_expression(&mut self, _: &AwaitExpression<'a>) {
            self.0 = true;
        }
        fn visit_call_expression(&mut self, _: &CallExpression<'a>) {
            self.0 = true;
        }
        fn visit_import_expression(&mut self, _: &ImportExpression<'a>) {
            self.0 = true;
        }
        fn visit_new_expression(&mut self, _: &NewExpression<'a>) {
            self.0 = true;
        }
        fn visit_update_expression(&mut self, _: &UpdateExpression<'a>) {
            self.0 = true;
        }
        fn visit_yield_expression(&mut self, _: &YieldExpression<'a>) {
            self.0 = true;
        }
        fn visit_unary_expression(&mut self, it: &UnaryExpression<'a>) {
            if it.operator == UnaryOperator::Delete {
                self.0 = true;
            } else {
                walk::walk_unary_expression(self, it);
            }
        }
    }
    let mut found = FindSideEffect(false);
    found.visit_expression(expression);
    found.0
}

/// Whether code writes to the node or deletes it, also inside of a pattern.
pub fn is_assignee(node: NodeId, ctx: &LintContext<'_>) -> bool {
    let parent = estree_parent_node(node, ctx);
    match parent.kind() {
        AstKind::AssignmentExpression(it) => !is_same_expression(&it.right, node),
        AstKind::AssignmentTargetWithDefault(it) => !is_same_expression(&it.init, node),
        AstKind::ForInStatement(it) => !is_same_expression(&it.right, node),
        AstKind::ForOfStatement(it) => !is_same_expression(&it.right, node),
        // A computed name in a pattern is only read
        AstKind::AssignmentTargetPropertyProperty(it) => {
            property_key_node(&it.name).node_id() != node
        }
        AstKind::UnaryExpression(it) => it.operator == UnaryOperator::Delete,
        AstKind::UpdateExpression(_)
        | AstKind::ArrayAssignmentTarget(_)
        | AstKind::AssignmentTargetRest(_) => true,
        AstKind::ChainExpression(_)
        | AstKind::TSNonNullExpression(_)
        | AstKind::TSAsExpression(_)
        | AstKind::TSTypeAssertion(_)
        | AstKind::TSSatisfiesExpression(_) => is_assignee(parent.id(), ctx),
        _ => false,
    }
}

/// Name of a member as the original compares it. A symbol such as `Symbol.iterator` has one too.
fn member_key<'a>(key: &'a PropertyKey<'a>, ctx: &LintContext<'a>) -> Option<String> {
    get_static_property_name(key, ctx).or_else(|| match static_value(key.as_expression()?, ctx)? {
        Value::Builtin(path) => Some(path.into_owned()),
        _ => None,
    })
}

/// Whether other declarations without a body belong to this function or method.
pub fn has_overload_signatures<'a>(node: AstKind<'a>, ctx: &LintContext<'a>) -> bool {
    fn statements_of(node: AstKind<'_>) -> &[Statement<'_>] {
        match node {
            AstKind::Program(it) => &it.body,
            AstKind::BlockStatement(it) => &it.body,
            AstKind::FunctionBody(it) => &it.statements,
            AstKind::StaticBlock(it) => &it.body,
            AstKind::TSModuleBlock(it) => &it.body,
            _ => &[],
        }
    }
    let is_signature = |it: &Function<'a>| it.r#type == FunctionType::TSDeclareFunction;
    let parent = ctx.nodes().parent_node(node.node_id());
    let function = match node {
        AstKind::MethodDefinition(method) => {
            let AstKind::ClassBody(body) = parent.kind() else { return false };
            let key = member_key(&method.key, ctx);
            return body.body.iter().any(|member| {
                matches!(member, ClassElement::MethodDefinition(it)
                    if it.value.body.is_none()
                        && !it.r#type.is_abstract()
                        && member_key(&it.key, ctx) == key)
            });
        }
        AstKind::Function(it) => it,
        _ => return false,
    };
    let is_same = |it: &Function<'a>| {
        is_signature(it)
            && it.id.as_ref().map(|id| id.name) == function.id.as_ref().map(|id| id.name)
    };
    let around = || statements_of(ctx.nodes().parent_kind(parent.id()));
    match parent.kind() {
        AstKind::ExportDefaultDeclaration(_) => around().iter().any(|statement| {
            matches!(statement, Statement::ExportDefaultDeclaration(it)
                if matches!(&it.declaration, ExportDefaultDeclarationKind::FunctionDeclaration(it) if is_signature(it)))
        }),
        AstKind::ExportDeclaration(_) => around().iter().any(|statement| {
            matches!(statement, Statement::ExportDeclaration(it)
                if matches!(&it.declaration, Declaration::FunctionDeclaration(it) if is_same(it)))
        }),
        _ => statements_of(parent.kind())
            .iter()
            .any(|statement| matches!(statement, Statement::FunctionDeclaration(it) if is_same(it))),
    }
}

/// `services.getContextualType(node)`, the type that the code around an expression expects.
///
/// A method is no expression for TypeScript and has none.
pub fn contextual_type_at(types: &TypeServices, node: P<Node>) -> Option<P<Type>> {
    if !oxc_type_aware::ast::is_expression(node) {
        return None;
    }
    types.checker().get_contextual_type_exported(node, ContextFlags::None)
}

/// Whether a name inside of `span` is not declared in the file.
///
/// A rule calls it for names such as `setTimeout`, which only mean the global function then.
pub fn is_reference_to_global_function(
    name: &str,
    node: NodeId,
    span: Span,
    ctx: &LintContext<'_>,
) -> bool {
    let scopes = ctx.scope_manager();
    let mut scope = Some(scopes.scope_of(node, ctx));
    while let Some(index) = scope {
        let found = scopes.scopes[index]
            .references
            .iter()
            .map(|reference| &scopes.references[*reference])
            .find(|it| it.identifier.name == name && span.contains_inclusive(it.identifier.span));
        if let Some(reference) = found {
            return reference
                .resolved
                .is_none_or(|variable| scopes.variables[variable].defs.is_empty());
        }
        scope = scopes.scopes[index].upper;
    }
    true
}

/// Whether a property name only works in quotes, as in `{ 'a-b': 1 }`.
pub fn requires_quoting(name: &str) -> bool {
    // The original looks at UTF-16 units, so no character beyond them is part of a name
    let is_in_units = |char: char| char <= '\u{ffff}';
    let mut chars = name.chars();
    !chars.next().is_some_and(|first| is_identifier_start(first) && is_in_units(first))
        || !chars.all(|char| is_identifier_part(char) && is_in_units(char))
}

/// `a.localeCompare(b)` for text of a type, which is nearly always ASCII.
///
/// Letters come in the order of the alphabet and only then lower case before upper case. Other
/// characters come after the letters, in the order of their code points.
pub fn locale_compare(a: &str, b: &str) -> Ordering {
    const ORDER: &str =
        "\t\n\u{b}\u{c}\r _-,;:!?.'\"()[]{}@*/\\&#%`^+<=>|~$0123456789abcdefghijklmnopqrstuvwxyz";
    let weights = |text: &str| -> Vec<usize> {
        text.chars()
            // Control characters do not count
            .filter(|char| !char.is_control() || char.is_ascii_whitespace() || *char == '\u{b}')
            .map(|char| {
                let lower = char.to_ascii_lowercase();
                ORDER.find(lower).unwrap_or(ORDER.len() + char as usize)
            })
            .collect()
    };
    let cases =
        |text: &str| -> Vec<bool> { text.chars().map(|char| char.is_ascii_uppercase()).collect() };
    weights(a).cmp(&weights(b)).then_with(|| cases(a).cmp(&cases(b)))
}

/// Whether the member expression reads one of these properties, as in `a.sort` or `a['sort']`.
pub fn is_static_member_access_of_value<'a>(
    member: &'a Expression<'a>,
    names: &[&str],
    ctx: &LintContext<'a>,
) -> bool {
    get_static_member_access_value(member, ctx).is_some_and(|name| names.contains(&name.as_str()))
}

/// `property` of a member expression, without parentheses.
pub fn member_property<'a>(member: &'a Expression<'a>) -> Option<AstKind<'a>> {
    match unparenthesized(member) {
        Expression::StaticMemberExpression(it) => Some(AstKind::IdentifierName(&it.property)),
        Expression::PrivateFieldExpression(it) => Some(AstKind::PrivateIdentifier(&it.field)),
        Expression::ComputedMemberExpression(it) => {
            Some(AstKind::from_expression(unparenthesized(&it.expression)))
        }
        _ => None,
    }
}

/// An argument without parentheses. `...a` stays as it is.
pub fn argument_node<'a>(argument: &'a Argument<'a>) -> AstKind<'a> {
    match argument {
        Argument::SpreadElement(it) => AstKind::SpreadElement(it),
        argument => AstKind::from_expression(unparenthesized(argument.to_expression())),
    }
}

/// `String(new RegExp(pattern))`.
pub fn regex_text(pattern: &str) -> String {
    if pattern.is_empty() {
        return "/(?:)/".to_string();
    }
    let mut text = String::from("/");
    let (mut is_escaped, mut is_in_class) = (false, false);
    for char in pattern.chars() {
        let line_break = match char {
            '\n' => Some("n"),
            '\r' => Some("r"),
            '\u{2028}' => Some("u2028"),
            '\u{2029}' => Some("u2029"),
            _ => None,
        };
        if let Some(name) = line_break {
            if !is_escaped {
                text.push('\\');
            }
            text.push_str(name);
        } else {
            if char == '/' && !is_escaped && !is_in_class {
                text.push('\\');
            }
            text.push(char);
        }
        if !is_escaped && char == '[' {
            is_in_class = true;
        } else if !is_escaped && char == ']' {
            is_in_class = false;
        }
        is_escaped = !is_escaped && char == '\\';
    }
    text.push('/');
    text
}

/// `getNameFromMember(member).name`: the text that tells whether two members have the same name.
pub fn name_from_member(key: &PropertyKey<'_>, ctx: &LintContext<'_>) -> String {
    let quoted = |name: String| if requires_quoting(&name) { format!("\"{name}\"") } else { name };
    match key {
        PropertyKey::StaticIdentifier(it) => it.name.to_string(),
        PropertyKey::PrivateIdentifier(it) => format!("#{}", it.name),
        key => match unparenthesized(key.to_expression()) {
            Expression::Identifier(it) => it.name.to_string(),
            Expression::StringLiteral(it) => quoted(it.value.display().to_string()),
            Expression::NumericLiteral(it) => quoted(it.value.to_js_string()),
            Expression::BigIntLiteral(it) => quoted(it.value.to_string()),
            expression => {
                let text = ctx.source_range(expression.span()).to_string();
                if expression.is_literal() && !matches!(expression, Expression::TemplateLiteral(_))
                {
                    quoted(text)
                } else {
                    text
                }
            }
        },
    }
}

/// Values after `return`, without those of functions inside, and whether a `return` has none.
pub fn returned_expressions<'a>(
    function: &oxc_semantic::AstNode<'a>,
    ctx: &LintContext<'a>,
) -> (Vec<&'a Expression<'a>>, bool) {
    let mut found = vec![];
    let mut has_empty = false;
    let end = function.kind().span().end;
    // Nodes are in the order of the code, so all parts of the function come right after it
    let parts = ctx.nodes().iter().skip(function.id().index() + 1);
    for node in parts.take_while(|node| node.kind().span().start < end) {
        let AstKind::ReturnStatement(it) = node.kind() else { continue };
        let owner = get_parent_function_node(node.id(), ctx);
        if owner.is_none_or(|owner| owner.kind().node_id() != function.id()) {
            continue;
        }
        match &it.argument {
            Some(argument) => found.push(unparenthesized(argument)),
            None => has_empty = true,
        }
    }
    (found, has_empty)
}

/// The part of a regular expression that fixes the place of the text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Anchor {
    None,
    /// `^` at the start.
    Start,
    /// `$` at the end.
    End,
}

/// The only text that the regular expression matches, without the anchor.
pub fn plain_regex_text(pattern: &str, flags: &str, anchor: Anchor) -> Option<String> {
    let allocator = Allocator::default();
    let parser = LiteralParser::new(&allocator, pattern, Some(flags), Options::default());
    let parsed = parser.parse().ok()?;
    let [alternative] = parsed.body.body.as_slice() else { return None };
    let terms = match (anchor, alternative.body.as_slice()) {
        (Anchor::Start, [_, terms @ ..]) | (Anchor::End, [terms @ .., _]) => terms,
        (_, terms) => terms,
    };
    let mut units: Vec<u16> = vec![];
    for term in terms {
        let Term::Character(character) = term else { return None };
        // Without the `u` flag, each half of a surrogate pair is a character
        match char::from_u32(character.value) {
            Some(char) => units.extend_from_slice(char.encode_utf16(&mut [0; 2])),
            None => units.push(u16::try_from(character.value).ok()?),
        }
    }
    Some(String::from_utf16_lossy(&units))
}

/// Whether two pieces of code are the same apart from spaces and comments.
pub fn is_same_tokens(a: Span, b: Span, ctx: &LintContext<'_>) -> bool {
    let source = ctx.source_code();
    let (a, b) = (source.tokens_in(a), source.tokens_in(b));
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| source.value(a) == source.value(b))
}

/// Whether an expression can stand before `.` without parentheses, as rules of the original decide.
pub fn is_simple_receiver(node: AstKind<'_>) -> bool {
    matches!(
        node,
        AstKind::StringLiteral(_)
            | AstKind::NumericLiteral(_)
            | AstKind::BigIntLiteral(_)
            | AstKind::BooleanLiteral(_)
            | AstKind::NullLiteral(_)
            | AstKind::RegExpLiteral(_)
            | AstKind::TemplateLiteral(_)
            | AstKind::IdentifierReference(_)
            | AstKind::StaticMemberExpression(_)
            | AstKind::ComputedMemberExpression(_)
            | AstKind::PrivateFieldExpression(_)
            | AstKind::CallExpression(_)
    )
}

/// The parent, if the node passes its value on to it: a side of `&&`, `||` or `??`, a branch of a
/// ternary, or the end of a sequence.
pub fn passes_value_to_parent(node: NodeId, parent: AstKind<'_>) -> bool {
    match parent {
        AstKind::LogicalExpression(_) => true,
        AstKind::ConditionalExpression(it) => !is_same_expression(&it.test, node),
        AstKind::SequenceExpression(it) => {
            it.expressions.last().is_some_and(|last| is_same_expression(last, node))
        }
        _ => false,
    }
}

pub fn is_conditional_test(node: NodeId, ctx: &LintContext<'_>) -> bool {
    let parent = estree_parent_node(node, ctx);
    if passes_value_to_parent(node, parent.kind()) {
        return is_conditional_test(parent.id(), ctx);
    }
    match parent.kind() {
        AstKind::UnaryExpression(it) => {
            it.operator == UnaryOperator::LogicalNot && is_conditional_test(parent.id(), ctx)
        }
        AstKind::ConditionalExpression(_) => true,
        AstKind::DoWhileStatement(it) => is_same_expression(&it.test, node),
        AstKind::IfStatement(it) => is_same_expression(&it.test, node),
        AstKind::WhileStatement(it) => is_same_expression(&it.test, node),
        AstKind::ForStatement(it) => {
            it.test.as_ref().is_some_and(|test| is_same_expression(test, node))
        }
        _ => false,
    }
}

/// What has to go together with one part of a union or intersection type.
pub struct TypeConstituentTokens<'c> {
    pub operator_before: Option<&'c Token>,
    /// Only set if there is no operator before the part.
    pub operator_after: Option<&'c Token>,
    /// Parentheses around the part, from the outer to the inner one.
    pub brackets_before: Vec<&'c Token>,
    pub brackets_after: Vec<&'c Token>,
    /// Where the outer parentheses start and end, or the part itself.
    pub start: u32,
    pub end: u32,
}

impl TypeConstituentTokens<'_> {
    pub fn outer_start(&self) -> u32 {
        self.operator_before.map_or(self.start, |token| token.start())
    }

    pub fn outer_end(&self) -> u32 {
        self.operator_after.map_or(self.end, |token| token.end())
    }
}

/// `getTypeConstituentTokens(sourceCode, constituent)`.
///
/// @param `parent` - The whole union or intersection.
/// @returns `None` if the part has no operator next to it.
pub fn type_constituent_tokens<'c>(
    source: &SourceCode<'c>,
    constituent: Span,
    parent: Span,
) -> Option<TypeConstituentTokens<'c>> {
    let is_operator = |token: &&Token| matches!(source.value(token), "|" | "&");
    let before = source.tokens_in(Span::new(parent.start, constituent.start));
    let (operator_before, operator_after, brackets_before, brackets_after);
    if let Some(index) = before.iter().rposition(|token| is_operator(&token)) {
        operator_before = before.get(index);
        operator_after = None;
        brackets_before = before[index + 1..].iter().collect::<Vec<_>>();
        let mut brackets = vec![];
        let mut end = constituent.end;
        for _ in 0..brackets_before.len() {
            let token = source.token_after(end)?;
            end = token.end();
            brackets.push(token);
        }
        brackets_after = brackets;
    } else {
        let after = source.tokens_in(Span::new(constituent.end, parent.end));
        let index = after.iter().position(|token| is_operator(&token))?;
        operator_before = None;
        operator_after = after.get(index);
        brackets_after = after[..index].iter().collect::<Vec<_>>();
        let mut brackets = vec![];
        let mut start = constituent.start;
        for _ in 0..brackets_after.len() {
            let token = source.token_before(start)?;
            start = token.start();
            brackets.insert(0, token);
        }
        brackets_before = brackets;
    }
    Some(TypeConstituentTokens {
        start: brackets_before.first().map_or(constituent.start, |token| token.start()),
        end: brackets_after.last().map_or(constituent.end, |token| token.end()),
        operator_before,
        operator_after,
        brackets_before,
        brackets_after,
    })
}

/// `a, b and c`.
pub fn format_word_list(words: &[String]) -> String {
    match words {
        [] => String::new(),
        [word] => word.clone(),
        [words @ .., last] => format!("{} and {last}", words.join(", ")),
    }
}

/// A type of TypeScript without the parentheses that ESTree does not have.
pub fn without_type_parentheses(mut node: P<Node>) -> P<Node> {
    while node.kind() == oxc_type_aware::ast::Kind::ParenthesizedType {
        let Some(inner) = node.type_node() else { break };
        node = inner;
    }
    node
}

/// [`contextual_type_at`] for an expression.
pub fn contextual_type<'a>(
    types: &TypeServices,
    expression: &'a Expression<'a>,
) -> Option<P<Type>> {
    contextual_type_at(types, types.ts_expression(expression))
}
