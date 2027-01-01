//! Finds the places that `eslint-plugin-react-hooks` reports for errors of `oxc_react_compiler`.
//!
//! The crate points at other parts of the code to keep its output short: the head of a function where
//! the original has the value that React keeps, or a name where it has the whole call. Each function here
//! goes from the place of the crate to the one of the original, with the tree of the file.

use oxc_ast::{
    AstKind,
    ast::{
        Argument, AssignmentTarget, BindingPattern, CallExpression, ChainElement, Expression,
        ForStatementLeft,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_react_compiler::LintDiagnostic;
use oxc_semantic::{AstNode, NodeId, SymbolId};
use oxc_span::{GetSpan, Span};

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        estree_nodes::is_function, react_compiler_lint::is_react_name,
        react_compiler_refs::constant_value,
    },
};

/// A place where React gets a function and keeps it, such as `f` in `<a onClick={f} />`.
pub struct KeptFunction {
    pub span: Span,
    /// Whether the component or hook returns it there.
    pub is_returned: bool,
}

/// Finds the function whose head the crate marks, as `() => {` of `() => { a = 1 }`.
pub fn function_with_head<'c, 'a>(head: Span, ctx: &'c LintContext<'a>) -> Option<&'c AstNode<'a>> {
    ctx.nodes().iter().find(|node| {
        let span = node.kind().span();
        is_function(node.kind()) && span.start == head.start && span.end >= head.end
    })
}

/// Lists where React gets a function, in the order of the code.
///
/// The original reports the first of these places, and the crate only says which function it is.
pub fn kept_places(function: &AstNode<'_>, ctx: &LintContext<'_>) -> Vec<KeptFunction> {
    let mut finder = KeptPlaces { ctx, owner: owner_of(function.id(), ctx), found: vec![], seen: vec![] };
    match function.kind() {
        AstKind::Function(it) if it.is_declaration() => {
            if let Some(symbol) = it.id.as_ref().and_then(|id| id.symbol_id.get()) {
                finder.follow_variable(symbol);
            }
        }
        _ => finder.follow_value(function.id()),
    }
    finder.found.sort_by_key(|place| place.span.end);
    finder.found
}

/// The function around a node.
fn owner_of(node: NodeId, ctx: &LintContext<'_>) -> Option<NodeId> {
    ctx.nodes().ancestors(node).find(|node| is_function(node.kind())).map(AstNode::id)
}

struct KeptPlaces<'c, 'a> {
    ctx: &'c LintContext<'a>,
    /// The function that creates the value. Other functions only capture it.
    owner: Option<NodeId>,
    found: Vec<KeptFunction>,
    seen: Vec<SymbolId>,
}

impl KeptPlaces<'_, '_> {
    fn keep(&mut self, span: Span) {
        self.found.push(KeptFunction { span, is_returned: false });
    }

    /// Goes from a value to what gets it.
    fn follow_value(&mut self, value: NodeId) {
        let nodes = self.ctx.nodes();
        let mut node = value;
        // `f!` and `(f)` are the value itself
        while matches!(
            nodes.parent_kind(node),
            AstKind::ParenthesizedExpression(_)
                | AstKind::TSNonNullExpression(_)
                | AstKind::TSInstantiationExpression(_)
        ) {
            node = nodes.parent_id(node);
        }
        let span = nodes.kind(value).span();
        match nodes.parent_kind(node) {
            AstKind::JSXExpressionContainer(_) | AstKind::JSXSpreadAttribute(_) => self.keep(span),
            AstKind::ReturnStatement(_) => self.follow_return(span),
            AstKind::ExpressionStatement(_) if is_arrow_body(node, self.ctx) => {
                self.follow_return(span);
            }
            AstKind::ArrowFunctionExpression(_) => self.follow_return(span),
            AstKind::CallExpression(call) => {
                let Some(name) = hook_name(call) else { return };
                let is_first = call.arguments.first().is_some_and(|it| it.node_id() == node);
                self.keep(span);
                if name == "useCallback" && is_first {
                    self.follow_value(nodes.parent_id(node));
                }
            }
            // The list of dependencies of `useMemo` and `useCallback`
            AstKind::ArrayExpression(_) => {
                let list = nodes.parent_id(node);
                if let AstKind::CallExpression(call) = nodes.parent_kind(list)
                    && matches!(hook_name(call), Some("useMemo" | "useCallback"))
                    && call.arguments.get(1).is_some_and(|it| it.node_id() == list)
                {
                    self.keep(span);
                }
            }
            AstKind::VariableDeclarator(it) => {
                if let BindingPattern::BindingIdentifier(id) = &it.id
                    && let Some(symbol) = id.symbol_id.get()
                {
                    self.follow_variable(symbol);
                }
            }
            AstKind::AssignmentExpression(it) => {
                if let AssignmentTarget::AssignmentTargetIdentifier(id) = &it.left
                    && let Some(symbol) =
                        self.ctx.scoping().get_reference(id.reference_id()).symbol_id()
                {
                    self.follow_variable(symbol);
                }
            }
            _ => {}
        }
    }

    /// What a component returns goes to React. What the callback of `useMemo` returns is its value.
    fn follow_return(&mut self, span: Span) {
        let nodes = self.ctx.nodes();
        let memo = self.owner.map(|owner| skip_wrappers(owner, self.ctx)).and_then(|callback| {
            let AstKind::CallExpression(call) = nodes.parent_kind(callback) else { return None };
            (hook_name(call) == Some("useMemo")).then(|| nodes.parent_id(callback))
        });
        let Some(memo) = memo else {
            self.found.push(KeptFunction { span, is_returned: true });
            return;
        };
        self.keep(nodes.kind(memo).span());
        self.owner = owner_of(memo, self.ctx);
        self.follow_value(memo);
    }

    fn follow_variable(&mut self, symbol: SymbolId) {
        if self.seen.contains(&symbol) {
            return;
        }
        self.seen.push(symbol);
        let ids: Vec<_> = self
            .ctx
            .scoping()
            .get_resolved_references(symbol)
            .filter(|reference| reference.is_read())
            .map(oxc_semantic::Reference::node_id)
            .filter(|&id| owner_of(id, self.ctx) == self.owner)
            .collect();
        for id in ids {
            self.follow_value(id);
        }
    }
}

fn skip_wrappers(node: NodeId, ctx: &LintContext<'_>) -> NodeId {
    let mut node = node;
    while matches!(ctx.nodes().parent_kind(node), AstKind::ParenthesizedExpression(_)) {
        node = ctx.nodes().parent_id(node);
    }
    node
}

/// Whether an expression is all that `() => expression` has.
fn is_arrow_body(node: NodeId, ctx: &LintContext<'_>) -> bool {
    ctx.nodes().ancestor_kinds(node).find(|kind| is_function(*kind)).is_some_and(
        |kind| matches!(kind, AstKind::ArrowFunctionExpression(it) if it.get_expression().is_some()),
    )
}

/// Name of the hook that a call runs, as `useEffect` of `React.useEffect(f)`.
pub fn hook_name<'a>(call: &CallExpression<'a>) -> Option<&'a str> {
    let name = match call.callee.get_inner_expression() {
        Expression::Identifier(id) => id.name.as_str(),
        Expression::StaticMemberExpression(member) => member.property.name.as_str(),
        _ => return None,
    };
    (name.starts_with("use") && is_react_name(name)).then_some(name)
}

/// Finds the whole call of a function that the crate marks at its name.
pub fn call_of(callee: Span, ctx: &LintContext<'_>) -> Option<Span> {
    let is_callee = |expression: &Expression<'_>| {
        let expression = expression.get_inner_expression();
        expression.span() == callee
            || matches!(expression, Expression::StaticMemberExpression(it) if it.property.span == callee)
            || matches!(expression, Expression::ComputedMemberExpression(it)
                if it.expression.without_parentheses().span() == callee)
    };
    ctx.nodes().iter().find_map(|node| match node.kind() {
        AstKind::CallExpression(it) if is_callee(&it.callee) => Some(it.span),
        AstKind::NewExpression(it) if is_callee(&it.callee) => Some(it.span),
        _ => None,
    })
}

/// Finds the callback in front of a list of dependencies.
pub fn callback_before(list: Span, ctx: &LintContext<'_>) -> Option<Span> {
    ctx.nodes().iter().find_map(|node| {
        let AstKind::CallExpression(call) = node.kind() else { return None };
        let [callback, dependencies, ..] = call.arguments.as_slice() else { return None };
        (argument_value(dependencies)?.span() == list).then(|| argument_value(callback))?.map(GetSpan::span)
    })
}

/// Finds what `useMemo` or `useCallback` gives back, from the name of the hook.
///
/// That is the whole call for `useMemo`, and the callback itself for `useCallback`.
pub fn memoized_value(name: Span, ctx: &LintContext<'_>) -> Option<Span> {
    ctx.nodes().iter().find_map(|node| {
        let AstKind::CallExpression(call) = node.kind() else { return None };
        if call.callee.get_inner_expression().span() != name {
            return None;
        }
        match hook_name(call) {
            Some("useCallback") => argument_value(call.arguments.first()?).map(GetSpan::span),
            _ => Some(call.span),
        }
    })
}

/// An argument without the parentheses and the `!` around it.
pub fn argument_value<'e, 'a>(argument: &'e Argument<'a>) -> Option<&'e Expression<'a>> {
    let mut value = argument.as_expression()?;
    loop {
        value = match value {
            Expression::ParenthesizedExpression(it) => &it.expression,
            Expression::TSNonNullExpression(it) => &it.expression,
            Expression::TSInstantiationExpression(it) => &it.expression,
            _ => return Some(value),
        };
    }
}

/// Finds the whole `ref.current` from the `.current` that the crate marks.
pub fn member_ending_at(property: Span, ctx: &LintContext<'_>) -> Option<Span> {
    let members = ctx.nodes().iter().filter_map(|node| match node.kind() {
        AstKind::StaticMemberExpression(it) => Some(it.span),
        AstKind::ComputedMemberExpression(it) => Some(it.span),
        _ => None,
    });
    members.filter(|it| it.end == property.end && it.start < property.start).min_by_key(|it| it.size())
}

/// Finds the name in `const a = 1, b = 2;` that a function gives another value.
pub fn captured_constant(declaration: Span, ctx: &LintContext<'_>) -> Option<Span> {
    let list = ctx.nodes().iter().find_map(|node| match node.kind() {
        AstKind::VariableDeclaration(it) if it.span == declaration => Some(it),
        _ => None,
    })?;
    let names = list.declarations.iter().filter_map(|it| it.id.get_binding_identifier());
    let changed = names.into_iter().find(|id| {
        id.symbol_id.get().is_some_and(|symbol| {
            ctx.scoping().get_resolved_references(symbol).any(oxc_semantic::Reference::is_write)
        })
    })?;
    let variables = &ctx.scope_manager().variables;
    let mut identifiers = variables.iter().flat_map(|variable| &variable.identifiers);
    // A name reaches to the end of its type
    identifiers.find(|it| it.span.start == changed.span.start).map(|it| it.span)
}

/// Whether a place is the value of a ref behind `!`, as in `if (!ref.current)`.
///
/// The original then adds how to write that check.
pub fn is_negated_ref(place: Span, ctx: &LintContext<'_>) -> bool {
    ctx.nodes().iter().any(|node| {
        let AstKind::UnaryExpression(it) = node.kind() else { return false };
        let value = it.argument.get_inner_expression();
        it.operator.is_not()
            && value.span() == place
            && match value {
                Expression::Identifier(id) => ctx
                    .scoping()
                    .get_reference(id.reference_id())
                    .symbol_id()
                    .and_then(|symbol| constant_value(symbol, ctx))
                    .is_some_and(|value| is_current(value.get_inner_expression())),
                value => is_current(value),
            }
    })
}

fn is_current(value: &Expression<'_>) -> bool {
    matches!(value, Expression::StaticMemberExpression(it) if it.property.name == "current")
}

/// Whether a name stands for a function around it, and another function in that one reads it.
pub fn is_captured_self(name: Span, ctx: &LintContext<'_>) -> bool {
    ctx.nodes().iter().any(|node| match node.kind() {
        AstKind::IdentifierReference(it) if it.span == name => ctx
            .scoping()
            .get_reference(it.reference_id())
            .symbol_id()
            .map(|symbol| ctx.scoping().symbol_declaration(symbol))
            .is_some_and(|declaration| {
                matches!(ctx.nodes().kind(declaration), AstKind::Function(it) if it.is_expression())
                    && owner_of(node.id(), ctx) != Some(declaration)
            }),
        _ => false,
    })
}

pub fn is_optional_call(place: Span, ctx: &LintContext<'_>) -> bool {
    ctx.nodes().iter().any(|node| {
        matches!(node.kind(), AstKind::ChainExpression(it)
            if it.span == place && matches!(it.expression, ChainElement::CallExpression(_)))
    })
}

/// Finds where a variable gets its first value, from a place that reads it.
///
/// That is the whole `const a = 1;`, but only the name in `let a;` and in a pattern.
pub fn declaration_of(read: Span, ctx: &LintContext<'_>) -> Option<Span> {
    let nodes = ctx.nodes();
    let symbol = nodes.iter().find_map(|node| match node.kind() {
        AstKind::IdentifierReference(it) if it.span == read => {
            ctx.scoping().get_reference(it.reference_id()).symbol_id()
        }
        _ => None,
    })?;
    let name = ctx.scoping().symbol_span(symbol);
    let declaration = ctx.scoping().symbol_declaration(symbol);
    let AstKind::VariableDeclarator(declarator) = nodes.kind(declaration) else {
        return Some(name);
    };
    if declarator.id.is_binding_identifier() {
        let has_value = declarator.init.is_some();
        return Some(if has_value { nodes.parent_kind(declaration).span() } else { name });
    }
    // `a = 1` in a pattern
    let default = nodes.iter().find_map(|node| match node.kind() {
        AstKind::AssignmentPattern(it) if it.left.span() == name => Some(it.span),
        _ => None,
    });
    Some(default.unwrap_or(name))
}

/// Gives an error the place that the original has, if it has one.
///
/// The crate has none for some errors of the last step, which writes the new code. There it also prints the
/// number of a kind of instruction where the original has its name.
///
/// @param `unit` - The compiled function with the error. The first code in it that fits has the error.
pub fn place_lost_error(error: &mut LintDiagnostic, unit: Span, ctx: &LintContext<'_>) -> bool {
    let message = error.diagnostic.message.to_string();
    let code = || {
        ctx.nodes().iter().map(AstNode::kind).filter(move |kind| unit.contains_inclusive(kind.span()))
    };
    let new_message: &str;
    let mut help = None;
    let place = match message.as_str() {
        "Unexpected empty block with `goto` terminal" => {
            new_message = &message;
            code().find_map(|kind| match kind {
                AstKind::ForStatement(it) => {
                    let init = it.init.as_ref().and_then(|it| it.as_expression());
                    let mut parts = init.into_iter().chain(it.update.as_ref());
                    parts
                        .any(|it| {
                            matches!(it.without_parentheses(), Expression::SequenceExpression(_))
                        })
                        .then_some(it.span)
                }
                _ => None,
            })
        }
        "Unexpected Reassign variable in for..of collection" => {
            new_message = &message;
            code().find_map(|kind| match kind {
                AstKind::ForOfStatement(it) => is_local_target(&it.left, ctx).then_some(it.span),
                _ => None,
            })
        }
        "Unexpected Reassign variable in for..in collection" => {
            new_message =
                "Destructure should never be Reassign as it would be an Object/ArrayPattern";
            code().find_map(|kind| match kind {
                AstKind::ForInStatement(it) => is_local_target(&it.left, ctx).then_some(it.span),
                _ => None,
            })
        }
        message if message.starts_with("Expected a StoreLocal or Destructure in for..") => {
            new_message = "Expected a StoreLocal or Destructure to be assigned to the collection";
            let target = code().find_map(|kind| {
                let left = match kind {
                    AstKind::ForOfStatement(it) => &it.left,
                    AstKind::ForInStatement(it) => &it.left,
                    _ => return None,
                };
                (!is_local_target(left, ctx)).then(|| left.as_assignment_target()).flatten()
            });
            help = target.map(|target| match target {
                AssignmentTarget::AssignmentTargetIdentifier(_) => "Found StoreGlobal",
                _ => "Found UnsupportedNode",
            });
            target.map(GetSpan::span)
        }
        START_MEMOIZE => {
            new_message = "Unexpected StartMemoize in codegenInstructionValue";
            code().find_map(|kind| match kind {
                AstKind::CallExpression(it) if it.optional => memo_callback(it),
                _ => None,
            })
        }
        FINISH_MEMOIZE => {
            new_message = "Unexpected FinishMemoize in codegenInstructionValue";
            let tests = code().filter_map(|kind| match kind {
                AstKind::WhileStatement(it) => Some(it.test.span()),
                AstKind::DoWhileStatement(it) => Some(it.test.span()),
                _ => None,
            });
            let tests: Vec<_> = tests.collect();
            code().find_map(|kind| match kind {
                AstKind::CallExpression(it)
                    if tests.iter().any(|test| test.contains_inclusive(it.span)) =>
                {
                    memo_callback(it)
                }
                _ => None,
            })
        }
        _ => return false,
    };
    let Some(place) = place else { return false };
    let mut diagnostic = OxcDiagnostic::error(new_message.to_string());
    diagnostic.help = match help {
        Some(help) => Some(help.into()),
        None => error.diagnostic.help.clone(),
    };
    error.diagnostic = diagnostic.with_label(place.label(new_message.to_string()));
    true
}

/// `StartMemoize` and `FinishMemoize` stand around the value of `useMemo`. The crate prints them as numbers.
const START_MEMOIZE: &str = "Unexpected Discriminant(43) in codegenInstructionValue";
const FINISH_MEMOIZE: &str = "Unexpected Discriminant(44) in codegenInstructionValue";

/// Whether the head of a loop sets a variable of the component, as `a` in `for (a of b) {}`.
fn is_local_target(left: &ForStatementLeft<'_>, ctx: &LintContext<'_>) -> bool {
    match left {
        ForStatementLeft::AssignmentTargetIdentifier(id) => {
            ctx.scoping().get_reference(id.reference_id()).symbol_id().is_some()
        }
        ForStatementLeft::ArrayAssignmentTarget(_) | ForStatementLeft::ObjectAssignmentTarget(_) => true,
        _ => false,
    }
}

fn memo_callback(call: &CallExpression<'_>) -> Option<Span> {
    matches!(hook_name(call), Some("useMemo" | "useCallback"))
        .then(|| argument_value(call.arguments.first()?))?
        .map(GetSpan::span)
}
