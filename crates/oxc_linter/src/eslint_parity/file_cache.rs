use std::{
    cell::{OnceCell, RefCell},
    rc::Rc,
};

use super::utils::{
    esquery,
    estree_tree::EstreeTree,
    import_file::ImportFile,
    react::ReactFile,
    react_compiler_lint::{self, CompilerOptions, CompilerReport, CompilerRuns},
    react_you_might_not_need_an_effect::EffectIndex,
    scope_manager::ScopeManager,
};
use crate::context::LintContext;

/// Views of one file that ESLint parity rules share. Each is built when a rule first asks for it.
///
/// `ContextSubHost` holds one per file. Without it, every rule that needs scopes or lines would
/// build them again, which costs more than most rules themselves.
#[derive(Default)]
pub struct FileCache<'a> {
    pub(super) line_starts: OnceCell<Vec<u32>>,
    scopes: OnceCell<ScopeManager<'a>>,
    estree_json: OnceCell<String>,
    estree_tree: OnceCell<Rc<EstreeTree>>,
    effects: OnceCell<EffectIndex>,
    /// Where each variable that a rule marked as used is declared.
    used_variables: RefCell<Vec<u32>>,
    react: OnceCell<ReactFile<'a>>,
    import: OnceCell<Box<ImportFile<'a>>>,
    compiler_runs: RefCell<CompilerRuns>,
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

    /// The variables that rules marked as used.
    pub fn used_variables(&self) -> std::cell::Ref<'_, Vec<u32>> {
        self.used_variables.borrow()
    }

    /// What the rules of the import plugins know about the file.
    pub fn import(&self) -> &ImportFile<'a> {
        self.import.get_or_init(Box::default)
    }

    /// The program as ESTree JSON, which `esquery::EsTree` reads.
    pub fn estree_json(&self, ctx: &LintContext<'a>) -> &str {
        self.estree_json.get_or_init(|| esquery::serialize(ctx.nodes().program()))
    }

    /// The program as ESTree nodes, which `indent` and the React detection walk.
    pub fn estree_tree(&self, ctx: &LintContext<'a>) -> Rc<EstreeTree> {
        Rc::clone(
            self.estree_tree
                .get_or_init(|| Rc::new(EstreeTree::new(ctx.nodes().program(), ctx.nodes().len()))),
        )
    }

    /// Effects of the file, for the `react-you-might-not-need-an-effect` rules.
    pub fn effects(&self, ctx: &LintContext<'a>) -> &EffectIndex {
        self.effects.get_or_init(|| EffectIndex::new(ctx))
    }

    /// The components of the file the way `eslint-plugin-react` detects them.
    pub fn react(&self, ctx: &LintContext<'a>) -> &ReactFile<'a> {
        self.react.get_or_init(|| ReactFile::new(ctx, &[]))
    }

    /// Errors of the React Compiler, for the rules of `eslint-plugin-react-hooks` about it.
    ///
    /// The compiler is the slowest part of these rules, so they share a run if their options are equal.
    pub fn compiler_reports(
        &self,
        ctx: &LintContext<'a>,
        options: &CompilerOptions,
    ) -> Rc<[CompilerReport]> {
        if let Some((_, reports)) =
            self.compiler_runs.borrow().iter().find(|(known, _)| known == options)
        {
            return Rc::clone(reports);
        }
        let reports = react_compiler_lint::run(ctx, options);
        self.compiler_runs.borrow_mut().push((options.clone(), Rc::clone(&reports)));
        reports
    }
}
