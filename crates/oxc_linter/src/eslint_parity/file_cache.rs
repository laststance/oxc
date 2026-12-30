use std::cell::OnceCell;

use super::utils::{
    esquery, react_you_might_not_need_an_effect::EffectIndex, scope_manager::ScopeManager,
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
    effects: OnceCell<EffectIndex>,
}

impl<'a> FileCache<'a> {
    /// Scopes, variables and references the way `eslint-scope` finds them.
    pub fn scopes(&self, ctx: &LintContext<'a>) -> &ScopeManager<'a> {
        self.scopes.get_or_init(|| ScopeManager::new(ctx))
    }

    /// The program as ESTree JSON, which `esquery::EsTree` reads.
    pub fn estree_json(&self, ctx: &LintContext<'a>) -> &str {
        self.estree_json.get_or_init(|| esquery::serialize(ctx.nodes().program()))
    }

    /// Effects of the file, for the `react-you-might-not-need-an-effect` rules.
    pub fn effects(&self, ctx: &LintContext<'a>) -> &EffectIndex {
        self.effects.get_or_init(|| EffectIndex::new(ctx))
    }
}
