//! Lists of dependencies, the way the published React Compiler checks them.
//!
//! That compiler forgets that a variable belongs to the callback, if a function inside of the callback reads
//! it before its declaration is over. It then asks for the variable in the list:
//! ```jsx
//! const start = useCallback(() => {
//!   const step = () => requestAnimationFrame(step); // Missing dependency `step`
//!   step();
//! }, []);
//! ```
//! The crate has a fix for that. [`add_callback_variables`] brings the errors back.

use oxc_ast::{
    AstKind,
    ast::{CallExpression, Expression},
};
use oxc_diagnostics::{LabeledSpan, OxcDiagnostic};
use oxc_react_compiler::{ErrorCategory, LintDiagnostic};
use oxc_semantic::{NodeId, SymbolId};
use oxc_span::{GetSpan, Span};

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        react_compiler_places::{argument_value, hook_name},
        react_compiler_rewrite::{Rewrites, function_around, is_context_variable},
    },
};

const MISSING: &str = "Missing dependencies can cause a value to update less often than it should, resulting in stale UI";
const EXTRA: &str = "Extra dependencies can cause a value to update more often than it should, resulting in performance problems such as excessive renders or effects firing too often";

/// Finds the list of dependencies that an error is about.
pub fn dependency_list_of(error: &LintDiagnostic, ctx: &LintContext<'_>) -> Option<Span> {
    if !matches!(
        error.category,
        ErrorCategory::MemoDependencies | ErrorCategory::EffectExhaustiveDependencies
    ) {
        return None;
    }
    // In `useEffect(f, [useMemo(g, [])])`, a value that `g` lacks also stands in the list of `useEffect`
    let missing =
        error.diagnostic.labels.iter().find(|label| {
            label.label().is_some_and(|text| text.starts_with("Missing dependency `"))
        });
    let missing = missing.map(|label| Span::sized(label.offset(), label.len()));
    let is_in_list = |call: &CallExpression<'_>| {
        let list = dependency_list(call);
        missing.is_some_and(|it| list.is_some_and(|list| list.contains_inclusive(it)))
    };
    let calls = || calls_with_callback(ctx).filter(|call| is_about(error, call));
    let call = calls().find(|call| !is_in_list(call)).or_else(|| calls().next())?;
    dependency_list(call)
}

/// Calls of hooks that get a function first.
fn calls_with_callback<'c, 'a>(
    ctx: &'c LintContext<'a>,
) -> impl Iterator<Item = &'c CallExpression<'a>> {
    ctx.nodes().iter().filter_map(|node| match node.kind() {
        AstKind::CallExpression(call)
            if hook_name(call).is_some() && callback_of(call).is_some() =>
        {
            Some(call)
        }
        _ => None,
    })
}

/// The function that a hook gets.
fn callback_of<'c, 'a>(call: &'c CallExpression<'a>) -> Option<&'c Expression<'a>> {
    argument_value(call.arguments.first()?).filter(|callback| {
        matches!(
            callback,
            Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_)
        )
    })
}

fn dependency_list(call: &CallExpression<'_>) -> Option<Span> {
    let list = argument_value(call.arguments.get(1)?)?;
    matches!(list, Expression::ArrayExpression(_)).then(|| list.span())
}

fn is_about(error: &LintDiagnostic, call: &CallExpression<'_>) -> bool {
    let mut labels = error.diagnostic.labels.iter();
    labels.any(|label| call.span.contains_inclusive(Span::sized(label.offset(), label.len())))
}

/// Names of the values that an error says are missing.
pub fn missing_dependencies(error: &LintDiagnostic) -> impl Iterator<Item = &str> {
    let texts = error.diagnostic.labels.iter().filter_map(|label| label.label());
    texts.filter_map(|text| text.strip_prefix("Missing dependency `")?.split('`').next())
}

/// Adds the variables of callbacks that the published compiler misses in the lists.
///
/// @param `unit` - A compiled function, in which nothing stopped the compiler before this check.
/// @param `changes` - Knows the code that the published compiler does not read.
pub fn add_callback_variables(
    unit: Span,
    errors: &mut Vec<LintDiagnostic>,
    changes: &Rewrites,
    ctx: &LintContext<'_>,
) {
    for call in calls_with_callback(ctx) {
        if !unit.contains_inclusive(call.span)
            || !matches!(hook_name(call), Some("useMemo" | "useCallback"))
        {
            continue;
        }
        let Some(callback) = callback_of(call) else { continue };
        let missing = early_reads(callback.span(), changes, ctx);
        if missing.is_empty() {
            continue;
        }
        let labels = missing
            .iter()
            .map(|read| read.span.label(format!("Missing dependency `{}`", read.path)))
            .collect::<Vec<LabeledSpan>>();
        // A wrong list keeps the compiler from comparing what the callback really needs
        errors.retain(|error| {
            error.category != ErrorCategory::PreserveManualMemo || !is_about(error, call)
        });
        let known = errors
            .iter_mut()
            .find(|it| it.category == ErrorCategory::MemoDependencies && is_about(it, call));
        if let Some(known) = known {
            let known = &mut known.diagnostic;
            if known.message == "Found extra memoization dependencies" {
                known.message = "Found missing/extra memoization dependencies".into();
                known.help = Some(format!("{MISSING}. {EXTRA}").into());
            }
            known.labels.splice(0..0, labels);
            continue;
        }
        let diagnostic = OxcDiagnostic::error("Found missing memoization dependencies")
            .with_help(MISSING)
            .with_labels(labels);
        errors.push(LintDiagnostic { category: ErrorCategory::MemoDependencies, diagnostic });
    }
}

/// A value that a callback reads, such as `observer.target`.
struct EarlyRead {
    span: Span,
    path: String,
}

/// Finds the reads of variables in a callback that come before the compiler knows the variable.
fn early_reads(callback: Span, changes: &Rewrites, ctx: &LintContext<'_>) -> Vec<EarlyRead> {
    let mut found: Vec<EarlyRead> = vec![];
    for symbol in ctx.scoping().symbol_ids() {
        if !callback.contains_inclusive(ctx.scoping().symbol_span(symbol)) {
            continue;
        }
        let Some(known_from) = known_from(symbol, ctx) else { continue };
        let owner = function_around(ctx.scoping().symbol_declaration(symbol), ctx);
        for reference in ctx.scoping().get_resolved_references(symbol) {
            let node = reference.node_id();
            let is_early = match known_from {
                KnownFrom::Never => true,
                KnownFrom::End(end) => ctx.nodes().kind(node).span().end <= end,
                KnownFrom::EndForFunctions(end) => {
                    ctx.nodes().kind(node).span().end <= end && function_around(node, ctx) != owner
                }
            };
            let is_tag = matches!(
                ctx.nodes().parent_kind(node),
                AstKind::JSXOpeningElement(_) | AstKind::JSXClosingElement(_)
            );
            if is_early
                && reference.is_read()
                && !reference.is_type()
                && !is_tag
                && !changes.is_dropped(node, ctx)
            {
                found.push(read_at(node, ctx));
            }
        }
    }
    found.sort_by_key(|read| read.span.start);
    // `observer` also stands for `observer.target`
    let paths: Vec<String> = found.iter().map(|read| read.path.clone()).collect();
    let is_part = |path: &str, whole: &str| {
        path.strip_prefix(whole).is_some_and(|rest| rest.starts_with(['.', '?']))
    };
    let mut seen = vec![];
    found.retain(|read| {
        let is_new = !seen.contains(&read.path) && !paths.iter().any(|it| is_part(&read.path, it));
        seen.push(read.path.clone());
        is_new
    });
    found
}

/// From where on the compiler knows that a variable belongs to the callback.
enum KnownFrom {
    /// The end of `function f() {}`.
    End(u32),
    /// The end of `const a = 1;`. Only functions can read it before that.
    EndForFunctions(u32),
    /// `let a;` with a value that a function shares.
    Never,
}

fn known_from(symbol: SymbolId, ctx: &LintContext<'_>) -> Option<KnownFrom> {
    let nodes = ctx.nodes();
    let declaration = ctx.scoping().symbol_declaration(symbol);
    match nodes.kind(declaration) {
        AstKind::Function(it) if it.is_declaration() && it.body.is_some() => {
            Some(KnownFrom::End(it.span.end))
        }
        AstKind::VariableDeclarator(it) => {
            let statement = nodes.parent_node(declaration);
            let AstKind::VariableDeclaration(list) = statement.kind() else { return None };
            let is_in_loop = matches!(
                nodes.parent_kind(statement.id()),
                AstKind::ForOfStatement(_) | AstKind::ForInStatement(_) | AstKind::ForStatement(_)
            );
            if is_in_loop {
                return None;
            }
            if it.init.is_some() {
                return Some(KnownFrom::EndForFunctions(list.span.end));
            }
            is_context_variable(symbol, ctx).then_some(KnownFrom::Never)
        }
        _ => None,
    }
}

/// The path that starts with a name. Of a method, the compiler only takes the object.
fn read_at(name: NodeId, ctx: &LintContext<'_>) -> EarlyRead {
    let nodes = ctx.nodes();
    let mut path = match nodes.kind(name) {
        AstKind::IdentifierReference(id) => id.name.to_string(),
        _ => String::new(),
    };
    let mut value = name;
    let mut span = nodes.kind(name).span();
    loop {
        let parent = nodes.parent_id(value);
        match nodes.kind(parent) {
            AstKind::StaticMemberExpression(it) => {
                let user = nodes.parent_kind(parent);
                let is_used_whole = matches!(user, AstKind::CallExpression(call)
                    if call.callee.span() == it.span)
                    || matches!(user, AstKind::AssignmentExpression(_) | AstKind::UpdateExpression(_)
                        if is_target(user, it.span))
                    || matches!(user, AstKind::UnaryExpression(it) if it.operator.is_delete());
                if is_used_whole || it.property.name == "current" {
                    break;
                }
                path.push_str(if it.optional { "?." } else { "." });
                path.push_str(&it.property.name);
                span = it.span;
            }
            AstKind::ParenthesizedExpression(_) | AstKind::TSNonNullExpression(_) => {}
            _ => break,
        }
        value = parent;
    }
    EarlyRead { span, path }
}

/// Whether `a.b = c` and `a.b++` set the member at a place.
fn is_target(user: AstKind<'_>, member: Span) -> bool {
    match user {
        AstKind::AssignmentExpression(it) => it.left.span() == member,
        AstKind::UpdateExpression(_) => true,
        _ => false,
    }
}
