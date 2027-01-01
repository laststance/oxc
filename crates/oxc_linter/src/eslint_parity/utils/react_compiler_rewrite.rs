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
        Argument, AssignmentTarget, AssignmentTargetMaybeDefault, AssignmentTargetPropertyProperty,
        AssignmentTargetProperty, BindingPattern, BindingProperty, BlockStatement, CallExpression, Expression, ForStatement, ForStatementInit, Function,
        IdentifierName, JSXAttribute, JSXAttributeName, Program, PropertyKey,
        SimpleAssignmentTarget, StaticMemberExpression,
    },
    builder::AstBuilder,
};
use oxc_ast_visit::{VisitMut, walk_mut};
use oxc_diagnostics::OxcDiagnostic;
use oxc_react_compiler::{ErrorCategory, LintDiagnostic};
use oxc_semantic::{NodeId, SymbolId};
use oxc_span::{GetSpan, Span};
use oxc_str::Ident;
use oxc_syntax::scope::ScopeFlags;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        estree_nodes::{is_function, parent},
        react_compiler_lint::is_typescript_file,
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
    /// Whether the code around it reads its value.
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
                            Some(Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_)),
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
            || self.refused.iter().any(|(code, refused)| {
                refused.is_expression && code.contains_inclusive(place)
            })
    }

    /// Gives an error about changed code the words for the code in the file.
    pub fn restore(&self, found: &mut LintDiagnostic) {
        let diagnostic = &mut found.diagnostic;
        if diagnostic.message == YIELD
            && let Some(label) = diagnostic.labels.first()
            && let Some(refused) =
                self.refused.get(&Span::sized(label.offset(), label.len()))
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
                "(BuildHIR::lowerExpression) Handle tagged template with interpolations".to_string(),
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

/// Whether the code around an expression reads its value.
fn has_user(node: NodeId, ctx: &LintContext<'_>) -> bool {
    let span = ctx.nodes().kind(node).span();
    match parent(node, ctx).kind() {
        AstKind::ExpressionStatement(_) => false,
        AstKind::ForStatement(it) => {
            !it.update.as_ref().is_some_and(|it| it.without_parentheses().span() == span)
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
    ctx.nodes().ancestors(node).find(|node| is_function(node.kind())).map(|node| node.id())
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

/// Finds the compiled functions in which the published compiler stops before it checks anything.
///
/// It comes with the error that the original then reports, if that one has a place.
pub fn find_refused_units(
    ctx: &LintContext<'_>,
    units: &[Span],
) -> Vec<(Span, Option<LintDiagnostic>)> {
    let mut found: Vec<(Span, Option<LintDiagnostic>)> = vec![];
    for node in ctx.nodes().iter() {
        let error = match node.kind() {
            // `function (this: T) {}`. Hermes leaves out the parameter
            AstKind::Function(it) if it.this_param.is_some() && is_typescript_file(ctx) => None,
            AstKind::CatchClause(it) => {
                let Some(parameter) = &it.param else { continue };
                // Without an error to catch, it drops the whole `catch`
                let AstKind::TryStatement(tried) = ctx.nodes().parent_kind(node.id()) else { continue };
                if !may_throw(tried.block.span, ctx) {
                    continue;
                }
                let has_captured_name = parameter.pattern.get_binding_identifiers().iter().any(|id| {
                    id.symbol_id.get().is_some_and(|symbol| is_captured_in_catch(symbol, node.id(), ctx))
                });
                if !has_captured_name {
                    continue;
                }
                None
            }
            AstKind::AssignmentExpression(it) => match cast_in_target(&it.left) {
                Some(cast) => Some(cast),
                None => continue,
            },
            AstKind::UpdateExpression(it) => match cast_of(&it.argument) {
                Some(cast) => Some(cast),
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

/// Finds the first loop that the published compiler cannot write, as `for (i = 0; i < 3; i++) {}`.
///
/// It needs a declaration in the head. The compiler only finds that at the end, when it writes the code.
pub fn find_unwritable_loop(
    unit: Span,
    changes: &Rewrites,
    ctx: &LintContext<'_>,
) -> Option<LintDiagnostic> {
    let nodes = ctx.nodes();
    let (node, span) = nodes.iter().find_map(|node| match node.kind() {
        AstKind::ForStatement(it)
            if unit.contains_inclusive(it.span)
                && !matches!(it.init, Some(ForStatementInit::VariableDeclaration(_))) =>
        {
            Some((node.id(), it.span))
        }
        _ => None,
    })?;
    let diagnostic = OxcDiagnostic::error("Expected a variable declaration")
        .with_help("Got ExpressionStatement")
        .with_label(span);
    (!changes.is_dropped(node, ctx))
        .then_some(LintDiagnostic { category: ErrorCategory::Invariant, diagnostic })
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

/// Whether a function in a `catch` reads the caught value.
///
/// The published compiler then takes the name for two variables, and ends with an invariant.
fn is_captured_in_catch(symbol: SymbolId, catch: NodeId, ctx: &LintContext<'_>) -> bool {
    let owner = function_around(catch, ctx);
    ctx.scoping().get_resolved_references(symbol).any(|reference| {
        !reference.is_type()
            && function_around(reference.node_id(), ctx) != owner
            && matches!(ctx.nodes().kind(reference.node_id()), AstKind::IdentifierReference(_))
            && !matches!(
                ctx.nodes().parent_kind(reference.node_id()),
                AstKind::JSXOpeningElement(_) | AstKind::JSXClosingElement(_)
            )
    })
}

/// The error for a cast that gets a value, as `a as T` in `[a as T] = b`.
fn cast_in_target(target: &AssignmentTarget<'_>) -> Option<LintDiagnostic> {
    let in_element = |element: &AssignmentTargetMaybeDefault<'_>| match element {
        AssignmentTargetMaybeDefault::AssignmentTargetWithDefault(it) => cast_in_target(&it.binding),
        element => cast_in_target(element.as_assignment_target()?),
    };
    match target {
        AssignmentTarget::ArrayAssignmentTarget(it) => {
            it.elements.iter().filter_map(|it| it.as_assignment_target_maybe_default()).find_map(in_element)
        }
        AssignmentTarget::ObjectAssignmentTarget(it) => it.properties.iter().find_map(|property| {
            match property {
                AssignmentTargetProperty::AssignmentTargetPropertyProperty(it) => in_element(&it.binding),
                AssignmentTargetProperty::AssignmentTargetPropertyIdentifier(_) => None,
            }
        }),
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
        Expression::new_call_expression(span, callee, None, ArenaVec::new_in(&self.builder), false, &self.builder)
    }

    /// The value of one of two refs. The crate has no place for such a value and reports where it is used.
    fn new_ref_value(&self, span: Span) -> Expression<'a> {
        let value = || {
            let name = IdentifierName::new(span, "current", &self.builder);
            Expression::new_static_member_expression(span, self.new_ref(span), name, false, &self.builder)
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
            Some(list) if self.rewrites.empty_lists.contains(&list.without_parentheses().span()) => {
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
    /// Puts `null` in place of the name in `{ ["a"]: b }`, because both compilers refuse that key.
    fn hide_name(&self, key: &mut PropertyKey<'a>) {
        if self.rewrites.computed_keys.contains(&key.span()) {
            *key = PropertyKey::new_null_literal(key.span(), &self.builder);
        }
    }
}
