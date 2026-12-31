use std::{
    cell::{OnceCell, RefCell},
    rc::Rc,
};

use super::utils::{
    code_path::CodePaths,
    dead_code, esquery,
    estree_tree::EstreeTree,
    import_file::ImportFile,
    react::ReactFile,
    react_compiler_lint::{self, CompilerOptions, CompilerReport, CompilerRuns},
    react_presence,
    react_you_might_not_need_an_effect::EffectIndex,
    scope_manager::ScopeManager,
};
use crate::context::LintContext;

/// A variable that a rule such as `react/jsx-uses-react` marked as used.
struct UsedVariable {
    declared_at: u32,
    /// The first place that uses it.
    marked_at: u32,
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
    estree_tokens_json: OnceCell<String>,
    estree_tree: OnceCell<Rc<EstreeTree>>,
    code_paths: OnceCell<CodePaths<'a>>,
    effects: OnceCell<EffectIndex>,
    used_variables: RefCell<Vec<UsedVariable>>,
    react: OnceCell<ReactFile<'a>>,
    may_have_components: OnceCell<bool>,
    may_have_dead_code: OnceCell<bool>,
    import: OnceCell<Box<ImportFile<'a>>>,
    compiler_runs: RefCell<CompilerRuns>,
}

impl<'a> FileCache<'a> {
    /// Scopes, variables and references the way `eslint-scope` finds them.
    pub fn scopes(&self, ctx: &LintContext<'a>) -> &ScopeManager<'a> {
        self.scopes.get_or_init(|| ScopeManager::new(ctx))
    }

    /// Keeps a variable that a rule marks as used. `LintContext::mark_variable_as_used` calls it.
    pub fn mark_variable_as_used(&self, declared_at: u32, marked_at: u32) {
        let mut used = self.used_variables.borrow_mut();
        // A file has few such variables, and each is marked once per place that uses it
        match used.iter_mut().find(|variable| variable.declared_at == declared_at) {
            Some(variable) => variable.marked_at = variable.marked_at.min(marked_at),
            None => used.push(UsedVariable { declared_at, marked_at }),
        }
    }

    /// Whether a rule marked the variable declared there because of code before `end`.
    pub fn is_marked_as_used(&self, declared_at: u32, end: u32) -> bool {
        self.used_variables
            .borrow()
            .iter()
            .any(|variable| variable.declared_at == declared_at && variable.marked_at < end)
    }

    pub fn has_used_variables(&self) -> bool {
        !self.used_variables.borrow().is_empty()
    }

    /// What the rules of the import plugins know about the file.
    pub fn import(&self) -> &ImportFile<'a> {
        self.import.get_or_init(Box::default)
    }

    /// The program as ESTree JSON, which `esquery::EsTree` reads.
    pub fn estree_json(&self, ctx: &LintContext<'a>) -> &str {
        self.estree_json.get_or_init(|| esquery::serialize(ctx.nodes().program()))
    }

    /// The tokens as ESTree JSON, for selectors that read `Program.tokens`.
    pub fn estree_tokens_json(&self, ctx: &LintContext<'a>) -> &str {
        self.estree_tokens_json.get_or_init(|| esquery::serialize_tokens(ctx))
    }

    /// The program as ESTree nodes, which `indent` and the React detection walk.
    pub fn estree_tree(&self, ctx: &LintContext<'a>) -> Rc<EstreeTree> {
        Rc::clone(
            self.estree_tree
                .get_or_init(|| Rc::new(EstreeTree::new(ctx.nodes().program(), ctx.nodes().len()))),
        )
    }

    /// The code paths of the file the way ESLint finds them.
    pub fn code_paths(&self, ctx: &LintContext<'a>) -> &CodePaths<'a> {
        self.code_paths.get_or_init(|| CodePaths::new(ctx.nodes().program(), ctx.nodes().len()))
    }

    /// Effects of the file, for the `react-you-might-not-need-an-effect` rules.
    pub fn effects(&self, ctx: &LintContext<'a>) -> &EffectIndex {
        self.effects.get_or_init(|| EffectIndex::new(ctx))
    }

    /// The components of the file the way `eslint-plugin-react` detects them.
    pub fn react(&self, ctx: &LintContext<'a>) -> &ReactFile<'a> {
        self.react.get_or_init(|| ReactFile::new(ctx, &[]))
    }

    /// Whether [`Self::react`] can find a component.
    pub fn may_have_components(&self, ctx: &LintContext<'a>) -> bool {
        *self.may_have_components.get_or_init(|| react_presence::find_may_have_components(ctx))
    }

    /// Whether the code paths can show code that nothing reaches.
    pub fn may_have_dead_code(&self, ctx: &LintContext<'a>) -> bool {
        *self.may_have_dead_code.get_or_init(|| dead_code::find_may_have_dead_code(ctx))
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
