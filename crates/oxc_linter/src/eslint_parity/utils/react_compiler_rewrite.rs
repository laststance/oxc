//! Changes a copy of the program so that `oxc_react_compiler` answers like the published compiler.
//!
//! The crate reads more syntax than the compiler in `eslint-plugin-react-hooks`, and knows more globals.
//! [`find`] looks for such code in the functions that the crate compiled. The copy then has something in
//! its place that both handle the same way. Every node keeps its range, so the errors of the copy are right
//! for the file.

use cow_utils::CowUtils;
use rustc_hash::{FxHashMap, FxHashSet};

use oxc_allocator::{Allocator, ArenaVec, ReplaceWith, TakeIn};
use oxc_ast::{
    AstKind,
    ast::{
        Argument, AssignmentTarget, AssignmentTargetMaybeDefault, AssignmentTargetProperty,
        AssignmentTargetPropertyProperty, BindingIdentifier, BindingPattern, BindingProperty,
        BlockStatement, CallExpression, CatchClause, ClassBody, ClassType, Expression,
        ForStatement, ForStatementInit, Function, IdentifierName, JSXAttribute, JSXAttributeName,
        Program, PropertyKey, SimpleAssignmentTarget, Statement, StaticMemberExpression,
        VariableDeclarationKind, VariableDeclarator,
    },
    builder::AstBuilder,
};
use oxc_ast_visit::{VisitMut, walk_mut};
use oxc_diagnostics::OxcDiagnostic;
use oxc_react_compiler::{ErrorCategory, LintDiagnostic};
use oxc_semantic::{AstNode, NodeId, Semantic, SymbolId};
use oxc_span::{GetSpan, Span};
use oxc_str::Ident;
use oxc_syntax::scope::ScopeFlags;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        estree_nodes::{is_function, parent},
        react_compiler_lint::is_typescript_file,
        react_compiler_places::{argument_value, hook_name},
    },
};

/// What the crate says about `yield`, which neither compiler reads.
const YIELD: &str = "(BuildHIR::lowerExpression) Handle YieldExpression expressions";

/// Stands behind a name that the published compiler does not know. Messages lose it again.
const UNKNOWN: &str = "ꞏunknown";

/// What to change in the copy, by the range of each node.
#[derive(Default, Clone)]
pub struct Rewrites {
    /// Expressions and `for (;;)` that the published compiler cannot read.
    refused: FxHashMap<Span, Refused>,
    /// Blocks whose code the published compiler leaves out.
    skipped_blocks: FxHashSet<Span>,
    /// `"a"` in `{ ["a"]: b }`, which the published compiler does not read as a name.
    computed_keys: FxHashSet<Span>,
    /// `a satisfies T` in a default value or a `case`, which the published compiler does not move.
    fixed_casts: FxHashSet<Span>,
    /// Names that only the crate has a type for.
    unknown_names: FxHashSet<Span>,
    /// `class A {}`. The published compiler keeps an unknown node for it, which takes a number. Some
    /// messages print such numbers.
    classes: FxHashSet<Span>,
    /// `function f() { f(); }` as a value. The published compiler never gives such an `f` a value.
    self_users: FxHashSet<Span>,
    /// A `try` whose caught value the crate has to print, with the name in `catch`.
    pub printed_catch: Option<(Span, Span)>,
    /// `{ message }` in `catch ({ message })`, at which the crate stops.
    caught_patterns: FxHashSet<Span>,
    /// Callbacks of `useMemo` that run right away in the copy, as `(() => {})()`.
    pub called_callbacks: FxHashSet<Span>,
    /// Lists of dependencies that the copy has without their elements.
    pub empty_lists: FxHashSet<Span>,
    /// Functions that the copy gives to a hook, `a` in `<p onClick={a} />`, with the names of others that it
    /// calls.
    pub called_values: FxHashMap<Span, Vec<String>>,
    /// Names that the call of a hook gets too.
    pub more_arguments: FxHashMap<Span, Vec<String>>,
    /// Async functions that the copy has without `async`.
    pub sync_functions: FxHashSet<Span>,
    /// Objects that stand for a ref or for its value.
    pub refs: FxHashMap<Span, RefState>,
    /// `ref` attributes that get another name.
    pub ref_attributes: FxHashSet<Span>,
}

/// Code that the published compiler cannot read.
#[derive(Clone)]
struct Refused {
    message: String,
    /// Whether it is an expression, whose parts then have no meaning. Loops keep theirs.
    is_expression: bool,
    /// Whether the code around it needs its value.
    has_user: bool,
}

/// What an object counts as, once one of its properties is known to be a ref.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefState {
    Ref,
    Value,
}

impl Rewrites {
    pub fn is_empty(&self) -> bool {
        self.refused.is_empty()
            && self.skipped_blocks.is_empty()
            && self.computed_keys.is_empty()
            && self.fixed_casts.is_empty()
            && self.classes.is_empty()
            && self.caught_patterns.is_empty()
            && self.called_callbacks.is_empty()
            && self.self_users.is_empty()
            && self.printed_catch.is_none()
            && self.unknown_names.is_empty()
            && self.empty_lists.is_empty()
            && self.sync_functions.is_empty()
            && self.refs.is_empty()
    }

    /// Makes the crate forget what it knows about a name.
    pub fn add_unknown_name(&mut self, name: Span) {
        self.unknown_names.insert(name);
    }

    /// Changes the copy of the program.
    pub fn apply<'a>(&self, program: &mut Program<'a>, allocator: &'a Allocator) {
        let builder = AstBuilder::from_program(allocator, program);
        Rewriter { rewrites: self, builder }.visit_program(program);
    }

    /// Whether the published compiler leaves out the code of a node.
    ///
    /// It does that with code that it cannot read, and with a function that nothing uses, not even itself.
    pub fn is_dropped(&self, node: NodeId, ctx: &LintContext<'_>) -> bool {
        self.is_skipped(ctx.nodes().kind(node).span())
            || ctx.nodes().ancestors(node).any(|it| {
                let name = match it.kind() {
                    AstKind::Function(it) if it.is_declaration() => it.id.as_ref(),
                    AstKind::VariableDeclarator(it) => match (&it.id, &it.init) {
                        (
                            BindingPattern::BindingIdentifier(id),
                            Some(
                                Expression::ArrowFunctionExpression(_)
                                | Expression::FunctionExpression(_),
                            ),
                        ) => Some(&**id),
                        _ => None,
                    },
                    _ => None,
                };
                let Some(symbol) = name.and_then(|name| name.symbol_id.get()) else { return false };
                // A function of the file is there for others
                ctx.scoping().symbol_scope_id(symbol) != ctx.scoping().root_scope_id()
                    && ctx.scoping().get_resolved_references(symbol).all(|reference| {
                        self.is_skipped(ctx.nodes().kind(reference.node_id()).span())
                    })
            })
    }

    /// Whether a place is in code that the published compiler cannot read.
    fn is_skipped(&self, place: Span) -> bool {
        self.skipped_blocks.iter().any(|block| block.contains_inclusive(place))
            || self
                .refused
                .iter()
                .any(|(code, refused)| refused.is_expression && code.contains_inclusive(place))
    }

    /// Lets the last `name` of [`Self::printed_catch`] stand for the name in `catch`, whose scope has ended.
    pub fn link_printed_catch(&self, semantic: &mut Semantic<'_>) {
        let Some((_, name)) = self.printed_catch else { return };
        let (mut read, mut caught) = (None, None);
        for node in semantic.nodes() {
            match node.kind() {
                AstKind::IdentifierReference(it) if it.span == name => {
                    read = Some(it.reference_id());
                }
                AstKind::BindingIdentifier(it) if it.span == name => caught = it.symbol_id.get(),
                _ => {}
            }
        }
        if let (Some(read), Some(caught)) = (read, caught) {
            let scoping = semantic.scoping_mut();
            scoping.get_reference_mut(read).set_symbol_id(caught);
            scoping.add_resolved_reference(caught, read);
        }
    }

    /// Gives an error about changed code the words for the code in the file.
    pub fn restore(&self, found: &mut LintDiagnostic) {
        let diagnostic = &mut found.diagnostic;
        if diagnostic.message == YIELD
            && let Some(label) = diagnostic.labels.first()
            && let Some(refused) = self.refused.get(&Span::sized(label.offset(), label.len()))
        {
            diagnostic.message = refused.message.clone().into();
        }
        if let Some(label) = diagnostic.labels.first()
            && self.fixed_casts.contains(&Span::sized(label.offset(), label.len()))
            && diagnostic.message.contains("`SequenceExpression`")
        {
            let message =
                diagnostic.message.cow_replace("`SequenceExpression`", "`TSSatisfiesExpression`");
            diagnostic.message = message.into_owned().into();
        }
        if !self.unknown_names.is_empty()
            && let Some(help) = &diagnostic.help
            && help.contains(UNKNOWN)
        {
            diagnostic.help = Some(help.split(UNKNOWN).collect::<String>().into());
        }
    }
}

/// Finds what the published compiler handles in another way in the functions that the crate compiled.
pub fn find(ctx: &LintContext<'_>, units: &[Span]) -> Rewrites {
    let mut found = Rewrites::default();
    let is_compiled = |span: Span| units.iter().any(|unit| unit.contains_inclusive(span));
    for node in ctx.nodes().iter().filter(|node| is_compiled(node.kind().span())) {
        let refused = match node.kind() {
            AstKind::AssignmentExpression(it) if it.operator.is_logical() => Some(format!(
                "(BuildHIR::lowerExpression) Handle {} operators in AssignmentExpression",
                it.operator.as_str()
            )),
            AstKind::UpdateExpression(it) => match &it.argument {
                SimpleAssignmentTarget::AssignmentTargetIdentifier(id) => {
                    let symbol = ctx.scoping().get_reference(id.reference_id()).symbol_id();
                    match symbol.filter(|&it| is_compiled(ctx.scoping().symbol_span(it))) {
                        Some(symbol) => is_context_variable(symbol, ctx).then(|| "(BuildHIR::lowerExpression) Handle UpdateExpression to variables captured within lambdas.".to_string()),
                        None => Some("(BuildHIR::lowerExpression) Support UpdateExpression where argument is a global".to_string()),
                    }
                }
                _ => None,
            },
            AstKind::TaggedTemplateExpression(it) if !it.quasi.expressions.is_empty() => Some(
                "(BuildHIR::lowerExpression) Handle tagged template with interpolations"
                    .to_string(),
            ),
            AstKind::ForStatement(it) if it.test.is_none() => {
                Some("(BuildHIR::lowerStatement) Handle empty test in ForStatement".to_string())
            }
            _ => None,
        };
        if let Some(message) = refused {
            let has_user = has_user(node.id(), ctx);
            let is_expression = !matches!(node.kind(), AstKind::ForStatement(_));
            let refused = Refused { message, is_expression, has_user };
            found.refused.insert(node.kind().span(), refused);
            continue;
        }
        match node.kind() {
            AstKind::TryStatement(it) => {
                if let Some(finalizer) = &it.finalizer {
                    found.skipped_blocks.insert(finalizer.span);
                }
                if it.handler.is_none() {
                    found.skipped_blocks.insert(it.block.span);
                }
            }
            AstKind::CatchParameter(it) if !it.pattern.is_binding_identifier() => {
                found.caught_patterns.insert(it.pattern.span());
            }
            AstKind::Class(it) if it.is_declaration() => {
                found.classes.insert(it.span);
            }
            AstKind::Function(it) if it.is_expression() && uses_itself(it, ctx) => {
                found.self_users.insert(it.span);
            }
            AstKind::TSSatisfiesExpression(it) if is_in_reordered_code(node.id(), ctx) => {
                found.fixed_casts.insert(it.span);
            }
            AstKind::BindingProperty(it) => found.computed_keys.extend(computed_name(&it.key)),
            AstKind::AssignmentTargetPropertyProperty(it) => {
                found.computed_keys.extend(computed_name(&it.name));
            }
            // `new Date()` is an unknown constructor there, and only `Date.now` is impure
            AstKind::NewExpression(it) => {
                found.unknown_names.extend(unknown_global(&it.callee, &["Date"], ctx));
            }
            AstKind::CallExpression(it) => {
                found.unknown_names.extend(unknown_global(&it.callee, &["BigInt", "Symbol"], ctx));
                // `a.FOO()` may be a component there, and is a constant for the crate
                if let Expression::StaticMemberExpression(member) = it.callee.get_inner_expression()
                    && let name = &member.property.name
                    && name.starts_with(|first: char| first.is_ascii_uppercase())
                    && !name.contains(char::is_lowercase)
                {
                    found.unknown_names.insert(member.property.span);
                }
            }
            _ => {}
        }
    }
    found
}

/// Finds the callbacks of `useMemo` with a variable that a function in them shares.
///
/// The published compiler puts the code of every callback into the component. The crate keeps such a callback
/// as a function of its own, and so does not see that the function outlives the render.
pub fn find_shared_callbacks(ctx: &LintContext<'_>, units: &[Span]) -> FxHashSet<Span> {
    let declarations = ctx.nodes().iter().filter(|node| {
        matches!(node.kind(), AstKind::VariableDeclarator(_) | AstKind::Function(_))
            && units.iter().any(|unit| unit.contains_inclusive(node.kind().span()))
    });
    declarations
        .filter_map(|node| {
            let callback = function_around(node.id(), ctx)?;
            (is_memo_callback(callback, ctx) && has_shared_name(node.kind(), callback, ctx))
                .then(|| ctx.nodes().kind(callback).span())
        })
        .collect()
}

/// Whether a function is the callback of `useMemo`.
fn is_memo_callback(function: NodeId, ctx: &LintContext<'_>) -> bool {
    let is_sync = match ctx.nodes().kind(function) {
        AstKind::ArrowFunctionExpression(it) => !it.r#async && it.params.is_empty(),
        AstKind::Function(it) => !it.r#async && !it.generator && it.params.is_empty(),
        _ => false,
    };
    let span = ctx.nodes().kind(function).span();
    is_sync
        && matches!(parent(function, ctx).kind(), AstKind::CallExpression(call)
            if hook_name(call) == Some("useMemo")
                && call.arguments.first().and_then(argument_value).is_some_and(|it| it.span() == span))
}

/// Whether a function in a callback reads or sets a name that a declaration in the callback has.
fn has_shared_name(declaration: AstKind<'_>, callback: NodeId, ctx: &LintContext<'_>) -> bool {
    let names = match declaration {
        AstKind::VariableDeclarator(it) => it.id.get_binding_identifiers(),
        AstKind::Function(it) if it.is_declaration() => it.id.iter().collect(),
        _ => return false,
    };
    names.iter().filter_map(|name| name.symbol_id.get()).any(|symbol| {
        ctx.scoping()
            .get_resolved_references(symbol)
            .any(|reference| function_around(reference.node_id(), ctx) != Some(callback))
    })
}

/// Whether a function reads its own name, which only the function knows.
fn uses_itself(function: &Function<'_>, ctx: &LintContext<'_>) -> bool {
    let symbol = function.id.as_ref().and_then(|id| id.symbol_id.get());
    symbol.is_some_and(|symbol| {
        ctx.scoping().get_resolved_references(symbol).any(|reference| {
            !reference.is_type()
                && !matches!(
                    ctx.nodes().parent_kind(reference.node_id()),
                    AstKind::JSXOpeningElement(_) | AstKind::JSXClosingElement(_)
                )
        })
    })
}

/// Whether an expression is a part of a default value or of a `case`. The compiler moves that code.
fn is_in_reordered_code(node: NodeId, ctx: &LintContext<'_>) -> bool {
    let span = ctx.nodes().kind(node).span();
    let mut kinds = ctx.nodes().ancestor_kinds(node).take_while(|kind| !is_function(*kind));
    kinds.any(|kind| match kind {
        AstKind::AssignmentPattern(it) => it.right.span().contains_inclusive(span),
        AstKind::AssignmentTargetWithDefault(it) => it.init.span().contains_inclusive(span),
        AstKind::SwitchCase(it) => {
            it.test.as_ref().is_some_and(|test| test.span().contains_inclusive(span))
        }
        _ => false,
    })
}

/// Whether the code around an expression needs its value. A `try` needs it too, because it may throw.
fn has_user(node: NodeId, ctx: &LintContext<'_>) -> bool {
    let span = ctx.nodes().kind(node).span();
    let mut around = ctx.nodes().ancestor_kinds(node).take_while(|kind| !is_function(*kind));
    if around.any(
        |kind| matches!(kind, AstKind::TryStatement(it) if it.block.span.contains_inclusive(span)),
    ) {
        return true;
    }
    match parent(node, ctx).kind() {
        AstKind::ExpressionStatement(_) => false,
        AstKind::ForStatement(it) => {
            it.update.as_ref().is_none_or(|it| it.without_parentheses().span() != span)
        }
        _ => true,
    }
}

/// The key of `{ ["a"]: b }` in a pattern.
fn computed_name(key: &PropertyKey<'_>) -> Option<Span> {
    match key.as_expression()?.without_parentheses() {
        Expression::StringLiteral(it) => Some(it.span),
        _ => None,
    }
}

fn unknown_global(callee: &Expression<'_>, names: &[&str], ctx: &LintContext<'_>) -> Option<Span> {
    let Expression::Identifier(id) = callee.get_inner_expression() else { return None };
    let is_global = ctx.scoping().get_reference(id.reference_id()).symbol_id().is_none();
    (is_global && names.contains(&id.name.as_str())).then_some(id.span)
}

/// The function around a node.
pub fn function_around(node: NodeId, ctx: &LintContext<'_>) -> Option<NodeId> {
    ctx.nodes().ancestors(node).find(|node| is_function(node.kind())).map(AstNode::id)
}

/// `findContextIdentifiers`: whether a function inside of its own function sets a variable, or reads one
/// that gets a new value anywhere.
pub fn is_context_variable(symbol: SymbolId, ctx: &LintContext<'_>) -> bool {
    let owner = function_around(ctx.scoping().symbol_declaration(symbol), ctx);
    let (mut is_set, mut is_captured) = (false, false);
    for reference in ctx.scoping().get_resolved_references(symbol) {
        let is_inside = function_around(reference.node_id(), ctx) != owner;
        let is_target = reference.is_write() && is_assigned(reference.node_id(), ctx);
        if is_inside && is_target {
            return true;
        }
        is_captured |= is_inside && !reference.is_type();
        is_set |= is_target;
    }
    is_set && is_captured
}

/// Whether `a = 1`, `[a] = b` or `a++` sets a name. The head of a loop does not count.
fn is_assigned(name: NodeId, ctx: &LintContext<'_>) -> bool {
    ctx.nodes().ancestor_kinds(name).find_map(|kind| match kind {
        AstKind::AssignmentExpression(_) | AstKind::UpdateExpression(_) => Some(true),
        AstKind::ForInStatement(_) | AstKind::ForOfStatement(_) => Some(false),
        _ => None,
    }) == Some(true)
}

/// What the original reports for a function that the published compiler does not check.
pub enum Refusal {
    Error(LintDiagnostic),
    /// The compiler has no place for the error, and the plugin then reports nothing.
    Silent,
    /// `catch (name) { f(() => name); }`. The message has the number of the variable.
    CapturedCatch {
        tried: Span,
        name: Span,
        read: Span,
    },
}

/// Finds the compiled functions in which the published compiler stops before it checks anything.
///
/// It comes with what the original then reports.
pub fn find_refused_units(ctx: &LintContext<'_>, units: &[Span]) -> Vec<(Span, Refusal)> {
    let mut found: Vec<(Span, Refusal)> = vec![];
    for node in ctx.nodes().iter() {
        let error = match node.kind() {
            // `function (this: T) {}`. Hermes leaves out the parameter
            AstKind::Function(it) if it.this_param.is_some() && is_typescript_file(ctx) => {
                Refusal::Silent
            }
            AstKind::CatchClause(it) => {
                let Some(parameter) = &it.param else { continue };
                // Without an error to catch, it drops the whole `catch`
                let AstKind::TryStatement(tried) = ctx.nodes().parent_kind(node.id()) else {
                    continue;
                };
                if !may_throw(tried.block.span, ctx) {
                    continue;
                }
                let BindingPattern::BindingIdentifier(name) = &parameter.pattern else { continue };
                let Some(symbol) = name.symbol_id.get() else { continue };
                // It knows a name that another function changes as a variable of its own kind
                if is_context_variable(symbol, ctx) {
                    continue;
                }
                let Some(read) = first_capture_in_catch(symbol, node.id(), ctx) else { continue };
                Refusal::CapturedCatch { tried: tried.span, name: name.span, read }
            }
            AstKind::AssignmentExpression(it) => match cast_in_target(&it.left) {
                Some(cast) => Refusal::Error(cast),
                None if sets_outer_variable(&it.left, node.id(), units, ctx) => Refusal::Silent,
                None => continue,
            },
            AstKind::UpdateExpression(it) => match cast_of(&it.argument) {
                Some(cast) => Refusal::Error(cast),
                None => continue,
            },
            _ => continue,
        };
        let span = node.kind().span();
        if let Some(unit) = units.iter().find(|unit| unit.contains_inclusive(span))
            && found.iter().all(|(known, _)| known != unit)
        {
            found.push((*unit, error));
        }
    }
    found
}

/// A `function go() {}` that React gets before the code reaches it, inside of another function:
/// ```jsx
/// function App() {
///   useEffect(() => { go(); }, []);
///   function go() {}
/// }
/// ```
///
/// The published compiler believes that the function is not there yet.
pub struct EarlyFunction {
    pub error: LintDiagnostic,
    /// Whether later code reads the function too. The compiler then ends with an invariant, when it has
    /// found all other errors.
    pub is_last: bool,
}

/// Finds all such functions of a component.
pub fn find_early_functions(
    unit: Span,
    changes: &Rewrites,
    ctx: &LintContext<'_>,
) -> Vec<EarlyFunction> {
    let nodes = ctx.nodes();
    let functions = nodes.iter().filter_map(|node| {
        let AstKind::Function(function) = node.kind() else { return None };
        if !function.is_declaration() || !unit.contains_inclusive(function.span) {
            return None;
        }
        let owner = function_around(node.id(), ctx)?;
        if nodes.kind(owner).span() != unit {
            return None;
        }
        let name = function.id.as_ref()?;
        let reads: Vec<(NodeId, Span)> = ctx
            .scoping()
            .get_resolved_references(name.symbol_id.get()?)
            .filter(|read| read.is_read() && !read.is_type())
            .map(oxc_semantic::Reference::node_id)
            .filter(|read| !changes.is_dropped(*read, ctx))
            .map(|read| (read, nodes.kind(read).span()))
            .collect();
        let &(_, early) = reads.iter().find(|(read, span)| {
            let around = nodes.ancestors(*read).take_while(|it| it.id() != owner);
            span.end <= function.span.start
                && around
                    .filter(|it| is_function(it.kind()))
                    .any(|callback| is_kept_by_react(callback.id(), ctx))
        })?;
        let is_last = reads.iter().any(|(_, span)| span.start >= function.span.end);
        let (category, diagnostic) = if is_last {
            let message = "[PruneHoistedContexts] Unexpected hoisted function";
            (ErrorCategory::Invariant, OxcDiagnostic::error(message).with_label(function.span))
        } else {
            let name = &name.name;
            let message = "Cannot access variable while it is being initialized";
            let diagnostic = OxcDiagnostic::error(message)
                .with_help(format!(
                    "`{name}` is read while its declaration is still being initialized"
                ))
                .with_labels([
                    early.label(format!("`{name}` is read during its own initialization")),
                    function.span.label(format!("`{name}` is initialized here")),
                ]);
            (ErrorCategory::Immutability, diagnostic)
        };
        Some(EarlyFunction { error: LintDiagnostic { category, diagnostic }, is_last })
    });
    functions.collect()
}

/// Whether a function goes straight to a hook or to JSX. `useMemo` runs its callback and forgets it.
fn is_kept_by_react(function: NodeId, ctx: &LintContext<'_>) -> bool {
    let span = ctx.nodes().kind(function).span();
    match parent(function, ctx).kind() {
        AstKind::JSXExpressionContainer(_) => true,
        AstKind::CallExpression(call) => {
            hook_name(call).is_some_and(|hook| hook != "useMemo")
                && call
                    .arguments
                    .iter()
                    .any(|it| argument_value(it).is_some_and(|it| it.span() == span))
        }
        _ => false,
    }
}

/// Finds the first loop that the published compiler cannot write, as `for (i = 0; i < 3; i++) {}`.
///
/// It needs a declaration in the head. The compiler only finds that at the end, when it writes the code.
pub fn find_unwritable_loop(
    unit: Span,
    changes: &Rewrites,
    ctx: &LintContext<'_>,
) -> Option<LintDiagnostic> {
    let span = ctx.nodes().iter().find_map(|node| match node.kind() {
        AstKind::ForStatement(it)
            if unit.contains_inclusive(it.span)
                && !matches!(it.init, Some(ForStatementInit::VariableDeclaration(_)))
                && !changes.is_dropped(node.id(), ctx) =>
        {
            Some(it.span)
        }
        _ => None,
    })?;
    let diagnostic = OxcDiagnostic::error("Expected a variable declaration")
        .with_help("Got ExpressionStatement")
        .with_label(span);
    Some(LintDiagnostic { category: ErrorCategory::Invariant, diagnostic })
}

/// Whether a block has more than literals and `throw`, which the published compiler cannot read.
fn may_throw(block: Span, ctx: &LintContext<'_>) -> bool {
    ctx.nodes().iter().any(|node| {
        matches!(node.kind(), AstKind::IdentifierReference(_) | AstKind::ThisExpression(_))
            && block.contains_inclusive(node.kind().span())
            && !ctx.nodes().ancestor_kinds(node.id()).any(|kind| {
                matches!(kind, AstKind::ThrowStatement(it) if block.contains_inclusive(it.span))
            })
    })
}

/// Finds where a function in a `catch` first reads the caught value.
///
/// The published compiler then takes the name for two variables, and ends with an invariant.
fn first_capture_in_catch(symbol: SymbolId, catch: NodeId, ctx: &LintContext<'_>) -> Option<Span> {
    let owner = function_around(catch, ctx);
    let mut references = ctx.scoping().get_resolved_references(symbol);
    let first = references.find(|reference| {
        !reference.is_type()
            && function_around(reference.node_id(), ctx) != owner
            && matches!(ctx.nodes().kind(reference.node_id()), AstKind::IdentifierReference(_))
            && !matches!(
                ctx.nodes().parent_kind(reference.node_id()),
                AstKind::JSXOpeningElement(_) | AstKind::JSXClosingElement(_)
            )
    });
    first.map(|reference| ctx.nodes().kind(reference.node_id()).span())
}

/// Whether a function sets a variable of the component with a pattern, as `[a] = b` does.
///
/// The published compiler does not see that the function needs the variable, and ends with an invariant.
/// That message has the number of the variable, which the crate does not print here.
fn sets_outer_variable(
    target: &AssignmentTarget<'_>,
    assignment: NodeId,
    units: &[Span],
    ctx: &LintContext<'_>,
) -> bool {
    if !matches!(
        target,
        AssignmentTarget::ArrayAssignmentTarget(_) | AssignmentTarget::ObjectAssignmentTarget(_)
    ) {
        return false;
    }
    let owner = function_around(assignment, ctx);
    ctx.nodes().iter().any(|node| {
        let AstKind::IdentifierReference(name) = node.kind() else { return false };
        let reference = ctx.scoping().get_reference(name.reference_id());
        target.span().contains_inclusive(name.span)
            && reference.is_write()
            && reference.symbol_id().is_some_and(|symbol| {
                let declaration = ctx.scoping().symbol_declaration(symbol);
                units.iter().any(|unit| unit.contains_inclusive(ctx.scoping().symbol_span(symbol)))
                    && function_around(declaration, ctx) != owner
            })
    })
}

/// The error for a cast that gets a value, as `a as T` in `[a as T] = b`.
fn cast_in_target(target: &AssignmentTarget<'_>) -> Option<LintDiagnostic> {
    let in_element = |element: &AssignmentTargetMaybeDefault<'_>| match element {
        AssignmentTargetMaybeDefault::AssignmentTargetWithDefault(it) => {
            cast_in_target(&it.binding)
        }
        element => cast_in_target(element.as_assignment_target()?),
    };
    match target {
        AssignmentTarget::ArrayAssignmentTarget(it) => it
            .elements
            .iter()
            .filter_map(|it| it.as_assignment_target_maybe_default())
            .find_map(in_element),
        AssignmentTarget::ObjectAssignmentTarget(it) => {
            it.properties.iter().find_map(|property| match property {
                AssignmentTargetProperty::AssignmentTargetPropertyProperty(it) => {
                    in_element(&it.binding)
                }
                AssignmentTargetProperty::AssignmentTargetPropertyIdentifier(_) => None,
            })
        }
        target => cast_of(target.as_simple_assignment_target()?),
    }
}

fn cast_of(target: &SimpleAssignmentTarget<'_>) -> Option<LintDiagnostic> {
    let kind = match target {
        SimpleAssignmentTarget::TSAsExpression(_) => "TSAsExpression",
        SimpleAssignmentTarget::TSSatisfiesExpression(_) => "TSSatisfiesExpression",
        SimpleAssignmentTarget::TSNonNullExpression(_) => "TSNonNullExpression",
        SimpleAssignmentTarget::TSTypeAssertion(_) => "TSTypeAssertion",
        _ => return None,
    };
    let message = format!(
        "[FindContextIdentifiers] Cannot handle Object destructuring assignment target {kind}"
    );
    let diagnostic = OxcDiagnostic::error(message).with_label(target.span());
    Some(LintDiagnostic { category: ErrorCategory::Todo, diagnostic })
}

struct Rewriter<'r, 'a> {
    rewrites: &'r Rewrites,
    builder: AstBuilder<'a>,
}

impl<'a> Rewriter<'_, 'a> {
    fn new_names(&self, names: &[String], span: Span) -> impl Iterator<Item = Argument<'a>> {
        names.iter().map(move |name| {
            let name = Ident::from_str_in(name, &self.builder);
            Argument::from(Expression::new_identifier(span, name, &self.builder))
        })
    }

    /// `useRef()`, which has the type of a ref.
    fn new_ref(&self, span: Span) -> Expression<'a> {
        let callee = Expression::new_identifier(span, "useRef", &self.builder);
        Expression::new_call_expression(
            span,
            callee,
            None,
            ArenaVec::new_in(&self.builder),
            false,
            &self.builder,
        )
    }

    /// The value of one of two refs. The crate has no place for such a value and reports where it is used.
    fn new_ref_value(&self, span: Span) -> Expression<'a> {
        let value = || {
            let name = IdentifierName::new(span, "current", &self.builder);
            Expression::new_static_member_expression(
                span,
                self.new_ref(span),
                name,
                false,
                &self.builder,
            )
        };
        let test = Expression::new_identifier(span, "isFirst", &self.builder);
        Expression::new_conditional_expression(span, test, value(), value(), &self.builder)
    }
}

impl<'a> VisitMut<'a> for Rewriter<'_, 'a> {
    fn visit_expression(&mut self, expression: &mut Expression<'a>) {
        walk_mut::walk_expression(self, expression);
        let span = expression.span();
        match expression {
            Expression::AssignmentExpression(_)
            | Expression::UpdateExpression(_)
            | Expression::TaggedTemplateExpression(_)
                if let Some(Refused { has_user, .. }) = self.rewrites.refused.get(&span) =>
            {
                let builder = &self.builder;
                expression.replace_with(|refused| {
                    let refused =
                        Expression::new_yield_expression(span, false, Some(refused), builder);
                    if !has_user {
                        return refused;
                    }
                    // For the crate, the value of `yield` is always `undefined`
                    let callee = Expression::new_identifier(span, UNKNOWN, builder);
                    let arguments = ArenaVec::from_value_in(Argument::from(refused), builder);
                    Expression::new_call_expression(span, callee, None, arguments, false, builder)
                });
            }
            Expression::Identifier(id) if self.rewrites.unknown_names.contains(&span) => {
                id.name = Ident::from_strs_array_in([&id.name, UNKNOWN], &self.builder);
            }
            // Neither compiler moves a sequence, and both read one of a single value like the value
            Expression::TSSatisfiesExpression(_) if self.rewrites.fixed_casts.contains(&span) => {
                let builder = &self.builder;
                expression.replace_with(|cast| {
                    let values = ArenaVec::from_value_in(cast, builder);
                    Expression::new_sequence_expression(span, values, builder)
                });
            }
            Expression::ArrowFunctionExpression(it)
                if self.rewrites.sync_functions.contains(&span) =>
            {
                it.r#async = false;
            }
            _ => {}
        }
        if let Expression::CallExpression(call) = expression
            && let Some(callback) = call.arguments.first_mut().and_then(Argument::as_expression_mut)
            && self.rewrites.called_callbacks.contains(&callback.span())
        {
            call.callee = callback.take_in(&self.builder);
            call.arguments.clear();
        }
        if let Some(names) = self.rewrites.called_values.get(&span) {
            let builder = &self.builder;
            expression.replace_with(|function| {
                let hook = Expression::new_identifier(span, "useFunction", builder);
                let mut arguments = ArenaVec::from_value_in(Argument::from(function), builder);
                arguments.extend(self.new_names(names, span));
                Expression::new_call_expression(span, hook, None, arguments, false, builder)
            });
        }
        if let Some(state) = self.rewrites.refs.get(&span) {
            *expression = match state {
                RefState::Ref => self.new_ref(span),
                RefState::Value => self.new_ref_value(span),
            };
        }
    }

    fn visit_call_expression(&mut self, call: &mut CallExpression<'a>) {
        walk_mut::walk_call_expression(self, call);
        if let Some(names) = self.rewrites.more_arguments.get(&call.span) {
            call.arguments.extend(self.new_names(names, call.span));
        }
        // The values stay in the call, because they can change variables too
        let values = match call.arguments.get_mut(1).and_then(Argument::as_expression_mut) {
            Some(list)
                if self.rewrites.empty_lists.contains(&list.without_parentheses().span()) =>
            {
                match list {
                    Expression::ArrayExpression(list) => list.elements.take_in(&self.builder),
                    _ => return,
                }
            }
            _ => return,
        };
        call.arguments.extend(values.into_iter().filter_map(|value| {
            value.try_into().ok().map(|value: Expression<'a>| Argument::from(value))
        }));
    }

    fn visit_static_member_expression(&mut self, member: &mut StaticMemberExpression<'a>) {
        walk_mut::walk_static_member_expression(self, member);
        if self.rewrites.unknown_names.contains(&member.property.span) {
            member.property.name =
                Ident::from_strs_array_in([&member.property.name, UNKNOWN], &self.builder);
        }
    }

    fn visit_for_statement(&mut self, it: &mut ForStatement<'a>) {
        walk_mut::walk_for_statement(self, it);
        if self.rewrites.refused.contains_key(&it.span) {
            it.test = Some(Expression::new_yield_expression(it.span, false, None, &self.builder));
        }
    }

    fn visit_block_statement(&mut self, it: &mut BlockStatement<'a>) {
        if self.rewrites.skipped_blocks.contains(&it.span) {
            it.body.clear();
        }
        walk_mut::walk_block_statement(self, it);
    }

    fn visit_statements(&mut self, statements: &mut ArenaVec<'a, Statement<'a>>) {
        walk_mut::walk_statements(self, statements);
        let is_numbered = |statement: &Statement<'a>| {
            matches!(statement, Statement::ClassDeclaration(it)
            if self.rewrites.classes.contains(&it.span))
        };
        let mut index = 0;
        while let Some(statement) = statements.get(index) {
            index += 1;
            if is_numbered(statement) {
                let span = statement.span();
                let value = Expression::new_null_literal(span, &self.builder);
                statements
                    .insert(index, Statement::new_expression_statement(span, value, &self.builder));
                index += 1;
            }
        }
    }

    fn visit_statement(&mut self, statement: &mut Statement<'a>) {
        walk_mut::walk_statement(self, statement);
        let Some((tried, name)) = self.rewrites.printed_catch else { return };
        if statement.span() != tried || !matches!(statement, Statement::TryStatement(_)) {
            return;
        }
        // `{ if (isFirst) { try { } catch (name) { } return; } name; }`. The only way to the last `name`
        // goes past `catch`, and the crate then says that it has no value
        let builder = &self.builder;
        statement.replace_with(|tried| {
            let span = tried.span();
            let test = Expression::new_identifier(span, "isFirst", builder);
            let end = Statement::new_return_statement(span, None, builder);
            let tried = ArenaVec::from_array_in([tried, end], builder);
            let tried = Statement::new_block_statement(span, tried, builder);
            let first = Statement::new_if_statement(span, test, tried, None, builder);
            let value = Expression::new_identifier(name, UNKNOWN, builder);
            let last = Statement::new_expression_statement(name, value, builder);
            Statement::new_block_statement(
                span,
                ArenaVec::from_array_in([first, last], builder),
                builder,
            )
        });
    }

    /// Writes `catch ({ a }) { }` as `catch (caught) { const { a } = caught; }`.
    fn visit_catch_clause(&mut self, it: &mut CatchClause<'a>) {
        walk_mut::walk_catch_clause(self, it);
        let Some(parameter) = &mut it.param else { return };
        let span = parameter.pattern.span();
        if !self.rewrites.caught_patterns.contains(&span) {
            return;
        }
        let builder = &self.builder;
        let caught = BindingPattern::new_binding_identifier(span, UNKNOWN, builder);
        let pattern = std::mem::replace(&mut parameter.pattern, caught);
        let value = Expression::new_identifier(span, UNKNOWN, builder);
        let kind = VariableDeclarationKind::Const;
        let declarator = VariableDeclarator::new(span, pattern, None, Some(value), false, builder);
        let declarators = ArenaVec::from_value_in(declarator, builder);
        let declaration =
            Statement::new_variable_declaration(span, kind, declarators, false, builder);
        it.body.body.insert(0, declaration);
    }

    fn visit_binding_property(&mut self, it: &mut BindingProperty<'a>) {
        walk_mut::walk_binding_property(self, it);
        self.hide_name(&mut it.key);
    }

    fn visit_assignment_target_property_property(
        &mut self,
        it: &mut AssignmentTargetPropertyProperty<'a>,
    ) {
        walk_mut::walk_assignment_target_property_property(self, it);
        self.hide_name(&mut it.name);
    }

    fn visit_function(&mut self, it: &mut Function<'a>, flags: ScopeFlags) {
        walk_mut::walk_function(self, it, flags);
        if self.rewrites.self_users.contains(&it.span)
            && let Some(name) = it.id.take()
            && let Some(body) = &mut it.body
        {
            // The crate refuses a class, so its name has no value either
            let class = self.new_class(name);
            body.statements.insert(0, class);
        }
        if self.rewrites.sync_functions.contains(&it.span) {
            it.r#async = false;
        }
    }

    fn visit_jsx_attribute(&mut self, it: &mut JSXAttribute<'a>) {
        walk_mut::walk_jsx_attribute(self, it);
        if self.rewrites.ref_attributes.contains(&it.span)
            && let JSXAttributeName::Identifier(name) = &mut it.name
        {
            name.name = "element".into();
        }
    }
}

impl<'a> Rewriter<'_, 'a> {
    fn new_class(&self, name: BindingIdentifier<'a>) -> Statement<'a> {
        let span = name.span;
        let builder = &self.builder;
        Statement::new_class_declaration(
            span,
            ClassType::ClassDeclaration,
            ArenaVec::new_in(builder),
            Some(name),
            None,
            None,
            ArenaVec::new_in(builder),
            ClassBody::boxed(span, ArenaVec::new_in(builder), builder),
            false,
            false,
            builder,
        )
    }

    /// Puts `null` in place of the name in `{ ["a"]: b }`, because both compilers refuse that key.
    fn hide_name(&self, key: &mut PropertyKey<'a>) {
        if self.rewrites.computed_keys.contains(&key.span()) {
            *key = PropertyKey::new_null_literal(key.span(), &self.builder);
        }
    }
}
