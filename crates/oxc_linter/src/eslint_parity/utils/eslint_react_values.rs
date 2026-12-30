//! Where values come from and what code assigns, for the rules of `@eslint-react/eslint-plugin` that
//! follow a value through a file.
//!
//! These are parts of the packages `var` and `ast` of the plugin. Unlike `eslint_react.rs`, names go
//! through `ctx.scope_manager()`, which has the same scopes as ESLint.

use oxc_ast::{
    AstKind,
    ast::{
        ArrayAssignmentTargetElement, ArrowFunctionBody, ArrowFunctionExpression, AssignmentTarget,
        AssignmentTargetMaybeDefault, AssignmentTargetProperty, Expression, Function, Statement,
        TryStatement,
    },
};
use oxc_ast_visit::Visit;
use oxc_span::GetSpan;
use oxc_syntax::scope::ScopeFlags;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        eslint_react::{
            ancestors, enclosing_function, expression_kind, identifier_name, is_function,
            is_same_node, unwrap,
        },
        scope_manager::{Definition, DefinitionKind, Variable, VariableIndex},
    },
};

/// Finds the variable that a name means where a node stands. Same as `findVariable`.
pub fn find_variable<'a, 'c>(
    name: &str,
    node: AstKind<'a>,
    ctx: &'c LintContext<'a>,
) -> Option<&'c Variable<'a>> {
    variable_index(name, node, ctx).map(|index| &ctx.scope_manager().variables[index])
}

/// [`find_variable`] for code that compares variables or keeps them in a map.
pub fn variable_index<'a>(
    name: &str,
    node: AstKind<'a>,
    ctx: &LintContext<'a>,
) -> Option<VariableIndex> {
    let scopes = ctx.scope_manager();
    scopes.variable_by_name(scopes.scope_of(node.node_id(), ctx), name)
}

/// The closest node that a variable gets its value from. Same as `projectBinding(.., "origin")`.
pub fn origin_of<'a>(definition: &Definition, ctx: &LintContext<'a>) -> Option<AstKind<'a>> {
    let node = ctx.nodes().kind(definition.node);
    match definition.kind {
        DefinitionKind::FunctionName
        | DefinitionKind::ClassName
        | DefinitionKind::TsEnumName
        | DefinitionKind::ImportBinding => Some(node),
        DefinitionKind::Variable => initializer(node).map(expression_kind),
        DefinitionKind::Parameter => is_function(node).then_some(node),
        DefinitionKind::TsEnumMember => match node {
            AstKind::TSEnumMember(member) => member.initializer.as_ref().map(expression_kind),
            _ => None,
        },
        DefinitionKind::CatchClause | DefinitionKind::Type | DefinitionKind::TsModuleName => None,
    }
}

/// The first value of a declarator, if a node is one.
pub fn initializer(node: AstKind<'_>) -> Option<&Expression<'_>> {
    match node {
        AstKind::VariableDeclarator(declarator) => declarator.init.as_ref(),
        _ => None,
    }
}

/// Origin of the first definition of the variable that an identifier means. Same as `resolveOrigin`.
pub fn resolve_origin<'a>(node: AstKind<'a>, ctx: &LintContext<'a>) -> Option<AstKind<'a>> {
    let variable = find_variable(identifier_name(node)?, node, ctx)?;
    origin_of(variable.defs.first()?, ctx)
}

/// Follows an identifier from variable to variable until something else stands there.
///
/// Same as `resolveOriginChain`.
pub fn resolve_origin_chain<'a>(node: AstKind<'a>, ctx: &LintContext<'a>) -> Option<AstKind<'a>> {
    let mut seen = Vec::new();
    let mut current = node;
    // The original gives up after 32 steps
    for _ in 0..32 {
        if identifier_name(current).is_none() {
            return Some(current);
        }
        if seen.contains(&current.node_id()) {
            return None;
        }
        seen.push(current.node_id());
        current = unwrap(resolve_origin(current, ctx)?);
    }
    identifier_name(current).is_none().then_some(current)
}

/// The function of this file that an expression means, directly or by a name.
///
/// Same as `resolveToFunction` in `globals` and `resolveToFunctionNode` in `immutability`.
pub fn resolve_to_function<'a>(node: AstKind<'a>, ctx: &LintContext<'a>) -> Option<AstKind<'a>> {
    let node = unwrap(node);
    if is_function(node) {
        return Some(node);
    }
    identifier_name(node)?;
    resolve_origin_chain(node, ctx).map(unwrap).filter(|origin| is_function(*origin))
}

/// Whether a node reads or writes a member, as in `a.b`, `a[b]` and `a.#b`.
pub fn is_member(node: AstKind<'_>) -> bool {
    matches!(
        node,
        AstKind::StaticMemberExpression(_)
            | AstKind::ComputedMemberExpression(_)
            | AstKind::PrivateFieldExpression(_)
    )
}

/// Name of the member that `a.b` reads, and also `b` in `a[b]`.
///
/// The original often asks for `node.property` to be an identifier without a look at the brackets.
pub fn member_property(node: AstKind<'_>) -> Option<&str> {
    match node {
        AstKind::StaticMemberExpression(member) => Some(member.property.name.as_str()),
        AstKind::ComputedMemberExpression(member) => {
            identifier_name(expression_kind(&member.expression))
        }
        _ => None,
    }
}

/// The names and members that a node writes: an assignment, or a loop without a declaration.
///
/// Uses `resolveAssignmentTargets` like the visitors of the original.
pub fn written_targets<'a>(node: AstKind<'a>, ctx: &LintContext<'a>) -> Vec<AstKind<'a>> {
    let target = match node {
        AstKind::AssignmentExpression(assignment) => Some(&assignment.left),
        AstKind::ForInStatement(statement) => statement.left.as_assignment_target(),
        AstKind::ForOfStatement(statement) => statement.left.as_assignment_target(),
        _ => None,
    };
    let mut targets = Vec::new();
    if let Some(target) = target {
        collect_targets(target, &mut targets, ctx);
    }
    targets
}

fn collect_targets<'a>(
    target: &'a AssignmentTarget<'a>,
    targets: &mut Vec<AstKind<'a>>,
    ctx: &LintContext<'a>,
) {
    match target {
        AssignmentTarget::ArrayAssignmentTarget(pattern) => {
            for element in &pattern.elements {
                if let ArrayAssignmentTargetElement::Elision(_) = element {
                    continue;
                }
                if let Some(element) = element.as_assignment_target_maybe_default() {
                    collect_maybe_default(element, targets, ctx);
                }
            }
            if let Some(rest) = &pattern.rest {
                collect_targets(&rest.target, targets, ctx);
            }
        }
        AssignmentTarget::ObjectAssignmentTarget(pattern) => {
            for property in &pattern.properties {
                match property {
                    AssignmentTargetProperty::AssignmentTargetPropertyIdentifier(property) => {
                        targets.push(AstKind::IdentifierReference(&property.binding));
                    }
                    AssignmentTargetProperty::AssignmentTargetPropertyProperty(property) => {
                        collect_maybe_default(&property.binding, targets, ctx);
                    }
                }
            }
            if let Some(rest) = &pattern.rest {
                collect_targets(&rest.target, targets, ctx);
            }
        }
        target => {
            let node = unwrap(ctx.nodes().kind(target.node_id()));
            if identifier_name(node).is_some() || is_member(node) {
                targets.push(node);
            }
        }
    }
}

fn collect_maybe_default<'a>(
    target: &'a AssignmentTargetMaybeDefault<'a>,
    targets: &mut Vec<AstKind<'a>>,
    ctx: &LintContext<'a>,
) {
    match target {
        AssignmentTargetMaybeDefault::AssignmentTargetWithDefault(target) => {
            collect_targets(&target.binding, targets, ctx);
        }
        target => collect_targets(target.to_assignment_target(), targets, ctx),
    }
}

/// What a function returns, without parentheses. Same as `Collect.getReturnExpressions`.
pub fn return_expressions<'a>(function: AstKind<'a>, ctx: &LintContext<'a>) -> Vec<AstKind<'a>> {
    if let AstKind::ArrowFunctionExpression(arrow) = function
        && !matches!(arrow.body, ArrowFunctionBody::FunctionBody(_))
    {
        return arrow.body.as_expression().map(expression_kind).into_iter().collect();
    }
    let returns = ctx.nodes().iter().filter_map(|node| match node.kind() {
        AstKind::ReturnStatement(statement)
            if function.span().contains_inclusive(statement.span)
                && enclosing_function(node.kind(), ctx)
                    .is_some_and(|it| is_same_node(it, function)) =>
        {
            statement.argument.as_ref().map(expression_kind)
        }
        _ => None,
    });
    returns.collect()
}

/// The `try` statement whose block holds a node, even across functions.
///
/// Same as `Traverse.findEnclosingTryBlock`.
pub fn enclosing_try<'a>(node: AstKind<'a>, ctx: &LintContext<'a>) -> Option<&'a TryStatement<'a>> {
    let mut child = node;
    ancestors(node, ctx).find_map(|parent| {
        let found = match parent {
            AstKind::TryStatement(statement) if statement.block.node_id() == child.node_id() => {
                Some(statement)
            }
            _ => None,
        };
        child = parent;
        found
    })
}

/// Whether a statement ends with a jump. Same as `Analyze.isTerminatingStatement`.
pub fn is_terminating(statement: &Statement<'_>) -> bool {
    match statement {
        Statement::ReturnStatement(_)
        | Statement::ThrowStatement(_)
        | Statement::BreakStatement(_)
        | Statement::ContinueStatement(_) => true,
        Statement::BlockStatement(it) => it.body.iter().any(is_terminating),
        Statement::IfStatement(it) => {
            is_terminating(&it.consequent) && it.alternate.as_ref().is_some_and(is_terminating)
        }
        Statement::TryStatement(it) => {
            it.finalizer.as_ref().is_some_and(|block| block.body.iter().any(is_terminating))
                || it.block.body.iter().any(is_terminating)
                    && it
                        .handler
                        .as_ref()
                        .is_none_or(|handler| handler.body.body.iter().any(is_terminating))
        }
        _ => false,
    }
}

/// Whether control never gets behind a statement. Same as `Analyze.isUnconditionallyTerminating`.
pub fn is_unconditionally_terminating(statement: &Statement<'_>) -> bool {
    let ends = |statements: &[Statement<'_>]| {
        statements.last().is_some_and(is_unconditionally_terminating)
    };
    let is_true = |test: &Expression<'_>| matches!(expression_kind(test), AstKind::BooleanLiteral(it) if it.value);
    match statement {
        Statement::ReturnStatement(_) | Statement::ThrowStatement(_) => true,
        Statement::BlockStatement(it) => ends(&it.body),
        Statement::IfStatement(it) => {
            is_unconditionally_terminating(&it.consequent)
                && it.alternate.as_ref().is_some_and(is_unconditionally_terminating)
        }
        Statement::TryStatement(it) => {
            it.finalizer.as_ref().is_some_and(|block| ends(&block.body))
                || ends(&it.block.body)
                    && it.handler.as_ref().is_none_or(|handler| ends(&handler.body.body))
        }
        Statement::SwitchStatement(it) => {
            it.cases.iter().any(|case| case.test.is_none())
                && it.cases.iter().all(|case| {
                    ends(&case.consequent)
                        && !case.consequent.iter().any(|it| has_exiting_jump(it, true))
                })
        }
        Statement::WhileStatement(it) => {
            is_true(&it.test)
                && is_unconditionally_terminating(&it.body)
                && !has_exiting_jump(&it.body, false)
        }
        Statement::DoWhileStatement(it) => {
            is_unconditionally_terminating(&it.body) && !has_exiting_jump(&it.body, true)
        }
        Statement::ForStatement(it) => {
            it.test.as_ref().is_none_or(is_true)
                && is_unconditionally_terminating(&it.body)
                && !has_exiting_jump(&it.body, false)
        }
        _ => false,
    }
}

/// Whether a `break` or `continue` leaves a statement. Same as `hasExitingJump`.
fn has_exiting_jump(statement: &Statement<'_>, checks_continue: bool) -> bool {
    let mut finder = JumpFinder { checks_continue, loops: 0, loops_or_switches: 0, found: false };
    finder.visit_statement(statement);
    finder.found
}

struct JumpFinder {
    checks_continue: bool,
    loops: u32,
    loops_or_switches: u32,
    found: bool,
}

impl<'a> Visit<'a> for JumpFinder {
    fn enter_node(&mut self, kind: AstKind<'a>) {
        match kind {
            AstKind::BreakStatement(it) => {
                self.found |= it.label.is_some() || self.loops_or_switches == 0;
            }
            AstKind::ContinueStatement(it) => {
                self.found |= it.label.is_some() || self.checks_continue && self.loops == 0;
            }
            _ if is_loop(kind) => {
                self.loops += 1;
                self.loops_or_switches += 1;
            }
            AstKind::SwitchStatement(_) => self.loops_or_switches += 1,
            _ => {}
        }
    }

    fn leave_node(&mut self, kind: AstKind<'a>) {
        if is_loop(kind) {
            self.loops -= 1;
            self.loops_or_switches -= 1;
        } else if matches!(kind, AstKind::SwitchStatement(_)) {
            self.loops_or_switches -= 1;
        }
    }

    // A jump cannot leave a function
    fn visit_function(&mut self, _: &Function<'a>, _: ScopeFlags) {}

    fn visit_arrow_function_expression(&mut self, _: &ArrowFunctionExpression<'a>) {}
}

/// Same as `Check.isLoopStatement`.
fn is_loop(node: AstKind<'_>) -> bool {
    matches!(
        node,
        AstKind::WhileStatement(_)
            | AstKind::DoWhileStatement(_)
            | AstKind::ForStatement(_)
            | AstKind::ForInStatement(_)
            | AstKind::ForOfStatement(_)
    )
}
