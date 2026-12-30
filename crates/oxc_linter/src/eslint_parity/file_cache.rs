use std::cell::{OnceCell, RefCell};

use smallvec::SmallVec;

use super::utils::{
    esquery, react::ReactFile, react_you_might_not_need_an_effect::EffectIndex,
    scope_manager::ScopeManager,
};
use crate::context::LintContext;

/// What it means for a report of `no-unused-vars` that another rule marks a variable as used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarkEffect {
    /// The report says that something is unused, so it goes away.
    Drops,
    /// The report says that something is used, so it only stays with the mark.
    Keeps,
}

/// A report of `no-unused-vars` that depends on what other rules mark.
struct VariableReport {
    start: u32,
    /// Where the variables are declared. One marked variable is enough.
    declared_at: SmallVec<u32, 1>,
    effect: MarkEffect,
}

/// Views of one file that ESLint parity rules share. Each is built when a rule first asks for it.
///
/// `ContextSubHost` holds one per file. Without it, every rule that needs scopes or lines would
/// build them again, which costs more than most rules themselves.
#[derive(Default)]
pub struct FileCache<'a> {
    pub(super) line_starts: OnceCell<Vec<u32>>,
    scopes: OnceCell<ScopeManager<'a>>,
    estree_json: OnceCell<String>,
    effects: OnceCell<EffectIndex>,
    /// Where each variable that a rule marked as used is declared.
    used_variables: RefCell<Vec<u32>>,
    variable_reports: RefCell<Vec<VariableReport>>,
    react: OnceCell<ReactFile<'a>>,
}

impl<'a> FileCache<'a> {
    /// Scopes, variables and references the way `eslint-scope` finds them.
    pub fn scopes(&self, ctx: &LintContext<'a>) -> &ScopeManager<'a> {
        self.scopes.get_or_init(|| ScopeManager::new(ctx))
    }

    /// Keeps a variable that a rule marks as used. `LintContext::mark_variable_as_used` calls it.
    pub fn mark_variable_as_used(&self, declared_at: u32) {
        let mut used = self.used_variables.borrow_mut();
        // A file has few such variables, and each is marked once per place that uses it
        if !used.contains(&declared_at) {
            used.push(declared_at);
        }
    }

    /// Keeps which variables a report depends on. `LintContext::tie_report_to_variables` calls it.
    pub fn tie_report_to_variables(
        &self,
        start: u32,
        declared_at: impl IntoIterator<Item = u32>,
        effect: MarkEffect,
    ) {
        let declared_at = declared_at.into_iter().collect();
        self.variable_reports.borrow_mut().push(VariableReport { start, declared_at, effect });
    }

    /// Whether marks can change any report, which is rarely so.
    pub fn has_marks_to_apply(&self) -> bool {
        !self.used_variables.borrow().is_empty()
            || self.variable_reports.borrow().iter().any(|it| it.effect == MarkEffect::Keeps)
    }

    /// Whether the `no-unused-vars` report at this place has to go because of the marked variables.
    ///
    /// The linter asks for each such report after all rules ran.
    pub fn is_dropped_by_marks(&self, report_start: u32) -> bool {
        let used = self.used_variables.borrow();
        let reports = self.variable_reports.borrow();
        let Some(report) = reports.iter().find(|report| report.start == report_start) else {
            // Upstream's rule ties nothing, and reports where the variable is declared
            return used.contains(&report_start);
        };
        let is_marked = report.declared_at.iter().any(|start| used.contains(start));
        is_marked == (report.effect == MarkEffect::Drops)
    }

    /// The program as ESTree JSON, which `esquery::EsTree` reads.
    pub fn estree_json(&self, ctx: &LintContext<'a>) -> &str {
        self.estree_json.get_or_init(|| esquery::serialize(ctx.nodes().program()))
    }

    /// Effects of the file, for the `react-you-might-not-need-an-effect` rules.
    pub fn effects(&self, ctx: &LintContext<'a>) -> &EffectIndex {
        self.effects.get_or_init(|| EffectIndex::new(ctx))
    }

    /// The components of the file the way `eslint-plugin-react` detects them.
    pub fn react(&self, ctx: &LintContext<'a>) -> &ReactFile<'a> {
        self.react.get_or_init(|| ReactFile::new(ctx, &[]))
    }
}
