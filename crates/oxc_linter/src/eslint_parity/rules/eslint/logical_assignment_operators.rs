use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{
        AssignmentExpression, AssignmentTarget, Expression, IfStatement, LogicalExpression,
        MemberExpression, Statement,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Token;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};
use oxc_syntax::operator::{AssignmentOperator, BinaryOperator, LogicalOperator, UnaryOperator};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        eslint_a::{
            is_start_of_expression_statement, needs_preceding_semicolon, precedence_of,
            static_member_name,
        },
        eslint_blocks::is_parenthesised,
        estree_nodes::parent,
        scope_manager::ScopeManager,
    },
    fixer::{RuleFix, RuleFixer},
    rule::{Rule, TupleRuleConfig},
};

#[derive(Debug, Default, Clone)]
pub struct LogicalAssignmentOperators(Box<Config>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default)]
struct Config(Option<Mode>, Option<Options>);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Mode {
    /// Use `||=`, `&&=` and `??=` where possible.
    #[default]
    Always,
    /// Do not use them.
    Never,
}

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct Options {
    /// Also reports `if` statements that only assign.
    enforce_for_if_statements: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires or disallows the operators `||=`, `&&=` and `??=`.
    ///
    /// ### Why is this bad?
    ///
    /// The short form names the variable once, so the two sides cannot drift apart.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule with the default `"always"` option:
    /// ```js
    /// a = a || b;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// a ||= b;
    /// ```
    LogicalAssignmentOperators,
    eslint,
    style,
    tokens,
    fix = fix_suggestion,
    config = Config,
    version = "1.100.0",
    short_description = "Require or disallow logical assignment operator shorthand.",
);

/// Either side of a comparison, as far as `astUtils.isSameReference` tells them apart.
#[derive(Clone, Copy)]
enum Side<'e, 'a> {
    Name(&'e str),
    Member(&'e MemberExpression<'a>),
    Expression(&'e Expression<'a>),
    /// A TypeScript node or a pattern, which never counts as the same.
    Other,
}

impl<'e, 'a> Side<'e, 'a> {
    /// The side that an expression is.
    fn of(expression: &'e Expression<'a>) -> Self {
        let expression = expression.without_parentheses();
        match expression {
            Expression::Identifier(id) => Self::Name(id.name.as_str()),
            // An optional chain is the same reference as a plain one
            Expression::ChainExpression(chain) => {
                chain.expression.as_member_expression().map_or(Self::Other, Self::Member)
            }
            expression => {
                expression.as_member_expression().map_or(Self::Expression(expression), Self::Member)
            }
        }
    }

    /// The side that the left of an assignment is.
    fn of_target(target: &'e AssignmentTarget<'a>) -> Self {
        match target {
            AssignmentTarget::AssignmentTargetIdentifier(id) => Self::Name(id.name.as_str()),
            target => target.as_member_expression().map_or(Self::Other, Self::Member),
        }
    }
}

/// Whether both sides surely read the same value, `astUtils.isSameReference`.
fn is_same_reference(left: Side, right: Side) -> bool {
    match (left, right) {
        (Side::Name(left), Side::Name(right)) => left == right,
        (Side::Member(left), Side::Member(right)) => is_same_member(left, right),
        (Side::Expression(left), Side::Expression(right)) => is_same_value(left, right),
        _ => false,
    }
}

/// [`is_same_reference`] for two member expressions, where `a.b` equals `a["b"]`.
fn is_same_member(left: &MemberExpression, right: &MemberExpression) -> bool {
    let is_same_object = || is_same_reference(Side::of(left.object()), Side::of(right.object()));
    if let Some(name) = static_member_name(left) {
        return is_same_object() && static_member_name(right) == Some(name);
    }
    match (left, right) {
        (
            MemberExpression::ComputedMemberExpression(left),
            MemberExpression::ComputedMemberExpression(right),
        ) => {
            is_same_object()
                && is_same_reference(Side::of(&left.expression), Side::of(&right.expression))
        }
        (
            MemberExpression::PrivateFieldExpression(left),
            MemberExpression::PrivateFieldExpression(right),
        ) => is_same_object() && left.field.name == right.field.name,
        _ => false,
    }
}

/// `this`, `super` and literals.
fn is_same_value(left: &Expression, right: &Expression) -> bool {
    match (left, right) {
        (Expression::ThisExpression(_), Expression::ThisExpression(_))
        | (Expression::Super(_), Expression::Super(_))
        | (Expression::NullLiteral(_), Expression::NullLiteral(_)) => true,
        (Expression::StringLiteral(left), Expression::StringLiteral(right)) => {
            left.value == right.value
        }
        #[expect(clippy::float_cmp, reason = "this is JavaScript `===`")]
        (Expression::NumericLiteral(left), Expression::NumericLiteral(right)) => {
            left.value == right.value
        }
        (Expression::BooleanLiteral(left), Expression::BooleanLiteral(right)) => {
            left.value == right.value
        }
        (Expression::BigIntLiteral(left), Expression::BigIntLiteral(right)) => {
            left.value == right.value
        }
        (Expression::RegExpLiteral(left), Expression::RegExpLiteral(right)) => {
            left.regex.to_string() == right.regex.to_string()
        }
        _ => false,
    }
}

/// Whether the expression can be the target of an assignment.
fn is_reference(expression: &Expression) -> bool {
    match expression.without_parentheses() {
        Expression::Identifier(id) => id.name != "undefined",
        expression => expression.is_member_expression(),
    }
}

/// The token between two sides that spells the operator.
fn operator_span(start: u32, end: u32, operator: &str, ctx: &LintContext) -> Option<Span> {
    let source_code = ctx.source_code();
    source_code
        .tokens_in(Span::new(start, end))
        .iter()
        .find(|token| source_code.value(token) == operator)
        .map(Token::span)
}

struct Checker<'c, 'a> {
    ctx: &'c LintContext<'a>,
    is_strict: bool,
}

impl<'a> Checker<'_, 'a> {
    /// Whether the name reads a global that no code declares, seen from the node.
    fn is_global(&self, node: NodeId, id: &oxc_ast::ast::IdentifierReference) -> bool {
        let scopes = self.ctx.scope_manager();
        // The original only looks at the references of the scope around the node
        let scope = scopes.scope_of(node, self.ctx);
        scopes.scopes[scope].references.iter().any(|reference| {
            let reference = &scopes.references[*reference];
            reference.identifier.node == id.node_id()
                && reference.resolved.is_some_and(|variable| {
                    let variable = &scopes.variables[variable];
                    variable.scope == ScopeManager::GLOBAL && variable.defs.is_empty()
                })
        })
    }

    /// Whether the node is `undefined` or `void 0`.
    fn is_undefined(&self, node: NodeId, expression: &Expression<'a>) -> bool {
        match expression.without_parentheses() {
            Expression::Identifier(id) => id.name == "undefined" && self.is_global(node, id),
            Expression::UnaryExpression(unary) => {
                unary.operator == UnaryOperator::Void
                    && matches!(
                        unary.argument.without_parentheses(),
                        Expression::NumericLiteral(literal) if literal.value == 0.0
                    )
            }
            _ => false,
        }
    }

    /// Whether the node is `null` or `undefined`.
    fn is_nullish(&self, node: NodeId, expression: &Expression<'a>) -> bool {
        matches!(expression.without_parentheses(), Expression::NullLiteral(_))
            || self.is_undefined(node, expression)
    }

    /// The reference that a condition asks about, and the operator that asks the same.
    fn existence<'e>(
        &self,
        node: NodeId,
        expression: &'e Expression<'a>,
    ) -> Option<(&'e Expression<'a>, LogicalOperator)> {
        let expression = expression.without_parentheses();
        let negated = match expression {
            Expression::UnaryExpression(unary) if unary.operator == UnaryOperator::LogicalNot => {
                Some(unary.argument.without_parentheses())
            }
            _ => None,
        };
        let base = negated.unwrap_or(expression);
        let operator = if negated.is_some() { LogicalOperator::Or } else { LogicalOperator::And };
        if is_reference(base) {
            return Some((base, operator));
        }
        if let Expression::UnaryExpression(unary) = base
            && unary.operator == UnaryOperator::LogicalNot
            && is_reference(&unary.argument)
        {
            return Some((&unary.argument, LogicalOperator::And));
        }
        // `Boolean(a)`
        if let Expression::CallExpression(call) = base
            && let Expression::Identifier(callee) = call.callee.without_parentheses()
            && callee.name == "Boolean"
            && let [argument] = call.arguments.as_slice()
            && let Some(argument) = argument.as_expression()
            && is_reference(argument)
            && self.is_global(node, callee)
        {
            return Some((argument, operator));
        }
        self.nullish_check(node, expression).map(|reference| (reference, LogicalOperator::Coalesce))
    }

    /// The reference in `a == null`, or in `a === null || a === undefined`.
    fn nullish_check<'e>(
        &self,
        node: NodeId,
        expression: &'e Expression<'a>,
    ) -> Option<&'e Expression<'a>> {
        // The side that is a reference comes first
        let split = |expression: &'e Expression<'a>, wanted: BinaryOperator| {
            let Expression::BinaryExpression(binary) = expression.without_parentheses() else {
                return None;
            };
            if binary.operator != wanted {
                return None;
            }
            Some(if is_reference(&binary.left) {
                (&binary.left, &binary.right)
            } else {
                (&binary.right, &binary.left)
            })
        };
        if let Some((reference, nullish)) = split(expression, BinaryOperator::Equality) {
            return (is_reference(reference) && self.is_nullish(node, nullish))
                .then_some(reference);
        }
        let Expression::LogicalExpression(logical) = expression else { return None };
        if logical.operator != LogicalOperator::Or {
            return None;
        }
        let (first, first_nullish) = split(&logical.left, BinaryOperator::StrictEquality)?;
        let (second, second_nullish) = split(&logical.right, BinaryOperator::StrictEquality)?;
        let is_null = |expression: &Expression| {
            matches!(expression.without_parentheses(), Expression::NullLiteral(_))
        };
        let is_both = (is_null(first_nullish) && self.is_undefined(node, second_nullish))
            || (self.is_undefined(node, first_nullish) && is_null(second_nullish));
        (is_same_reference(Side::of(first), Side::of(second)) && is_both).then_some(first)
    }

    /// Whether the node sits in the body of a `with`, where a name can be a property.
    fn is_in_with(&self, node: NodeId) -> bool {
        let nodes = self.ctx.nodes();
        let mut child = node;
        for around in nodes.ancestors(node) {
            if let AstKind::WithStatement(statement) = around.kind()
                && statement.body.node_id() == child
            {
                return true;
            }
            child = around.id();
        }
        false
    }

    /// Whether reading the name twice and once cannot differ.
    fn cannot_be_getter(&self, node: NodeId, side: Side) -> bool {
        matches!(side, Side::Name(_)) && (self.is_strict || !self.is_in_with(node))
    }

    /// Whether only one property is read on the way to the value.
    fn accesses_single_property(&self, node: NodeId, side: Side) -> bool {
        if !self.is_strict && self.is_in_with(node) {
            return matches!(side, Side::Name(_));
        }
        let Side::Member(member) = side else { return false };
        matches!(
            member.object().without_parentheses(),
            Expression::Identifier(_) | Expression::Super(_) | Expression::ThisExpression(_)
        ) && match member {
            MemberExpression::ComputedMemberExpression(member) => !matches!(
                member.expression.without_parentheses(),
                expression if expression.is_member_expression()
                    || matches!(expression, Expression::ChainExpression(_))
            ),
            _ => true,
        }
    }

    /// Reports with a fix if it is safe, and else with a suggestion.
    fn report(
        &self,
        message: String,
        suggestion: String,
        span: Span,
        is_safe: bool,
        fix: impl FnOnce(RuleFixer<'_, 'a>) -> Option<RuleFix>,
    ) {
        let diagnostic = OxcDiagnostic::warn(message).with_label(span);
        let kind = if is_safe { FixKind::SafeFix } else { FixKind::Suggestion };
        let fix = fix(RuleFixer::new(kind, self.ctx)).map(|fix| fix.with_message(suggestion));
        match fix {
            Some(fix) => self.ctx.diagnostic_with_suggestions(diagnostic, [fix]),
            None => self.ctx.diagnostic(diagnostic),
        }
    }

    /// `a ||= b`, which `"never"` reports.
    fn check_never(&self, node: &AstNode<'a>, assignment: &AssignmentExpression<'a>) {
        let operator = match assignment.operator {
            AssignmentOperator::LogicalOr => LogicalOperator::Or,
            AssignmentOperator::LogicalAnd => LogicalOperator::And,
            AssignmentOperator::LogicalNullish => LogicalOperator::Coalesce,
            _ => return,
        };
        let left = Side::of_target(&assignment.left);
        self.report(
            format!(
                "Unexpected logical operator assignment ({}) shorthand.",
                assignment.operator.as_str()
            ),
            "Separate the logical assignment into an assignment with a logical operator."
                .to_string(),
            assignment.span,
            self.cannot_be_getter(node.id(), left),
            |fixer| {
                let source_code = self.ctx.source_code();
                if !source_code.comments_in(assignment.span).is_empty() {
                    return None;
                }
                let right = &assignment.right;
                let token = operator_span(
                    assignment.left.span().end,
                    right.span().start,
                    assignment.operator.as_str(),
                    self.ctx,
                )?;
                let fixer = fixer.for_multifix();
                let mut fix = fixer.new_fix_with_capacity(4);
                let text = self.ctx.source_range(assignment.left.span());
                fix.push(fixer.replace(token, format!("= {text} {}", operator.as_str())));
                let inner = right.without_parentheses();
                let needs = precedence_of(AstKind::from_expression(inner))
                    <= logical_precedence(operator)
                    || (operator == LogicalOperator::Coalesce
                        && matches!(inner, Expression::LogicalExpression(_)));
                if needs && !is_parenthesised(&source_code, inner.span()) {
                    fix.push(fixer.insert_text_before_range(inner.span(), "("));
                    fix.push(fixer.insert_text_after_range(inner.span(), ")"));
                }
                Some(fix)
            },
        );
    }

    /// `a = a || b`
    fn check_assignment(&self, node: &AstNode<'a>, assignment: &AssignmentExpression<'a>) {
        if assignment.operator != AssignmentOperator::Assign {
            return;
        }
        let Expression::LogicalExpression(right) = assignment.right.without_parentheses() else {
            return;
        };
        // The leftmost operand of the chain of one operator, and the expression that holds it
        let source_code = self.ctx.source_code();
        let mut holder: &LogicalExpression = right;
        while let Expression::LogicalExpression(inner) = holder.left.without_parentheses()
            && inner.operator == right.operator
        {
            if is_parenthesised(&source_code, inner.span) {
                return;
            }
            holder = inner;
        }
        let left = Side::of_target(&assignment.left);
        if !is_same_reference(left, Side::of(&holder.left)) {
            return;
        }
        let operator = format!("{}=", right.operator.as_str());
        self.report(
            format!("Assignment (=) can be replaced with operator assignment ({operator})."),
            format!("Convert this assignment to use the operator {operator}."),
            assignment.span,
            self.cannot_be_getter(node.id(), left),
            |fixer| {
                if !source_code.comments_in(assignment.span).is_empty() {
                    return None;
                }
                let equals = operator_span(
                    assignment.left.span().end,
                    assignment.right.span().start,
                    "=",
                    self.ctx,
                )?;
                let logical = operator_span(
                    holder.left.span().end,
                    holder.right.span().start,
                    holder.operator.as_str(),
                    self.ctx,
                )?;
                let first = source_code.token_after(logical.end)?;
                let fixer = fixer.for_multifix();
                let mut fix = fixer.new_fix_with_capacity(2);
                fix.push(fixer.insert_text_before_range(equals, right.operator.as_str()));
                fix.push(fixer.delete_range(Span::new(holder.span.start, first.start())));
                Some(fix)
            },
        );
    }

    /// `a || (a = b)`
    fn check_logical(&self, node: &AstNode<'a>, logical: &LogicalExpression<'a>) {
        let Expression::AssignmentExpression(assignment) = logical.right.without_parentheses()
        else {
            return;
        };
        if assignment.operator != AssignmentOperator::Assign
            || !is_reference(&logical.left)
            || !is_same_reference(Side::of(&logical.left), Side::of_target(&assignment.left))
        {
            return;
        }
        let left = Side::of(&logical.left);
        let is_safe = self.cannot_be_getter(node.id(), left)
            || self.accesses_single_property(node.id(), left);
        let operator = format!("{}=", logical.operator.as_str());
        self.report(
            format!("Logical expression can be replaced with an assignment ({operator})."),
            format!(
                "Replace this logical expression with an assignment with the operator {operator}."
            ),
            logical.span,
            is_safe,
            |fixer| {
                let source_code = self.ctx.source_code();
                if !source_code.comments_in(logical.span).is_empty() {
                    return None;
                }
                let around = parent(node.id(), self.ctx).kind();
                let around_precedence = precedence_of(around);
                let needs = !matches!(around, AstKind::ExpressionStatement(_))
                    && (around_precedence == -1 || 1 < around_precedence);
                let adds = needs && !is_parenthesised(&source_code, logical.span);
                let opens = source_code
                    .first_token(assignment.span)
                    .is_some_and(|token| source_code.value(token) == "(");
                let token = operator_span(
                    assignment.left.span().end,
                    assignment.right.span().start,
                    "=",
                    self.ctx,
                )?;
                let fixer = fixer.for_multifix();
                let mut fix = fixer.new_fix_with_capacity(6);
                let mut before = String::new();
                if (adds || opens)
                    && is_start_of_expression_statement(node, self.ctx)
                    && needs_preceding_semicolon(logical.span, self.ctx)
                {
                    before.push(';');
                }
                if adds {
                    before.push('(');
                }
                // Everything in front of the assignment goes, and comes back as the prefix
                fix.push(
                    fixer.replace(Span::new(logical.span.start, assignment.span.start), before),
                );
                let close = if adds { ")" } else { "" };
                fix.push(fixer.replace(Span::new(assignment.span.end, logical.span.end), close));
                fix.push(fixer.insert_text_before_range(token, logical.operator.as_str()));
                Some(fix)
            },
        );
    }

    /// `if (a) a = b;`
    fn check_if(&self, node: &AstNode<'a>, statement: &IfStatement<'a>) {
        if statement.alternate.is_some() {
            return;
        }
        let block = match &statement.consequent {
            Statement::BlockStatement(block) => Some(block),
            _ => None,
        };
        let body = match block {
            Some(block) => match block.body.as_slice() {
                [only] => only,
                _ => return,
            },
            None => &statement.consequent,
        };
        let Statement::ExpressionStatement(expression) = body else { return };
        let Expression::AssignmentExpression(assignment) =
            expression.expression.without_parentheses()
        else {
            return;
        };
        if assignment.operator != AssignmentOperator::Assign {
            return;
        }
        let Some((reference, logical)) = self.existence(node.id(), &statement.test) else { return };
        let reference = Side::of(reference);
        if !is_same_reference(reference, Side::of_target(&assignment.left)) {
            return;
        }
        let is_safe = self.cannot_be_getter(node.id(), reference)
            || (!matches!(statement.test.without_parentheses(), Expression::LogicalExpression(_))
                && self.accesses_single_property(node.id(), reference));
        let operator = format!("{}=", logical.as_str());
        self.report(
            format!(
                "'if' statement can be replaced with a logical operator assignment with operator \
                 {operator}."
            ),
            format!(
                "Replace this 'if' statement with a logical assignment with operator {operator}."
            ),
            statement.span,
            is_safe,
            |fixer| {
                let source_code = self.ctx.source_code();
                if !source_code.comments_in(statement.span).is_empty() {
                    return None;
                }
                let body = body.span();
                let first = source_code.first_token(body)?;
                // Without braces around, the code before could run into the assignment
                if let Some(previous) = source_code.token_before(statement.span.start)
                    && !matches!(source_code.value(previous), ";" | "{")
                    && !source_code.value(first).starts_with(|first: char| {
                        first.is_alphabetic() || matches!(first, '_' | '$' | '\\')
                    })
                {
                    return None;
                }
                let token = operator_span(
                    assignment.left.span().end,
                    assignment.right.span().start,
                    "=",
                    self.ctx,
                )?;
                let fixer = fixer.for_multifix();
                let mut fix = fixer.new_fix_with_capacity(4);
                fix.push(fixer.delete_range(Span::new(statement.span.start, body.start)));
                fix.push(fixer.insert_text_before_range(token, logical.as_str()));
                let needs_semicolon = block.is_some()
                    && source_code
                        .token_after(assignment.span.end)
                        .is_some_and(|next| source_code.value(next) != ";");
                let end = if needs_semicolon { ";" } else { "" };
                if body.end < statement.span.end || needs_semicolon {
                    fix.push(fixer.replace(Span::new(body.end, statement.span.end), end));
                }
                Some(fix)
            },
        );
    }
}

/// How tightly `||`, `??` and `&&` bind, on the scale of [`precedence_of`].
fn logical_precedence(operator: LogicalOperator) -> i8 {
    if operator == LogicalOperator::And { 5 } else { 4 }
}

impl Rule for LogicalAssignmentOperators {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<TupleRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run_once(&self, ctx: &LintContext) {
        let Config(mode, options) = &*self.0;
        let never = *mode == Some(Mode::Never);
        let checks_if =
            !never && options.as_ref().is_some_and(|options| options.enforce_for_if_statements);
        let mut checker = None;
        for node in ctx.nodes() {
            if !matches!(
                node.kind(),
                AstKind::AssignmentExpression(_)
                    | AstKind::LogicalExpression(_)
                    | AstKind::IfStatement(_)
            ) {
                continue;
            }
            // Strictness comes from the scopes, which only files with such a node need
            let checker = checker.get_or_insert_with(|| Checker {
                ctx,
                is_strict: ctx.scope_manager().global_scope().is_strict,
            });
            match node.kind() {
                AstKind::AssignmentExpression(assignment) if never => {
                    checker.check_never(node, assignment);
                }
                AstKind::AssignmentExpression(assignment) => {
                    checker.check_assignment(node, assignment);
                }
                AstKind::LogicalExpression(logical) if !never => {
                    checker.check_logical(node, logical);
                }
                AstKind::IfStatement(statement) if checks_if => checker.check_if(node, statement),
                _ => {}
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<LogicalAssignmentOperators>();
}
