//! Writes the errors of `oxc_react_compiler` the way `eslint-plugin-react-hooks` 7.1.1 does.
//!
//! The crate words them in its own way and points at shorter ranges. This file restores the text of
//! the original, its code frames and its suggestions.

use std::{cmp::Ordering, fmt::Write};

use cow_utils::CowUtils;
use rustc_hash::FxHashMap;

use oxc_ast::AstKind;
use oxc_react_compiler::{ErrorCategory, LintDiagnostic};
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::{
        source_code::is_line_break,
        utils::{
            collation::locale_compare,
            estree_nodes::is_function,
            react_compiler_dependencies::dependency_list_of,
            react_compiler_lint::{CompilerReport, Suggestion, is_typescript_file},
            react_compiler_places::{
                call_of, callback_before, captured_constant, declaration_of, function_with_head,
                is_captured_self, is_negated_ref, is_optional_call, kept_places, member_ending_at,
                memoized_value,
            },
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

/// The values that a callback needs, by the range of its list of dependencies.
pub type DependencyLists = FxHashMap<Span, Vec<String>>;

/// Writes errors the way `printErrorMessage` does.
pub struct Printer<'c, 'a> {
    ctx: &'c LintContext<'a>,
    /// Every error of the file.
    found: &'c [LintDiagnostic],
    lists: DependencyLists,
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
        let by_name = |a: &str, b: &str| locale_compare(a, b, "en");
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
}

/// What the crate says about the array of dependencies.
const DEPENDENCY_LIST: &str = "This dependency list is missing values used by the callback";

const MANUAL_MEMO: &str = "React Compiler has skipped optimizing this component because the existing manual memoization could not be preserved. ";

const PROPS_CANNOT_CHANGE: &str = "Modifying component props or hook arguments is not allowed. Consider using a local variable instead";

impl<'c, 'a> Printer<'c, 'a> {
    pub fn new(
        ctx: &'c LintContext<'a>,
        found: &'c [LintDiagnostic],
        lists: DependencyLists,
    ) -> Self {
        let path = ctx.file_path();
        let file_name = is_typescript_file(ctx).then(|| ctx.cwd().join(path).display().to_string());
        Self { ctx, found, lists, lines: Lines::new(ctx.source_text()), file_name }
    }

    /// Writes all errors that the original also reports.
    pub fn print_all(&self) -> Vec<CompilerReport> {
        (0..self.found.len()).filter_map(|index| self.print(index)).collect()
    }

    fn print(&self, index: usize) -> Option<CompilerReport> {
        let found = &self.found[index];
        let original = self.original(index);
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
            let is_reason =
                original.is_detail || found.category == ErrorCategory::Invariant && text.is_empty();
            let text = if is_reason { &original.reason } else { text };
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
    fn original(&self, index: usize) -> Original {
        let found = &self.found[index];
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
            .map(|label| {
                (
                    Span::sized(label.offset(), label.len()),
                    label.label().unwrap_or_default().to_string(),
                )
            })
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
            );
        let mut original =
            Original { is_detail, reason, description, places, hint, suggestion: None };
        if matches!(
            found.category,
            ErrorCategory::MemoDependencies | ErrorCategory::EffectExhaustiveDependencies
        ) {
            self.suggest_dependencies(found, &mut original);
        }
        // Other notes are general advice that only the crate gives
        let ref_hint = diagnostic.note.as_ref().filter(|it| it.starts_with("To initialize a ref"));
        if let Some(hint) = ref_hint {
            original.hint = Some(hint.to_string());
        }
        self.restore_words(found, &mut original);
        self.restore_places(index, &mut original);
        original
    }

    fn restore_words(&self, found: &LintDiagnostic, original: &mut Original) {
        let quoted = |text: &str| text.split('`').nth(1).unwrap_or_default().to_string();
        let description = original.description.clone().unwrap_or_default();
        let set_reason = |original: &mut Original, reason: &str| original.reason = reason.into();
        let describe =
            |original: &mut Original, text: &str| original.description = Some(text.to_string());
        if let Some((place, _)) = original.places.first() {
            // This one offers a fix, unlike most errors
            if original.reason == "Only object properties can be deleted" {
                original.suggestion = Some(("Remove this line", *place, String::new()));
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
                for (_, text) in &mut original.places {
                    let part = if text.ends_with("is initialized here") {
                        "is declared here"
                    } else {
                        "accessed before it is declared"
                    };
                    *text = format!("`{variable}` {part}");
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
            "[InferMutationAliasingEffects] Expected value kind to be initialized"
                if original
                    .places
                    .first()
                    .is_some_and(|(place, _)| is_captured_self(*place, self.ctx)) =>
            {
                describe(original, &description.cow_replacen("<unknown>", "capture", 1));
            }
            "Cannot access refs during render" => {
                describe(
                    original,
                    &format!("{description} (https://react.dev/reference/react/useRef)"),
                );
                if original
                    .places
                    .first()
                    .is_some_and(|(place, _)| is_negated_ref(*place, self.ctx))
                {
                    original.hint = Some("To initialize a ref only once, check that the ref is null with the pattern `if (ref.current == null) { ref.current = ... }`".to_string());
                }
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
                // Only `Date.now` is impure there
                if quoted(&description) == "Date" {
                    original.places.clear();
                }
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
            // Both are a `ChainExpression` in the tree of Oxc
            "(BuildHIR::node.lowerReorderableExpression) Expression type `OptionalMemberExpression` cannot be safely reordered"
                if original
                    .places
                    .first()
                    .is_some_and(|(place, _)| is_optional_call(*place, self.ctx)) =>
            {
                set_reason(
                    original,
                    "(BuildHIR::node.lowerReorderableExpression) Expression type `OptionalCallExpression` cannot be safely reordered",
                );
            }
            // `arguments` is a global like any other there
            "Implicit 'arguments' is not supported" => original.places.clear(),
            "Import from a blocklisted module" => {
                set_reason(original, "Bailing out due to blocklisted import");
                describe(original, &format!("Import from module {}", quoted(&description)));
            }
            _ => {}
        }
    }

    /// Restores the ranges of the original, which the crate cuts down to a name or a keyword.
    fn restore_places(&self, index: usize, original: &mut Original) {
        let category = self.found[index].category;
        // Places that only the crate has
        original.places.retain(|(_, text)| {
            !(text.ends_with("originates here")
                || text.ends_with("is declared here")
                    && original.reason != "Cannot access variable before it is declared"
                || text == "This is the containing effect"
                || text == "The ref is accessed here"
                || text == "This value is a ref"
                || text == "This variable is captured from outside the callback"
                || text == "This dependency is inferred here"
                || text == DEPENDENCY_LIST)
        });
        // The original knows no place for a global in the list of an effect. It leaves out such a detail,
        // and the whole error if that is the first one
        if category == ErrorCategory::EffectExhaustiveDependencies {
            let has_no_place =
                |(span, _): &(Span, String)| self.ctx.source_range(*span).starts_with('[');
            if original.places.first().is_some_and(has_no_place) {
                original.places.clear();
            }
            original.places.retain(|place| !has_no_place(place));
        }
        if original.is_detail {
            original.places.truncate(1);
        }
        sort_missing_dependencies(&mut original.places);
        if original.reason == "Cannot modify local variables after render completes" {
            original.places.reverse();
        }
        if original.reason == "Cannot access variable before it is declared"
            && let [(read, text)] = original.places.as_slice()
            && let Some(declaration) = declaration_of(*read, self.ctx)
        {
            let name = text.split('`').nth(1).unwrap_or_default();
            original.places.push((declaration, format!("`{name}` is declared here")));
        }
        let places: Vec<_> = original
            .places
            .iter()
            .map(|(span, text)| {
                let span = match text.as_str() {
                    it if it.starts_with("This function may (indirectly)") => {
                        self.kept_place(index, *span)
                    }
                    _ => self.grow(*span, text, original, category),
                };
                (span, text.clone())
            })
            .collect();
        original.places = places;
        for (_, text) in &mut original.places {
            let words = match text.as_str() {
                "Cannot update ref value during render" => "Cannot update ref during render",
                "Manual memoization is not preserved here" => {
                    "Could not preserve existing memoization"
                }
                "This dependency list does not match the dependencies inferred from the callback" => {
                    "Could not preserve existing manual memoization"
                }
                _ => continue,
            };
            *text = words.to_string();
        }
    }

    /// Finds where React gets a function that changes a variable, from the head of that function.
    ///
    /// The crate has one error for each such place, and all of them mark the same function.
    fn kept_place(&self, index: usize, head: Span) -> Span {
        let Some(function) = function_with_head(head, self.ctx) else { return head };
        let labels = |found: &LintDiagnostic| {
            let labels = found.diagnostic.labels.iter();
            labels.map(|it| Span::sized(it.offset(), it.len())).collect::<Vec<_>>()
        };
        let is_same = |it: &&LintDiagnostic| {
            it.diagnostic.message == self.found[index].diagnostic.message
                && labels(it).contains(&head)
        };
        let before = self.found[..index].iter().filter(is_same).count();
        let mut places = kept_places(function, self.ctx);
        // A function that only changes values of React counts as one of its values from the start
        let changed = labels(&self.found[index]).first().copied();
        if self.found.iter().any(|it| {
            it.diagnostic.message == "This value cannot be modified"
                && labels(it).first().copied() == changed
        }) && places.iter().any(|place| place.is_returned)
        {
            places.retain(|place| place.is_returned);
        }
        places.get(before).or(places.last()).map_or(head, |place| place.span)
    }

    /// Finds the range that the original reports for a shorter one.
    ///
    /// @param `text` - What the crate says about the place, which tells what it points at.
    fn grow(&self, span: Span, text: &str, original: &Original, category: ErrorCategory) -> Span {
        // The original marks the whole `function f() {}` there
        if original.reason
            == "Support functions with unreachable code that may contain hoisted declarations"
        {
            let mut kinds = self.ctx.nodes().iter().map(AstNode::kind);
            let declaration = kinds.find(|kind| {
                matches!(kind, AstKind::Function(it)
                    if it.id.as_ref().is_some_and(|id| id.span == span))
            });
            return declaration.map_or(span, |it| it.span());
        }
        // A declared name reaches to the end of its type, as in `const name: string = ''`
        let variables = &self.ctx.scope_manager().variables;
        let mut names = variables.iter().flat_map(|variable| &variable.identifiers);
        if let Some(name) = names.find(|it| self.ctx.nodes().kind(it.node).span() == span) {
            return name.span;
        }
        let source = self.ctx.source_range(span);
        let find = |matches: &dyn Fn(AstKind<'a>) -> bool| {
            let mut kinds = self.ctx.nodes().iter().map(AstNode::kind);
            kinds.find(|kind| matches(*kind)).map(|kind| kind.span())
        };
        let starts_here = |kind: AstKind<'a>| kind.span().start == span.start;
        let is_function_here = |kind: AstKind<'a>| starts_here(kind) && is_function(kind);
        let grown = match category {
            ErrorCategory::ErrorBoundaries => find(&|kind| match kind {
                AstKind::JSXElement(element) => element.opening_element.name.span() == span,
                AstKind::JSXFragment(fragment) => fragment.opening_fragment.span == span,
                _ => false,
            }),
            ErrorCategory::Gating => {
                find(&|kind| matches!(kind, AstKind::Directive(_)) && starts_here(kind))
            }
            _ if text.ends_with("callbacks must return a value")
                || text.starts_with("Async and generator functions")
                || original.reason.ends_with("cannot be safely reordered") =>
            {
                find(&is_function_here)
            }
            ErrorCategory::Refs if text == "Cannot update ref value during render" => {
                member_ending_at(span, self.ctx)
            }
            ErrorCategory::CapitalizedCalls => call_of(span, self.ctx),
            ErrorCategory::Syntax
                if original.reason == "Expected `const` declaration not to be reassigned" =>
            {
                captured_constant(span, self.ctx)
            }
            ErrorCategory::StaticComponents
                if text == "The component is created during render here" =>
            {
                call_of(span, self.ctx).or_else(|| find(&is_function_here))
            }
            ErrorCategory::PreserveManualMemo => match text {
                "This dependency list does not match the dependencies inferred from the callback" => {
                    callback_before(span, self.ctx)
                }
                "Manual memoization is not preserved here" => memoized_value(span, self.ctx),
                _ => None,
            },
            ErrorCategory::Todo => match original.reason.as_str() {
                "Bailing out due to blocklisted import" => find(
                    &|kind| matches!(kind, AstKind::ImportDeclaration(import) if import.source.span == span),
                ),
                // The crate points at a keyword. The innermost statement around it is last, because
                // children come after their parents
                reason if reason.contains("Handle TryStatement") => {
                    let kinds = self.ctx.nodes().iter().map(AstNode::kind);
                    let statements = kinds.filter(|kind| {
                        matches!(kind, AstKind::TryStatement(it) if it.span.contains_inclusive(span))
                    });
                    statements.last().map(|statement| statement.span())
                }
                // `b.c` in `({ ...b.c } = d)`, without the dots
                reason if reason.ends_with("rest element in ObjectPattern") => {
                    let name = source.trim_start_matches('.').trim_start();
                    let length = u32::try_from(name.len()).unwrap_or_default();
                    Some(Span::new(span.end - length, span.end))
                }
                // The crate points at the variable of the loop
                reason if reason.starts_with("Support non-trivial for..") => {
                    let kinds = self.ctx.nodes().iter().map(AstNode::kind);
                    let loops = kinds.filter(|kind| {
                        matches!(kind, AstKind::ForOfStatement(_) | AstKind::ForInStatement(_))
                            && kind.span().contains_inclusive(span)
                    });
                    loops.last().map(|it| it.span())
                }
                _ => find(&|kind| {
                    starts_here(kind)
                        && match kind {
                            AstKind::ForOfStatement(_) => true,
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

    /// Adds the dependencies that the callback needs, as a hint and as a suggestion.
    fn suggest_dependencies(&self, found: &LintDiagnostic, original: &mut Original) {
        let Some(list) = dependency_list_of(found, self.ctx) else { return };
        let Some(names) = self.lists.get(&list) else { return };
        let mut paths: Vec<_> = names.iter().map(String::as_str).collect();
        paths.sort_by(|a, b| DependencyPath::parse(a).compare(&DependencyPath::parse(b)));
        let array = format!("[{}]", paths.join(", "));
        original.hint = Some(format!("Inferred dependencies: `{array}`"));
        original.suggestion = Some(("Update dependencies", list, array));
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
