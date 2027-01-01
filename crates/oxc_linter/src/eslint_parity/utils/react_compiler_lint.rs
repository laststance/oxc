//! Runs the React Compiler the way `eslint-plugin-react-hooks` does.
//!
//! The plugin has one rule per category of compiler errors, and all of them share one run. The crate
//! `oxc_react_compiler` finds the errors. It belongs to upstream and follows the main branch of React, so
//! it differs from the compiler in the plugin. What can be handled on this side is in these files:
//!
//! - `react_compiler_rewrite.rs` changes a copy of the program where the crate reads more syntax.
//! - `react_compiler_refs.rs` finds objects that count as refs there.
//! - `react_compiler_places.rs` goes from the places of the crate to the ones of the original.
//! - `react_compiler_printer.rs` writes the errors like the plugin.
//!
//! Names follow `src/shared/RunReactCompiler.ts` and `ReactCompiler.ts` in the plugin.

use std::rc::Rc;

use cow_utils::CowUtils;
use rustc_hash::FxHashSet;
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Map, Value};

use oxc_allocator::{Allocator, ReplaceWith};
use oxc_ast::{
    AstKind, AstType,
    ast::{
        BindingPattern, CallExpression, ComputedMemberExpression, Declaration,
        ExportDefaultDeclarationKind, Expression, Function, Program, PropertyKey, Statement,
        StaticMemberExpression, TSTypeOperatorOperator,
    },
};
use oxc_ast_visit::{VisitMut, walk_mut};
use oxc_diagnostics::OxcDiagnostic;
use oxc_ecmascript::BoundNames;
use oxc_parser::{ParseOptions, Source};
use oxc_react_compiler::{
    CompilationMode, CompileResult, CompilerTarget, DynamicGatingConfig, EnvironmentConfig, ErrorCategory,
    ExhaustiveEffectDepsMode, GatingConfig, LintDiagnostic, PluginOptions,
    source_may_contain_hook_call,
};
use oxc_semantic::{NodeId, Semantic, SemanticBuilder};
use oxc_span::{GetSpan, Span};
use oxc_syntax::scope::ScopeFlags;

use crate::{
    context::LintContext,
    eslint_parity::source_code::is_line_break,
    eslint_parity::utils::{
        react_compiler_dependencies::{
            add_callback_variables, dependency_list_of, missing_dependencies,
        },
        react_compiler_memoization::Comparison,
        react_compiler_places::place_lost_error,
        react_compiler_printer::{DependencyLists, Printer},
        react_compiler_refs::{RefObjects, RepeatedUses, Round, repeat_checks},
        react_compiler_rewrite::{self, Refusal, Rewrites, find_refused_units,
            find_shared_callbacks, find_unwritable_loop},
        scope_manager::{Definition, DefinitionKind, ScopeKind},
    },
};

/// One error of the compiler, as the original reports it.
#[derive(Debug, Clone)]
pub struct CompilerReport {
    pub category: ErrorCategory,
    pub message: String,
    pub span: Span,
    pub suggestion: Option<Suggestion>,
}

/// Title of a suggestion, and the code that it puts in place of a range.
pub type Suggestion = (&'static str, Span, String);

/// Runs of the compiler over one file, by the options they ran with.
///
/// `FileCache` holds it. All rules of a config mostly have the same options, and then share one run.
pub type CompilerRuns = Vec<(CompilerOptions, Rc<[CompilerReport]>)>;

/// Options of the React Compiler and its `environment`, as the config of a rule gives them.
///
/// The original takes any object. Unknown names have no effect.
#[derive(Debug, Default, Clone, PartialEq, Eq, Deserialize, JsonSchema)]
pub struct CompilerOptions(Box<Map<String, Value>>);

impl CompilerOptions {
    /// A text in lowercase, the way `parsePluginOptions` reads it.
    fn text(&self, name: &str) -> Option<String> {
        self.0.get(name)?.as_str().map(|text| text.cow_to_ascii_lowercase().into_owned())
    }
}

/// Reports the errors of one category.
///
/// Every rule about the React Compiler calls it once per file.
///
/// @param `options` - The options that the config gives the rule, or an empty object.
pub fn check(ctx: &LintContext<'_>, category: ErrorCategory, options: &CompilerOptions) {
    for report in ctx.compiler_reports(options).iter().filter(|it| it.category == category) {
        let diagnostic = OxcDiagnostic::warn(report.message.clone()).with_label(report.span);
        match &report.suggestion {
            Some((title, span, text)) => ctx.diagnostic_with_suggestion(diagnostic, |fixer| {
                fixer.replace(*span, text.clone()).with_message(*title)
            }),
            None => ctx.diagnostic(diagnostic),
        }
    }
}

/// `runReactCompiler`: compiles the file and keeps the errors.
pub fn run(ctx: &LintContext<'_>, options: &CompilerOptions) -> Rc<[CompilerReport]> {
    let program = ctx.nodes().program();
    if !program.body.iter().any(may_be_react_code) || !may_compile(ctx, options) {
        return Rc::new([]);
    }
    let compiler = Compiler { ctx, options };
    let compiled = compiler.compile(&Rewrites::default());
    if compiled.errors.is_empty() && compiled.units.is_empty() || is_refused(ctx) {
        return Rc::new([]);
    }
    let changes = react_compiler_rewrite::find(ctx, &compiled.units);
    let compiled = if changes.is_empty() { compiled } else { compiler.compile(&changes) };
    let found = compiler.find_errors(compiled, &changes);
    let lists = compiler.inferred_dependencies(&found, &changes);
    let reports = Printer::new(ctx, &found, lists).print_all();
    reports.into_iter().filter(|report| is_checked(report.category, options)).collect()
}

/// Errors of one run of the crate.
struct Compiled {
    errors: Vec<LintDiagnostic>,
    /// The functions that it compiled. Each one has its own errors.
    units: Vec<Span>,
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
struct Compiler<'c, 'a> {
    ctx: &'c LintContext<'a>,
    options: &'c CompilerOptions,
}

impl Compiler<'_, '_> {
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
            compiler_options(self.options).environment.validate_exhaustive_memoization_dependencies;
        for &unit in &units {
            let has_stopped = errors
                .iter()
                .any(|it| it.category == ErrorCategory::Invariant && is_inside(it, unit));
            if has_stopped {
                continue;
            }
            if checks_memo_dependencies {
                add_callback_variables(unit, &mut errors, changes, ctx);
            }
            if let Some(error) = find_unwritable_loop(unit, changes, ctx) {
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
        let environment = compiler_options(self.options).environment;
        let keeps_lists = environment.enable_preserve_existing_memoization_guarantees;
        if !keeps_lists && !environment.validate_preserve_existing_memoization_guarantees {
            return;
        }
        let has_stopped = |errors: &[LintDiagnostic], unit: Span| {
            errors.iter().any(|it| it.category == ErrorCategory::Invariant && is_inside(it, unit))
        };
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
                let round = |unit: Span| match needs_second.contains(&unit) {
                    true => Round::Second,
                    false => Round::First,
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
        let mut options = compiler_options(self.options);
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

/// Whether the original gets to the check of a category with the modes in the options.
///
/// `run` calls it, because the crate checks everything whatever the modes are.
fn is_checked(category: ErrorCategory, options: &CompilerOptions) -> bool {
    // The original stops at the first function in a mode that it does not know
    let is_known_mode = options.0.get("compilationMode").is_none_or(|_| {
        options.text("compilationMode").is_some_and(|mode| mode.parse::<CompilationMode>().is_ok())
    });
    let output_mode = options.text("outputMode");
    is_known_mode
        && match output_mode.as_deref().unwrap_or("lint") {
            "lint" => true,
            "client" | "ssr" => !matches!(
                category,
                ErrorCategory::StaticComponents
                    | ErrorCategory::EffectSetState
                    | ErrorCategory::ErrorBoundaries
            ),
            // The check for `useMemo` without a value comes before the first look at the mode
            _ => category == ErrorCategory::VoidUseMemo,
        }
}

/// Whether the compiler can pick a function of the file.
///
/// By default it only compiles functions with JSX, a call of a hook, or a directive that asks for it.
/// Upstream's `may_contain_react_code` has the same check. An option can change what it picks.
fn may_compile(ctx: &LintContext<'_>, options: &CompilerOptions) -> bool {
    !options.0.is_empty()
        || [AstType::JSXElement, AstType::JSXFragment, AstType::Directive]
            .into_iter()
            .any(|kind| ctx.nodes().contains(kind))
        || source_may_contain_hook_call(ctx.source_text())
        // The search in the text does not find `(useName)()`
        || ctx.nodes().contains(AstType::ParenthesizedExpression)
            && ctx.nodes().iter().any(|node| {
                matches!(node.kind(), AstKind::CallExpression(call)
                    if matches!(call.callee, Expression::ParenthesizedExpression(_)))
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

/// Whether the parser of the original refuses the file. It then compiles nothing and reports nothing.
fn is_refused(ctx: &LintContext<'_>) -> bool {
    let is_typescript = is_typescript_file(ctx);
    let is_strict_at = |node: NodeId| {
        // Hermes reads every file as a script
        is_typescript && ctx.module_record().has_module_syntax
            || ctx.nodes().ancestor_kinds(node).any(is_strict)
    };
    let is_reserved = |name: &str| matches!(name, "eval" | "arguments");
    // Hermes takes these as names in strict mode
    let is_keyword = |name: &str| {
        is_typescript
            && matches!(
                name,
                "implements"
                    | "interface"
                    | "let"
                    | "package"
                    | "private"
                    | "protected"
                    | "public"
                    | "static"
                    | "yield"
            )
    };
    let has_wrong_syntax = ctx.nodes().iter().any(|node| match node.kind() {
        // Hermes knows the types of Flow, and Flow has none of these. It also reads no `static { }`
        AstKind::TSNonNullExpression(_)
        | AstKind::TSSatisfiesExpression(_)
        | AstKind::TSNamespaceDeclaration(_)
        | AstKind::TSTemplateLiteralType(_)
        | AstKind::StaticBlock(_) => !is_typescript,
        // Babel only reads them with a plugin that the original does not turn on
        // It takes `<any>a` for JSX in a `.ts` file too
        AstKind::Decorator(_) | AstKind::AccessorProperty(_) | AstKind::TSTypeAssertion(_) => true,
        // `{ 1n: 2 }`
        AstKind::BigIntLiteral(literal) if !is_typescript => {
            let key = match ctx.nodes().parent_kind(node.id()) {
                AstKind::ObjectProperty(it) => &it.key,
                AstKind::BindingProperty(it) => &it.key,
                AstKind::PropertyDefinition(it) => &it.key,
                AstKind::MethodDefinition(it) => &it.key,
                _ => return false,
            };
            matches!(key, PropertyKey::StaticBigIntLiteral(key) if key.span == literal.span)
        }
        // `function App({ name }?: Props) {}`
        AstKind::FormalParameter(parameter) => {
            parameter.optional && !parameter.pattern.is_binding_identifier()
        }
        // `<p id={} />`
        AstKind::JSXEmptyExpression(_) => {
            matches!(ctx.nodes().ancestor_kinds(node.id()).nth(1), Some(AstKind::JSXAttribute(_)))
        }
        // Hermes takes no cast as the target of an assignment
        AstKind::TSAsExpression(cast) if !is_typescript => {
            let target = match ctx.nodes().parent_kind(node.id()) {
                AstKind::AssignmentExpression(it) => it.left.span(),
                AstKind::AssignmentTargetWithDefault(it) => it.binding.span(),
                AstKind::AssignmentTargetPropertyProperty(it) => it.binding.span(),
                AstKind::ForOfStatement(it) => it.left.span(),
                AstKind::ForInStatement(it) => it.left.span(),
                AstKind::UpdateExpression(_)
                | AstKind::ArrayAssignmentTarget(_)
                | AstKind::AssignmentTargetRest(_) => cast.span,
                _ => return false,
            };
            target == cast.span
        }
        // `()` and `=>` in two lines. Hermes accepts that behind `async`, and Babel only with types
        AstKind::ArrowFunctionExpression(it) => {
            let is_accepted = it.r#async
                && (!is_typescript || it.return_type.is_some() || it.type_parameters.is_some());
            let end = it.return_type.as_ref().map_or(it.params.span.end, |it| it.span.end);
            let between = ctx.source_range(Span::new(end, it.body.span().start));
            let mut before_arrow = between.split("=>").take(1);
            !is_accepted && before_arrow.any(|text| text.contains(is_line_break))
        }
        // Flow has none of these either
        AstKind::TSTypeOperator(it) => {
            !is_typescript && it.operator == TSTypeOperatorOperator::Readonly
        }
        AstKind::Class(it) => !is_typescript && it.r#abstract,
        AstKind::PropertyDefinition(it) => !is_typescript && it.accessibility.is_some(),
        AstKind::MethodDefinition(it) => !is_typescript && it.accessibility.is_some(),
        AstKind::WithStatement(_) => is_typescript && is_strict_at(node.id()),
        // `if (a) function f() {}` and `a: function f() {}`
        AstKind::Function(it) => {
            it.is_declaration()
                && match ctx.nodes().parent_kind(node.id()) {
                    AstKind::IfStatement(_) => is_typescript && is_strict_at(node.id()),
                    AstKind::LabeledStatement(_) => !is_typescript || is_strict_at(node.id()),
                    // `for (;;) function f() {}`
                    AstKind::ForStatement(_)
                    | AstKind::ForInStatement(_)
                    | AstKind::ForOfStatement(_)
                    | AstKind::WhileStatement(_)
                    | AstKind::DoWhileStatement(_) => true,
                    _ => false,
                }
        }
        AstKind::FormalParameters(it) => {
            let mut names = FxHashSet::default();
            let mut has_twice = false;
            it.bound_names(&mut |id| has_twice |= !names.insert(id.name));
            has_twice && is_typescript && is_strict_at(node.id())
        }
        // `delete name` in strict mode
        AstKind::UnaryExpression(it) => {
            it.operator.is_delete()
                && it.argument.without_parentheses().is_identifier_reference()
                && is_strict_at(node.id())
        }
        // `let eval` and `eval = 1` in strict mode
        AstKind::BindingIdentifier(id) => {
            (is_reserved(&id.name) || is_keyword(&id.name)) && is_strict_at(node.id())
        }
        AstKind::IdentifierReference(id) => {
            (is_reserved(&id.name) && ctx.scoping().get_reference(id.reference_id()).is_write()
                || is_keyword(&id.name))
                && is_strict_at(node.id())
        }
        _ => false,
    });
    has_wrong_syntax || has_duplicate_declaration(ctx)
}

/// Whether the code inside of a node runs in strict mode because of that node.
///
/// `is_refused` calls it for files without `import` and `export`.
fn is_strict(kind: AstKind<'_>) -> bool {
    match kind {
        AstKind::Class(_) => true,
        AstKind::Function(function) => function.has_use_strict_directive(),
        AstKind::ArrowFunctionExpression(arrow) => arrow.has_use_strict_directive(),
        AstKind::Program(program) => program.has_use_strict_directive(),
        _ => false,
    }
}

/// Whether Babel refuses the file because a name is declared twice.
///
/// Its scopes keep the first declaration of a name and compare each later one with that, so
/// `function A() {}` and then `import { A }` is fine, but not the other way round.
fn has_duplicate_declaration(ctx: &LintContext<'_>) -> bool {
    let is_typescript = is_typescript_file(ctx);
    let scopes = ctx.scope_manager();
    scopes.variables.iter().any(|variable| {
        // `catch (a) { let a }`
        if let Some(upper) = scopes.scopes[variable.scope].upper
            && scopes.scopes[upper].kind == ScopeKind::Catch
            && scopes.scopes[upper]
                .variables
                .iter()
                .any(|&it| scopes.variables[it].name == variable.name)
        {
            return true;
        }
        // Its parser for TypeScript lets no second function or `var` use the name of a function that
        // stands in a module or a block. In another function that is fine
        let has_unique_functions = is_typescript
            && ctx.module_record().has_module_syntax
            && matches!(scopes.scopes[variable.scope].kind, ScopeKind::Module | ScopeKind::Block);
        let mut defs: Vec<_> = variable.defs.iter().collect();
        defs.sort_by_key(|def| def.name.start);
        let mut kinds = defs.into_iter().filter_map(|def| declaration_kind(ctx, def));
        let Some(first) = kinds.next() else { return false };
        kinds.any(|kind| match (first, kind) {
            (_, DeclarationKind::Let)
            | (
                DeclarationKind::Let
                | DeclarationKind::Const
                | DeclarationKind::Import
                | DeclarationKind::NamedImport,
                DeclarationKind::Const
                | DeclarationKind::Import
                | DeclarationKind::NamedImport
                | DeclarationKind::Function
                | DeclarationKind::Var,
            )
            | (DeclarationKind::Parameter, DeclarationKind::Const) => true,
            // The parser for TypeScript checks this by itself, but not for `import { name }`
            (_, DeclarationKind::Const | DeclarationKind::Import) => is_typescript,
            (DeclarationKind::Function, DeclarationKind::Function | DeclarationKind::Var)
            | (DeclarationKind::Var, DeclarationKind::Function) => has_unique_functions,
            _ => false,
        })
    })
}

/// `binding.kind` in Babel. A class counts as `let` there.
#[derive(Clone, Copy)]
enum DeclarationKind {
    Let,
    Const,
    Var,
    Import,
    /// `import { name }`.
    NamedImport,
    Function,
    Parameter,
}

fn declaration_kind(ctx: &LintContext<'_>, def: &Definition) -> Option<DeclarationKind> {
    let nodes = ctx.nodes();
    Some(match def.kind {
        DefinitionKind::ImportBinding => match nodes.kind(def.node) {
            AstKind::ImportSpecifier(_) => DeclarationKind::NamedImport,
            _ => DeclarationKind::Import,
        },
        DefinitionKind::ClassName => DeclarationKind::Let,
        DefinitionKind::Parameter => DeclarationKind::Parameter,
        DefinitionKind::FunctionName => match nodes.kind(def.node) {
            AstKind::Function(function) if function.body.is_some() => DeclarationKind::Function,
            _ => return None,
        },
        DefinitionKind::Variable => match nodes.parent_kind(def.node) {
            AstKind::VariableDeclaration(it) if it.kind.is_var() => DeclarationKind::Var,
            AstKind::VariableDeclaration(it) if it.kind.is_lexical() && !it.kind.is_const() => {
                DeclarationKind::Let
            }
            _ => DeclarationKind::Const,
        },
        _ => return None,
    })
}

/// Whether the original reads the file with Babel's parser. It reads all others with Hermes.
pub fn is_typescript_file(ctx: &LintContext<'_>) -> bool {
    ctx.file_path().extension().is_some_and(|extension| extension == "ts" || extension == "tsx")
}

/// `checkTopLevelNode`: whether a statement can hold a component or a hook.
fn may_be_react_code(statement: &Statement<'_>) -> bool {
    match statement {
        Statement::ExportDeclaration(export) => is_react_declaration(&export.declaration),
        Statement::ExportDefaultDeclaration(export) => match &export.declaration {
            ExportDefaultDeclarationKind::FunctionDeclaration(function) => {
                function.is_function_declaration()
                    && (function.id.is_none() || is_react_function(function))
            }
            declaration => declaration.as_expression().is_some_and(is_function_expression),
        },
        _ => statement.as_declaration().is_some_and(is_react_declaration),
    }
}

fn is_react_declaration(declaration: &Declaration<'_>) -> bool {
    match declaration {
        Declaration::FunctionDeclaration(function) => {
            function.is_function_declaration() && is_react_function(function)
        }
        Declaration::VariableDeclaration(declaration) => {
            declaration.declarations.iter().any(|declarator| {
                matches!(&declarator.id, BindingPattern::BindingIdentifier(id)
                    if is_react_name(&id.name))
                    && declarator.init.as_ref().is_some_and(is_function_expression)
            })
        }
        _ => false,
    }
}

fn is_react_function(function: &Function<'_>) -> bool {
    function.id.as_ref().is_some_and(|id| is_react_name(&id.name))
}

fn is_function_expression(expression: &Expression<'_>) -> bool {
    matches!(
        expression.without_parentheses(),
        Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_)
    )
}

/// Name of a component or a hook.
pub fn is_react_name(name: &str) -> bool {
    let is_upper = |char: char| char.is_ascii_uppercase();
    name.starts_with(is_upper)
        || name
            .strip_prefix("use")
            .is_some_and(|rest| rest.starts_with(|char| is_upper(char) || char.is_ascii_digit()))
}

/// `COMPILER_OPTIONS` of the original, with the options of the config on top.
fn compiler_options(options: &CompilerOptions) -> PluginOptions {
    let text = |name: &str| options.text(name);
    let options = &options.0;
    let flag = |name: &str| options.get(name).and_then(Value::as_bool);
    let names = |name: &str| options.get(name).and_then(string_list);
    let gating = |value: &Value| {
        Some(GatingConfig {
            source: value.get("source")?.as_str()?.to_string(),
            import_specifier_name: value.get("importSpecifierName")?.as_str()?.to_string(),
        })
    };
    let mut result = PluginOptions {
        flow_suppressions: false,
        // The original also sets three that are on by default: `validateRefAccessDuringRender`,
        // `validateNoSetStateInRender` and `validateHooksUsage`. Another one,
        // `validateNoFreezingKnownMutableFunctions`, changes nothing in either compiler
        environment: EnvironmentConfig {
            validate_no_set_state_in_effects: true,
            validate_no_jsx_in_try_statements: true,
            validate_no_impure_functions_in_render: true,
            validate_static_components: true,
            validate_no_void_use_memo: true,
            validate_no_capitalized_calls: Some(vec![]),
            validate_no_derived_computations_in_effects: true,
            report_upstream_syntax_todos: true,
            ..EnvironmentConfig::default()
        },
        ..PluginOptions::default()
    };
    if let Some(mode) = text("compilationMode").and_then(|mode| mode.parse().ok()) {
        result.compilation_mode = mode;
    }
    if let Some(threshold) = text("panicThreshold").and_then(|threshold| threshold.parse().ok()) {
        result.panic_threshold = threshold;
    }
    if let Some(mode) = text("outputMode") {
        result.output_mode = mode.parse().ok();
    }
    if let Some(target) = options.get("target") {
        result.target = match target.as_str() {
            Some(version) => CompilerTarget::Version(version.to_string()),
            None => CompilerTarget::MetaInternal {
                kind: "donotuse_meta_internal".to_string(),
                runtime_module: target
                    .get("runtimeModule")
                    .and_then(Value::as_str)
                    .unwrap_or("react")
                    .to_string(),
            },
        };
    }
    result.gating = options.get("gating").and_then(gating);
    result.dynamic_gating = options
        .get("dynamicGating")
        .and_then(|gating| gating.get("source")?.as_str())
        .map(|source| DynamicGatingConfig { source: source.to_string() });
    result.eslint_suppression_rules = names("eslintSuppressionRules");
    result.custom_opt_out_directives = names("customOptOutDirectives");
    if let Some(value) = flag("flowSuppressions") {
        result.flow_suppressions = value;
    }
    if let Some(value) = flag("ignoreUseNoForget") {
        result.ignore_use_no_forget = value;
    }
    if let Some(environment) = options.get("environment") {
        set_environment(&mut result.environment, environment);
    }
    result
}

fn string_list(value: &Value) -> Option<Vec<String>> {
    let names = value.as_array()?.iter();
    Some(names.filter_map(|name| name.as_str().map(ToString::to_string)).collect())
}

/// Copies the settings of `EnvironmentConfigSchema` that a config gives. Others have no effect.
fn set_environment(config: &mut EnvironmentConfig, environment: &Value) {
    let flags = [
        (
            "enablePreserveExistingMemoizationGuarantees",
            &mut config.enable_preserve_existing_memoization_guarantees,
        ),
        (
            "validatePreserveExistingMemoizationGuarantees",
            &mut config.validate_preserve_existing_memoization_guarantees,
        ),
        (
            "validateExhaustiveMemoizationDependencies",
            &mut config.validate_exhaustive_memoization_dependencies,
        ),
        ("enableForest", &mut config.enable_forest),
        ("enableOptionalDependencies", &mut config.enable_optional_dependencies),
        ("enableNameAnonymousFunctions", &mut config.enable_name_anonymous_functions),
        ("validateHooksUsage", &mut config.validate_hooks_usage),
        ("validateRefAccessDuringRender", &mut config.validate_ref_access_during_render),
        ("validateNoSetStateInRender", &mut config.validate_no_set_state_in_render),
        ("enableUseKeyedState", &mut config.enable_use_keyed_state),
        ("validateNoSetStateInEffects", &mut config.validate_no_set_state_in_effects),
        (
            "validateNoDerivedComputationsInEffects",
            &mut config.validate_no_derived_computations_in_effects,
        ),
        (
            "validateNoDerivedComputationsInEffects_exp",
            &mut config.validate_no_derived_computations_in_effects_exp,
        ),
        ("validateNoJSXInTryStatements", &mut config.validate_no_jsx_in_try_statements),
        ("validateStaticComponents", &mut config.validate_static_components),
        ("validateSourceLocations", &mut config.validate_source_locations),
        ("validateNoImpureFunctionsInRender", &mut config.validate_no_impure_functions_in_render),
        (
            "enableAssumeHooksFollowRulesOfReact",
            &mut config.enable_assume_hooks_follow_rules_of_react,
        ),
        (
            "enableTransitivelyFreezeFunctionExpressions",
            &mut config.enable_transitively_freeze_function_expressions,
        ),
        ("enableFunctionOutlining", &mut config.enable_function_outlining),
        ("enableJsxOutlining", &mut config.enable_jsx_outlining),
        ("assertValidMutableRanges", &mut config.assert_valid_mutable_ranges),
        ("throwUnknownException__testonly", &mut config.throw_unknown_exception_testonly),
        (
            "enableCustomTypeDefinitionForReanimated",
            &mut config.enable_custom_type_definition_for_reanimated,
        ),
        (
            "enableTreatRefLikeIdentifiersAsRefs",
            &mut config.enable_treat_ref_like_identifiers_as_refs,
        ),
        (
            "enableTreatSetIdentifiersAsStateSetters",
            &mut config.enable_treat_set_identifiers_as_state_setters,
        ),
        ("validateNoVoidUseMemo", &mut config.validate_no_void_use_memo),
        (
            "enableAllowSetStateFromRefsInEffects",
            &mut config.enable_allow_set_state_from_refs_in_effects,
        ),
        ("enableVerboseNoSetStateInEffect", &mut config.enable_verbose_no_set_state_in_effect),
    ];
    for (name, flag) in flags {
        if let Some(value) = environment.get(name).and_then(Value::as_bool) {
            *flag = value;
        }
    }
    if let Some(value) = environment.get("enableResetCacheOnSourceFileChanges") {
        config.enable_reset_cache_on_source_file_changes = value.as_bool();
    }
    if let Some(macros) = environment.get("customMacros") {
        config.custom_macros = string_list(macros);
    }
    if let Some(names) = environment.get("validateNoCapitalizedCalls") {
        config.validate_no_capitalized_calls = string_list(names);
    }
    if let Some(names) = environment.get("validateBlocklistedImports") {
        config.validate_blocklisted_imports = string_list(names);
    }
    if let Some(mode) = environment.get("validateExhaustiveEffectDependencies") {
        config.validate_exhaustive_effect_dependencies = match mode.as_str() {
            Some("all") => ExhaustiveEffectDepsMode::All,
            Some("missing-only") => ExhaustiveEffectDepsMode::MissingOnly,
            Some("extra-only") => ExhaustiveEffectDepsMode::ExtraOnly,
            _ => ExhaustiveEffectDepsMode::Off,
        };
    }
}
