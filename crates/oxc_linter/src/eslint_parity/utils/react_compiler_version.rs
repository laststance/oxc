//! What the React Compiler in `eslint-plugin-react-hooks` 7.1.1 does differently than
//! `oxc_react_compiler`.
//!
//! The crate follows the newest compiler, which understands more syntax. The published one throws at
//! some of it, and then forgets what else is wrong in that component. [`restore`] brings that back, so
//! that a file gets the same reports from both.

use std::borrow::Cow;

use rustc_hash::{FxHashMap, FxHashSet};

use oxc_ast::{
    AstKind,
    ast::{
        ArrowFunctionBody, AssignmentExpression, AssignmentTarget, BindingPattern, CallExpression,
        Expression, ForStatementInit, ForStatementLeft, JSXElementName, Statement,
        VariableDeclaration,
    },
};
use oxc_diagnostics::{LabeledSpan, OxcDiagnostic};
use oxc_react_compiler::{ErrorCategory, LintDiagnostic};
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};
use oxc_syntax::operator::{AssignmentOperator, UnaryOperator};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        eslint_react::{
            argument_kind, callee_name, expression_kind, member_object, unwrap, unwrap_expression,
        },
        eslint_react_values::{initializer, return_expressions},
        estree_nodes::is_function,
        react_compiler_lint::{CompilerOptions, is_react_name, lint_text},
        scope_manager::{DefinitionKind, Identifier, ScopeKind, VariableIndex},
    },
};

/// Finds variables by their uses, the way Babel's scopes give them to the compiler.
#[derive(Clone, Copy)]
pub struct Names<'c, 'a> {
    pub ctx: &'c LintContext<'a>,
}

impl<'a> Names<'_, 'a> {
    /// The variable that an identifier means.
    pub fn variable_of(self, identifier: NodeId) -> Option<VariableIndex> {
        let scopes = self.ctx.scope_manager();
        scopes.references.iter().find(|it| it.identifier.node == identifier)?.resolved
    }

    /// Identifiers that read a variable, in source order.
    pub fn reads_of(self, variable: VariableIndex) -> Vec<NodeId> {
        let scopes = self.ctx.scope_manager();
        let references = scopes.variables[variable].references.iter();
        let reads = references.map(|it| &scopes.references[*it]).filter(|it| it.is_read);
        reads.map(|it| it.identifier.node).collect()
    }

    /// The variable that holds a value, as in `const onClick = () => {}`.
    pub fn name_of(self, value: NodeId) -> Option<VariableIndex> {
        let scopes = self.ctx.scope_manager();
        let declaration = match self.ctx.nodes().kind(value) {
            AstKind::Function(function) if function.is_function_declaration() => value,
            _ => match self.unwrapped_parent(value) {
                AstKind::VariableDeclarator(declarator)
                    if matches!(declarator.id, BindingPattern::BindingIdentifier(_)) =>
                {
                    declarator.node_id()
                }
                _ => return None,
            },
        };
        scopes.declared_variables(declaration).first().copied()
    }

    pub fn unwrapped_parent(self, node: NodeId) -> AstKind<'a> {
        let is_type_or_parentheses = |kind: &AstKind<'a>| {
            matches!(
                kind,
                AstKind::ParenthesizedExpression(_)
                    | AstKind::TSAsExpression(_)
                    | AstKind::TSNonNullExpression(_)
                    | AstKind::TSSatisfiesExpression(_)
                    | AstKind::ChainExpression(_)
            )
        };
        let mut parents = self.ctx.nodes().ancestor_kinds(node);
        parents.find(|kind| !is_type_or_parentheses(kind)).unwrap_or(self.ctx.nodes().kind(node))
    }

    /// Range of the name that declares what an identifier means.
    pub fn declaration_of(self, identifier: Span) -> Option<Span> {
        let scopes = self.ctx.scope_manager();
        let reference = scopes.references.iter().find(|it| it.identifier.span == identifier)?;
        scopes.variables[reference.resolved?].identifiers.first().map(|name| name.span)
    }

    /// The variable in backticks in a text of the crate, if it is a parameter of a component.
    pub fn is_parameter(self, declaration: Option<Span>) -> bool {
        declaration.is_some_and(|declaration| {
            self.ctx.nodes().iter().any(|node| {
                matches!(node.kind(), AstKind::FormalParameter(parameter)
                    if parameter.span.contains_inclusive(declaration))
            })
        })
    }

    /// Whether the first name of a callee has a declaration that is not an import.
    pub fn is_declared_in_file(self, callee: &Expression<'a>) -> bool {
        let object = callee.get_inner_expression().as_member_expression();
        let object = object.map_or(callee, |member| member.object());
        let Expression::Identifier(id) = object.get_inner_expression() else { return false };
        self.variable_of(id.node_id()).is_some_and(|variable| {
            let mut defs = self.ctx.scope_manager().variables[variable].defs.iter();
            defs.any(|def| def.kind != DefinitionKind::ImportBinding)
        })
    }

    pub fn enclosing_functions(self, node: NodeId) -> impl Iterator<Item = NodeId> {
        self.ctx.nodes().ancestors(node).filter(|node| is_function(node.kind())).map(AstNode::id)
    }
}

/// The file without code at which the crate gives up and the published compiler does not.
///
/// All changes keep the length, so all places in the file stay:
/// - A pattern in `catch ({ message })` becomes a plain name.
/// - `import { useData }` below `function useData() {}` gets another name. Babel keeps the first
///   declaration, and Oxc gives both the same symbol.
/// - `new Date()` becomes `new Math()`. The published compiler knows both as objects that nobody
///   calls, and the crate knows `Date` as a function that is impure and leaves its arguments alone.
pub fn adapted_text<'a>(ctx: &LintContext<'a>) -> Cow<'a, str> {
    let mut text = Cow::Borrowed(ctx.source_text());
    for node in ctx.nodes() {
        if let AstKind::CatchParameter(parameter) = node.kind()
            && !parameter.pattern.is_binding_identifier()
        {
            let span = parameter.pattern.span();
            let name = "$".repeat(span.size() as usize);
            text.to_mut().replace_range(span.start as usize..span.end as usize, &name);
        }
    }
    for variable in &ctx.scope_manager().variables {
        let first = variable.defs.iter().min_by_key(|def| def.name.start);
        if first.is_none_or(|def| def.kind != DefinitionKind::FunctionName) {
            continue;
        }
        for import in variable.defs.iter().filter(|def| def.kind == DefinitionKind::ImportBinding) {
            let end = import.name.end as usize;
            if text.as_bytes()[end - 1].is_ascii() {
                text.to_mut().replace_range(end - 1..end, "$");
            }
        }
    }
    let names = Names { ctx };
    for reference in &ctx.scope_manager().references {
        let Identifier { name, node, span } = reference.identifier;
        let is_called = || {
            let callee = match names.unwrapped_parent(node) {
                AstKind::CallExpression(call) => call.callee.span(),
                AstKind::NewExpression(new) => new.callee.span(),
                _ => return false,
            };
            callee.contains_inclusive(span)
        };
        if name == "Date" && names.declaration_of(span).is_none() && is_called() {
            text.to_mut().replace_range(span.start as usize..span.end as usize, "Math");
        }
    }
    text
}

/// Finds the functions that the compiler reads. The crate does not tell which ones it skips.
///
/// The compiler reports every `this`, so this puts one into each function of a copy of the file.
fn compiled_functions(ctx: &LintContext<'_>, options: &CompilerOptions) -> FxHashSet<NodeId> {
    let mut edits: Vec<(u32, &str, Option<NodeId>)> = Vec::new();
    for node in ctx.nodes() {
        match node.kind() {
            AstKind::Function(function) if is_function(node.kind()) => {
                let Some(body) = &function.body else { continue };
                let after = body.directives.last().map_or(body.span.start + 1, |it| it.span.end);
                edits.push((after, ";this;", Some(node.id())));
            }
            AstKind::ArrowFunctionExpression(function) => match &function.body {
                ArrowFunctionBody::FunctionBody(body) => {
                    let after =
                        body.directives.last().map_or(body.span.start + 1, |it| it.span.end);
                    edits.push((after, ";this;", Some(node.id())));
                }
                body => {
                    edits.push((body.span().start, "{;this;return (", Some(node.id())));
                    edits.push((body.span().end, ")}", None));
                }
            },
            _ => {}
        }
    }
    edits.sort_by_key(|(at, ..)| *at);
    let source = adapted_text(ctx);
    let mut text = String::with_capacity(source.len() + edits.len() * 16);
    let mut functions: FxHashMap<usize, NodeId> = FxHashMap::default();
    let mut end = 0;
    for (at, inserted, function) in edits {
        text.push_str(&source[end..at as usize]);
        end = at as usize;
        if let Some(function) = function {
            functions.insert(text.len() + inserted.find("this").unwrap_or_default(), function);
        }
        text.push_str(inserted);
    }
    text.push_str(&source[end..]);
    lint_text(&text, ctx, options)
        .iter()
        .filter_map(|found| {
            let label = found.diagnostic.labels.first()?;
            functions.get(&(label_span(label).start as usize)).copied()
        })
        .collect()
}

/// How far the published compiler gets before it throws.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Stage {
    /// While it reads the syntax. No other report of the component survives.
    Lowering,
    /// After the check for unused `useMemo` results.
    Analysis,
    /// While it writes the new code. The checks in [`LOGGED`] have reported by then.
    Codegen,
}

/// Reason of the error for a variable that the published compiler does not find.
const UNKNOWN_KIND: &str = "[InferMutationAliasingEffects] Expected value kind to be initialized";

const UNREACHABLE_CODE: &str =
    "Support functions with unreachable code that may contain hoisted declarations";

/// What the compiler writes next to a variable without a value.
const UNINITIALIZED: &str = "this is uninitialized";

/// Categories that the published compiler reports at once, even if it throws later.
const LOGGED: [ErrorCategory; 5] = [
    ErrorCategory::VoidUseMemo,
    ErrorCategory::EffectSetState,
    ErrorCategory::EffectDerivationsOfState,
    ErrorCategory::ErrorBoundaries,
    ErrorCategory::StaticComponents,
];

/// A place where only the published compiler throws.
struct Crash {
    stage: Stage,
    node: NodeId,
    /// What it reports instead. A plain JavaScript error has no place, so no rule reports it.
    report: Option<LintDiagnostic>,
}

/// An error only of the published compiler.
struct Added {
    node: NodeId,
    report: LintDiagnostic,
}

fn todo(reason: &'static str, span: Span) -> LintDiagnostic {
    let diagnostic = OxcDiagnostic::error(reason).with_label(span);
    LintDiagnostic { category: ErrorCategory::Todo, diagnostic }
}

/// The error for a new value of a parameter.
fn changed_parameter(name: Identifier<'_>) -> LintDiagnostic {
    let label = name.span.label(format!("`{}` cannot be modified", name.name));
    let mut diagnostic = OxcDiagnostic::error("This value cannot be modified").with_label(label);
    diagnostic.help = Some("Do not mutate component props or hook arguments".into());
    LintDiagnostic { category: ErrorCategory::Immutability, diagnostic }
}

/// An internal error of the compiler. The original repeats the reason next to the code.
fn invariant(reason: &'static str, description: Option<String>, span: Span) -> LintDiagnostic {
    labeled_invariant(reason, description, span, reason)
}

fn labeled_invariant(
    reason: &'static str,
    description: Option<String>,
    span: Span,
    label: &'static str,
) -> LintDiagnostic {
    let mut diagnostic = OxcDiagnostic::error(reason).with_label(span.label(label));
    diagnostic.help = description.map(Into::into);
    LintDiagnostic { category: ErrorCategory::Invariant, diagnostic }
}

/// Changes the errors of the crate into those of the published compiler.
///
/// `react_compiler_lint::run` calls it after each run of the crate.
pub fn restore(
    ctx: &LintContext<'_>,
    options: &CompilerOptions,
    found: Vec<LintDiagnostic>,
) -> Vec<LintDiagnostic> {
    let version = Version { ctx, names: Names { ctx } };
    let mut crashes = version.crashes();
    let mut added = version.added();
    // Finding the compiled functions takes another run, and most files have nothing that needs it
    let compiled = if crashes.is_empty() && added.is_empty() {
        FxHashSet::default()
    } else {
        compiled_functions(ctx, options)
    };
    let is_compiled = |node: NodeId| {
        version.names.enclosing_functions(node).next().is_some_and(|it| compiled.contains(&it))
    };
    crashes.retain(|crash| {
        is_compiled(crash.node) && (crash.stage != Stage::Codegen || !version.is_unused(crash.node))
    });
    added.retain(|added| is_compiled(added.node));
    // The first throw ends the work on a component
    crashes.sort_by_key(|crash| (crash.stage, crash.node));
    let root_of = |node: NodeId| {
        version.names.enclosing_functions(node).filter(|it| compiled.contains(it)).last()
    };
    let mut crashed: FxHashMap<NodeId, Crash> = FxHashMap::default();
    for crash in crashes {
        if let Some(root) = root_of(crash.node) {
            crashed.entry(root).or_insert(crash);
        }
    }
    let survives = |report: &LintDiagnostic| {
        let Some(span) = report.diagnostic.labels.first().map(label_span) else { return true };
        crashed.iter().all(|(root, crash)| {
            let is_logged = match crash.stage {
                Stage::Lowering => false,
                Stage::Analysis => report.category == ErrorCategory::VoidUseMemo,
                Stage::Codegen => LOGGED.contains(&report.category),
            };
            is_logged || !ctx.nodes().kind(*root).span().contains_inclusive(span)
        })
    };
    added.extend(version.writes_in_same_callbacks(&found));
    let mut restored: Vec<_> = found
        .into_iter()
        .flat_map(|report| version.replace_invariant(report))
        .filter(|report| !version.is_only_in_new_version(report))
        .flat_map(|report| {
            let count = version.count(&report);
            std::iter::repeat_n(report, count)
        })
        .chain(added.into_iter().map(|added| added.report))
        .filter(survives)
        .collect();
    restored.extend(crashed.into_values().filter_map(|crash| crash.report));
    restored
}

/// Whether code after a node has several ways to get there.
fn is_branch(node: AstKind<'_>) -> bool {
    matches!(
        node,
        AstKind::ChainExpression(_)
            | AstKind::LogicalExpression(_)
            | AstKind::ConditionalExpression(_)
            | AstKind::IfStatement(_)
            | AstKind::SwitchStatement(_)
            | AstKind::ForStatement(_)
            | AstKind::ForInStatement(_)
            | AstKind::ForOfStatement(_)
            | AstKind::WhileStatement(_)
            | AstKind::DoWhileStatement(_)
    )
}

struct Version<'c, 'a> {
    ctx: &'c LintContext<'a>,
    names: Names<'c, 'a>,
}

impl<'a> Version<'_, 'a> {
    /// Finds the syntax at which only the published compiler throws.
    fn crashes(&self) -> Vec<Crash> {
        let nodes = self.ctx.nodes();
        let mut crashes: Vec<_> = nodes.iter().filter_map(|node| self.crash_at(node)).collect();
        let scopes = self.ctx.scope_manager();
        for variable in &scopes.variables {
            let [def] = variable.defs.as_slice() else { continue };
            let uses = || variable.references.iter().map(|it| &scopes.references[*it]);
            let (first, reason, is_reference) = match (def.kind, nodes.kind(def.node)) {
                // `const f = function g() { g(); }`
                (DefinitionKind::FunctionName, AstKind::Function(function))
                    if function.is_expression() =>
                {
                    (uses().find(|it| it.is_read), UNKNOWN_KIND, false)
                }
                // `catch (error) { log(() => error); }`
                (DefinitionKind::CatchClause, AstKind::CatchClause(clause)) => {
                    // A name directly in a pattern only is unknown syntax
                    let is_known = clause.param.is_some()
                        && variable
                            .identifiers
                            .first()
                            .is_some_and(|name| self.catch_place(name.node).is_none());
                    let own = self.names.enclosing_functions(def.node).next();
                    let captured = uses().find(|it| {
                        self.names.enclosing_functions(it.identifier.node).next() != own
                    });
                    // Nothing in an empty block can throw, so the compiler removes the `catch`. It
                    // only does so in the component itself
                    let is_nested = self.names.enclosing_functions(def.node).nth(1).is_some();
                    let can_throw = is_nested
                        || matches!(nodes.parent_kind(def.node), AstKind::TryStatement(it)
                        if it.block.body.first().is_some_and(|first| {
                            !matches!(first, Statement::ThrowStatement(_))
                        }));
                    let captured = captured.filter(|_| is_known && can_throw);
                    if captured.is_some() && uses().any(|it| it.is_write) {
                        (uses().next(), UNKNOWN_KIND, false)
                    } else {
                        let reason = "Expected all references to a variable to be consistently local or context references";
                        (captured, reason, true)
                    }
                }
                _ => continue,
            };
            if let Some(first) = first {
                // The original also prints its internal number of the variable, as in `error$7`
                let name = format!("<unknown> {}", variable.name);
                let (description, label) = if is_reference {
                    let text = format!(
                        "Identifier {name} is referenced as a context variable, but was previously referenced as a local variable"
                    );
                    (text, "this is local")
                } else {
                    (name, UNINITIALIZED)
                };
                let span = first.identifier.span;
                let report = labeled_invariant(reason, Some(description), span, label);
                crashes.push(Crash {
                    stage: Stage::Analysis,
                    node: first.identifier.node,
                    report: Some(report),
                });
            }
        }
        crashes
    }

    fn crash_at(&self, node: &AstNode<'a>) -> Option<Crash> {
        let (stage, report) = match node.kind() {
            // A parameter with the name `this`. The one of the component itself is no problem
            AstKind::TSThisParameter(_) => {
                self.names.enclosing_functions(node.id()).nth(1)?;
                (Stage::Lowering, None)
            }
            // `try { throw error; } catch { if (a) {} }`. The error of this has no place either
            AstKind::TryStatement(statement) => {
                let throws_first =
                    matches!(statement.block.body.first(), Some(Statement::ThrowStatement(_)));
                let handler = statement.handler.as_ref().filter(|_| throws_first)?.body.span;
                let own = self.names.enclosing_functions(node.id()).next();
                let has_branch = self.ctx.nodes().iter().any(|inner| {
                    handler.contains_inclusive(inner.kind().span())
                        && is_branch(inner.kind())
                        && self.names.enclosing_functions(inner.id()).next() == own
                });
                if !has_branch {
                    return None;
                }
                (Stage::Lowering, None)
            }
            AstKind::JSXOpeningElement(element) => {
                let (JSXElementName::Identifier(_) | JSXElementName::IdentifierReference(_)) =
                    &element.name
                else {
                    return None;
                };
                let span = element.name.span();
                let reason = match self.ctx.source_range(span) {
                    "fbt" => "<fbt> tags should be module-level imports",
                    "fbs" => "<fbs> tags should be module-level imports",
                    _ => return None,
                };
                let scopes = self.ctx.scope_manager();
                let scope = scopes.scope_of(node.id(), self.ctx);
                let variable = scopes.variable_by_name(scope, self.ctx.source_range(span))?;
                if self.is_outside_of_functions(variable) {
                    return None;
                }
                (Stage::Lowering, Some(invariant(reason, None, span)))
            }
            AstKind::CallExpression(call) if self.is_optional_memo(call) => {
                let callback = argument_kind(call.arguments.first()?);
                let report = if is_function(unwrap(callback)) {
                    let reason = "Unexpected StartMemoize in codegenInstructionValue";
                    invariant(reason, None, callback.span())
                } else {
                    let reason = "Expected an optional value to resolve to a call expression or member expression";
                    invariant(reason, Some("Got a `SequenceExpression`".to_string()), call.span)
                };
                (Stage::Codegen, Some(report))
            }
            // `function next() { return next; }`. The error for this has no place
            AstKind::ReturnStatement(it) => {
                let value = expression_kind(it.argument.as_ref()?);
                let variable = self.names.variable_of(value.node_id())?;
                let function = self.names.enclosing_functions(node.id()).next()?;
                let defs = &self.ctx.scope_manager().variables[variable].defs;
                if self.is_outside_of_functions(variable)
                    || !defs
                        .iter()
                        .any(|def| def.kind == DefinitionKind::FunctionName && def.node == function)
                {
                    return None;
                }
                (Stage::Analysis, None)
            }
            // `isOpen ? (name = 1) : null` with a variable that nothing reads
            AstKind::AssignmentExpression(it) if self.is_unread_in_branch(it, node.id()) => {
                let reason = "Const declaration cannot be referenced as an expression";
                let report = labeled_invariant(reason, None, it.left.span(), "this is Const");
                (Stage::Codegen, Some(report))
            }
            // `for (;;) {}` and `for (i = 0; i < 3; i++) {}`
            AstKind::ForStatement(it)
                if !matches!(it.init, Some(ForStatementInit::VariableDeclaration(_))) =>
            {
                let description = Some("Got ExpressionStatement".to_string());
                let report = invariant("Expected a variable declaration", description, it.span);
                (Stage::Codegen, Some(report))
            }
            // `for await` is unknown syntax before this matters
            AstKind::ForOfStatement(it) if !it.r#await => {
                let reason = "Unexpected Reassign variable in for..of collection";
                (Stage::Codegen, Some(self.loop_target_crash(&it.left, it.span, reason)?))
            }
            AstKind::ForInStatement(it) => {
                let reason =
                    "Destructure should never be Reassign as it would be an Object/ArrayPattern";
                (Stage::Codegen, Some(self.loop_target_crash(&it.left, it.span, reason)?))
            }
            _ => return None,
        };
        Some(Crash { stage, node: node.id(), report })
    }

    /// Whether an expression sets a variable only under a condition, and nothing reads the variable.
    fn is_unread_in_branch(&self, assignment: &AssignmentExpression<'a>, node: NodeId) -> bool {
        let AssignmentTarget::AssignmentTargetIdentifier(name) = &assignment.left else {
            return false;
        };
        let nodes = self.ctx.nodes();
        let is_in_branch = nodes
            .ancestor_kinds(node)
            .take_while(|kind| !kind.is_statement() && !is_function(*kind))
            .any(|kind| match kind {
                AstKind::ConditionalExpression(it) => !it.test.span().contains_inclusive(name.span),
                AstKind::LogicalExpression(it) => it.right.span().contains_inclusive(name.span),
                _ => false,
            });
        assignment.operator == AssignmentOperator::Assign
            && is_in_branch
            && self.names.variable_of(name.node_id()).is_some_and(|variable| {
                !self.is_outside_of_functions(variable) && self.names.reads_of(variable).is_empty()
            })
    }

    /// `for (item of items)` without a declaration. Members, as in `for (a.b of items)`, only are
    /// unknown syntax.
    fn loop_target_crash(
        &self,
        left: &ForStatementLeft<'a>,
        statement: Span,
        reason: &'static str,
    ) -> Option<LintDiagnostic> {
        let target = left.as_assignment_target()?;
        if target.is_member_expression() {
            return None;
        }
        let is_global = matches!(self.ctx.nodes().kind(target.node_id()), AstKind::IdentifierReference(id)
            if self.names.variable_of(id.node_id()).is_none_or(|it| self.is_outside_of_functions(it)));
        Some(if is_global {
            let reason = "Expected a StoreLocal or Destructure to be assigned to the collection";
            invariant(reason, Some("Found StoreGlobal".to_string()), target.span())
        } else {
            invariant(reason, None, statement)
        })
    }

    /// Whether a node stands in a function of a component that nothing uses. The compiler drops such a
    /// function before it writes any code.
    fn is_unused(&self, node: NodeId) -> bool {
        let functions: Vec<_> = self.names.enclosing_functions(node).collect();
        let Some((_, inner)) = functions.split_last() else { return false };
        inner.iter().any(|function| {
            self.names
                .name_of(*function)
                .is_some_and(|variable| self.names.reads_of(variable).is_empty())
        })
    }

    /// Whether a variable belongs to the file and not to a component.
    fn is_outside_of_functions(&self, variable: VariableIndex) -> bool {
        let scopes = self.ctx.scope_manager();
        let scope = scopes.variables[variable].scope;
        matches!(scopes.scopes[scope].kind, ScopeKind::Global | ScopeKind::Module)
    }

    /// Whether a call is `useMemo?.(callback)` or `useCallback?.(callback)`.
    fn is_optional_memo(&self, call: &'a CallExpression<'a>) -> bool {
        // Without an array of dependencies, the call stays an ordinary one
        let has_array = call
            .arguments
            .get(1)
            .is_none_or(|argument| matches!(argument_kind(argument), AstKind::ArrayExpression(_)));
        call.optional
            && has_array
            && matches!(callee_name(&call.callee), Some("useMemo" | "useCallback"))
            // `React?.useMemo?.()` is no known Hook for the original
            && !matches!(unwrap_expression(&call.callee), AstKind::StaticMemberExpression(it)
                if it.optional)
            && !self.names.is_declared_in_file(&call.callee)
    }

    /// Finds the syntax that the published compiler does not know. It reports that and goes on.
    fn added(&self) -> Vec<Added> {
        let nodes = self.ctx.nodes();
        let scopes = self.ctx.scope_manager();
        let mut added = Vec::new();
        let mut add = |node: NodeId, reason: &'static str, span: Span| {
            added.push(Added { node, report: todo(reason, span) });
        };
        for (index, variable) in scopes.variables.iter_enumerated() {
            if !self.is_context_variable(index) {
                continue;
            }
            let destructured = self.destructured_place(index);
            for reference in variable.references.iter().map(|it| &scopes.references[*it]) {
                let node = reference.identifier.node;
                if let AstKind::UpdateExpression(update) = nodes.parent_kind(node) {
                    let reason = "(BuildHIR::lowerExpression) Handle UpdateExpression to variables captured within lambdas.";
                    add(node, reason, update.span);
                } else if let Some(name) = destructured
                    && !reference.is_init
                {
                    // `foo += 1` loads the variable, stores it, and loads the result
                    let count = if reference.is_read && reference.is_write { 3 } else { 1 };
                    for _ in 0..count {
                        add(node, "Support destructuring of context variables", name);
                    }
                }
            }
        }
        added.extend(self.parameter_writes());
        added.extend(self.shared_catch_names());
        let mut add = |node: NodeId, reason: &'static str, span: Span| {
            added.push(Added { node, report: todo(reason, span) });
        };
        for node in nodes {
            let (left, reason, span) = match node.kind() {
                AstKind::ForStatement(it) if it.test.is_none() => {
                    let reason = "(BuildHIR::lowerStatement) Handle empty test in ForStatement";
                    add(node.id(), reason, it.span);
                    continue;
                }
                AstKind::AssignmentExpression(it) if it.operator.is_logical() => {
                    let reason = match it.operator {
                        AssignmentOperator::LogicalNullish => {
                            "(BuildHIR::lowerExpression) Handle ??= operators in AssignmentExpression"
                        }
                        AssignmentOperator::LogicalOr => {
                            "(BuildHIR::lowerExpression) Handle ||= operators in AssignmentExpression"
                        }
                        _ => {
                            "(BuildHIR::lowerExpression) Handle &&= operators in AssignmentExpression"
                        }
                    };
                    add(node.id(), reason, it.span);
                    continue;
                }
                AstKind::ForOfStatement(it) => {
                    (&it.left, "Support non-trivial for..of inits", it.span)
                }
                AstKind::ForInStatement(it) => {
                    (&it.left, "Support non-trivial for..in inits", it.span)
                }
                _ => continue,
            };
            let is_unknown = match left {
                ForStatementLeft::VariableDeclaration(it) => self.declares_context_variable(it),
                left => {
                    left.as_assignment_target().is_some_and(AssignmentTarget::is_member_expression)
                }
            };
            // The compiler finds these while it writes the new code
            if is_unknown && !self.is_unused(node.id()) {
                add(node.id(), reason, span);
            }
        }
        added
    }

    /// Finds new values for a destructured parameter that a callback shares, as in
    /// `function List({ items }) { items = []; return <a onClick={() => items} />; }`.
    ///
    /// The crate treats such a parameter as a variable of the component.
    fn parameter_writes(&self) -> Vec<Added> {
        let scopes = self.ctx.scope_manager();
        let mut found = Vec::new();
        for (index, variable) in scopes.variables.iter_enumerated() {
            let Some(name) = variable.identifiers.first() else { continue };
            // A rest element is a new array, which the component may change
            if self.destructured_place(index) != Some(name.span) || !self.is_context_variable(index)
            {
                continue;
            }
            let own = self.names.enclosing_functions(name.node).next();
            // The original points at the first one each time
            let mut first = None;
            for reference in variable.references.iter().map(|it| &scopes.references[*it]) {
                let node = reference.identifier.node;
                let is_update =
                    matches!(self.ctx.nodes().parent_kind(node), AstKind::UpdateExpression(_));
                if reference.is_write
                    && !reference.is_init
                    && !is_update
                    && self.names.enclosing_functions(node).next() == own
                {
                    let place = *first.get_or_insert(reference.identifier);
                    found.push(Added { node, report: changed_parameter(place) });
                }
            }
        }
        found
    }

    /// Finds the other parameters that a callback changes, next to one that the crate reports.
    ///
    /// The crate stops at the first change in a callback, and the original at the first one of each
    /// parameter.
    fn writes_in_same_callbacks(&self, found: &[LintDiagnostic]) -> Vec<Added> {
        let scopes = self.ctx.scope_manager();
        let place = |report: &LintDiagnostic| {
            let label = report.diagnostic.labels.first().map(label_span)?;
            scopes.references.iter().find(|it| it.identifier.span == label)
        };
        let mut added: Vec<Added> = Vec::new();
        let changes = found.iter().filter(|it| {
            it.diagnostic.message == "Cannot reassign variable after render completes"
        });
        for known in changes.filter_map(place) {
            let callback = self.names.enclosing_functions(known.identifier.node).next();
            let mut seen = vec![known.resolved];
            for other in &scopes.references {
                let node = other.identifier.node;
                let is_change = other.is_write
                    && !other.is_init
                    && !matches!(self.ctx.nodes().parent_kind(node), AstKind::UpdateExpression(_))
                    && self.names.enclosing_functions(node).next() == callback
                    && other.resolved.is_some_and(|it| self.destructured_place(it).is_some());
                if is_change && !seen.contains(&other.resolved) {
                    seen.push(other.resolved);
                    added.push(Added { node, report: changed_parameter(other.identifier) });
                }
            }
        }
        added
    }

    /// Whether `for (let item of items)` declares a variable that a callback shares.
    fn declares_context_variable(&self, declaration: &VariableDeclaration<'a>) -> bool {
        declaration.declarations.iter().any(|declarator| {
            matches!(declarator.id, BindingPattern::BindingIdentifier(_))
                && self
                    .ctx
                    .scope_manager()
                    .declared_variables(declarator.node_id())
                    .iter()
                    .any(|variable| self.is_context_variable(*variable))
        })
    }

    /// How often the published compiler reports a local variable with the name `fbt`.
    ///
    /// It does so at every use. A second variable of that name gets another one, so only its
    /// declaration counts.
    fn count_fbt_uses(&self, declaration: Span) -> usize {
        let scopes = self.ctx.scope_manager();
        let root = |name: NodeId| self.names.enclosing_functions(name).last();
        let mut named: Vec<_> = scopes
            .variables
            .iter()
            .filter(|variable| variable.name == "fbt")
            .filter_map(|variable| Some((variable.identifiers.first()?, variable)))
            .collect();
        named.sort_by_key(|(name, _)| name.span.start);
        let Some((name, variable)) =
            named.iter().find(|(name, _)| name.span.start == declaration.start)
        else {
            return 1;
        };
        let first = named.iter().find(|(other, _)| root(other.node) == root(name.node));
        if first.is_none_or(|(other, _)| other.span != name.span) {
            return 1;
        }
        let uses = variable.references.iter().map(|it| &scopes.references[*it]);
        let own = self.names.enclosing_functions(name.node).next();
        let mut callbacks = FxHashSet::default();
        // `fbt++` reads and writes
        let mut count = 1;
        for reference in uses.filter(|it| !it.is_init) {
            count += usize::from(reference.is_read) + usize::from(reference.is_write);
            let functions = self.names.enclosing_functions(reference.identifier.node);
            callbacks.extend(functions.take_while(|function| Some(*function) != own));
        }
        // Each callback also resolves the name once, to pass it on
        count + callbacks.len()
    }

    /// How often the original reports an error. The crate reports each place once.
    fn count(&self, found: &LintDiagnostic) -> usize {
        let Some(label) = found.diagnostic.labels.first() else { return 1 };
        let is_passed = match label.label() {
            Some("Cannot access ref value during render") => false,
            Some("Passing a ref to a function may read its value during render") => true,
            _ if found.diagnostic.message == "Support local variables named `fbt`" => {
                return self.count_fbt_uses(label_span(label));
            }
            _ => return 1,
        };
        let span = label_span(label);
        let mut nodes = self.ctx.nodes().iter();
        if !is_passed && let Some(count) = self.count_null_check_uses(span) {
            return count;
        }
        nodes
            .find(|node| {
                node.kind().span() == span
                    && node.kind().is_member_expression_kind()
                    && member_object(node.kind()).is_some_and(Expression::is_identifier_reference)
            })
            .map_or(1, |node| self.count_ref_uses(node.id(), is_passed).max(1))
    }

    /// `findContextIdentifiers`: whether a callback shares a variable that changes.
    fn is_context_variable(&self, variable: VariableIndex) -> bool {
        let scopes = self.ctx.scope_manager();
        let variable = &scopes.variables[variable];
        let Some(name) = variable.identifiers.first() else { return false };
        // The name of a function declaration belongs to the function around it
        let own = self.names.enclosing_functions(name.node).find(|function| {
            !matches!(self.ctx.nodes().kind(*function), AstKind::Function(function)
                if function.is_function_declaration()
                    && function.id.as_ref().is_some_and(|id| id.span == name.span))
        });
        if own.is_none() {
            return false;
        }
        let references = || variable.references.iter().map(|it| &scopes.references[*it]);
        references().any(|it| it.is_write && !it.is_init)
            && references()
                .any(|it| self.names.enclosing_functions(it.identifier.node).next() != own)
    }

    /// The name of a parameter that the original puts into a pattern directly.
    fn destructured_place(&self, variable: VariableIndex) -> Option<Span> {
        let name = self.ctx.scope_manager().variables[variable].identifiers.first()?;
        self.pattern_place(name.node, &|kind| matches!(kind, AstKind::FormalParameter(_)))
    }

    /// The same for the name of a caught error, as in `catch ({ message })`.
    fn catch_place(&self, name: NodeId) -> Option<Span> {
        self.pattern_place(name, &|kind| matches!(kind, AstKind::CatchParameter(_)))
    }

    fn pattern_place(&self, name: NodeId, is_owner: &dyn Fn(AstKind<'a>) -> bool) -> Option<Span> {
        let nodes = self.ctx.nodes();
        let mut place = nodes.kind(name).span();
        let mut parents = nodes.ancestor_kinds(name);
        let is_direct = match parents.next()? {
            AstKind::BindingProperty(_) | AstKind::ArrayPattern(_) => true,
            AstKind::BindingRestElement(rest) => {
                // The original points at the whole `...rest`
                place = rest.span;
                matches!(parents.next()?, AstKind::ArrayPattern(_))
            }
            _ => false,
        };
        let owner = nodes.ancestor_kinds(name).find(|kind| {
            matches!(
                kind,
                AstKind::FormalParameter(_)
                    | AstKind::VariableDeclaration(_)
                    | AstKind::CatchParameter(_)
            )
        });
        (is_direct && owner.is_some_and(is_owner)).then_some(place)
    }

    /// Finds names in `catch ({ message })` that a callback shares.
    fn shared_catch_names(&self) -> Vec<Added> {
        let scopes = self.ctx.scope_manager();
        let mut added = Vec::new();
        for variable in &scopes.variables {
            let Some(name) = variable.identifiers.first() else { continue };
            let Some(place) = self.catch_place(name.node) else { continue };
            let own = self.names.enclosing_functions(name.node).next();
            let uses = || variable.references.iter().map(|it| &scopes.references[*it]);
            let is_shared =
                uses().any(|it| self.names.enclosing_functions(it.identifier.node).next() != own);
            if is_shared {
                // Once for the name itself, and once for each use
                let places = std::iter::once(name.node).chain(uses().map(|it| it.identifier.node));
                added.extend(places.map(|node| Added {
                    node,
                    report: todo("Support destructuring of context variables", place),
                }));
            }
        }
        added
    }

    /// Corrects the internal errors of the crate, which it throws at other code than the original.
    fn replace_invariant(&self, report: LintDiagnostic) -> Vec<LintDiagnostic> {
        let Some(span) = report.diagnostic.labels.first().map(label_span) else {
            return vec![report];
        };
        if report.diagnostic.message == UNREACHABLE_CODE {
            // The original has an instruction for the caught error too, and points there
            let mut nodes = self.ctx.nodes().iter().map(AstNode::kind);
            let name = nodes.find_map(|kind| match kind {
                AstKind::CatchClause(it) if it.body.span.contains_inclusive(span) => {
                    it.param.as_ref().map(|param| param.pattern.span())
                }
                _ => None,
            });
            return vec![name.map_or(report, |name| todo(UNREACHABLE_CODE, name))];
        }
        if report.category != ErrorCategory::Invariant {
            return vec![report];
        }
        let function = self.outer_function(span);
        let nodes = self.ctx.nodes().iter().map(AstNode::kind);
        let mut inner = nodes.filter(|kind| {
            function.is_some_and(|function| function.contains_inclusive(kind.span()))
        });
        match report.diagnostic.message.as_ref() {
            // The crate points at the name of the component, and the original at the loop
            "Unexpected empty block with `goto` terminal" => {
                let statement = inner.find(|kind| {
                    matches!(kind, AstKind::ForStatement(it) if it
                        .update
                        .as_ref()
                        .is_some_and(|it| matches!(expression_kind(it), AstKind::SequenceExpression(_))))
                });
                let description = report.diagnostic.help.as_ref().map(ToString::to_string);
                let place = statement.map_or(span, |statement| statement.span());
                vec![invariant("Unexpected empty block with `goto` terminal", description, place)]
            }
            // The crate throws at `var` in a block that a callback shares. The original does not know
            // any `var`, says so, and goes on
            _ if report.diagnostic.labels.first().and_then(LabeledSpan::label)
                == Some(UNINITIALIZED)
                && self.ctx.nodes().iter().any(|node| {
                    node.kind().span() == span
                        && matches!(node.kind(), AstKind::VariableDeclaration(it) if it.kind.is_var())
                }) =>
            {
                inner
                    .filter(
                        |kind| matches!(kind, AstKind::VariableDeclaration(it) if it.kind.is_var()),
                    )
                    .map(|kind| {
                        let reason =
                            "(BuildHIR::lowerStatement) Handle var kinds in VariableDeclaration";
                        todo(reason, kind.span())
                    })
                    .collect()
            }
            _ => vec![report],
        }
    }

    /// Outermost function around a range. The compiler works on one of these at a time.
    fn outer_function(&self, span: Span) -> Option<Span> {
        let mut kinds = self.ctx.nodes().iter().map(AstNode::kind);
        kinds
            .find(|kind| is_function(*kind) && kind.span().contains_inclusive(span))
            .map(|kind| kind.span())
    }

    /// Whether the compiler in the published plugin does not have an error.
    ///
    /// `oxc_react_compiler` follows a newer version, which understands more syntax.
    fn is_only_in_new_version(&self, found: &LintDiagnostic) -> bool {
        let Some(span) = found.diagnostic.labels.first().map(label_span) else { return false };
        let message = found.diagnostic.message.as_ref();
        // `const D = Date; new D()` keeps the name
        let is_date = |help: &Cow<'_, str>| help.starts_with("`Date` is an impure function");
        if found.diagnostic.help.as_ref().is_some_and(is_date) {
            return true;
        }
        // The crate does not see the names in `catch ({ message })` and takes them for globals
        let is_caught = self.ctx.scope_manager().references.iter().any(|it| {
            it.identifier.span == span
                && it.resolved.is_some_and(|variable| {
                    self.ctx.scope_manager().variables[variable]
                        .identifiers
                        .first()
                        .is_some_and(|name| self.catch_place(name.node).is_some())
                })
        });
        if is_caught {
            return true;
        }
        // `for (i = 0; ...)` makes the original throw later
        if message.contains("Handle non-variable initialization in ForStatement") {
            return true;
        }
        // The original skips `a ??= b` as unknown syntax
        let is_in_logical_assignment = self.ctx.nodes().iter().any(|node| {
            matches!(node.kind(), AstKind::AssignmentExpression(it)
                if it.operator.is_logical() && it.left.span().contains_inclusive(span))
        });
        if is_in_logical_assignment {
            return true;
        }
        // The original does not know what `useRef?.()` returns, so it does not mind `ref.current` as a
        // dependency
        if found.category == ErrorCategory::PreserveManualMemo
            && self.outer_function(span).is_some_and(|function| self.has_optional_ref(function))
        {
            return true;
        }
        if message == "This value cannot be modified" && self.is_memoized_object_list(span) {
            return true;
        }
        let is_reassignment = message == "Cannot reassign variable after render completes";
        // `count++` in a callback is not a reassignment there, but syntax that it does not know
        if (is_reassignment || message == "Cannot modify local variables after render completes")
            && self.is_updated(span)
        {
            return true;
        }
        // The crate says twice that a callback sets a parameter, unless the code destructures it
        if is_reassignment
            && self.names.declaration_of(span).is_some_and(|declaration| {
                self.ctx.nodes().iter().any(|node| {
                    matches!(node.kind(), AstKind::FormalParameter(parameter)
                        if parameter.pattern.is_binding_identifier()
                            && parameter.span.contains_inclusive(declaration))
                })
            })
        {
            return true;
        }
        // A callback that sets a parameter of the component is no problem there, only the change is
        let is_assigned = || {
            self.ctx.nodes().iter().any(|node| {
                matches!(node.kind(), AstKind::AssignmentExpression(assignment)
                    if assignment.left.span() == span)
            })
        };
        message == "Cannot modify local variables after render completes"
            && self.names.is_parameter(self.names.declaration_of(span))
            && is_assigned()
    }

    fn has_optional_ref(&self, function: Span) -> bool {
        self.ctx.nodes().iter().any(|node| {
            matches!(node.kind(), AstKind::CallExpression(call)
                if call.optional
                    && function.contains_inclusive(call.span)
                    && callee_name(&call.callee) == Some("useRef"))
        })
    }

    /// Whether a name stands for `useMemo(() => Object.values(user), [user])`. Only the crate knows
    /// that the items of this list belong to the object.
    fn is_memoized_object_list(&self, name: Span) -> bool {
        let is_list = |node: AstKind<'a>| {
            matches!(unwrap(node), AstKind::CallExpression(call)
                if self.ctx.source_range(call.callee.span()).starts_with("Object"))
        };
        let scopes = self.ctx.scope_manager();
        let reference = scopes.references.iter().find(|it| it.identifier.span == name);
        reference
            .and_then(|it| scopes.variables[it.resolved?].defs.first())
            .and_then(|def| initializer(self.ctx.nodes().kind(def.node)))
            .map(unwrap_expression)
            .is_some_and(|init| match init {
                AstKind::CallExpression(call) if callee_name(&call.callee) == Some("useMemo") => {
                    let callback = call.arguments.first().map(argument_kind).map(unwrap);
                    callback.is_some_and(|callback| {
                        return_expressions(callback, self.ctx).into_iter().any(is_list)
                    })
                }
                _ => false,
            })
    }

    /// Whether `++` or `--` changes the identifier at a range.
    fn is_updated(&self, identifier: Span) -> bool {
        self.ctx.nodes().iter().any(|node| {
            matches!(node.kind(), AstKind::UpdateExpression(update)
                if update.argument.span() == identifier)
        })
    }

    /// How often the original reports `!ref.current`, or a variable that holds it.
    fn count_null_check_uses(&self, span: Span) -> Option<usize> {
        let nodes = self.ctx.nodes();
        let is_check = |kind: AstKind<'a>| {
            matches!(kind, AstKind::UnaryExpression(unary)
                if unary.operator == UnaryOperator::LogicalNot
                    && self.ctx.source_range(unary.argument.span()).ends_with(".current"))
        };
        let node = nodes.iter().find(|node| {
            node.kind().span() == span
                && (is_check(node.kind()) || matches!(node.kind(), AstKind::IdentifierReference(_)))
        })?;
        let above = self.names.unwrapped_parent(node.id());
        if is_check(node.kind()) {
            // On the left side it decides whether the right side runs
            let is_left = matches!(above, AstKind::LogicalExpression(it)
                if expression_kind(&it.left).span() == span);
            return Some(if is_left { 3 } else { 1 });
        }
        let variable = &self.ctx.scope_manager().variables[self.names.variable_of(node.id())?];
        let AstKind::VariableDeclarator(declarator) = nodes.kind(variable.defs.first()?.node)
        else {
            return None;
        };
        let init = expression_kind(declarator.init.as_ref()?);
        is_check(init).then_some(match above {
            AstKind::CallExpression(_)
            | AstKind::ReturnStatement(_)
            | AstKind::JSXExpressionContainer(_) => 2,
            _ => 1,
        })
    }

    /// Counts the steps that hand on a value from a ref: into an array, an object, or a call.
    ///
    /// @param `is_passed` - Whether to count calls. The original has other words for those.
    fn count_ref_uses(&self, node: NodeId, is_passed: bool) -> usize {
        let nodes = self.ctx.nodes();
        let own = usize::from(!is_passed);
        match self.names.unwrapped_parent(node) {
            AstKind::ObjectProperty(property) => {
                own + self.count_ref_uses(nodes.parent_id(property.node_id()), is_passed)
            }
            AstKind::SpreadElement(spread) => self.count_ref_uses(spread.node_id(), is_passed),
            AstKind::ArrayExpression(array) => {
                // Only the first ref of an array counts for what happens to the array
                let start = nodes.kind(node).span().start;
                let is_first = !array.elements.iter().any(|element| {
                    let Some(element) = element.as_expression().map(expression_kind) else {
                        return false;
                    };
                    let text = self.ctx.source_range(element.span());
                    element.span().start < start
                        && (text.ends_with(".current") || text.ends_with("[\"current\"]"))
                });
                let uses =
                    if is_first { self.count_ref_uses(array.node_id(), is_passed) } else { 0 };
                own + uses
            }
            // `ref.current && other` also decides which side gives the value
            AstKind::LogicalExpression(it)
                if expression_kind(&it.left).span() == nodes.kind(node).span() =>
            {
                own + self.count_ref_uses(it.node_id(), is_passed)
            }
            AstKind::VariableDeclarator(_) => self.names.name_of(node).map_or(own, |variable| {
                let uses = self.names.reads_of(variable).into_iter();
                uses.map(|node| self.count_ref_uses(node, is_passed)).sum()
            }),
            AstKind::CallExpression(call) => {
                let is_hook = callee_name(&call.callee).is_some_and(is_react_name);
                usize::from(is_passed != is_hook)
            }
            _ => own,
        }
    }
}

pub fn label_span(label: &LabeledSpan) -> Span {
    Span::sized(label.offset(), label.len())
}
