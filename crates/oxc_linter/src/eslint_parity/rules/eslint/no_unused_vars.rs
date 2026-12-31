use rustc_hash::FxHashSet;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{ClassElement, MethodDefinitionKind, ObjectMethodKind, Statement},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        comments::exported_names,
        ecma_regex::EcmaRegex,
        estree_nodes::{is_function, parent},
        scope_manager::{
            Definition, DefinitionKind, ScopeKind, ScopeManager, Variable, VariableIndex,
            global_directive,
        },
        typescript_extends_b::{has_rest_sibling, is_used_variable, name_in_comment, regex_text},
        unused_variable_removal::removal_of_variable,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoUnusedVars(Box<Config>);

#[derive(Debug, Clone, Default)]
struct Config {
    options: Settings,
    vars_ignore: Option<Pattern>,
    args_ignore: Option<Pattern>,
    caught_errors_ignore: Option<Pattern>,
    destructured_array_ignore: Option<Pattern>,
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
    /// Every parameter.
    All,
    /// Only parameters after the last one that the function uses.
    #[default]
    AfterUsed,
    /// No parameter.
    None,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Vars {
    #[default]
    All,
    /// Not the ones in the global scope.
    Local,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum CaughtErrors {
    #[default]
    All,
    None,
}

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct Settings {
    /// Which variables to check.
    vars: Vars,
    /// Names of variables that may stay unused.
    vars_ignore_pattern: Option<String>,
    /// Which parameters to check.
    args: Args,
    /// Names of parameters that may stay unused.
    args_ignore_pattern: Option<String>,
    /// Whether to check names of `catch` clauses.
    caught_errors: CaughtErrors,
    /// Names of `catch` clauses that may stay unused.
    caught_errors_ignore_pattern: Option<String>,
    /// Names in array patterns that may stay unused.
    destructured_array_ignore_pattern: Option<String>,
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
    /// Reports variables, functions and parameters that no code reads.
    ///
    /// ### Why is this bad?
    ///
    /// It is code to read that does nothing, and often a sign of an unfinished change.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// const limit = 10;
    /// let count = 0;
    /// count = 5;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const limit = 10;
    /// console.log(limit);
    /// ```
    NoUnusedVars,
    eslint,
    correctness,
    tokens,
    suggestion,
    config = Options,
    version = "1.100.0",
    short_description = "Disallow unused variables.",
);

/// How a variable was declared, which picks the ignore pattern.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sort {
    ArrayDestructure,
    CatchClause,
    Parameter,
    Variable,
}

struct Check<'c, 'a> {
    config: &'c Config,
    ctx: &'c LintContext<'a>,
    manager: &'c ScopeManager<'a>,
    /// Names from `/* exported */` comments, which make a global count as used.
    exported: FxHashSet<&'a str>,
}

impl<'a> Check<'_, 'a> {
    /// What ESLint calls `eslintUsed`.
    fn is_marked(&self, variable: &Variable) -> bool {
        self.ctx.is_marked_as_used(variable, u32::MAX)
            || (variable.scope == ScopeManager::GLOBAL && self.exported.contains(variable.name))
    }

    fn is_used(&self, variable: &Variable<'a>) -> bool {
        self.is_marked(variable)
            || variable.references.iter().any(|reference| {
                is_in_returning_loop(self.manager.references[*reference].identifier.node, self.ctx)
            })
            || is_used_variable(variable, self.manager, self.ctx, |_| false)
    }

    /// Whether the name stands right in an array pattern, without a default value.
    fn is_array_element(&self, name: NodeId) -> bool {
        matches!(
            self.ctx.nodes().parent_kind(name),
            AstKind::ArrayPattern(_) | AstKind::ArrayAssignmentTarget(_)
        )
    }

    /// `pattern` and `variableDescription` of the original.
    fn description(&self, sort: Sort) -> Option<(&str, &'static str)> {
        let (pattern, description) = match sort {
            Sort::ArrayDestructure => {
                (&self.config.destructured_array_ignore, "elements of array destructuring")
            }
            Sort::CatchClause => (&self.config.caught_errors_ignore, "caught errors"),
            Sort::Parameter => (&self.config.args_ignore, "args"),
            Sort::Variable => (&self.config.vars_ignore, "vars"),
        };
        pattern.as_ref().map(|pattern| (pattern.text.as_str(), description))
    }

    /// Whether a parameter that comes later has a use.
    fn has_used_parameter_after(&self, index: VariableIndex, function: NodeId) -> bool {
        self.manager
            .declared_variables(function)
            .iter()
            .skip_while(|parameter| **parameter != index)
            .skip(1)
            .map(|parameter| &self.manager.variables[*parameter])
            .any(|variable| !variable.references.is_empty() || self.is_marked(variable))
    }

    /// Whether ESTree has the name directly in the parameter list of a function with a body.
    fn is_plain_parameter(&self, name: NodeId) -> bool {
        let nodes = self.ctx.nodes();
        if matches!(nodes.kind(name), AstKind::TSThisParameter(_)) {
            return is_function(nodes.parent_kind(name));
        }
        let around = nodes.parent_node(name);
        matches!(
            around.kind(),
            AstKind::FormalParameter(parameter)
                if parameter.initializer.is_none() && !parameter.has_modifier()
        ) && is_function(nodes.parent_kind(nodes.parent_id(around.id())))
    }

    /// Whether the options exclude the variable. This also reports ignored names that are used.
    fn is_ignored(&self, index: VariableIndex, definition: &Definition, name_node: NodeId) -> bool {
        let config = self.config;
        let nodes = self.ctx.nodes();
        let variable = &self.manager.variables[index];
        let matches = |pattern: &Option<Pattern>| {
            pattern.as_ref().is_some_and(|pattern| pattern.regex.is_match(variable.name))
        };
        let is_in_array = || {
            self.is_array_element(name_node)
                || variable.references.iter().any(|reference| {
                    self.is_array_element(self.manager.references[*reference].identifier.node)
                })
        };
        let sort = if matches(&config.destructured_array_ignore) && is_in_array() {
            Sort::ArrayDestructure
        } else {
            let (sort, pattern) = match definition.kind {
                DefinitionKind::CatchClause => {
                    if config.options.caught_errors == CaughtErrors::None {
                        return true;
                    }
                    (Sort::CatchClause, &config.caught_errors_ignore)
                }
                DefinitionKind::Parameter => {
                    let is_setter = match nodes.parent_kind(definition.node) {
                        AstKind::MethodDefinition(method) => {
                            method.kind == MethodDefinitionKind::Set && !method.r#type.is_abstract()
                        }
                        AstKind::ObjectMethodProperty(method) => {
                            method.kind == ObjectMethodKind::Set
                        }
                        _ => false,
                    };
                    if is_setter || config.options.args == Args::None {
                        return true;
                    }
                    (Sort::Parameter, &config.args_ignore)
                }
                DefinitionKind::ClassName
                    if config.options.ignore_class_with_static_init_block
                        && matches!(
                            nodes.kind(definition.node),
                            AstKind::Class(class) if class.body.body.iter().any(|element| {
                                matches!(element, ClassElement::StaticBlock(_))
                            })
                        ) =>
                {
                    return true;
                }
                _ => (Sort::Variable, &config.vars_ignore),
            };
            if !matches(pattern) {
                return definition.kind == DefinitionKind::Parameter
                    && config.options.args == Args::AfterUsed
                    && self.is_plain_parameter(name_node)
                    && self.has_used_parameter_after(index, definition.node);
            }
            sort
        };
        if config.options.report_used_ignore_pattern && self.is_used(variable) {
            let additional = self.description(sort).map_or_else(String::new, |(pattern, what)| {
                format!(". Used {what} must not match {pattern}")
            });
            self.ctx.diagnostic(
                OxcDiagnostic::warn(format!(
                    "'{}' is marked as ignored but is used{additional}.",
                    variable.name
                ))
                .with_label(definition.name),
            );
        }
        true
    }

    /// Whether other files, a `using` or a rest sibling give the unused variable a purpose.
    fn has_purpose(&self, variable: &Variable, definition: &Definition) -> bool {
        let nodes = self.ctx.nodes();
        let declaration = match nodes.kind(definition.node) {
            AstKind::VariableDeclarator(_) => nodes.parent_id(definition.node),
            _ => definition.node,
        };
        let is_exported = matches!(
            nodes.parent_kind(declaration),
            AstKind::ExportDeclaration(_) | AstKind::ExportDefaultDeclaration(_)
        ) && definition.kind != DefinitionKind::Parameter;
        let is_using = || {
            matches!(
                nodes.kind(declaration),
                AstKind::VariableDeclaration(it) if it.kind.is_using() || it.kind.is_await_using()
            )
        };
        let has_rest_sibling = || {
            let names = variable.identifiers.iter().map(|identifier| identifier.node);
            let references = variable
                .references
                .iter()
                .map(|reference| self.manager.references[*reference].identifier.node);
            names.chain(references).any(|name| has_rest_sibling(name, self.ctx))
        };
        is_exported
            || (self.config.options.ignore_using_declarations
                && definition.kind == DefinitionKind::Variable
                && is_using())
            || (self.config.options.ignore_rest_siblings && has_rest_sibling())
    }

    fn check(&self, index: VariableIndex) {
        let options = &self.config.options;
        let variable = &self.manager.variables[index];
        if !options.report_used_ignore_pattern && self.is_marked(variable) {
            return;
        }
        // Globals that only a comment declares come later
        let (Some(definition), Some(identifier)) =
            (variable.defs.first(), variable.identifiers.first())
        else {
            return;
        };
        if self.is_ignored(index, definition, identifier.node)
            || self.has_purpose(variable, definition)
            || self.is_used(variable)
        {
            return;
        }
        let writes = || {
            variable
                .references
                .iter()
                .map(|reference| &self.manager.references[*reference])
                .filter(|reference| reference.is_write)
        };
        let scopes = &self.manager.scopes;
        // The last write in the same function
        let last_write = writes().rfind(|reference| {
            scopes[reference.from].variable_scope == scopes[variable.scope].variable_scope
        });
        let span = last_write.map_or(identifier.span, |reference| reference.identifier.span);
        let sort = match definition.kind {
            _ if self.config.destructured_array_ignore.is_some()
                && self.is_array_element(identifier.node) =>
            {
                Sort::ArrayDestructure
            }
            DefinitionKind::CatchClause => Sort::CatchClause,
            DefinitionKind::Parameter => Sort::Parameter,
            _ => Sort::Variable,
        };
        let additional = self.description(sort).map_or_else(String::new, |(pattern, what)| {
            format!(". Allowed unused {what} must match {pattern}")
        });
        let action = if writes().next().is_some() { "assigned a value" } else { "defined" };
        let name = variable.name;
        let diagnostic =
            OxcDiagnostic::warn(format!("'{name}' is {action} but never used{additional}."))
                .with_label(span);
        // Other writes would stay behind without the variable
        let removal = writes()
            .all(|reference| reference.identifier.span.start == identifier.span.start)
            .then(|| removal_of_variable(identifier.node, self.ctx))
            .flatten();
        let Some((span, text)) = removal else {
            self.ctx.diagnostic(diagnostic);
            return;
        };
        self.ctx.diagnostic_with_suggestion(diagnostic, |fixer| {
            fixer.replace(span, text).with_message(format!("Remove unused variable '{name}'."))
        });
    }

    /// Globals that only a `/* global */` comment declares, and nothing uses.
    fn check_comment_globals(&self) {
        let ctx = self.ctx;
        let manager = self.manager;
        let mut seen = FxHashSet::default();
        for comment in ctx.comments().iter().filter(|comment| comment.is_block()) {
            for (name, _) in global_directive(ctx.source_range(comment.content_span())) {
                if manager.configured_global(name, ctx).is_none() || !seen.insert(name) {
                    continue;
                }
                let is_used = manager.variable_in(ScopeManager::GLOBAL, name).map_or_else(
                    || self.exported.contains(name),
                    |variable| {
                        let variable = &manager.variables[variable];
                        !variable.defs.is_empty() || self.is_used(variable)
                    },
                );
                if !is_used {
                    ctx.diagnostic(
                        OxcDiagnostic::warn(format!("'{name}' is defined but never used."))
                            .with_label(name_in_comment(comment.span, name, ctx)),
                    );
                }
            }
        }
    }
}

/// Whether the name stands in the head of `for (const name in object) return;`, which only asks
/// whether the object has a key.
fn is_in_returning_loop(name: NodeId, ctx: &LintContext) -> bool {
    let mut around = parent(name, ctx);
    if matches!(around.kind(), AstKind::VariableDeclarator(_)) {
        around = parent(ctx.nodes().parent_id(around.id()), ctx);
    }
    let body = match around.kind() {
        AstKind::ForInStatement(statement) => &statement.body,
        AstKind::ForOfStatement(statement) => &statement.body,
        _ => return false,
    };
    let first = match body {
        Statement::BlockStatement(block) => block.body.first(),
        body => Some(body),
    };
    matches!(first, Some(Statement::ReturnStatement(_)))
}

impl Rule for NoUnusedVars {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        let options = match value.get(0).filter(|option| !option.is_null()) {
            Some(option) => match Options::deserialize(option)? {
                Options::Vars(vars) => Settings { vars, ..Settings::default() },
                Options::Settings(settings) => settings,
            },
            None => Settings::default(),
        };
        let pattern = |pattern: &Option<String>| {
            Pattern::new(pattern.as_ref()).map_err(serde::de::Error::custom)
        };
        Ok(Self(Box::new(Config {
            vars_ignore: pattern(&options.vars_ignore_pattern)?,
            args_ignore: pattern(&options.args_ignore_pattern)?,
            caught_errors_ignore: pattern(&options.caught_errors_ignore_pattern)?,
            destructured_array_ignore: pattern(&options.destructured_array_ignore_pattern)?,
            options,
        })))
    }

    fn run_once(&self, ctx: &LintContext) {
        let manager = ctx.scope_manager();
        let exported = exported_names(ctx).collect();
        let check = Check { config: &self.0, ctx, manager, exported };
        let checks_globals = self.0.options.vars == Vars::All;
        for (index, scope) in manager.scopes.iter_enumerated() {
            if (index == ScopeManager::GLOBAL && !checks_globals)
                // The name of a function expression is there for itself
                || scope.kind == ScopeKind::FunctionExpressionName
            {
                continue;
            }
            let own_name = match ctx.nodes().kind(scope.block) {
                AstKind::Class(class) if scope.kind == ScopeKind::Class => {
                    class.id.as_ref().map(|id| id.node_id.get())
                }
                _ => None,
            };
            for variable in &scope.variables {
                let name = manager.variables[*variable].identifiers.first().map(|id| id.node);
                // The class has a variable outside of it too
                if own_name.is_none() || own_name != name {
                    check.check(*variable);
                }
            }
        }
        if checks_globals {
            check.check_comment_globals();
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUnusedVars>();
}
