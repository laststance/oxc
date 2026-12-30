use rustc_hash::FxHashSet;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{
        BindingPattern, Expression, ForStatementLeft, FormalParameters, ImportDeclaration,
        ImportOrExportKind, MethodDefinitionKind, ObjectMethodKind, Statement, TSThisParameter,
        VariableDeclarationKind,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Kind;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};

use crate::{
    context::LintContext,
    eslint_parity::{
        source_code::is_whitespace,
        utils::{
            ecma_regex::EcmaRegex,
            scope_manager::{
                DefinitionKind, Reference, ScopeKind, ScopeManager, Variable, VariableIndex,
                global_directive,
            },
            typescript_b::{
                estree_parent, is_definition_file, is_in_type_predicate, is_in_type_query,
            },
            typescript_extends_b::{
                has_rest_sibling, is_inside_blocks, is_used_variable, name_in_comment, regex_text,
            },
        },
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoUnusedVars(Box<Config>);

#[derive(Debug, Clone, Default)]
struct Config {
    vars_local: bool,
    args: Args,
    caught_errors_none: bool,
    vars_ignore: Option<Pattern>,
    args_ignore: Option<Pattern>,
    caught_errors_ignore: Option<Pattern>,
    destructured_array_ignore: Option<Pattern>,
    remove_imports: bool,
    ignore_class_with_static_init_block: bool,
    ignore_rest_siblings: bool,
    ignore_using_declarations: bool,
    report_used_ignore_pattern: bool,
}

/// A pattern of an option, with the text it has in a message.
#[derive(Debug, Clone)]
struct Pattern {
    regex: EcmaRegex,
    text: String,
}

impl Pattern {
    /// An empty pattern counts as missing, as the original tests for a truthy value.
    fn new(pattern: Option<&String>) -> Result<Option<Self>, String> {
        let Some(pattern) = pattern.filter(|pattern| !pattern.is_empty()) else { return Ok(None) };
        Ok(Some(Self { regex: EcmaRegex::new(pattern, "u")?, text: regex_text(pattern) }))
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
enum Args {
    All,
    #[default]
    AfterUsed,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Vars {
    All,
    Local,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum CaughtErrors {
    All,
    None,
}

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default)]
struct AutofixRemoval {
    /// Whether to remove unused imports without asking.
    imports: Option<bool>,
}

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
struct Settings {
    /// Whether to check globals too.
    vars: Option<Vars>,
    /// Names of variables that may stay unused.
    vars_ignore_pattern: Option<String>,
    /// Which parameters to check.
    args: Option<Args>,
    /// Names of parameters that may stay unused.
    args_ignore_pattern: Option<String>,
    /// Whether to check names of `catch` clauses.
    caught_errors: Option<CaughtErrors>,
    /// Names of `catch` clauses that may stay unused.
    caught_errors_ignore_pattern: Option<String>,
    /// Names in array patterns that may stay unused.
    destructured_array_ignore_pattern: Option<String>,
    /// Which unused code the linter removes without asking.
    enable_autofix_removal: Option<AutofixRemoval>,
    /// Whether to ignore classes with a `static` block.
    ignore_class_with_static_init_block: bool,
    /// Whether to ignore names next to a `...` rest.
    ignore_rest_siblings: bool,
    /// Whether to ignore `using` declarations.
    ignore_using_declarations: bool,
    /// Whether to report ignored names that are used.
    report_used_ignore_pattern: bool,
}

/// The option can be the value of `vars` alone.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(untagged)]
enum Options {
    Vars(Vars),
    Settings(Settings),
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows variables that nothing reads.
    ///
    /// ### Why is this bad?
    ///
    /// It is code to read that does nothing, and often a sign of a mistake.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// const a = 1;
    /// function f(b: string) {}
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// const a = 1;
    /// console.log(a);
    /// ```
    NoUnusedVars,
    typescript,
    correctness,
    tokens,
    fix_suggestion,
    config = Options,
    version = "1.100.0",
    short_description = "Disallow unused variables.",
);

/// Source that a fix takes away, and the text of its suggestion.
struct Removal {
    span: Span,
    /// `None` for the message that names the variable.
    message: Option<&'static str>,
    /// Whether it is a fix and not a suggestion.
    is_automatic: bool,
}

/// How a variable was declared, which picks the ignore pattern.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sort {
    ArrayDestructure,
    CatchClause,
    Parameter,
    Other,
}

impl Rule for NoUnusedVars {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        let settings = match value.get(0).filter(|option| !option.is_null()) {
            Some(option) => match Options::deserialize(option)? {
                Options::Vars(vars) => Settings { vars: Some(vars), ..Settings::default() },
                Options::Settings(settings) => settings,
            },
            None => Settings::default(),
        };
        let pattern = |pattern: &Option<String>| {
            Pattern::new(pattern.as_ref()).map_err(serde::de::Error::custom)
        };
        Ok(Self(Box::new(Config {
            vars_local: settings.vars == Some(Vars::Local),
            args: settings.args.unwrap_or_default(),
            caught_errors_none: settings.caught_errors == Some(CaughtErrors::None),
            vars_ignore: pattern(&settings.vars_ignore_pattern)?,
            args_ignore: pattern(&settings.args_ignore_pattern)?,
            caught_errors_ignore: pattern(&settings.caught_errors_ignore_pattern)?,
            destructured_array_ignore: pattern(&settings.destructured_array_ignore_pattern)?,
            remove_imports: settings
                .enable_autofix_removal
                .and_then(|removal| removal.imports)
                .unwrap_or(false),
            ignore_class_with_static_init_block: settings.ignore_class_with_static_init_block,
            ignore_rest_siblings: settings.ignore_rest_siblings,
            ignore_using_declarations: settings.ignore_using_declarations,
            report_used_ignore_pattern: settings.report_used_ignore_pattern,
        })))
    }

    fn run_once(&self, ctx: &LintContext<'_>) {
        let manager = ctx.scope_manager();
        let marked = marked_variables(manager, ctx);
        let mut check =
            Check { config: &self.0, ctx, manager, marked, reported: FxHashSet::default() };
        check.run();
    }
}

struct Check<'b, 'a> {
    config: &'b Config,
    ctx: &'b LintContext<'a>,
    manager: &'b ScopeManager<'a>,
    /// Variables that count as used whatever their references do, which ESLint calls `eslintUsed`.
    marked: FxHashSet<VariableIndex>,
    /// Variables reported as unused, which decides whether a whole import can go.
    reported: FxHashSet<VariableIndex>,
}

impl Check<'_, '_> {
    fn run(&mut self) {
        let manager = self.manager;
        let mut unused = vec![];
        let mut used = vec![];
        // Depth first, as the original walks the scopes
        let mut scopes = vec![ScopeManager::GLOBAL];
        while let Some(index) = scopes.pop() {
            let scope = &manager.scopes[index];
            scopes.extend(scope.child_scopes.iter().rev());
            // The name of a function expression is used by being there
            if scope.kind == ScopeKind::FunctionExpressionName {
                continue;
            }
            for &variable in &scope.variables {
                if self.is_lib_variable(variable) {
                    continue;
                }
                if self.is_used(variable) {
                    used.push(variable);
                } else {
                    unused.push(variable);
                }
            }
        }
        let mut reported = vec![];
        for (list, is_used) in [(unused, false), (used, true)] {
            for variable in list {
                if self.is_wanted(variable, is_used) && !is_used {
                    reported.push(variable);
                }
            }
        }
        for variable in reported {
            self.report_unused(variable);
        }
        self.report_comment_globals();
    }

    /// Whether `lib.d.ts` declares the global, which the rule never looks at.
    fn is_lib_variable(&self, variable: VariableIndex) -> bool {
        let variable = &self.manager.variables[variable];
        variable.scope == ScopeManager::GLOBAL
            && self.ctx.source_type().is_typescript()
            && ScopeManager::lib_global(variable.name).is_some()
    }

    fn is_used(&self, variable: VariableIndex) -> bool {
        self.marked.contains(&variable)
            || is_exported(&self.manager.variables[variable], self.ctx)
            || is_used_by_a_reference(&self.manager.variables[variable], self.manager, self.ctx)
    }

    /// Applies the options to one variable. Returns whether it still counts as unused.
    fn is_wanted(&self, index: VariableIndex, used: bool) -> bool {
        let config = self.config;
        let ctx = self.ctx;
        let variable = &self.manager.variables[index];
        let Some(def) = variable.defs.first() else {
            // Globals from the config have no comment to report
            return false;
        };
        if config.vars_local && variable.scope == ScopeManager::GLOBAL {
            return false;
        }
        let name = variable.name;
        let is_ignored = |pattern: &Option<Pattern>| {
            pattern.as_ref().is_some_and(|pattern| pattern.regex.is_match(name))
        };
        let in_array = is_in_array_pattern(variable.identifiers.first().map(|id| id.node), ctx)
            || variable.references.iter().any(|reference| {
                let node = self.manager.references[*reference].identifier.node;
                matches!(
                    estree_parent(node, ctx).kind(),
                    AstKind::ArrayPattern(_) | AstKind::ArrayAssignmentTarget(_)
                )
            });
        let ignored = if in_array && is_ignored(&config.destructured_array_ignore) {
            Some(Sort::ArrayDestructure)
        } else {
            if def.kind == DefinitionKind::ClassName
                && config.ignore_class_with_static_init_block
                && matches!(ctx.nodes().kind(def.node), AstKind::Class(class)
                if class.body.body.iter().any(|element| {
                    matches!(element, oxc_ast::ast::ClassElement::StaticBlock(_))
                }))
            {
                return false;
            }
            match def.kind {
                DefinitionKind::CatchClause => {
                    if config.caught_errors_none {
                        return false;
                    }
                    is_ignored(&config.caught_errors_ignore).then_some(Sort::CatchClause)
                }
                DefinitionKind::Parameter => {
                    if config.args == Args::None {
                        return false;
                    }
                    if is_ignored(&config.args_ignore) {
                        Some(Sort::Parameter)
                    } else {
                        if config.args == Args::AfterUsed
                            && self.is_plain_parameter(variable)
                            && !self.is_after_last_used(index, def.node)
                        {
                            return false;
                        }
                        None
                    }
                }
                _ => is_ignored(&config.vars_ignore).then_some(Sort::Other),
            }
        };
        if let Some(sort) = ignored {
            let is_enum_member = def.kind == DefinitionKind::TsEnumMember;
            if config.report_used_ignore_pattern && used && !(sort == Sort::Other && is_enum_member)
            {
                self.report_used_ignored(index, sort);
            }
            return false;
        }
        if def.kind == DefinitionKind::Variable
            && config.ignore_using_declarations
            && matches!(ctx.nodes().parent_kind(def.node), AstKind::VariableDeclaration(declaration)
                if matches!(declaration.kind, VariableDeclarationKind::Using | VariableDeclarationKind::AwaitUsing))
        {
            return false;
        }
        if config.ignore_rest_siblings && self.has_rest_spread_sibling(variable) {
            return false;
        }
        !self.marked.contains(&index)
    }

    fn has_rest_spread_sibling(&self, variable: &Variable) -> bool {
        variable.identifiers.iter().any(|identifier| has_rest_sibling(identifier.node, self.ctx))
            || variable.references.iter().any(|reference| {
                has_rest_sibling(self.manager.references[*reference].identifier.node, self.ctx)
            })
    }

    /// Whether ESTree has the name directly in the parameter list of a function with a body.
    fn is_plain_parameter(&self, variable: &Variable) -> bool {
        let Some(identifier) = variable.identifiers.first() else { return false };
        let nodes = self.ctx.nodes();
        match nodes.parent_kind(identifier.node) {
            AstKind::FormalParameter(parameter) => {
                parameter.initializer.is_none() && !parameter.has_modifier() && {
                    let params = nodes.parent_id(nodes.parent_id(identifier.node));
                    match nodes.parent_kind(params) {
                        AstKind::Function(function) => function.body.is_some(),
                        AstKind::ArrowFunctionExpression(_) => true,
                        _ => false,
                    }
                }
            }
            _ => false,
        }
    }

    fn is_after_last_used(&self, index: VariableIndex, function: NodeId) -> bool {
        let params = self.manager.declared_variables(function);
        let Some(at) = params.iter().position(|param| *param == index) else { return true };
        !params[at + 1..].iter().any(|param| {
            let variable = &self.manager.variables[*param];
            self.marked.contains(param)
                || variable.references.iter().any(|reference| {
                    !is_type_only(variable, &self.manager.references[*reference], self.ctx)
                })
        })
    }

    fn sort(&self, variable: &Variable) -> Sort {
        let Some(def) = variable.defs.first() else { return Sort::Other };
        if self.config.destructured_array_ignore.is_some()
            && is_in_array_pattern(variable.identifiers.first().map(|id| id.node), self.ctx)
        {
            return Sort::ArrayDestructure;
        }
        match def.kind {
            DefinitionKind::CatchClause => Sort::CatchClause,
            DefinitionKind::Parameter => Sort::Parameter,
            _ => Sort::Other,
        }
    }

    /// `pattern` and `variableDescription` of the original.
    fn description(&self, sort: Sort) -> Option<(&str, &'static str)> {
        let (pattern, description) = match sort {
            Sort::ArrayDestructure => {
                (&self.config.destructured_array_ignore, "elements of array destructuring")
            }
            Sort::CatchClause => (&self.config.caught_errors_ignore, "caught errors"),
            Sort::Parameter => (&self.config.args_ignore, "args"),
            Sort::Other => (&self.config.vars_ignore, "vars"),
        };
        pattern.as_ref().map(|pattern| (pattern.text.as_str(), description))
    }

    /// Where a report points: the last write in the scope of the variable, or its declaration.
    fn report_span(&self, variable: &Variable) -> Option<Span> {
        let variable_scope = self.manager.scopes[variable.scope].variable_scope;
        let identifier = variable
            .references
            .iter()
            .rev()
            .map(|reference| &self.manager.references[*reference])
            .find(|reference| {
                reference.is_write
                    && self.manager.scopes[reference.from].variable_scope == variable_scope
            })
            .map(|reference| reference.identifier)
            .or_else(|| variable.identifiers.first().copied())?;
        // The original counts the letters of the name, not of the source text
        let source_code = self.ctx.source_code();
        let length = identifier.name.encode_utf16().count();
        let start = identifier.span.start;
        Some(Span::new(start, source_code.offset_after(start, length)))
    }

    fn report_used_ignored(&self, index: VariableIndex, sort: Sort) {
        let variable = &self.manager.variables[index];
        let Some(span) = self.report_span(variable) else { return };
        let additional = self.description(sort).map_or_else(String::new, |(pattern, what)| {
            format!(". Used {what} must not match {pattern}")
        });
        self.ctx.diagnostic(
            OxcDiagnostic::warn(format!(
                "'{}' is marked as ignored but is used{additional}.",
                variable.name
            ))
            .with_label(span),
        );
    }

    fn report_unused(&mut self, index: VariableIndex) {
        let manager = self.manager;
        let ctx = self.ctx;
        let variable = &manager.variables[index];
        let references =
            || variable.references.iter().map(|reference| &manager.references[*reference]);
        let is_type_only = references().any(|reference| is_type_only(variable, reference, ctx));
        if is_type_only && variable.defs.iter().any(|def| def.kind == DefinitionKind::ImportBinding)
        {
            return;
        }
        if !is_type_only {
            self.reported.insert(index);
        }
        let Some(span) = self.report_span(variable) else { return };
        let action = if references().any(|reference| reference.is_write) {
            "assigned a value"
        } else {
            "defined"
        };
        let additional =
            self.description(self.sort(variable)).map_or_else(String::new, |(pattern, what)| {
                format!(". Allowed unused {what} must match {pattern}")
            });
        let name = variable.name;
        let what = if is_type_only { "only used as a type" } else { "never used" };
        let diagnostic =
            OxcDiagnostic::warn(format!("'{name}' is {action} but {what}{additional}."))
                .with_label(span);
        let removal = if is_type_only
            || variable.defs.len() != 1
            || self.sort(variable) == Sort::ArrayDestructure
        {
            None
        } else {
            self.removal(variable)
        };
        let Some(Removal { span, message, is_automatic }) = removal else {
            ctx.diagnostic(diagnostic);
            return;
        };
        let message = message
            .map_or_else(|| format!("Remove unused variable \"{name}\"."), ToString::to_string);
        if is_automatic {
            ctx.diagnostic_with_fix(diagnostic, |fixer| fixer.delete_range(span));
        } else {
            ctx.diagnostic_with_suggestion(diagnostic, |fixer| {
                fixer.delete_range(span).with_message(message)
            });
        }
    }

    /// What can go away together with an unused import, interface or type alias.
    fn removal(&self, variable: &Variable) -> Option<Removal> {
        let def = variable.defs.first()?;
        let ctx = self.ctx;
        match def.kind {
            DefinitionKind::ImportBinding => {
                let is_automatic = self.config.remove_imports;
                let lines = |span: Span| Removal {
                    span: with_full_lines(span, ctx),
                    message: Some("Remove unused import declaration."),
                    is_automatic,
                };
                let node = ctx.nodes().get_node(def.node);
                match node.kind() {
                    AstKind::TSImportEqualsDeclaration(import) => Some(lines(import.span)),
                    AstKind::ImportDefaultSpecifier(_)
                    | AstKind::ImportSpecifier(_)
                    | AstKind::ImportNamespaceSpecifier(_) => {
                        let parent = ctx.nodes().parent_node(def.node);
                        let AstKind::ImportDeclaration(declaration) = parent.kind() else {
                            return None;
                        };
                        let count = declaration.specifiers.as_ref().map_or(0, |list| list.len());
                        let are_all_unused = || {
                            self.manager
                                .declared_variables(parent.id())
                                .iter()
                                .all(|variable| self.reported.contains(variable))
                        };
                        if matches!(node.kind(), AstKind::ImportNamespaceSpecifier(_))
                            || count == 1
                            || are_all_unused()
                        {
                            return Some(lines(declaration.span));
                        }
                        let span = if matches!(node.kind(), AstKind::ImportDefaultSpecifier(_)) {
                            self.with_comma_after(node.span())?
                        } else {
                            self.named_specifier(node.span(), parent.id(), declaration)?
                        };
                        Some(Removal { span, message: None, is_automatic })
                    }
                    _ => None,
                }
            }
            DefinitionKind::Type => match ctx.nodes().kind(def.node) {
                AstKind::TSInterfaceDeclaration(interface) => Some(Removal {
                    span: with_full_lines(interface.span, ctx),
                    message: None,
                    is_automatic: false,
                }),
                AstKind::TSTypeAliasDeclaration(alias) => Some(Removal {
                    span: with_full_lines(alias.span, ctx),
                    message: None,
                    is_automatic: false,
                }),
                _ => None,
            },
            _ => None,
        }
    }

    fn with_comma_after(&self, specifier: Span) -> Option<Span> {
        let comma = self.ctx.source_code().token_after(specifier.end)?;
        Some(Span::new(specifier.start, comma.end()))
    }

    /// The part of the declaration that goes away with one name in braces.
    fn named_specifier(
        &self,
        specifier: Span,
        declaration_id: NodeId,
        declaration: &ImportDeclaration,
    ) -> Option<Span> {
        let source_code = self.ctx.source_code();
        let keeps_a_name = self.manager.declared_variables(declaration_id).iter().any(|variable| {
            !self.reported.contains(variable)
                && self.manager.variables[*variable].defs.first().is_some_and(|def| {
                    matches!(self.ctx.nodes().kind(def.node), AstKind::ImportSpecifier(_))
                })
        });
        if !keeps_a_name {
            // The braces and the comma in front of them
            let tokens = source_code.tokens_in(declaration.span);
            let open = tokens.iter().find(|token| token.kind() == Kind::LCurly)?;
            let close = tokens.iter().find(|token| token.kind() == Kind::RCurly)?;
            let before = source_code.token_before(open.start())?;
            return Some(Span::new(before.start(), close.end()));
        }
        match source_code.token_before(specifier.start) {
            Some(comma) if comma.kind() == Kind::Comma => {
                Some(Span::new(comma.start(), specifier.end))
            }
            _ => self.with_comma_after(specifier),
        }
    }

    /// Globals that only a `/* global */` comment declares, and nothing uses.
    fn report_comment_globals(&self) {
        let ctx = self.ctx;
        let manager = self.manager;
        let mut seen = FxHashSet::default();
        for comment in ctx.comments().iter().filter(|comment| comment.is_block()) {
            for (name, _) in global_directive(ctx.source_range(comment.content_span())) {
                let is_off = manager.configured_global(name, ctx).is_none();
                if !seen.insert(name) || is_off {
                    continue;
                }
                if ctx.source_type().is_typescript() && ScopeManager::lib_global(name).is_some() {
                    continue;
                }
                let variable = manager.variable_in(ScopeManager::GLOBAL, name);
                // A comment global has no definition, so no pattern of an option applies to it
                if variable.is_some_and(|variable| {
                    !manager.variables[variable].defs.is_empty() || self.is_used(variable)
                }) {
                    continue;
                }
                ctx.diagnostic(
                    OxcDiagnostic::warn(format!("'{name}' is defined but never used."))
                        .with_label(name_in_comment(comment.span, name, ctx)),
                );
            }
        }
    }
}

/// `getFullLinesRange` of the plugin: the whole lines of a node that stands alone on them.
fn with_full_lines(span: Span, ctx: &LintContext) -> Span {
    let source_code = ctx.source_code();
    let start = source_code.line_starts()[source_code.line_of(span.start)];
    let next = source_code.line_of(span.end) + 1;
    let end = source_code
        .line_starts()
        .get(next)
        .copied()
        .unwrap_or_else(|| ctx.source_text().len().try_into().unwrap_or(u32::MAX));
    let lines = Span::new(start.min(span.start), end);
    let trimmed = |span: Span| ctx.source_range(span).trim_matches(is_whitespace);
    if trimmed(span) == trimmed(lines) { lines } else { span }
}

fn is_in_array_pattern(identifier: Option<NodeId>, ctx: &LintContext) -> bool {
    identifier.is_some_and(|identifier| {
        matches!(
            ctx.nodes().parent_kind(identifier),
            AstKind::ArrayPattern(_) | AstKind::ArrayAssignmentTarget(_)
        )
    })
}

/// Whether the reference uses the variable as a type only.
fn is_type_only<'a>(
    variable: &Variable<'a>,
    reference: &Reference<'a>,
    ctx: &LintContext<'a>,
) -> bool {
    // Only the TypeScript scope manager tells values from types
    if !ctx.source_type().is_typescript() {
        return false;
    }
    let node = reference.identifier.node;
    is_in_type_query(node, ctx)
        || is_in_type_predicate(node, ctx)
        || (variable.defs.iter().any(|def| def.kind == DefinitionKind::Variable)
            && !reference.is_value_reference())
}

fn is_type_import(definition: NodeId, ctx: &LintContext) -> bool {
    let is_type_declaration = || {
        matches!(ctx.nodes().parent_kind(definition), AstKind::ImportDeclaration(import)
            if import.import_kind == ImportOrExportKind::Type)
    };
    match ctx.nodes().kind(definition) {
        AstKind::ImportSpecifier(specifier) => {
            specifier.import_kind == ImportOrExportKind::Type || is_type_declaration()
        }
        AstKind::ImportDefaultSpecifier(_) | AstKind::ImportNamespaceSpecifier(_) => {
            is_type_declaration()
        }
        AstKind::TSImportEqualsDeclaration(import) => {
            import.import_kind == ImportOrExportKind::Type
        }
        _ => false,
    }
}

/// An interface or type alias whose name is also a value elsewhere.
fn is_merged_type_declaration(variable: &Variable, node: NodeId, ctx: &LintContext) -> bool {
    matches!(
        ctx.nodes().kind(node),
        AstKind::TSTypeAliasDeclaration(_) | AstKind::TSInterfaceDeclaration(_)
    ) && ctx.source_type().is_typescript()
        && (variable.defs.is_empty()
            || (variable.defs.iter().any(|def| def.kind == DefinitionKind::Type)
                && variable.defs.iter().any(|def| def.kind != DefinitionKind::Type)))
}

fn is_exported(variable: &Variable, ctx: &LintContext) -> bool {
    variable.defs.iter().any(|def| {
        let node = match ctx.nodes().kind(def.node) {
            AstKind::VariableDeclarator(_) => ctx.nodes().parent_id(def.node),
            _ if def.kind == DefinitionKind::Parameter => return false,
            _ => def.node,
        };
        !is_merged_type_declaration(variable, node, ctx)
            && matches!(
                ctx.nodes().parent_kind(node),
                AstKind::ExportDeclaration(_) | AstKind::ExportDefaultDeclaration(_)
            )
    })
}

fn is_used_by_a_reference<'a>(
    variable: &Variable<'a>,
    manager: &ScopeManager<'a>,
    ctx: &LintContext<'a>,
) -> bool {
    let (mut types, mut namespaces, mut enums) = (vec![], vec![], vec![]);
    for def in &variable.defs {
        match ctx.nodes().kind(def.node) {
            AstKind::TSInterfaceDeclaration(_) | AstKind::TSTypeAliasDeclaration(_) => {
                types.push(ctx.nodes().get_node(def.node).span());
            }
            AstKind::TSNamespaceDeclaration(_) => namespaces.push(def.node),
            AstKind::TSEnumDeclaration(_) => enums.push(def.node),
            _ => {}
        }
    }
    let is_imported_as_type = variable
        .defs
        .iter()
        .all(|def| def.kind == DefinitionKind::ImportBinding && is_type_import(def.node, ctx));
    is_used_variable(variable, manager, ctx, |reference| {
        (!is_imported_as_type && is_type_only(variable, reference, ctx))
            || types.iter().any(|span| span.contains_inclusive(reference.identifier.span))
            || is_inside_blocks(reference.from, &namespaces, manager)
            || is_inside_blocks(reference.from, &enums, manager)
    })
}

/// Variables that the original's visitor marks as used before it looks at references.
fn marked_variables<'a>(
    manager: &ScopeManager<'a>,
    ctx: &LintContext<'a>,
) -> FxHashSet<VariableIndex> {
    let mut marked = FxHashSet::default();
    // Parameters of signatures and setters, where every identifier counts as used
    let mut signatures: Vec<Span> = vec![];
    let nodes = ctx.nodes();
    let find =
        |name: &str, node: NodeId| manager.variable_by_name(manager.scope_of(node, ctx), name);
    for scope in &manager.scopes {
        let parameters = || {
            scope.variables.iter().copied().filter(|variable| {
                manager.variables[*variable]
                    .defs
                    .iter()
                    .any(|def| def.kind == DefinitionKind::Parameter)
            })
        };
        // A `this` parameter is never unused
        marked.extend(parameters().filter(|variable| manager.variables[*variable].name == "this"));
        let mut mark_signature = |this: Option<&TSThisParameter>, params: &FormalParameters| {
            signatures.extend(this.map(|this| this.span));
            signatures.extend(params.items.iter().map(|param| param.span));
            signatures.extend(params.rest.as_ref().map(|rest| rest.span));
        };
        match nodes.kind(scope.block) {
            AstKind::TSEnumDeclaration(_) if scope.kind == ScopeKind::TsEnum => {
                marked.extend(scope.variables.iter().copied());
            }
            AstKind::TSMappedType(mapped) => {
                marked.extend(
                    manager
                        .variable_in(manager.scope_of(scope.block, ctx), mapped.key.name.as_str()),
                );
            }
            AstKind::Class(class) if scope.kind == ScopeKind::Class => {
                if let Some(id) = &class.id {
                    marked.extend(scope.variables.iter().copied().find(|variable| {
                        manager.variables[*variable]
                            .identifiers
                            .first()
                            .is_some_and(|identifier| identifier.node == id.node_id.get())
                    }));
                }
            }
            AstKind::TSCallSignatureDeclaration(it) => {
                mark_signature(it.this_param.as_deref(), &it.params);
            }
            AstKind::TSConstructSignatureDeclaration(it) => mark_signature(None, &it.params),
            AstKind::TSConstructorType(it) => mark_signature(None, &it.params),
            AstKind::TSFunctionType(it) => mark_signature(it.this_param.as_deref(), &it.params),
            AstKind::TSMethodSignature(it) => {
                mark_signature(it.this_param.as_deref(), &it.params);
            }
            AstKind::Function(function) if scope.kind == ScopeKind::Function => {
                let is_setter = match nodes.parent_kind(scope.block) {
                    AstKind::MethodDefinition(method) => method.kind == MethodDefinitionKind::Set,
                    AstKind::ObjectMethodProperty(property) => {
                        property.kind == ObjectMethodKind::Set
                    }
                    _ => false,
                };
                if is_setter || function.body.is_none() {
                    mark_signature(function.this_param.as_deref(), &function.params);
                }
            }
            _ => {}
        }
    }
    // The original's pattern visitor also walks into types and keys
    signatures.sort_unstable_by_key(|span| span.start);
    // Lists nest or lie apart, so dropping the inner ones leaves spans that one search can read
    signatures.dedup_by(|inner, outer| outer.contains_inclusive(*inner));
    for node in nodes {
        let name = match node.kind() {
            AstKind::IdentifierReference(id) => Some(id.name.as_str()),
            AstKind::BindingIdentifier(id) => Some(id.name.as_str()),
            AstKind::IdentifierName(id) => Some(id.name.as_str()),
            AstKind::TSIndexSignatureName(id) => Some(id.name.as_str()),
            AstKind::TSThisParameter(_) => Some("this"),
            _ => None,
        };
        if let Some(name) = name {
            let span = node.span();
            let at = signatures.partition_point(|it| it.start <= span.start);
            if at.checked_sub(1).is_some_and(|at| signatures[at].contains_inclusive(span)) {
                marked.extend(find(name, node.id()));
            }
        }
        match node.kind() {
            AstKind::ForInStatement(statement) => {
                mark_loop(&statement.left, &statement.body, manager, ctx, &mut marked);
            }
            AstKind::ForOfStatement(statement) => {
                mark_loop(&statement.left, &statement.body, manager, ctx, &mut marked);
            }
            AstKind::FormalParameter(parameter) if parameter.has_modifier() => {
                if let BindingPattern::BindingIdentifier(id) = &parameter.pattern {
                    marked.extend(find(id.name.as_str(), id.node_id.get()));
                }
            }
            AstKind::TSGlobalDeclaration(_) => {
                marked.extend(find("global", nodes.parent_id(node.id())));
            }
            _ => {}
        }
    }
    // `/* exported a, b */` in a script
    for comment in ctx.comments().iter().filter(|comment| comment.is_block()) {
        let text = ctx.source_range(comment.content_span()).trim_start_matches(is_whitespace);
        let Some(list) = text.strip_prefix("exported") else { continue };
        if !list.starts_with(is_whitespace) {
            continue;
        }
        let list = list.split_once(" --").map_or(list, |(list, _)| list);
        for name in list.split(|char: char| is_whitespace(char) || char == ',') {
            let name = name.split_once(':').map_or(name, |(name, _)| name);
            marked.extend(manager.variable_in(ScopeManager::GLOBAL, name));
        }
    }
    mark_ambient(manager, ctx, &mut marked);
    marked
}

/// `for (const x in y) return;` uses `x` by running at all.
fn mark_loop<'a>(
    left: &ForStatementLeft<'a>,
    body: &Statement<'a>,
    manager: &ScopeManager<'a>,
    ctx: &LintContext<'a>,
    marked: &mut FxHashSet<VariableIndex>,
) {
    let variable = match left {
        ForStatementLeft::VariableDeclaration(declaration) => {
            manager.declared_variables(declaration.node_id.get()).first().copied()
        }
        ForStatementLeft::AssignmentTargetIdentifier(id) => {
            manager.variable_by_name(manager.scope_of(id.node_id.get(), ctx), id.name.as_str())
        }
        _ => None,
    };
    let body = match body {
        Statement::BlockStatement(block) => match block.body.as_slice() {
            [only] => only,
            _ => return,
        },
        body => body,
    };
    if matches!(body, Statement::ReturnStatement(_)) {
        marked.extend(variable);
    }
}

/// Everything declared in a `.d.ts` file or a `declare` namespace is used, unless an export
/// statement says what goes out.
fn mark_ambient<'a>(
    manager: &ScopeManager<'a>,
    ctx: &LintContext<'a>,
    marked: &mut FxHashSet<VariableIndex>,
) {
    let is_definition = is_definition_file(ctx);
    let program = ctx.nodes().program();
    if is_definition && !has_overriding_export(&program.body) {
        mark_statements(&program.body, manager, ctx, marked);
    }
    for node in ctx.nodes() {
        let AstKind::TSModuleBlock(block) = node.kind() else { continue };
        let is_ambient = is_definition
            || ctx.nodes().ancestor_kinds(node.id()).any(|kind| match kind {
                AstKind::TSNamespaceDeclaration(it) => it.declare,
                AstKind::TSExternalModuleDeclaration(it) => it.declare,
                AstKind::TSGlobalDeclaration(it) => it.declare,
                _ => false,
            });
        if is_ambient && !has_overriding_export(&block.body) {
            mark_statements(&block.body, manager, ctx, marked);
        }
    }
}

/// Whether an export statement names what goes out, so the rest does not.
fn has_overriding_export(body: &[Statement]) -> bool {
    body.iter().any(|statement| match statement {
        Statement::ExportNamedDeclaration(_)
        | Statement::ExportFromDeclaration(_)
        | Statement::ExportAllDeclaration(_)
        | Statement::TSExportAssignment(_) => true,
        // `export default (name)` counts too, ESTree has no parentheses
        Statement::ExportDefaultDeclaration(export) => matches!(
            export.declaration.as_expression().map(Expression::without_parentheses),
            Some(Expression::Identifier(_))
        ),
        _ => false,
    })
}

fn mark_statements<'a>(
    body: &[Statement<'a>],
    manager: &ScopeManager<'a>,
    ctx: &LintContext<'a>,
    marked: &mut FxHashSet<VariableIndex>,
) {
    for statement in body {
        let (node, names, goes_up): (NodeId, Vec<&str>, bool) = match statement {
            Statement::TSInterfaceDeclaration(it) => {
                (it.node_id.get(), vec![it.id.name.as_str()], false)
            }
            Statement::TSTypeAliasDeclaration(it) => {
                (it.node_id.get(), vec![it.id.name.as_str()], false)
            }
            Statement::ClassDeclaration(it) => {
                (it.node_id.get(), it.id.iter().map(|id| id.name.as_str()).collect(), false)
            }
            Statement::FunctionDeclaration(it) if it.body.is_none() => {
                (it.node_id.get(), it.id.iter().map(|id| id.name.as_str()).collect(), true)
            }
            Statement::TSEnumDeclaration(it) => {
                (it.node_id.get(), vec![it.id.name.as_str()], false)
            }
            Statement::TSNamespaceDeclaration(it) => {
                (it.node_id.get(), vec![it.id.name.as_str()], true)
            }
            Statement::TSGlobalDeclaration(it) => (it.node_id.get(), vec!["global"], true),
            Statement::VariableDeclaration(it) => (
                it.node_id.get(),
                it.declarations
                    .iter()
                    .flat_map(|declarator| declarator.id.get_binding_identifiers())
                    .map(|id| id.name.as_str())
                    .collect(),
                false,
            ),
            _ => continue,
        };
        let mut scope = manager.scope_of(node, ctx);
        let variable_scope = manager.scopes[scope].variable_scope;
        if variable_scope != scope {
            scope = variable_scope;
        } else if goes_up && let Some(upper) = manager.scopes[scope].upper {
            scope = upper;
        }
        marked.extend(names.into_iter().filter_map(|name| manager.variable_in(scope, name)));
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUnusedVars>();
}
