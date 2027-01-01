//! Runs `oxc_react_compiler` over a file, and turns its errors into the ones of the published compiler.
//!
//! One run is enough for most files. Where the two compilers handle code in another way, [`Compiler`] runs
//! the crate again over a copy of the program that [`Rewrites`] changed.

use rustc_hash::FxHashSet;

use oxc_allocator::{Allocator, ReplaceWith};
use oxc_ast::{
    AstKind, AstType,
    ast::{
        CallExpression, ComputedMemberExpression, Expression, Function, Program,
        StaticMemberExpression,
    },
};
use oxc_ast_visit::{VisitMut, walk_mut};
use oxc_diagnostics::OxcDiagnostic;
use oxc_parser::{ParseOptions, Source};
use oxc_react_compiler::{
    CompileResult, ErrorCategory, ExhaustiveEffectDepsMode, LintDiagnostic, PluginOptions,
};
use oxc_semantic::{Semantic, SemanticBuilder};
use oxc_span::Span;
use oxc_syntax::scope::ScopeFlags;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        react_compiler_dependencies::{
            add_callback_variables, dependency_list_of, missing_dependencies,
        },
        react_compiler_lint::is_typescript_file,
        react_compiler_memoization::Comparison,
        react_compiler_places::place_lost_error,
        react_compiler_printer::DependencyLists,
        react_compiler_refs::{RefObjects, RepeatedUses, Round, repeat_checks},
        react_compiler_rewrite::{
            self, EarlyFunction, Refusal, Rewrites, find_early_function, find_refused_units,
            find_shared_callbacks, find_unwritable_loop,
        },
    },
};

/// Errors of one run of the crate.
pub struct Compiled {
    errors: Vec<LintDiagnostic>,
    /// The functions that it compiled. Each one has its own errors.
    units: Vec<Span>,
}

impl Compiled {
    /// Whether the crate found no function that it could compile.
    pub fn is_empty(&self) -> bool {
        self.errors.is_empty() && self.units.is_empty()
    }
}

/// What a run of the crate is for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Goal {
    /// All errors. The original finds some of them only while it writes the new code.
    Errors,
    ErrorsBeforeNewCode,
    /// Every value that a callback needs, from a copy with empty lists.
    AllMissing,
    /// What the values of `useMemo` and `useCallback` depend on, from a copy with empty lists.
    AllInferred,
}

/// Runs `oxc_react_compiler` over a file, more than once if the original handles some code in another way.
pub struct Compiler<'c, 'a> {
    ctx: &'c LintContext<'a>,
    options: PluginOptions,
}

impl<'c, 'a> Compiler<'c, 'a> {
    pub fn new(ctx: &'c LintContext<'a>, options: PluginOptions) -> Self {
        Self { ctx, options }
    }

    /// Compiles the file as it is.
    pub fn compile_file(&self) -> Compiled {
        self.compile(&Rewrites::default())
    }

    /// Finds the errors of the published compiler.
    ///
    /// @param `compiled` - The result of [`Self::compile_file`], which is the last run for most files.
    /// @returns The errors, and the values for the lists of dependencies that have one.
    pub fn finish(&self, compiled: Compiled) -> (Vec<LintDiagnostic>, DependencyLists) {
        let changes = react_compiler_rewrite::find(self.ctx, &compiled.units);
        let compiled = if changes.is_empty() { compiled } else { self.compile(&changes) };
        let errors = self.find_errors(compiled, &changes);
        let lists = self.inferred_dependencies(&errors, &changes);
        (errors, lists)
    }

    /// Turns the errors of the crate into the ones of the published compiler.
    ///
    /// @param `changes` - What the copy had in another way for this result.
    fn find_errors(&self, compiled: Compiled, changes: &Rewrites) -> Vec<LintDiagnostic> {
        let ctx = self.ctx;
        let Compiled { mut errors, units } = compiled;
        self.add_late_changes(changes, &units, &mut errors);
        self.update_refs_and_purity(changes, &units, &mut errors);
        self.place_lost_errors(changes, &units, &mut errors);
        let checks_memo_dependencies =
            self.options.environment.validate_exhaustive_memoization_dependencies;
        for &unit in &units {
            if has_stopped(&errors, unit) {
                continue;
            }
            if checks_memo_dependencies {
                add_callback_variables(unit, &mut errors, changes, ctx);
            }
            let mut last_error = None;
            if let Some(EarlyFunction { error, is_last }) = find_early_function(unit, changes, ctx)
            {
                if is_last {
                    last_error = Some(error);
                } else {
                    errors.push(error);
                }
            }
            if let Some(error) = last_error.or_else(|| find_unwritable_loop(unit, changes, ctx)) {
                // It tells some errors as soon as it finds them, and keeps the others to the end
                errors.retain(|it| {
                    !is_inside(it, unit)
                        || matches!(
                            it.category,
                            ErrorCategory::Suppression
                                | ErrorCategory::Gating
                                | ErrorCategory::Config
                                | ErrorCategory::VoidUseMemo
                                | ErrorCategory::StaticComponents
                                | ErrorCategory::EffectSetState
                                | ErrorCategory::ErrorBoundaries
                        )
                });
                errors.push(error);
            }
        }
        self.compare_memo_lists(changes, &units, &mut errors);
        for (unit, refusal) in find_refused_units(ctx, &units) {
            // What the plugin finds before it compiles the function stays
            errors.retain(|it| {
                !is_inside(it, unit)
                    || matches!(
                        it.category,
                        ErrorCategory::Suppression | ErrorCategory::Gating | ErrorCategory::Config
                    )
            });
            match refusal {
                Refusal::Error(error) => errors.push(error),
                Refusal::Silent => {}
                Refusal::CapturedCatch { tried, name, read } => {
                    errors.extend(self.captured_catch_error(changes, tried, name, read));
                }
            }
        }
        errors
    }

    /// The error for a caught value that a function reads.
    ///
    /// Its message has the number that the compiler gives to the variable. The crate counts in the same way,
    /// and prints the number for a variable without a value.
    fn captured_catch_error(
        &self,
        changes: &Rewrites,
        tried: Span,
        name: Span,
        read: Span,
    ) -> Option<LintDiagnostic> {
        let mut changes = changes.clone();
        changes.printed_catch = Some((tried, name));
        let errors = self.run_crate(&changes, Goal::ErrorsBeforeNewCode).errors;
        let text = self.ctx.source_range(name);
        let number = errors.iter().find_map(|error| {
            let help = error.diagnostic.help.as_deref()?;
            // `Identifier a$1 is undefined` or `<unknown> a$1:TFunction`
            let printed = help.split(' ').nth(1)?.strip_prefix(text)?.strip_prefix('$')?;
            let digits = printed.split(|char: char| !char.is_ascii_digit()).next()?;
            digits.parse::<u32>().ok()
        })?;
        let diagnostic = OxcDiagnostic::error("Expected all references to a variable to be consistently local or context references")
            .with_help(format!("Identifier <unknown> {text}${number} is referenced as a context variable, but was previously referenced as a local variable"))
            .with_label(read.label("this is local"));
        Some(LintDiagnostic { category: ErrorCategory::Invariant, diagnostic })
    }

    /// Adds the errors for functions from a callback of `useMemo` that change its variables.
    fn add_late_changes(
        &self,
        changes: &Rewrites,
        units: &[Span],
        errors: &mut Vec<LintDiagnostic>,
    ) {
        let callbacks = find_shared_callbacks(self.ctx, units);
        if callbacks.is_empty() {
            return;
        }
        let mut changes = changes.clone();
        changes.called_callbacks.clone_from(&callbacks);
        let late = self.compile(&changes).errors.into_iter().filter(|error| {
            matches!(
                &*error.diagnostic.message,
                "Cannot modify local variables after render completes"
                    | "Cannot reassign variable after render completes"
            ) && callbacks.iter().any(|callback| is_inside(error, *callback))
        });
        for error in late {
            if !errors.iter().any(|known| is_same(known, &error)) {
                errors.push(error);
            }
        }
    }

    /// Compares the lists of `useMemo` and `useCallback` once more where the crate reads a callback in
    /// another way.
    fn compare_memo_lists(
        &self,
        changes: &Rewrites,
        units: &[Span],
        errors: &mut Vec<LintDiagnostic>,
    ) {
        let environment = &self.options.environment;
        let keeps_lists = environment.enable_preserve_existing_memoization_guarantees;
        if !keeps_lists && !environment.validate_preserve_existing_memoization_guarantees {
            return;
        }
        let units: Vec<Span> =
            units.iter().copied().filter(|unit| !has_stopped(errors, *unit)).collect();
        let comparison = Comparison::find(self.ctx, &units);
        if comparison.is_empty() {
            return;
        }
        let mut changes = changes.clone();
        comparison.changes(self.ctx, &units, &mut changes);
        let answers = self.run_crate(&changes, Goal::AllInferred).errors;
        comparison.update(&answers, keeps_lists, errors, self.ctx);
    }

    /// Takes the errors about refs and impure calls from another run, for functions that need one.
    fn update_refs_and_purity(
        &self,
        changes: &Rewrites,
        units: &[Span],
        errors: &mut Vec<LintDiagnostic>,
    ) {
        let ctx = self.ctx;
        let objects = RefObjects::find(ctx, units);
        // The crate allows impure calls in async components, which only run on the server
        let async_units: FxHashSet<Span> = units
            .iter()
            .copied()
            .filter(|unit| is_async_function(*unit, ctx))
            .filter(|unit| {
                let text = ctx.source_range(*unit);
                ["Date", "Math", "performance"].iter().any(|name| text.contains(name))
            })
            .collect();
        let mut changes = changes.clone();
        if !objects.is_empty() || !async_units.is_empty() {
            let ref_units: FxHashSet<Span> = objects.units().collect();
            changes.sync_functions.clone_from(&async_units);
            let mut first_round = changes.clone();
            objects.rewrites(ctx, |_| Round::First, &mut first_round);
            let mut other = self.compile(&first_round).errors;
            let has_ref_error = |errors: &[LintDiagnostic], unit| {
                errors.iter().any(|it| it.category == ErrorCategory::Refs && is_inside(it, unit))
            };
            let needs_second: FxHashSet<Span> =
                ref_units.iter().copied().filter(|unit| !has_ref_error(&other, *unit)).collect();
            if needs_second.is_empty() {
                changes = first_round;
            } else {
                let round = |unit: Span| {
                    if needs_second.contains(&unit) { Round::Second } else { Round::First }
                };
                objects.rewrites(ctx, round, &mut changes);
                other = self.compile(&changes).errors;
            }
            let is_from_other = |error: &LintDiagnostic| {
                let units = match error.category {
                    ErrorCategory::Refs => &ref_units,
                    ErrorCategory::Purity => &async_units,
                    _ => return false,
                };
                units.iter().any(|unit| is_inside(error, *unit))
            };
            errors.retain(|error| !is_from_other(error));
            errors.extend(other.into_iter().filter(is_from_other));
        }
        let repeated = RepeatedUses::find(errors, ctx);
        if !repeated.is_empty() {
            repeated.rewrites(&mut changes);
            repeated.repeat(&self.compile(&changes).errors, errors, ctx);
        }
        repeat_checks(errors, ctx);
    }

    /// Gives errors without a place the one that the original has.
    ///
    /// The crate puts such an error at the name of the function. If the original has none either, the
    /// plugin cannot report the error.
    fn place_lost_errors(
        &self,
        changes: &Rewrites,
        units: &[Span],
        errors: &mut Vec<LintDiagnostic>,
    ) {
        let mut lost_units = vec![];
        errors.retain_mut(|error| {
            let Some(unit) = units.iter().find(|unit| is_at_head(error, **unit, self.ctx)) else {
                return true;
            };
            let is_placed = place_lost_error(error, *unit, self.ctx);
            if !is_placed {
                lost_units.push(*unit);
            }
            is_placed
        });
        if lost_units.is_empty() {
            return;
        }
        // The crate can fail at new code that the original writes without a problem, and then drops the
        // other errors of the function
        for error in self.run_crate(changes, Goal::ErrorsBeforeNewCode).errors {
            if let Some(unit) = lost_units.iter().find(|unit| is_inside(&error, **unit))
                && !is_at_head(&error, *unit, self.ctx)
                && !errors.iter().any(|known| is_same(known, &error))
            {
                errors.push(error);
            }
        }
    }

    /// Finds all values that a callback needs, for the lists of dependencies that have an error.
    ///
    /// The crate only names the missing ones. So the copy has empty lists, and then all of them are missing.
    fn inferred_dependencies(
        &self,
        errors: &[LintDiagnostic],
        changes: &Rewrites,
    ) -> DependencyLists {
        // The original only knows the range of the list in a file that Babel parsed
        if !is_typescript_file(self.ctx) {
            return DependencyLists::default();
        }
        let lists: FxHashSet<Span> =
            errors.iter().filter_map(|error| dependency_list_of(error, self.ctx)).collect();
        if lists.is_empty() {
            return DependencyLists::default();
        }
        let mut changes = changes.clone();
        changes.empty_lists.clone_from(&lists);
        let mut found: DependencyLists = lists.into_iter().map(|list| (list, vec![])).collect();
        for error in self.run_crate(&changes, Goal::AllMissing).errors.iter().chain(errors) {
            if let Some(list) = dependency_list_of(error, self.ctx)
                && let Some(names) = found.get_mut(&list)
            {
                for name in missing_dependencies(error) {
                    if names.iter().all(|known| known != name) {
                        names.push(name.to_string());
                    }
                }
            }
        }
        found
    }

    fn compile(&self, changes: &Rewrites) -> Compiled {
        self.run_crate(changes, Goal::Errors)
    }

    fn run_crate(&self, changes: &Rewrites, goal: Goal) -> Compiled {
        let ctx = self.ctx;
        let mut options = self.options.clone();
        let environment = &mut options.environment;
        match goal {
            Goal::Errors | Goal::ErrorsBeforeNewCode => {}
            Goal::AllMissing => {
                let mode = &mut environment.validate_exhaustive_effect_dependencies;
                if *mode != ExhaustiveEffectDepsMode::Off {
                    *mode = ExhaustiveEffectDepsMode::All;
                }
            }
            // With an error of this check, the crate does not compare the list
            Goal::AllInferred => environment.validate_exhaustive_memoization_dependencies = false,
        }
        let emits = goal == Goal::Errors;
        // The parsers of the original build no nodes for parentheses. The compiler handles some of them
        // as unknown syntax
        let needs_copy = !changes.is_empty()
            || ctx.nodes().contains(AstType::ParenthesizedExpression)
            || ctx.nodes().contains(AstType::TSThisParameter);
        if !needs_copy {
            let program = ctx.nodes().program();
            return find_errors(program, ctx.semantic(), ctx.allocator(), options, emits);
        }
        let allocator = Allocator::default();
        let mut parsed = Source::from_str(ctx.source_text(), *ctx.source_type(), &allocator)
            .parse_with_options(ParseOptions { preserve_parens: false, ..ParseOptions::default() });
        JoinedChains.visit_program(&mut parsed.program);
        if !is_typescript_file(ctx) {
            NoThisParameters.visit_program(&mut parsed.program);
        }
        changes.apply(&mut parsed.program, &allocator);
        // The compiler reads the nodes and scopes, and none of what else a rule can ask for
        let mut semantic = SemanticBuilder::new_linter()
            .with_cfg(false)
            .with_class_table(false)
            .with_check_syntax_error(false)
            .build(&parsed.program)
            .semantic;
        changes.link_printed_catch(&mut semantic);
        let mut compiled = find_errors(&parsed.program, &semantic, &allocator, options, emits);
        for error in &mut compiled.errors {
            changes.restore(error);
        }
        compiled
    }
}

/// Where an error stands. All errors of the crate have a place.
pub fn place_of(error: &LintDiagnostic) -> Option<Span> {
    error.diagnostic.labels.first().map(|label| Span::sized(label.offset(), label.len()))
}

fn is_inside(error: &LintDiagnostic, unit: Span) -> bool {
    place_of(error).is_some_and(|place| unit.contains_inclusive(place))
}

/// Whether the compiler stopped in a function because of an error, and so did not get to later checks.
fn has_stopped(errors: &[LintDiagnostic], unit: Span) -> bool {
    errors.iter().any(|error| {
        let message = &error.diagnostic.message;
        let is_last = error.category == ErrorCategory::Invariant
            || message.starts_with("[hoisting]")
            || message.starts_with("Support functions with unreachable code");
        is_last && is_inside(error, unit)
    })
}

fn is_same(a: &LintDiagnostic, b: &LintDiagnostic) -> bool {
    a.category == b.category
        && a.diagnostic.message == b.diagnostic.message
        && a.diagnostic.labels == b.diagnostic.labels
}

/// Whether the crate knew no place for an error and took the head of the function.
fn is_at_head(error: &LintDiagnostic, unit: Span, ctx: &LintContext<'_>) -> bool {
    let [label] = error.diagnostic.labels.as_slice() else { return false };
    if label.label() != Some(&error.diagnostic.message) {
        return false;
    }
    let place = Span::sized(label.offset(), label.len());
    unit.contains_inclusive(place)
        && (place.start == unit.start
            || ctx.nodes().iter().any(|node| match node.kind() {
                AstKind::Function(it) => {
                    it.span == unit && it.id.as_ref().is_some_and(|id| id.span == place)
                }
                _ => false,
            }))
}

fn is_async_function(unit: Span, ctx: &LintContext<'_>) -> bool {
    ctx.nodes().iter().any(|node| match node.kind() {
        AstKind::Function(it) => it.span == unit && it.r#async,
        AstKind::ArrowFunctionExpression(it) => it.span == unit && it.r#async,
        _ => false,
    })
}

/// Compiles a program and keeps the errors.
fn find_errors<'a>(
    program: &Program<'a>,
    semantic: &Semantic<'_>,
    allocator: &'a Allocator,
    options: PluginOptions,
    emits: bool,
) -> Compiled {
    if !emits {
        let errors = oxc_react_compiler::lint(program, semantic, allocator, options).diagnostics;
        return Compiled { errors, units: vec![] };
    }
    let options = PluginOptions { no_emit: true, ..options };
    let mut outcomes = vec![];
    let result = oxc_react_compiler::compile_with_outcomes(
        program,
        semantic,
        allocator,
        options,
        &mut outcomes,
    );
    let (CompileResult::Success { diagnostics, .. } | CompileResult::Fatal { diagnostics }) =
        result;
    let categorize = |diagnostic: OxcDiagnostic| {
        let category = CATEGORIES.into_iter().find(|category| category.matches(&diagnostic))?;
        Some(LintDiagnostic { category, diagnostic })
    };
    Compiled {
        errors: diagnostics.into_vec().into_iter().filter_map(categorize).collect(),
        units: outcomes.into_iter().map(|outcome| outcome.span).collect(),
    }
}

/// Every category of the crate.
const CATEGORIES: [ErrorCategory; 24] = [
    ErrorCategory::Hooks,
    ErrorCategory::CapitalizedCalls,
    ErrorCategory::StaticComponents,
    ErrorCategory::UseMemo,
    ErrorCategory::VoidUseMemo,
    ErrorCategory::PreserveManualMemo,
    ErrorCategory::MemoDependencies,
    ErrorCategory::IncompatibleLibrary,
    ErrorCategory::Immutability,
    ErrorCategory::Globals,
    ErrorCategory::Refs,
    ErrorCategory::EffectExhaustiveDependencies,
    ErrorCategory::EffectSetState,
    ErrorCategory::EffectDerivationsOfState,
    ErrorCategory::ErrorBoundaries,
    ErrorCategory::Purity,
    ErrorCategory::RenderSetState,
    ErrorCategory::Invariant,
    ErrorCategory::Todo,
    ErrorCategory::Syntax,
    ErrorCategory::UnsupportedSyntax,
    ErrorCategory::Config,
    ErrorCategory::Gating,
    ErrorCategory::Suppression,
];

/// Reads `(a?.b)?.c` as `a?.b?.c`, because the parsers of the original build the same tree for both.
///
/// `Compiler::run_crate` runs it on its own copy of the program.
struct JoinedChains;

impl<'a> VisitMut<'a> for JoinedChains {
    fn visit_call_expression(&mut self, call: &mut CallExpression<'a>) {
        if call.optional {
            join_chain(&mut call.callee);
        }
        walk_mut::walk_call_expression(self, call);
    }

    fn visit_static_member_expression(&mut self, member: &mut StaticMemberExpression<'a>) {
        if member.optional {
            join_chain(&mut member.object);
        }
        walk_mut::walk_static_member_expression(self, member);
    }

    fn visit_computed_member_expression(&mut self, member: &mut ComputedMemberExpression<'a>) {
        if member.optional {
            join_chain(&mut member.object);
        }
        walk_mut::walk_computed_member_expression(self, member);
    }
}

/// Drops the parameter in `function f(this: T) {}`, as Hermes does.
///
/// `Compiler::run_crate` runs it on its own copy of a program that the original reads as Flow.
struct NoThisParameters;

impl<'a> VisitMut<'a> for NoThisParameters {
    fn visit_function(&mut self, function: &mut Function<'a>, flags: ScopeFlags) {
        function.this_param = None;
        walk_mut::walk_function(self, function, flags);
    }
}

fn join_chain(expression: &mut Expression<'_>) {
    expression.replace_with(|expression| match expression {
        Expression::ChainExpression(chain) => chain.unbox().expression.into(),
        expression => expression,
    });
}
