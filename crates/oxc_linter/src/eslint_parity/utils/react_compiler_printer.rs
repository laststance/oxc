//! Writes the errors of `oxc_react_compiler` the way `eslint-plugin-react-hooks` 7.1.1 does.
//!
//! The crate words them in its own way and points at shorter ranges. This file restores the text of
//! the original, its code frames and its suggestions.

use std::{cell::RefCell, cmp::Ordering, fmt::Write};

use cow_utils::CowUtils;
use rustc_hash::FxHashMap;

use oxc_ast::{
    AstKind,
    ast::{BindingPattern, Expression},
};
use oxc_react_compiler::{ErrorCategory, LintDiagnostic};
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};
use oxc_syntax::operator::UnaryOperator;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::{
        source_code::is_line_break,
        utils::{
            eslint_react::{argument_kind, callee_name, expression_kind, unwrap},
            estree_nodes::is_function,
            react_compiler_lint::{CompilerReport, Suggestion, is_react_name, is_typescript_file},
            react_compiler_version::{Names, label_span},
            scope_manager::{ScopeKind, VariableIndex},
        },
    },
};

/// An error with the words of the original.
///
/// The original has two shapes for errors, `CompilerDiagnostic` with a frame for each place, and the
/// older `CompilerErrorDetail` with one frame that repeats the reason.
struct Original {
    is_detail: bool,
    reason: String,
    description: Option<String>,
    places: Vec<(Span, String)>,
    hint: Option<String>,
    suggestion: Option<Suggestion>,
}

/// Writes errors the way `printErrorMessage` does.
pub struct Printer<'c, 'a> {
    ctx: &'c LintContext<'a>,
    names: Names<'c, 'a>,
    /// How often each function was reported as an argument that changes a variable.
    reported_functions: RefCell<FxHashMap<Span, usize>>,
    lines: Lines<'a>,
    /// Path in front of each frame. Only the parser for TypeScript passes it on.
    file_name: Option<String>,
}

/// Puts missing dependencies in the order of the original, which sorts names like a dictionary.
fn sort_missing_dependencies(places: &mut [(Span, String)]) {
    let path = |text: &str| {
        text.strip_prefix("Missing dependency `")?.split('`').next().map(str::to_string)
    };
    // The missing ones come first
    let count = places.iter().take_while(|(_, text)| path(text).is_some()).count();
    places[..count].sort_by(|(_, a), (_, b)| {
        let (a, b) = (path(a).unwrap_or_default(), path(b).unwrap_or_default());
        DependencyPath::parse(&a).compare(&DependencyPath::parse(&b))
    });
}

/// A value that a callback reads, such as `props.user?.name`.
struct DependencyPath<'a> {
    name: &'a str,
    /// Names behind the variable, each with whether `?.` is in front.
    members: Vec<(&'a str, bool)>,
}

impl<'a> DependencyPath<'a> {
    fn parse(path: &'a str) -> Self {
        let mut parts = path.split('.');
        let first = parts.next().unwrap_or_default();
        let mut is_optional = first.ends_with('?');
        let members = parts
            .map(|part| {
                let member = (part.trim_end_matches('?'), is_optional);
                is_optional = part.ends_with('?');
                member
            })
            .collect();
        Self { name: first.trim_end_matches('?'), members }
    }

    /// Sorts by name, then the shorter path first, then `?.` first.
    fn compare(&self, other: &Self) -> Ordering {
        let by_name = |a: &str, b: &str| {
            a.cow_to_ascii_lowercase().cmp(&b.cow_to_ascii_lowercase()).then_with(|| b.cmp(a))
        };
        by_name(self.name, other.name)
            .then_with(|| self.members.len().cmp(&other.members.len()))
            .then_with(|| {
                let pairs = self.members.iter().zip(&other.members);
                pairs
                    .map(|(a, b)| b.1.cmp(&a.1).then_with(|| by_name(a.0, b.0)))
                    .find(|order| order.is_ne())
                    .unwrap_or(Ordering::Equal)
            })
    }

    fn print(&self) -> String {
        let mut path = self.name.to_string();
        for (name, is_optional) in &self.members {
            path.push_str(if *is_optional { "?." } else { "." });
            path.push_str(name);
        }
        path
    }
}

const MANUAL_MEMO: &str = "React Compiler has skipped optimizing this component because the existing manual memoization could not be preserved. ";

const PROPS_CANNOT_CHANGE: &str = "Modifying component props or hook arguments is not allowed. Consider using a local variable instead";

impl<'c, 'a> Printer<'c, 'a> {
    pub fn new(ctx: &'c LintContext<'a>) -> Self {
        let path = ctx.file_path();
        let file_name = is_typescript_file(ctx).then(|| ctx.cwd().join(path).display().to_string());
        Self {
            ctx,
            names: Names { ctx },
            reported_functions: RefCell::default(),
            lines: Lines::new(ctx.source_text()),
            file_name,
        }
    }

    pub fn print(&self, found: &LintDiagnostic) -> Option<CompilerReport> {
        let original = self.original(found);
        let span = original.places.first()?.0;
        if self.has_flow_suppression(span) {
            return None;
        }
        let heading = match found.category {
            ErrorCategory::IncompatibleLibrary
            | ErrorCategory::PreserveManualMemo
            | ErrorCategory::UnsupportedSyntax => "Compilation Skipped",
            ErrorCategory::Invariant => "Invariant",
            ErrorCategory::Todo => "Todo",
            _ => "Error",
        };
        let mut message = format!("{heading}: {}", original.reason);
        if let Some(description) = &original.description {
            let _ = write!(message, "\n\n{description}.");
        }
        for (span, text) in &original.places {
            message.push_str("\n\n");
            if let Some(file_name) = &self.file_name {
                let (line, column) = self.lines.position(span.start);
                let _ = writeln!(message, "{file_name}:{line}:{}", column + 1);
            }
            let text = if original.is_detail { &original.reason } else { text };
            message.push_str(&self.lines.frame(*span, text));
        }
        if original.is_detail {
            message.push_str("\n\n");
        }
        if let Some(hint) = &original.hint {
            message.push_str("\n\n");
            message.push_str(hint);
        }
        Some(CompilerReport {
            category: found.category,
            message,
            span,
            suggestion: original.suggestion,
        })
    }

    /// `hasFlowSuppression`: whether a Flow comment ends on the line before.
    fn has_flow_suppression(&self, span: Span) -> bool {
        let (line, _) = self.lines.position(span.start);
        self.ctx.comments().iter().any(|comment| {
            let text = self.ctx.source_range(comment.content_span());
            (text.contains("$FlowFixMe[react-rule-hook]")
                || text.contains("$FlowFixMe[react-rule-unsafe-ref]"))
                && self.lines.position(comment.span.end).0 + 1 == line
        })
    }

    /// Restores the words and places that `oxc_react_compiler` changed.
    fn original(&self, found: &LintDiagnostic) -> Original {
        let diagnostic = &found.diagnostic;
        let reason = diagnostic.message.to_string();
        let help = diagnostic.help.as_deref().unwrap_or_default();
        // The crate gives every error some help. Only its own words are not the original's.
        let help = (!help.is_empty()
            && !help.starts_with("Rewrite the highlighted code")
            && !help.starts_with("Please report this internal React Compiler error"))
        .then_some(help);
        let (description, hint) = match help.and_then(|help| help.split_once("\n\n")) {
            Some((description, hint)) => (Some(description.to_string()), Some(hint.to_string())),
            None => (help.map(ToString::to_string), None),
        };
        let places = diagnostic
            .labels
            .iter()
            .map(|label| (label_span(label), label.label().unwrap_or_default().to_string()))
            .collect();
        let is_diagnostic = matches!(
            reason.as_str(),
            "Support duplicate fbt tags" | "Support destructuring of context variables"
        ) || reason.starts_with("Important source location");
        let is_detail = !is_diagnostic
            && matches!(
                found.category,
                ErrorCategory::Hooks
                    | ErrorCategory::CapitalizedCalls
                    | ErrorCategory::EffectDerivationsOfState
                    | ErrorCategory::Todo
                    | ErrorCategory::Syntax
                    | ErrorCategory::UnsupportedSyntax
                    | ErrorCategory::Gating
                    | ErrorCategory::Config
            );
        let mut original =
            Original { is_detail, reason, description, places, hint, suggestion: None };
        if matches!(
            found.category,
            ErrorCategory::MemoDependencies | ErrorCategory::EffectExhaustiveDependencies
        ) {
            self.suggest_dependencies(&mut original);
        }
        self.restore_words(found, &mut original);
        self.restore_places(found.category, &mut original);
        original
    }

    fn restore_words(&self, found: &LintDiagnostic, original: &mut Original) {
        let quoted = |text: &str| text.split('`').nth(1).unwrap_or_default().to_string();
        let description = original.description.clone().unwrap_or_default();
        let set_reason = |original: &mut Original, reason: &str| original.reason = reason.into();
        let describe =
            |original: &mut Original, text: &str| original.description = Some(text.to_string());
        if let Some((place, _)) = original.places.first() {
            // These two offer a fix, unlike most errors
            if original.reason == "Only object properties can be deleted" {
                original.suggestion = Some(("Remove this line", *place, String::new()));
            } else if original.reason.ends_with("`const` declaration not to be reassigned") {
                original.suggestion = self.change_to_let(*place);
            }
        }
        match original.reason.as_str() {
            "Hooks must always be called in a consistent order and may not be called conditionally" =>
            {
                set_reason(
                    original,
                    "Hooks must always be called in a consistent order, and may not be called conditionally. See the Rules of Hooks (https://react.dev/warnings/invalid-hook-call-warning)",
                );
                original.description = None;
            }
            "Hooks may not be referenced as normal values; they must be called" => {
                set_reason(
                    original,
                    "Hooks may not be referenced as normal values, they must be called. See https://react.dev/reference/rules/react-calls-components-and-hooks#never-pass-around-hooks-as-regular-values",
                );
                original.description = None;
            }
            "Hooks must be the same function on every render, but this value may change over time" =>
            {
                set_reason(
                    original,
                    "Hooks must be the same function on every render, but this value may change over time to a different function. See https://react.dev/reference/rules/react-calls-components-and-hooks#dont-dynamically-use-hooks",
                );
                original.description = None;
            }
            "Hooks must be called at the top level of a function component or custom Hook" => {
                set_reason(
                    original,
                    "Hooks must be called at the top level in the body of a function component or custom hook, and may not be called within function expressions. See the Rules of Hooks (https://react.dev/warnings/invalid-hook-call-warning)",
                );
            }
            "Capitalized function called without JSX" => {
                set_reason(
                    original,
                    "Capitalized functions are reserved for components, which must be invoked with JSX. If this is a component, render it with JSX. Otherwise, ensure that it has no hook calls and rename it to begin with a lowercase letter. Alternatively, if you know for a fact that this function is not a component, you can allowlist it via the compiler config",
                );
                describe(original, &format!("{} may be a component", quoted(&description)));
            }
            "Expected the first argument to be an inline function expression" => {
                describe(
                    original,
                    "Expected the first argument to be an inline function expression",
                );
            }
            reason
                if reason.starts_with("Expected the dependency list")
                    && found.category == ErrorCategory::UseMemo =>
            {
                original.description = Some(reason.to_string());
            }
            "Existing memoization could not be preserved"
                if !description.starts_with(MANUAL_MEMO) =>
            {
                describe(
                    original,
                    &format!(
                        "{MANUAL_MEMO}This value was memoized in source but not in compilation output"
                    ),
                );
                original.places.truncate(1);
            }
            "Cannot reassign variable after render completes"
                if original.places.first().is_some_and(|(span, _)| {
                    self.names.is_parameter(self.names.declaration_of(*span))
                }) =>
            {
                set_reason(original, "This value cannot be modified");
                describe(original, PROPS_CANNOT_CHANGE);
                original.places.truncate(1);
                original.places[0].1 = format!("`{}` cannot be modified", quoted(&description));
            }
            "This value cannot be modified"
                if description.starts_with("Do not mutate component props") =>
            {
                describe(original, PROPS_CANNOT_CHANGE);
            }
            "UpdateExpression where argument is a global is not yet supported" => set_reason(
                original,
                "(BuildHIR::lowerExpression) Support UpdateExpression where argument is a global",
            ),
            "Cannot access variable while it is being initialized" => {
                let variable = quoted(&description);
                set_reason(original, "Cannot access variable before it is declared");
                describe(
                    original,
                    &format!(
                        "`{variable}` is accessed before it is declared, which prevents the earlier access from updating when this value changes over time"
                    ),
                );
                if let Some((span, text)) = original.places.first_mut() {
                    *text = format!("`{variable}` accessed before it is declared");
                    let declaration = self.names.declaration_of(*span);
                    original.places.extend(
                        declaration.map(|span| (span, format!("`{variable}` is declared here"))),
                    );
                }
            }
            "Cannot reassign variables declared outside of the component/hook" => {
                describe(
                    original,
                    &format!(
                        "Variable `{}` is declared outside of the component/hook. Reassigning this value during render is a form of side effect, which can cause unpredictable behavior depending on when the component happens to re-render. If this variable is used in rendering, use useState instead. Otherwise, consider updating it in an effect. (https://react.dev/reference/rules/components-and-hooks-must-be-pure#side-effects-must-run-outside-of-render)",
                        quoted(&description)
                    ),
                );
            }
            "Cannot access refs during render" => {
                describe(
                    original,
                    &format!("{description} (https://react.dev/reference/react/useRef)"),
                );
            }
            "Calling setState synchronously within an effect can trigger cascading renders" => {
                describe(
                    original,
                    "Effects are intended to synchronize state between React and external systems such as manually updating the DOM, state management libraries, or other platform APIs. In general, the body of an effect should do one or both of the following:\n* Update external systems with the latest state from React.\n* Subscribe for updates from some external system, calling setState in a callback function when external state changes.\n\nCalling setState synchronously within an effect body causes cascading renders that can hurt performance, and is not recommended. (https://react.dev/learn/you-might-not-need-an-effect)",
                );
            }
            "Values derived from props and state should be calculated during render, not in an effect" =>
            {
                set_reason(
                    original,
                    "Values derived from props and state should be calculated during render, not in an effect. (https://react.dev/learn/you-might-not-need-an-effect#updating-state-based-on-props-or-state)",
                );
                original.description = None;
            }
            "Avoid constructing JSX within try/catch" => {
                describe(
                    original,
                    "React does not immediately render components when JSX is rendered, so any errors from this component will not be caught by the try/catch. To catch errors in rendering a given component, wrap that component in an error boundary. (https://react.dev/reference/react/Component#catching-rendering-errors-with-an-error-boundary)",
                );
            }
            "Cannot call impure function during render" => {
                describe(
                    original,
                    &format!(
                        "`{}` is an impure function. Calling an impure function can produce unstable results that update unpredictably when the component happens to re-render. (https://react.dev/reference/rules/components-and-hooks-must-be-pure#components-and-hooks-must-be-idempotent)",
                        quoted(&description)
                    ),
                );
            }
            "Cannot call setState during render" => {
                describe(original, &description.cow_replacen("update conditionally.", "update conditionally: https://react.dev/reference/react/useState#storing-information-from-previous-renders", 1));
            }
            "Calling setState from useMemo may trigger an infinite loop" => {
                describe(
                    original,
                    &format!("{description}. (https://react.dev/reference/react/useState)"),
                );
            }
            "React rule suppression prevents optimization" => {
                let note = found.diagnostic.note.as_deref().unwrap_or_default();
                if let Some((reason, description)) = note.split_once(". ") {
                    set_reason(original, reason);
                    describe(original, description);
                }
                let title = if original.reason.contains("ESLint") {
                    "Remove the ESLint suppression and address the React error"
                } else {
                    "Remove the Flow suppression and address the React error"
                };
                original.suggestion =
                    original.places.first().map(|(span, _)| (title, *span, String::new()));
            }
            "`try`/`finally` without `catch` is not supported by React Compiler" => {
                set_reason(
                    original,
                    "(BuildHIR::lowerStatement) Handle TryStatement without a catch clause",
                );
                original.description = None;
            }
            "Import from a blocklisted module" => {
                set_reason(original, "Bailing out due to blocklisted import");
                describe(original, &format!("Import from module {}", quoted(&description)));
            }
            _ => {}
        }
    }

    /// Restores the ranges of the original, which the crate cuts down to a name or a keyword.
    fn restore_places(&self, category: ErrorCategory, original: &mut Original) {
        // Places that only the crate has
        original.places.retain(|(_, text)| {
            !(text.ends_with("originates here")
                || text.ends_with("is declared here")
                    && original.reason != "Cannot access variable before it is declared"
                || text == "This is the containing effect"
                || text == "The ref is accessed here"
                || text == "This value is a ref"
                || text == "This variable is captured from outside the callback"
                || text == "This dependency list is missing values used by the callback")
        });
        if original.is_detail {
            original.places.truncate(1);
        }
        sort_missing_dependencies(&mut original.places);
        // The crate points at the dependencies or at the name of the Hook, the original at the value
        if let Some((span, text)) = original.places.first_mut() {
            let is_dependencies = text.starts_with("This dependency list does not match");
            if is_dependencies || text == "Manual memoization is not preserved here" {
                *text = if is_dependencies {
                    "Could not preserve existing manual memoization"
                } else {
                    "Could not preserve existing memoization"
                }
                .to_string();
                *span = self.memoized_value(*span, is_dependencies).unwrap_or(*span);
                original.places.truncate(1);
                return;
            }
        }
        if original.reason == "Cannot modify local variables after render completes" {
            original.places.reverse();
        }
        let places: Vec<_> = original
            .places
            .iter()
            .map(|(span, text)| (self.grow(*span, text, original, category), text.clone()))
            .collect();
        original.places = places;
        for (span, text) in &mut original.places {
            if text == "Cannot access ref value during render"
                && self.ctx.nodes().iter().any(|node| {
                    matches!(node.kind(), AstKind::UnaryExpression(unary)
                        if unary.operator == UnaryOperator::LogicalNot
                            && unary.argument.span() == *span)
                })
            {
                original.hint = Some("To initialize a ref only once, check that the ref is null with the pattern `if (ref.current == null) { ref.current = ... }`".to_string());
            } else if text == "Cannot update ref value during render" {
                *text = "Cannot update ref during render".to_string();
                original.hint = None;
            } else if text.starts_with("This function may (indirectly)") {
                *span = self.frozen_use(*span);
            }
        }
    }

    /// Finds the range that the original reports for a shorter one.
    ///
    /// @param `text` - What the crate says about the place, which tells what it points at.
    fn grow(&self, span: Span, text: &str, original: &Original, category: ErrorCategory) -> Span {
        let source = self.ctx.source_range(span);
        let find = |matches: &dyn Fn(AstKind<'a>) -> bool| {
            let mut kinds = self.ctx.nodes().iter().map(AstNode::kind);
            kinds.find(|kind| matches(*kind)).map(|kind| kind.span())
        };
        let starts_here = |kind: AstKind<'a>| kind.span().start == span.start;
        let is_function_here = |kind: AstKind<'a>| starts_here(kind) && is_function(kind);
        let is_call_of = |kind: AstKind<'a>| match kind {
            AstKind::CallExpression(call) => expression_kind(&call.callee).span() == span,
            AstKind::NewExpression(call) => expression_kind(&call.callee).span() == span,
            AstKind::TaggedTemplateExpression(it) => expression_kind(&it.tag).span() == span,
            _ => false,
        };
        let grown = match category {
            // `ref.current` is cut to `.current`, and `ref["current"]` to `["current"]`
            ErrorCategory::Refs if source.starts_with(['.', '[']) || source.starts_with("?.") => {
                find(&|kind| kind.is_member_expression_kind() && kind.span().end == span.end)
            }
            // The name can also stand in brackets, as in `lib["Button"]()`
            ErrorCategory::CapitalizedCalls => find(&|kind| {
                matches!(kind, AstKind::CallExpression(call) if match expression_kind(&call.callee) {
                    AstKind::ComputedMemberExpression(it) => it.expression.span() == span,
                    callee => callee.span().end == span.end,
                })
            }),
            ErrorCategory::ErrorBoundaries => find(&|kind| match kind {
                AstKind::JSXElement(element) => element.opening_element.name.span() == span,
                AstKind::JSXFragment(fragment) => fragment.opening_fragment.span == span,
                _ => false,
            }),
            ErrorCategory::StaticComponents if text.ends_with("render here") => {
                find(&is_function_here).or_else(|| find(&is_call_of))
            }
            ErrorCategory::Gating => {
                find(&|kind| matches!(kind, AstKind::Directive(_)) && starts_here(kind))
            }
            _ if text.starts_with("This function may (indirectly)")
                || text.ends_with("callbacks must return a value")
                || text.starts_with("Async and generator functions")
                || original.reason.ends_with("cannot be safely reordered") =>
            {
                find(&is_function_here)
            }
            ErrorCategory::Todo => match original.reason.as_str() {
                // A name reaches to the end of its type
                "Support local variables named `fbt`" => {
                    let variables = &self.ctx.scope_manager().variables;
                    let mut names = variables.iter().filter_map(|it| it.identifiers.first());
                    names.find(|name| name.span.start == span.start).map(|name| name.span)
                }
                "Bailing out due to blocklisted import" => find(
                    &|kind| matches!(kind, AstKind::ImportDeclaration(import) if import.source.span == span),
                ),
                "Support functions with unreachable code that may contain hoisted declarations" => {
                    find(&|kind| {
                        matches!(kind, AstKind::Function(function)
                            if function.id.as_ref().is_some_and(|id| id.span == span))
                    })
                }
                reason if reason.contains("Handle TryStatement") => find(&|kind| {
                    matches!(kind, AstKind::TryStatement(statement)
                        if starts_here(kind)
                            || statement.finalizer.as_ref().is_some_and(|it| it.span == span))
                }),
                _ => find(&|kind| {
                    starts_here(kind)
                        && match kind {
                            AstKind::ForOfStatement(_) => source.starts_with("for await"),
                            AstKind::ObjectMethodProperty(_) => matches!(source, "get" | "set"),
                            AstKind::Class(_) => source.starts_with("class"),
                            _ => false,
                        }
                }),
            },
            _ => None,
        };
        grown.unwrap_or(span)
    }

    /// Where the code hands a function to React. The crate points at the function itself.
    ///
    /// Each report of the same function stands for its next use as a prop, an argument of a Hook or a
    /// returned value.
    fn frozen_use(&self, function: Span) -> Span {
        let nodes = self.ctx.nodes();
        let Some(node) =
            nodes.iter().find(|node| node.kind().span() == function && is_function(node.kind()))
        else {
            return function;
        };
        let mut reported = self.reported_functions.borrow_mut();
        let count = reported.entry(function).or_default();
        *count += 1;
        let mut uses = Vec::new();
        if let Some(variable) = self.names.name_of(node.id()) {
            self.collect_frozen_uses(variable, &mut uses);
        }
        uses.get(*count - 1).copied().unwrap_or(function)
    }

    fn collect_frozen_uses(&self, variable: VariableIndex, uses: &mut Vec<Span>) {
        for node in self.names.reads_of(variable) {
            let is_use = match self.names.unwrapped_parent(node) {
                AstKind::JSXExpressionContainer(_) | AstKind::ReturnStatement(_) => true,
                AstKind::CallExpression(call) => {
                    call.callee.node_id() != node
                        && self
                            .ctx
                            .source_range(call.callee.span())
                            .rsplit('.')
                            .next()
                            .is_some_and(|name| name.starts_with("use"))
                }
                AstKind::VariableDeclarator(_) => {
                    if let Some(alias) = self.names.name_of(node).filter(|alias| *alias != variable)
                    {
                        self.collect_frozen_uses(alias, uses);
                    }
                    false
                }
                _ => false,
            };
            if is_use {
                uses.push(self.ctx.nodes().kind(node).span());
            }
        }
    }

    /// Range of the callback in `useCallback(callback, [a])`, or of the call for a lost `useMemo`.
    ///
    /// @param `span` - Range of the dependencies or of the callee.
    fn memoized_value(&self, span: Span, is_dependencies: bool) -> Option<Span> {
        self.ctx.nodes().iter().find_map(|node| {
            let AstKind::CallExpression(call) = node.kind() else { return None };
            let is_here = if is_dependencies {
                call.arguments.get(1).is_some_and(|it| argument_kind(it).span() == span)
            } else {
                expression_kind(&call.callee).span() == span
            };
            if !is_here {
                return None;
            }
            let is_use_memo = callee_name(&call.callee) == Some("useMemo");
            if is_use_memo && !is_dependencies {
                return Some(call.span);
            }
            // TypeScript's `!` and `as` around the callback are no part of it
            Some(unwrap(argument_kind(call.arguments.first()?)).span())
        })
    }

    /// The keyword of the declaration around a place, for the suggestion to write `let` there.
    fn change_to_let(&self, place: Span) -> Option<Suggestion> {
        let nodes = self.ctx.nodes().iter().map(AstNode::kind);
        let declarations = nodes.filter(|kind| {
            matches!(kind, AstKind::VariableDeclaration(it) if it.kind.is_const())
                && kind.span().contains_inclusive(place)
        });
        let start = declarations.last()?.span().start;
        Some(("Change to a `let` declaration", Span::sized(start, 5), "let".to_string()))
    }

    /// Adds the dependencies that the callback needs, as a hint and as a suggestion.
    ///
    /// The original only knows the range of the array in a file that Babel parsed.
    fn suggest_dependencies(&self, original: &mut Original) {
        if self.file_name.is_none() {
            return;
        }
        let Some((place, _)) = original.places.first() else { return };
        // The innermost call around the place is last, because children come after their parents
        let calls = self.ctx.nodes().iter().filter_map(|node| match node.kind() {
            AstKind::CallExpression(call)
                if call.span.contains_inclusive(*place)
                    && callee_name(&call.callee).is_some_and(is_react_name) =>
            {
                Some((call.arguments.first()?, call.arguments.get(1)?))
            }
            _ => None,
        });
        let arguments = calls.last();
        let Some((callback, dependencies)) = arguments else { return };
        let array = format!("[{}]", self.inferred_dependencies(callback.span()).join(", "));
        original.hint = Some(format!("Inferred dependencies: `{array}`"));
        original.suggestion =
            Some(("Update dependencies", argument_kind(dependencies).span(), array));
    }

    /// Paths such as `props.user?.name` that a callback reads from the component around it.
    ///
    /// The crate knows them but does not tell. This reads them from the syntax tree.
    fn inferred_dependencies(&self, callback: Span) -> Vec<String> {
        let scopes = self.ctx.scope_manager();
        let mut paths: Vec<(VariableIndex, DependencyPath<'a>)> = Vec::new();
        for reference in &scopes.references {
            let identifier = &reference.identifier;
            let Some(variable) = reference.resolved else { continue };
            let is_component_variable = !matches!(
                scopes.scopes[scopes.variables[variable].scope].kind,
                ScopeKind::Global | ScopeKind::Module
            ) && scopes.variables[variable]
                .identifiers
                .iter()
                .all(|name| !callback.contains_inclusive(name.span));
            if reference.is_read
                && callback.contains_inclusive(identifier.span)
                && is_component_variable
                && !self.is_type_only(identifier.node)
                && !self.is_unused(identifier.node)
                && !self.is_never_changing(variable)
            {
                let members = self.read_members(identifier.node);
                paths.push((variable, DependencyPath { name: identifier.name, members }));
            }
        }
        paths.sort_by(|(_, a), (_, b)| a.compare(b));
        let mut kept: Vec<(VariableIndex, DependencyPath<'a>)> = Vec::new();
        for (variable, path) in paths {
            let is_covered = kept.iter().any(|(other_variable, other)| {
                *other_variable == variable && path.members.starts_with(&other.members)
            });
            if !is_covered {
                kept.push((variable, path));
            }
        }
        kept.iter().map(|(_, path)| path.print()).collect()
    }

    /// Whether a statement only reads something, as in `props.name;`. The compiler drops such code.
    fn is_unused(&self, identifier: NodeId) -> bool {
        let nodes = self.ctx.nodes();
        let outer = nodes.ancestor_kinds(identifier).find(|kind| {
            !kind.is_member_expression_kind()
                && !matches!(
                    kind,
                    AstKind::ParenthesizedExpression(_)
                        | AstKind::ChainExpression(_)
                        | AstKind::TSNonNullExpression(_)
                        | AstKind::TSAsExpression(_)
                        | AstKind::TSSatisfiesExpression(_)
                )
        });
        matches!(outer, Some(AstKind::ExpressionStatement(_)))
    }

    /// Names that code reads behind an identifier, each with whether `?.` is in front.
    fn read_members(&self, identifier: NodeId) -> Vec<(&'a str, bool)> {
        let nodes = self.ctx.nodes();
        let mut members = Vec::new();
        let mut node = identifier;
        loop {
            // A cast such as `as` ends the path, and `!` does not
            let mut parents = nodes.ancestor_kinds(node).skip_while(|kind| {
                matches!(
                    kind,
                    AstKind::ParenthesizedExpression(_)
                        | AstKind::TSNonNullExpression(_)
                        | AstKind::ChainExpression(_)
                )
            });
            let Some(above) = parents.next() else { break };
            let (object, name, is_optional) = match above {
                AstKind::StaticMemberExpression(it) => {
                    (&it.object, it.property.name.as_str(), it.optional)
                }
                AstKind::ComputedMemberExpression(it) => match expression_kind(&it.expression) {
                    AstKind::StringLiteral(text) => match text.value.as_str() {
                        Some(name) => (&it.object, name, it.optional),
                        None => break,
                    },
                    _ => break,
                },
                _ => break,
            };
            if !object.span().contains_inclusive(nodes.kind(node).span()) {
                break;
            }
            // A method needs its object, and so does an assignment
            let is_read = match self.names.unwrapped_parent(above.node_id()) {
                AstKind::CallExpression(call) => {
                    !call.callee.span().contains_inclusive(above.span())
                }
                AstKind::AssignmentExpression(assignment) => {
                    !assignment.left.span().contains_inclusive(above.span())
                }
                AstKind::UpdateExpression(_) => false,
                AstKind::UnaryExpression(unary) => unary.operator != UnaryOperator::Delete,
                _ => true,
            };
            if !is_read {
                break;
            }
            members.push((name, is_optional));
            node = above.node_id();
        }
        members
    }

    /// Whether React keeps a value the same in every render, or the code never changes it.
    fn is_never_changing(&self, variable: VariableIndex) -> bool {
        let variable = &self.ctx.scope_manager().variables[variable];
        let (Some(def), Some(name)) = (variable.defs.first(), variable.identifiers.first()) else {
            return false;
        };
        let declaration = def.node;
        let AstKind::VariableDeclarator(declarator) = self.ctx.nodes().kind(declaration) else {
            return false;
        };
        let Some(init) = declarator.init.as_ref().map(Expression::get_inner_expression) else {
            return false;
        };
        let Expression::CallExpression(call) = init else {
            let is_const = matches!(
                self.ctx.nodes().parent_kind(declaration),
                AstKind::VariableDeclaration(declaration) if declaration.kind.is_const()
            );
            return is_const && init.is_literal();
        };
        match (callee_name(&call.callee), &declarator.id) {
            (Some("useRef" | "useEffectEvent"), BindingPattern::BindingIdentifier(_)) => true,
            (
                Some(
                    "useState" | "useReducer" | "useTransition" | "useActionState"
                    | "useOptimistic",
                ),
                BindingPattern::ArrayPattern(pattern),
            ) => pattern
                .elements
                .get(1)
                .is_some_and(|element| element.span().contains_inclusive(name.span)),
            _ => false,
        }
    }

    /// Whether an identifier stands in `typeof a` or another type.
    fn is_type_only(&self, identifier: NodeId) -> bool {
        matches!(
            self.ctx.nodes().parent_kind(identifier),
            AstKind::TSTypeQuery(_) | AstKind::TSTypeReference(_) | AstKind::TSQualifiedName(_)
        )
    }
}

/// Lines of the source, for code frames.
struct Lines<'a> {
    source: &'a str,
    /// Where each line starts and ends, without its line break.
    spans: Vec<Span>,
}

impl<'a> Lines<'a> {
    fn new(source: &'a str) -> Self {
        let mut spans = Vec::new();
        let mut start = 0;
        let mut chars = source.char_indices().peekable();
        while let Some((at, char)) = chars.next() {
            if !is_line_break(char) {
                continue;
            }
            let mut end = at + char.len_utf8();
            if char == '\r' && chars.next_if(|(_, next)| *next == '\n').is_some() {
                end += 1;
            }
            spans.push((start, at));
            start = end;
        }
        spans.push((start, source.len()));
        #[expect(clippy::cast_possible_truncation, reason = "files are under 4 GiB")]
        let spans =
            spans.into_iter().map(|(start, end)| Span::new(start as u32, end as u32)).collect();
        Self { source, spans }
    }

    /// Line from 1 and column from 0 of an offset, in UTF-16 units.
    fn position(&self, offset: u32) -> (usize, usize) {
        let line = self.spans.partition_point(|line| line.start <= offset).max(1);
        let start = self.spans[line - 1].start;
        let before = &self.source[start as usize..offset as usize];
        (line, before.encode_utf16().count())
    }

    fn text(&self, line: usize) -> &'a str {
        self.spans.get(line - 1).map_or("", |span| span.source_text(self.source))
    }

    /// `printCodeFrame`: the lines around a range, with a marker below it.
    fn frame(&self, span: Span, message: &str) -> String {
        const ABOVE: usize = 2;
        const BELOW: usize = 3;
        /// Longer ranges only show their first and last lines.
        const MAX: usize = 10;
        const SHORT: usize = 5;

        let (start_line, start_column) = self.position(span.start);
        let (end_line, end_column) = self.position(span.end);
        let (start_column, end_column) = (start_column + 1, end_column + 1);
        let first = start_line.saturating_sub(ABOVE).max(1);
        let last = self.spans.len().min(end_line + BELOW);
        let width = last.to_string().len();
        let length = |line: usize| self.text(line).encode_utf16().count();
        let mut frame = Vec::new();
        for number in first..=last {
            let line = self.text(number);
            let padded = format!(" {number}");
            let padded = &padded[padded.len().saturating_sub(width)..];
            let code = if line.is_empty() { String::new() } else { format!(" {line}") };
            if !(start_line..=end_line).contains(&number) {
                frame.push(format!("  {padded} |{code}"));
                continue;
            }
            // Where the marker starts, and how long it is. Later lines start at 0.
            let (from, count) = if start_line == end_line {
                (start_column, end_column - start_column)
            } else if number == start_line {
                (start_column, (length(number) + 1).saturating_sub(start_column))
            } else if number == end_line {
                (0, end_column)
            } else {
                // The original takes the length of the wrong line
                (0, length(start_line + 1))
            };
            let spacing: String = line
                .encode_utf16()
                .take(from.saturating_sub(1))
                .map(|unit| if unit == u16::from(b'\t') { '\t' } else { ' ' })
                .collect();
            let gutter: String =
                padded.chars().map(|char| if char.is_ascii_digit() { ' ' } else { char }).collect();
            frame.push(format!("> {padded} |{code}"));
            let marker = "^".repeat(count.max(1));
            let message = if number == end_line && !message.is_empty() {
                format!(" {message}")
            } else {
                String::new()
            };
            frame.push(format!("  {gutter} | {spacing}{marker}{message}"));
        }
        if end_line - start_line < MAX {
            return frame.join("\n");
        }
        // A message can have several lines, and the original counts lines at the end
        let printed = frame.join("\n");
        let lines: Vec<_> = printed.split('\n').collect();
        let pipe = lines[0].find('|').unwrap_or_default();
        let dots = format!("{}…", " ".repeat(pipe));
        let head = &lines[..(ABOVE + SHORT).min(lines.len())];
        let tail = &lines[lines.len().saturating_sub(BELOW + SHORT)..];
        [head, &[dots.as_str()], tail].concat().join("\n")
    }
}
