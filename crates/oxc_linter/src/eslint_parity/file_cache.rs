use std::cell::{OnceCell, RefCell};

use oxc_semantic::SymbolId;

use super::utils::{esquery, import_file::ImportFile, scope_manager::ScopeManager};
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
    used_variables: RefCell<Vec<SymbolId>>,
    import: OnceCell<Box<ImportFile<'a>>>,
}

impl<'a> FileCache<'a> {
    /// Scopes, variables and references the way `eslint-scope` finds them.
    pub fn scopes(&self, ctx: &LintContext<'a>) -> &ScopeManager<'a> {
        self.scopes.get_or_init(|| ScopeManager::new(ctx))
    }

    /// Keeps a variable that a rule marks as used. `LintContext::mark_variable_as_used` calls it.
    pub fn mark_variable_as_used(&self, symbol: SymbolId) {
        let mut used = self.used_variables.borrow_mut();
        // A file has few such variables, and each is marked once per place that uses it
        if !used.contains(&symbol) {
            used.push(symbol);
        }
    }

    /// The variables that rules marked as used.
    pub fn used_variables(&self) -> std::cell::Ref<'_, Vec<SymbolId>> {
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
}
