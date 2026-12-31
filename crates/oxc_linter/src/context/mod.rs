#![expect(rustdoc::private_intra_doc_links)] // useful for intellisense

use std::{ffi::OsStr, ops::Deref, path::Path, rc::Rc};

use javascript_globals::{GLOBALS, GLOBALS_BUILTIN, GLOBALS_ES2026};

use oxc_allocator::Allocator;
use oxc_ast::ast::IdentifierReference;
use oxc_cfg::ControlFlowGraph;
use oxc_diagnostics::{OxcDiagnostic, Severity};
use oxc_semantic::{IsGlobalReference, Semantic};
use oxc_span::{GetSpan, Span};
use oxc_type_aware::TypeServices;

#[cfg(debug_assertions)]
use crate::rule::RuleFixMeta;
use crate::{
    FrameworkFlags, ModuleRecord, OxlintEnv, OxlintGlobals, OxlintSettings, WEBSITE_BASE_RULES_URL,
    config::{GlobalValue, plugins::plugin_display_name},
    disable_directives::DisableDirectives,
    eslint_parity::{
        SourceCode,
        utils::{
            code_path::CodePaths,
            estree_tree::EstreeTree,
            import_file::ImportFile,
            react::React,
            react_compiler_lint::{CompilerOptions, CompilerReport},
            react_you_might_not_need_an_effect::EffectIndex,
            scope_manager::{ScopeKind, ScopeManager, Variable},
        },
    },
    fixer::{Fix, FixKind, Message, PossibleFixes, RuleFix, RuleFixer},
    frameworks::FrameworkOptions,
    utils::{ReactCompilerResults, build_react_compiler_results},
};

mod host;
pub use host::{ContextHost, ContextSubHost, ContextSubHostOptions};

/// Contains all of the state and context specific to this lint rule.
///
/// Includes information like the rule name, plugin name, and severity of the rule.
/// It also has a reference to the shared linting data [`ContextHost`], which is the same for all rules.
#[derive(Clone)]
#[must_use]
pub struct LintContext<'a> {
    /// Shared context independent of the rule being linted.
    parent: Rc<ContextHost<'a>>,
    /// Name of the plugin this rule belongs to. Example: `eslint`, `unicorn`, `react`
    current_plugin_name: &'static str,
    /// Whether the rule reports what its ESLint original reports, down to disable comments.
    current_rule_is_eslint_parity: bool,
    /// Kebab-cased name of the current rule being linted. Example: `no-unused-vars`, `no-undef`.
    current_rule_name: &'static str,
    /// Capabilities of the current rule to fix issues. Indicates whether:
    /// - Rule cannot be auto-fixed [`RuleFixMeta::None`]
    /// - Rule needs an auto-fix to be written still [`RuleFixMeta::FixPending`]
    /// - Rule can be fixed in some cases [`RuleFixMeta::Conditional`]
    /// - Rule is fully auto-fixable [`RuleFixMeta::Fixable`]
    #[cfg(debug_assertions)]
    current_rule_fix_capabilities: RuleFixMeta,
    /// Current rule severity. Allows for user severity overrides, e.g.
    /// ```json
    /// // .oxlintrc.json
    /// {
    ///   "rules": {
    ///     "no-debugger": "error"
    ///   }
    /// }
    /// ```
    severity: Severity,
}

impl<'a> Deref for LintContext<'a> {
    type Target = Semantic<'a>;

    #[inline]
    fn deref(&self) -> &Self::Target {
        self.parent.semantic()
    }
}

impl<'a> LintContext<'a> {
    /// Get information such as the control flow graph, bound symbols, AST, etc.
    /// for the file being linted.
    ///
    /// Refer to [`Semantic`]'s documentation for more information.
    #[inline]
    pub fn semantic(&self) -> &Semantic<'a> {
        self.parent.semantic()
    }

    /// Allocator that owns the parsed AST and semantic data.
    #[inline]
    pub fn allocator(&self) -> &'a Allocator {
        self.parent.allocator()
    }

    /// Shared per-file result of the React Compiler lint run, for the React
    /// Compiler family of rules. The compiler runs at most once per file, on
    /// first access; it never runs when no rule in the family is enabled.
    pub fn react_compiler_results(&self) -> &ReactCompilerResults {
        self.parent
            .react_compiler_results
            .get_or_init(|| build_react_compiler_results(&self.parent))
    }

    #[inline]
    pub fn module_record(&self) -> &ModuleRecord {
        self.parent.module_record()
    }

    /// Get the control flow graph for the current program.
    #[inline]
    pub fn cfg(&self) -> &ControlFlowGraph {
        // SAFETY: `LintContext::new` is the only way to construct a `LintContext` and we always
        // assert the existence of control flow so it should always be `Some`.
        unsafe { self.parent.semantic().cfg().unwrap_unchecked() }
    }

    /// Check for another fix in the same automatic pass. Individual editor actions
    /// remain available, and probing a directive must not mark it as used.
    pub(crate) fn has_competing_fix(
        &self,
        span: Span,
        kinds: FixKind,
        matches: impl Fn(&crate::RuleEnum) -> bool,
    ) -> bool {
        self.parent.fix.can_apply(kinds)
            && self.parent.automatic_fix_rules.as_deref().is_some_and(|rules| {
                rules.iter().any(|(rule, _)| {
                    matches(rule)
                        && !self.disable_directives().matches_rule(rule.name(), span, false)
                })
            })
    }

    /// Get the file as tokens and comments, with the lookups that ESLint rules use.
    ///
    /// Only rules declared with `tokens` get a token list. It is empty for all others.
    pub fn source_code(&self) -> SourceCode<'_> {
        debug_assert!(
            crate::eslint_parity::find_rule(self.current_plugin_name, self.current_rule_name, true)
                .is_some_and(|rule| rule.flags().contains(crate::RuleFlags::NEEDS_TOKENS)),
            "declare the rule with `tokens` to read tokens"
        );
        SourceCode::new(
            self.source_text(),
            self.parent.parser_tokens(),
            self.comments(),
            self.parent.eslint_parity_cache(),
        )
    }

    /// Get the scopes of the file the way ESLint sees them. All rules share one copy per file.
    ///
    /// Use it where the original reads `sourceCode.scopeManager` or `getDeclaredVariables`. Upstream
    /// rules read [`Semantic::scoping`] instead, which differs in what it calls a scope.
    pub fn scope_manager(&self) -> &ScopeManager<'a> {
        self.parent.eslint_parity_cache().scopes(self)
    }

    /// `sourceCode.markVariableAsUsed(name, node)`: marks the nearest variable of that name.
    ///
    /// Rules that see a use which scope analysis does not, such as `react/jsx-uses-react`, call
    /// it, and `eslint_parity::marks_variables` lists them. `no-unused-vars` then does not report
    /// the variable.
    pub fn mark_variable_as_used(&self, name: &str, node: &crate::AstNode<'a>) {
        let scopes = self.scope_manager();
        let scope = scopes.scope_of(node.id(), self);
        let Some(variable) = scopes.variable_by_name(scope, name) else { return };
        let variable = &scopes.variables[variable];
        // ESLint gives the body of a class a variable of its own for the class name, and
        // `no-unused-vars` skips that one, so the class can still be unused
        if scopes.scopes[variable.scope].kind == ScopeKind::Class {
            return;
        }
        if let Some(identifier) = variable.identifiers.first() {
            let marked_at = node.span().start;
            self.parent
                .eslint_parity_cache()
                .mark_variable_as_used(identifier.span.start, marked_at);
        }
    }

    /// Whether a rule marked the variable because of code before `end`. ESLint calls this
    /// `variable.eslintUsed`.
    ///
    /// Rules that mark variables run first. A rule that ESLint runs while it walks the file passes
    /// where it is, `no-unused-vars` passes `u32::MAX`.
    pub fn is_marked_as_used(&self, variable: &Variable<'_>, end: u32) -> bool {
        variable.identifiers.first().is_some_and(|identifier| {
            self.parent.eslint_parity_cache().is_marked_as_used(identifier.span.start, end)
        })
    }

    /// Get what the ESLint parity rules of the import plugins know about the file.
    pub fn import_file(&self) -> &ImportFile<'a> {
        self.parent.eslint_parity_cache().import()
    }

    /// Get the file as ESTree JSON, for `esquery::EsTree`. All rules share one copy per file.
    pub fn estree_json(&self) -> &str {
        self.parent.eslint_parity_cache().estree_json(self)
    }

    /// Get the tokens of the file as ESTree JSON, for `esquery::EsTree`. Only rules declared with
    /// `tokens` can call it.
    pub fn estree_tokens_json(&self) -> &str {
        self.parent.eslint_parity_cache().estree_tokens_json(self)
    }

    /// Get the file as ESTree nodes. All rules share one copy per file.
    pub fn estree_tree(&self) -> Rc<EstreeTree> {
        self.parent.eslint_parity_cache().estree_tree(self)
    }

    /// Get the code paths of the file, like ESLint's code path analysis. All rules share one copy per
    /// file.
    pub fn code_paths(&self) -> &CodePaths<'a> {
        self.parent.eslint_parity_cache().code_paths(self)
    }

    /// Whether [`Self::code_paths`] can show code that nothing reaches. It is much cheaper to ask, so
    /// `no-unreachable` asks it first.
    pub fn may_have_dead_code(&self) -> bool {
        self.parent.eslint_parity_cache().may_have_dead_code(self)
    }

    /// Get the effects of the file, for `EffectAnalysis`. All rules share one copy per file.
    pub fn effect_index(&self) -> &EffectIndex {
        self.parent.eslint_parity_cache().effects(self)
    }

    /// Get the errors of the React Compiler. All rules with the same options share one run per file.
    pub fn compiler_reports(&self, options: &CompilerOptions) -> Rc<[CompilerReport]> {
        self.parent.eslint_parity_cache().compiler_reports(self, options)
    }

    /// Get the TypeScript types of the file, the way typescript-eslint's `getParserServices` does.
    ///
    /// # Panics
    /// Panics if the rule is not declared with `types`. Only such rules run where types exist.
    pub fn types(&self) -> &'a TypeServices {
        self.parent.types.expect("declare the rule with `types` to read types")
    }

    /// Get the React components of the file the way `eslint-plugin-react` detects them, with the
    /// file as ESTree. All rules share one copy per file.
    pub fn react(&self) -> React<'_, 'a> {
        React::new(self.parent.eslint_parity_cache().react(self), self)
    }

    /// Whether [`Self::react`] can find a component in the file. It is much cheaper to ask, so rules
    /// about components ask it first.
    pub fn may_have_components(&self) -> bool {
        self.parent.eslint_parity_cache().may_have_components(self)
    }

    /// List of all disable directives in the file being linted.
    #[inline]
    pub fn disable_directives(&self) -> &DisableDirectives {
        self.parent.disable_directives()
    }

    /// Get a snippet of source text covered by the given [`Span`]. For details,
    /// see [`Span::source_text`].
    pub fn source_range(&self, span: Span) -> &'a str {
        span.source_text(self.parent.semantic().source_text())
    }

    /// Finds the next occurrence of the given token within a bounded span,
    /// starting from the specified position, skipping over comments.
    ///
    /// Returns the offset from `start` if the token is found before `end`,
    /// otherwise returns `None`.
    #[expect(clippy::cast_possible_truncation)]
    pub fn find_next_token_within(&self, start: u32, end: u32, token: &str) -> Option<u32> {
        let source = self.source_range(Span::new(start, end));

        source
            .match_indices(token)
            .find(|(a, _)| !self.is_inside_comment(start + *a as u32))
            .map(|(a, _)| a as u32)
    }

    /// Finds the previous occurrence of the given token within a bounded span,
    /// starting from the specified position, skipping over comments.
    ///
    /// Returns the offset from `start` if the token is found before `end`,
    /// otherwise returns `None`.
    #[expect(clippy::cast_possible_truncation)]
    pub fn find_prev_token_within(&self, start: u32, end: u32, token: &str) -> Option<u32> {
        let source = self.source_range(Span::new(start, end));

        source
            .rmatch_indices(token)
            .find(|(a, _)| !self.is_inside_comment(start + *a as u32))
            .map(|(a, _)| a as u32)
    }

    /// Path to the file currently being linted.
    #[inline]
    pub fn file_path(&self) -> &Path {
        &self.parent.file_path
    }

    /// Folder that the linter runs in, like `context.cwd` and `process.cwd()` in ESLint.
    #[inline]
    pub fn cwd(&self) -> &Path {
        self.parent.cwd()
    }

    /// Extension of the file currently being linted, without the leading dot.
    #[inline]
    pub fn file_extension(&self) -> Option<&OsStr> {
        self.parent.file_extension()
    }

    /// Plugin settings
    #[inline]
    pub fn settings(&self) -> &OxlintSettings {
        &self.parent.config.settings
    }

    /// Sets of global variables that have been enabled or disabled.
    #[inline]
    pub fn globals(&self) -> &OxlintGlobals {
        &self.parent.config.globals
    }

    /// Checks if the provided identifier is a reference to a global variable.
    pub fn is_reference_to_global_variable(&self, ident: &IdentifierReference) -> bool {
        let name = ident.name.as_str();
        ident.is_global_reference(self.scoping())
            && !self.globals().get(name).is_some_and(|value| *value == GlobalValue::Off)
    }

    /// Checks if the provided identifier is a reference to a global variable.
    pub fn get_global_variable_value(&self, name: &str) -> Option<GlobalValue> {
        if !self.scoping().root_unresolved_references().contains_key(name) {
            return None;
        }

        if let Some(value) = self.globals().get(name) {
            return Some(*value);
        }

        self.get_env_global_entry(name)
    }

    /// Runtime environments turned on/off by the user.
    ///
    /// Examples of environments are `builtin`, `browser`, `node`, etc.
    #[inline]
    pub fn env(&self) -> &OxlintEnv {
        &self.parent.config.env
    }

    fn get_env_global_entry(&self, var: &str) -> Option<GlobalValue> {
        // builtin is always readonly
        if GLOBALS_BUILTIN.contains_key(var) {
            return Some(GlobalValue::Readonly);
        }

        for env in self.env().iter() {
            if let Some(env) = GLOBALS.get(env)
                && let Some(value) = env.get(var)
            {
                return Some(GlobalValue::from(*value));
            }
        }

        None
    }

    /// Checks if a given variable named is defined as a global variable in the current environment.
    ///
    /// Example:
    /// - `is_global_defined("Date")` returns `true` because it is a global builtin in all environments.
    /// - `is_global_defined("HTMLElement")` returns `true` only if the `browser` environment is enabled.
    /// - `is_global_defined("globalThis")` returns `true` only if the `es2020` environment or higher is enabled.
    /// - `is_global_defined("myGlobalVar")` returns `true` only if it is defined in the `globals` section as a non "off" value.
    pub fn is_global_defined(&self, var: &str) -> bool {
        if !self.scoping().root_unresolved_references().contains_key(var) {
            return false;
        }
        if self.globals().is_enabled(var) {
            return true;
        }
        self.env_contains_var(var)
    }

    pub fn is_ecma_script_global(&self, var: &str) -> bool {
        if !self.scoping().root_unresolved_references().contains_key(var) {
            return false;
        }

        GLOBALS_ES2026.contains_key(var) || GLOBALS_BUILTIN.contains_key(var)
    }

    fn env_contains_var(&self, var: &str) -> bool {
        if GLOBALS_BUILTIN.contains_key(var) {
            return true;
        }
        for env in self.env().iter() {
            if let Some(env) = GLOBALS.get(env)
                && env.contains_key(var)
            {
                return true;
            }
        }
        false
    }

    /* Diagnostics */

    /// Add a diagnostic message to the list of diagnostics. Outputs a diagnostic with the current rule
    /// name, severity, and a link to the rule's documentation URL.
    fn add_diagnostic(&self, message: Message) {
        let directives = self.parent.disable_directives();
        let is_disabled = if self.current_rule_is_eslint_parity {
            directives.contains_like_eslint(
                self.current_plugin_name,
                self.current_rule_name,
                message.span.start,
            )
        } else {
            directives.contains(self.current_rule_name, message.span)
        };
        if !is_disabled {
            self.add_enabled_diagnostic(message);
        }
    }

    /// Reports a problem of the whole file, which an ESLint rule places on line 0.
    ///
    /// No disable comment reaches that line, not even one at the start of the file. Oxlint has no
    /// such line, so the label of the diagnostic is at the start of the first one.
    pub fn diagnostic_on_line_zero(&self, diagnostic: OxcDiagnostic) {
        self.add_enabled_diagnostic(Message::new(diagnostic, PossibleFixes::None));
    }

    /// Adds a diagnostic that no comment disables.
    fn add_enabled_diagnostic(&self, mut message: Message) {
        message.error = message
            .error
            .with_error_code(plugin_display_name(self.current_plugin_name), self.current_rule_name)
            // `format!` would grow this string more than once, for each report
            .with_url(
                [
                    WEBSITE_BASE_RULES_URL,
                    "/",
                    self.current_plugin_name,
                    "/",
                    self.current_rule_name,
                    ".html",
                ]
                .concat(),
            );
        if message.error.severity != self.severity {
            message.error = message.error.with_severity(self.severity);
        }
        // The builds that run recorded cases compare what the rule says
        #[cfg(not(any(test, feature = "eslint_parity_cases")))]
        if self.current_rule_is_eslint_parity {
            crate::eslint_parity::show_halves(&mut message);
        }

        self.parent.push_diagnostic(message);
    }

    /// Report a lint rule violation.
    ///
    /// Use [`LintContext::diagnostic_with_fix`] to provide an automatic fix.
    #[cold]
    #[inline(never)]
    pub fn diagnostic(&self, diagnostic: OxcDiagnostic) {
        self.add_diagnostic(Message::new(diagnostic, PossibleFixes::None));
    }

    /// Report a lint rule violation and provide an automatic fix.
    ///
    /// The second argument is a [closure] that takes a [`RuleFixer`] and
    /// returns something that can turn into a `CompositeFix`.
    ///
    /// Fixes created this way should not create parse errors or change the
    /// semantics of the linted code. If your fix may change the code's
    /// semantics, use [`LintContext::diagnostic_with_suggestion`] instead. If
    /// your fix has the potential to create parse errors, use
    /// [`LintContext::diagnostic_with_dangerous_fix`].
    ///
    /// [closure]: <https://doc.rust-lang.org/book/ch13-01-closures.html>
    #[inline]
    pub fn diagnostic_with_fix<C, F>(&self, diagnostic: OxcDiagnostic, fix: F)
    where
        C: Into<RuleFix>,
        F: FnOnce(RuleFixer<'_, 'a>) -> C,
    {
        self.diagnostic_with_fix_of_kind(diagnostic, FixKind::SafeFix, fix);
    }

    /// Report a lint rule violation and provide a suggestion for fixing it.
    ///
    /// The second argument is a [closure] that takes a [`RuleFixer`] and
    /// returns something that can turn into a `CompositeFix`.
    ///
    /// Fixes created this way should not create parse errors, but have the
    /// potential to change the code's semantics. If your fix is completely safe
    /// and definitely does not change semantics, use [`LintContext::diagnostic_with_fix`].
    /// If your fix has the potential to create parse errors, use
    /// [`LintContext::diagnostic_with_dangerous_fix`].
    ///
    /// [closure]: <https://doc.rust-lang.org/book/ch13-01-closures.html>
    #[inline]
    pub fn diagnostic_with_suggestion<C, F>(&self, diagnostic: OxcDiagnostic, fix: F)
    where
        C: Into<RuleFix>,
        F: FnOnce(RuleFixer<'_, 'a>) -> C,
    {
        self.diagnostic_with_fix_of_kind(diagnostic, FixKind::Suggestion, fix);
    }

    /// Report a lint rule violation and provide a suggestion for fixing it.
    ///
    /// The second argument is a [closure] that takes a [`RuleFixer`] and
    /// returns something that can turn into a `CompositeFix`.
    ///
    /// Fixes created this way should not create parse errors, but have the
    /// potential to change the code's semantics. If your fix is completely safe
    /// and definitely does not change semantics, use [`LintContext::diagnostic_with_fix`].
    /// If your fix has the potential to create parse errors, use
    /// [`LintContext::diagnostic_with_dangerous_fix`].
    ///
    /// [closure]: <https://doc.rust-lang.org/book/ch13-01-closures.html>
    #[inline]
    pub fn diagnostic_with_dangerous_suggestion<C, F>(&self, diagnostic: OxcDiagnostic, fix: F)
    where
        C: Into<RuleFix>,
        F: FnOnce(RuleFixer<'_, 'a>) -> C,
    {
        self.diagnostic_with_fix_of_kind(diagnostic, FixKind::DangerousSuggestion, fix);
    }

    /// Report a lint rule violation and provide a potentially dangerous
    /// automatic fix for it.
    ///
    /// The second argument is a [closure] that takes a [`RuleFixer`] and
    /// returns something that can turn into a `CompositeFix`.
    ///
    /// Dangerous fixes should be avoided and are not applied by default with
    /// `--fix`. Use this method if:
    /// - Your fix is experimental and you want to test it out in the wild
    ///   before marking it as safe.
    /// - Your fix is extremely aggressive and risky, but you want to provide
    ///   it as an option to users.
    ///
    /// When possible, prefer [`LintContext::diagnostic_with_fix`]. If the only
    /// risk your fix poses is minor(ish) changes to code semantics, use
    /// [`LintContext::diagnostic_with_suggestion`] instead.
    ///
    /// [closure]: <https://doc.rust-lang.org/book/ch13-01-closures.html>
    ///
    #[inline]
    pub fn diagnostic_with_dangerous_fix<C, F>(&self, diagnostic: OxcDiagnostic, fix: F)
    where
        C: Into<RuleFix>,
        F: FnOnce(RuleFixer<'_, 'a>) -> C,
    {
        self.diagnostic_with_fix_of_kind(diagnostic, FixKind::DangerousFix, fix);
    }

    /// Report a lint rule violation and provide an automatic fix of a specific kind.
    ///
    /// The second argument is a [closure] that takes a [`RuleFixer`] and
    /// returns something that can turn into a [`RuleFix`].
    ///
    /// [closure]: <https://doc.rust-lang.org/book/ch13-01-closures.html>
    pub fn diagnostic_with_fix_of_kind<C, F>(
        &self,
        mut diagnostic: OxcDiagnostic,
        fix_kind: FixKind,
        fix: F,
    ) where
        C: Into<RuleFix>,
        F: FnOnce(RuleFixer<'_, 'a>) -> C,
    {
        let fix = self.create_fix(fix_kind, fix, Some(&mut diagnostic));
        self.emit_single_fix(diagnostic, fix);
    }

    /// Non-generic emit tail shared by the `diagnostic_with_fix*` family, kept
    /// out of the generic methods so it is compiled once rather than
    /// monomorphized at every rule call site.
    fn emit_single_fix(&self, diagnostic: OxcDiagnostic, fix: Option<Fix>) {
        if let Some(fix) = fix {
            self.add_diagnostic(Message::new(diagnostic, PossibleFixes::Single(fix)));
        } else {
            self.diagnostic(diagnostic);
        }
    }

    /// Report a lint rule violation and provide an automatic fix of a specific kind.
    /// This method is used when the rule can provide multiple fixes for the same diagnostic.
    pub fn diagnostics_with_multiple_fixes<C, F1, F2>(
        &self,
        diagnostic: OxcDiagnostic,
        fix_one: (FixKind, F1),
        fix_two: (FixKind, F2),
    ) where
        C: Into<RuleFix>,
        F1: FnOnce(RuleFixer<'_, 'a>) -> C,
        F2: FnOnce(RuleFixer<'_, 'a>) -> C,
    {
        // Alternative fixes keep their own messages. Neither supplies the diagnostic's help.
        let first = self.create_fix(fix_one.0, fix_one.1, None);
        let second = self.create_fix(fix_two.0, fix_two.1, None);
        let fixes = match (first, second) {
            (None, None) => return self.diagnostic(diagnostic),
            (Some(fix), None) | (None, Some(fix)) => vec![fix],
            (Some(first), Some(second)) => vec![first, second],
        };
        self.add_diagnostic(Message::new(diagnostic, PossibleFixes::Multiple(fixes)));
    }

    /// Report a lint rule violation and provide multiple suggestions for fixing it.
    ///
    /// The second argument is an iterator of [`RuleFix`] values representing
    /// the available suggestions.
    ///
    /// Use this when a rule violation can be fixed in multiple ways and the user
    /// should choose which fix to apply.
    pub fn diagnostic_with_suggestions<I>(&self, diagnostic: OxcDiagnostic, suggestions: I)
    where
        I: IntoIterator<Item = RuleFix>,
    {
        // Nobody asked for one, and each can hold the text of a whole element
        if self.parent.fix.is_empty() {
            return self.diagnostic(diagnostic);
        }
        let fixes_result: Vec<Fix> = suggestions
            .into_iter()
            .filter_map(|rule_fix| {
                #[cfg(debug_assertions)]
                debug_assert!(
                    self.current_rule_fix_capabilities.supports_fix(rule_fix.kind()),
                    "Rule `{}` does not support this fix kind. Did you forget to update fix capabilities in declare_oxc_lint?.\n\tSupported fix kinds: {:?}\n\tAttempted fix kind: {:?}",
                    self.current_rule_name,
                    FixKind::from(self.current_rule_fix_capabilities),
                    rule_fix.kind()
                );

                if self.parent.fix.can_apply(rule_fix.kind()) && !rule_fix.is_empty() {
                    Some(rule_fix.into_fix(self.source_text()))
                } else {
                    None
                }
            })
            .collect();

        if fixes_result.is_empty() {
            self.diagnostic(diagnostic);
        } else {
            self.add_diagnostic(Message::new(diagnostic, PossibleFixes::Multiple(fixes_result)));
        }
    }

    fn create_fix<C, F>(
        &self,
        fix_kind: FixKind,
        fix: F,
        diagnostic: Option<&mut OxcDiagnostic>,
    ) -> Option<Fix>
    where
        C: Into<RuleFix>,
        F: FnOnce(RuleFixer<'_, 'a>) -> C,
    {
        let fixer = RuleFixer::new(fix_kind, self);
        let rule_fix: RuleFix = fix(fixer).into();
        self.finish_create_fix(fix_kind, rule_fix, diagnostic)
    }

    /// Non-generic tail of [`LintContext::create_fix`].
    ///
    /// `create_fix` is generic over the fixer closure and its return type, so it
    /// is monomorphized at every rule call site (hundreds of them). Keeping only
    /// the closure evaluation in the generic shim and routing the rest of the
    /// body through this non-generic function lets the bulk of the logic be
    /// compiled once instead of duplicated per instantiation.
    fn finish_create_fix(
        &self,
        #[cfg_attr(not(debug_assertions), expect(unused_variables))] fix_kind: FixKind,
        mut rule_fix: RuleFix,
        diagnostic: Option<&mut OxcDiagnostic>,
    ) -> Option<Fix> {
        // Kept here rather than in the generic `create_fix` so the formatting machinery for
        // this message is compiled once, not once per rule call site.
        #[cfg(debug_assertions)]
        debug_assert!(
            self.current_rule_fix_capabilities.supports_fix(fix_kind),
            "Rule `{}` does not support safe fixes. Did you forget to update fix capabilities in declare_oxc_lint?.\n\tSupported fix kinds: {:?}\n\tAttempted fix kind: {:?}",
            self.current_rule_name,
            FixKind::from(self.current_rule_fix_capabilities),
            rule_fix.kind()
        );
        let apply = self.parent.fix.can_apply(rule_fix.kind()) && !rule_fix.is_empty();
        if let Some(diagnostic) = diagnostic
            && diagnostic.help.is_none()
        {
            diagnostic.help = rule_fix.diagnostic_help(apply);
        }

        if apply {
            let fix = rule_fix.into_fix(self.source_text());
            #[cfg(debug_assertions)]
            {
                if fix.span.size() > 1 {
                    debug_assert!(
                        fix.message.as_ref().is_some_and(|msg| !msg.is_empty()),
                        "Rule `{}/{}` fix should have a message for a complex fix. Did you forget to add a message?\n   Source text: {:?}\n    Fixed text: {:?}\nhelp: You can add a message to a fix with `RuleFix.with_message()`",
                        self.current_plugin_name,
                        self.current_rule_name,
                        self.source_range(fix.span),
                        fix.content
                    );
                }
            }

            Some(fix)
        } else {
            None
        }
    }

    /// Framework flags, indicating front-end frameworks that might be in use.
    pub fn frameworks(&self) -> FrameworkFlags {
        self.parent.frameworks
    }

    /// Returns the framework options for the current script block.
    /// For Vue files, this can be `FrameworkOptions::VueSetup` if we're in a `<script setup>` block.
    pub fn frameworks_options(&self) -> FrameworkOptions {
        self.parent.frameworks_options()
    }

    pub fn other_file_hosts(&self) -> Vec<&ContextSubHost<'a>> {
        self.parent.other_file_hosts()
    }
}
