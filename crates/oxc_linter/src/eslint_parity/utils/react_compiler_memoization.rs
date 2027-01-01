//! Compares the list of `useMemo` and `useCallback` with what the callback needs, like the published compiler.
//!
//! Both compilers find out what a memoized value depends on, and both complain if the list in the source
//! says something else. The published one stops at other places:
//!
//! - It asks for `box.current` if `box` does not look like a ref. The crate takes `box` there.
//! - It knows `a?.b` of `a?.b.c`, where the crate only takes `a`.
//! - It believes that `a` is there if the list reads `a.b`. The copy below has no list to believe.
//! - It expects that React calls each function that JSX gets, so that their reads count.
//!
//! The crate only prints what it found if a list has an error. So [`Comparison::changes`] makes a copy with
//! empty lists, and [`Comparison::update`] compares the answer with the lists of the file.

use std::cmp::Ordering;

use rustc_hash::{FxHashMap, FxHashSet};

use oxc_ast::{
    AstKind,
    ast::{CallExpression, ChainElement, Expression, StaticMemberExpression},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_react_compiler::{ErrorCategory, LintDiagnostic};
use oxc_semantic::{NodeId, SymbolId};
use oxc_span::{GetSpan, Span};

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        react_compiler_dependencies::dependency_list_of,
        react_compiler_places::{argument_value, hook_name},
        react_compiler_refs::{constant_value, is_ref_name, value_of},
        react_compiler_rewrite::{Rewrites, function_around},
        react_compiler_runs::place_of,
    },
};

/// What the crate says about a list that does not fit.
pub const WRONG_LIST: &str =
    "This dependency list does not match the dependencies inferred from the callback";
/// What the message has in front of a dependency and behind it.
const BEFORE_INFERRED: &str = "The inferred dependency was `";
const BEFORE_LIST: &str = "`, but the source dependencies were [";

/// The memoized callbacks of a file that the two compilers read in another way.
#[derive(Default)]
pub struct Comparison {
    lists: Vec<MemoList>,
}

struct MemoList {
    call: Span,
    callback: Span,
    span: Span,
    /// What the source lists.
    dependencies: Vec<Path>,
}

/// A value that a callback depends on, such as `props.user?.name`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Path {
    name: String,
    members: Vec<Member>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Member {
    name: String,
    is_optional: bool,
}

impl Comparison {
    /// Finds the callbacks in the functions that the crate compiled.
    pub fn find(ctx: &LintContext<'_>, units: &[Span]) -> Self {
        let special: Vec<Span> = ctx
            .nodes()
            .iter()
            .filter_map(|node| match node.kind() {
                AstKind::StaticMemberExpression(it)
                    if continues_optional(it) || is_unknown_current(it, ctx) =>
                {
                    Some(it.span)
                }
                _ => None,
            })
            .collect();
        if special.is_empty() {
            return Self::default();
        }
        let lists = ctx.nodes().iter().filter_map(|node| match node.kind() {
            AstKind::CallExpression(call)
                if units.iter().any(|unit| unit.contains_inclusive(call.span)) =>
            {
                MemoList::new(call).filter(|list| {
                    special.iter().any(|member| list.callback.contains_inclusive(*member))
                })
            }
            _ => None,
        });
        Self { lists: lists.collect() }
    }

    pub fn is_empty(&self) -> bool {
        self.lists.is_empty()
    }

    /// Changes the copy of the program so that the crate prints every dependency.
    pub fn changes(&self, ctx: &LintContext<'_>, changes: &mut Rewrites) {
        changes.empty_lists = self.lists.iter().map(|list| list.span).collect();
        let uses = FunctionUses::new(ctx);
        for node in ctx.nodes().iter() {
            match node.kind() {
                AstKind::StaticMemberExpression(it) if is_unknown_current(it, ctx) => {
                    changes.add_unknown_name(it.property.span);
                }
                AstKind::JSXExpressionContainer(it) => {
                    let Some(value) = it.expression.as_expression() else { continue };
                    let value = value.without_parentheses();
                    if matches!(value, Expression::Identifier(_)) || is_function_expression(value) {
                        let names = uses.called_by(value);
                        changes.called_values.insert(value.span(), names);
                    }
                }
                _ => {}
            }
        }
    }

    /// Puts the errors of the published compiler in the place of the ones of the crate.
    ///
    /// @param `answers` - The errors for the copy with empty lists.
    /// @param `keeps_lists` - `enablePreserveExistingMemoizationGuarantees`. The compiler then believes that
    /// what the list reads is there.
    pub fn update(
        &self,
        answers: &[LintDiagnostic],
        keeps_lists: bool,
        errors: &mut Vec<LintDiagnostic>,
        ctx: &LintContext<'_>,
    ) {
        for list in &self.lists {
            errors.retain(|error| {
                !(error.category == ErrorCategory::PreserveManualMemo
                    && is_about(error, list)
                    && inferred(error).is_some())
            });
            // A wrong list already has another error
            if errors.iter().any(|error| dependency_list_of(error, ctx) == Some(list.span)) {
                continue;
            }
            for answer in answers.iter().filter(|answer| is_about(answer, list)) {
                let Some((text, path)) = inferred(answer) else { continue };
                let paths = if keeps_lists { list.known_paths(path, ctx) } else { vec![path] };
                for path in paths {
                    let path = list.continue_path(path, keeps_lists, ctx);
                    let Some(difference) = list.compare(&path) else { continue };
                    let names: Vec<_> = list.dependencies.iter().map(ToString::to_string).collect();
                    let help = format!(
                        "{text}{BEFORE_INFERRED}{path}{BEFORE_LIST}{}]. {difference}",
                        names.join(", ")
                    );
                    let diagnostic = OxcDiagnostic::error(answer.diagnostic.message.to_string())
                        .with_help(help)
                        .with_label(list.span.label(WRONG_LIST));
                    errors.push(LintDiagnostic {
                        category: ErrorCategory::PreserveManualMemo,
                        diagnostic,
                    });
                }
            }
        }
    }
}

fn is_function_expression(value: &Expression<'_>) -> bool {
    matches!(value, Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_))
}

/// The functions that each function uses, by calling them or by giving them to JSX.
struct FunctionUses<'c, 'a> {
    ctx: &'c LintContext<'a>,
    /// By the node of the function that uses them.
    used: FxHashMap<NodeId, Vec<(SymbolId, &'c Expression<'a>)>>,
}

impl<'c, 'a> FunctionUses<'c, 'a> {
    fn new(ctx: &'c LintContext<'a>) -> Self {
        let mut used: FxHashMap<_, Vec<_>> = FxHashMap::default();
        for node in ctx.nodes().iter() {
            let function = match node.kind() {
                AstKind::CallExpression(call) => Some(&call.callee),
                AstKind::JSXExpressionContainer(it) => it.expression.as_expression(),
                _ => None,
            };
            if let Some(Expression::Identifier(id)) = function.map(Expression::without_parentheses)
                && let Some(symbol) = ctx.scoping().get_reference(id.reference_id()).symbol_id()
                && let Some(value) = constant_value(symbol, ctx)
                && function_value(value, ctx).is_some()
                && let Some(user) = function_around(node.id(), ctx)
            {
                used.entry(user).or_default().push((symbol, value));
            }
        }
        Self { ctx, used }
    }

    /// Names of the functions that run once a function runs, if the published compiler is right.
    ///
    /// It believes that for each call in the function, also if the call stands behind an `if`.
    fn called_by(&self, function: &'c Expression<'a>) -> Vec<String> {
        let mut names = vec![];
        let mut waiting = vec![function];
        let mut seen = FxHashSet::default();
        while let Some(value) = waiting.pop() {
            let Some(called) = function_value(value, self.ctx) else { continue };
            if !seen.insert(called.node_id()) {
                continue;
            }
            for &(symbol, value) in self.used.get(&called.node_id()).into_iter().flatten() {
                names.push(self.ctx.scoping().symbol_name(symbol).to_string());
                waiting.push(value);
            }
        }
        names.sort_unstable();
        names.dedup();
        names
    }
}

/// The function that a variable or a call of `useCallback` gives.
fn function_value<'c, 'a>(
    value: &'c Expression<'a>,
    ctx: &'c LintContext<'a>,
) -> Option<&'c Expression<'a>> {
    match value.without_parentheses() {
        function if is_function_expression(function) => Some(function),
        Expression::Identifier(id) => function_value(value_of(id, ctx)?, ctx),
        Expression::CallExpression(call) => {
            argument_value(call.arguments.first()?).filter(|it| is_function_expression(it))
        }
        _ => None,
    }
}

/// The text in front of the dependency in an error, and the dependency.
fn inferred(error: &LintDiagnostic) -> Option<(&str, Path)> {
    let (text, rest) = error.diagnostic.help.as_deref()?.split_once(BEFORE_INFERRED)?;
    Some((text, Path::parse(rest.split('`').next()?)))
}

fn is_about(error: &LintDiagnostic, list: &MemoList) -> bool {
    place_of(error).is_some_and(|place| list.call.contains_inclusive(place))
}

impl MemoList {
    fn new(call: &CallExpression<'_>) -> Option<Self> {
        if !matches!(hook_name(call), Some("useMemo" | "useCallback")) {
            return None;
        }
        let callback = argument_value(call.arguments.first()?)?.span();
        let Expression::ArrayExpression(list) = argument_value(call.arguments.get(1)?)? else {
            return None;
        };
        // The compiler refuses a list with something else in it
        let dependencies: Option<Vec<_>> =
            list.elements.iter().map(|element| Path::of(element.as_expression()?)).collect();
        Some(Self { call: call.span, callback, span: list.span, dependencies: dependencies? })
    }

    /// Goes on from `a` to everything that the callback reads from it, if the list says that `a` is there.
    ///
    /// `[a.b]` says so, because it throws without an `a`. The crate stops at `a` in the copy without the
    /// list, as it is not sure that a function in the callback runs.
    fn known_paths(&self, mut path: Path, ctx: &LintContext<'_>) -> Vec<Path> {
        // `a?.b` is `a.b` for an `a` that is there
        for at in 0..path.members.len() {
            path.members[at].is_optional &= !self.is_known(&path.name, &path.members[..at]);
        }
        if !self.is_known(&path.name, &path.members) {
            return vec![path];
        }
        let mut longer: Vec<Path> = vec![];
        for read in self.reads(&path.name, ctx) {
            let Some(rest) = read.members_behind(&path) else { continue };
            // The callback needs the value itself
            let Some(next) = rest.first() else { return vec![path] };
            let mut path = path.clone();
            path.members.push(Member { name: next.name.clone(), is_optional: false });
            if !longer.contains(&path) {
                longer.push(path);
            }
        }
        if longer.is_empty() {
            return vec![path];
        }
        longer.into_iter().flat_map(|path| self.known_paths(path, ctx)).collect()
    }

    /// Whether the list reads something from the value, without a `?.` on the way.
    fn is_known(&self, name: &str, members: &[Member]) -> bool {
        self.dependencies.iter().any(|it| {
            it.name == name
                && it.members.len() > members.len()
                && it.members.iter().zip(members).all(|(one, other)| one.name == other.name)
                && it.members[..=members.len()].iter().all(|member| !member.is_optional)
        })
    }

    /// What the callback reads from a variable around it.
    fn reads(&self, name: &str, ctx: &LintContext<'_>) -> Vec<Path> {
        let nodes = ctx.nodes();
        let mut reads = vec![];
        for node in nodes.iter() {
            let AstKind::IdentifierReference(id) = node.kind() else { continue };
            if id.name != name || !self.callback.contains_inclusive(id.span) {
                continue;
            }
            let symbol = ctx.scoping().get_reference(id.reference_id()).symbol_id();
            if symbol.is_some_and(|symbol| {
                self.callback.contains_inclusive(ctx.scoping().symbol_span(symbol))
            }) {
                continue;
            }
            let mut path = Path { name: name.to_string(), members: vec![] };
            let mut value = node;
            let mut is_read = true;
            // `(a?.b).c` reads `c` from whatever the part in parentheses gives
            let mut is_closed = false;
            let mut needs_object = false;
            loop {
                let parent = nodes.parent_node(value.id());
                match parent.kind() {
                    AstKind::ChainExpression(_) => is_closed = true,
                    AstKind::StaticMemberExpression(it) if it.object.span() == value.span() => {
                        // Both compilers stop in front of the value of a ref
                        is_closed |= it.property.name == "current" && !is_unknown_current(it, ctx);
                        if !is_closed {
                            let name = it.property.name.to_string();
                            path.members.push(Member { name, is_optional: it.optional });
                        }
                    }
                    AstKind::ParenthesizedExpression(_) | AstKind::TSNonNullExpression(_) => {}
                    // A method gets its object, and a new value for a member changes it
                    AstKind::CallExpression(it) if it.callee.span() == value.span() => {
                        needs_object = true;
                        break;
                    }
                    AstKind::AssignmentExpression(it) if it.left.span() == value.span() => {
                        needs_object = true;
                        break;
                    }
                    AstKind::UpdateExpression(_) => {
                        needs_object = true;
                        break;
                    }
                    // The compiler leaves out variables that nothing reads
                    AstKind::VariableDeclarator(it) => {
                        is_read = it.id.get_binding_identifiers().iter().any(|id| {
                            !ctx.scoping().get_resolved_reference_ids(id.symbol_id()).is_empty()
                        });
                        break;
                    }
                    _ => break,
                }
                value = parent;
            }
            if needs_object && !is_closed {
                path.members.pop();
            }
            if is_read {
                reads.push(path);
            }
        }
        reads
    }

    /// Goes on from `a` to `a?.b`, if the callback reads `a?.b.c`.
    fn continue_path(&self, path: Path, keeps_lists: bool, ctx: &LintContext<'_>) -> Path {
        let length = path.members.len();
        let next = ctx.nodes().iter().find_map(|node| {
            let AstKind::StaticMemberExpression(it) = node.kind() else { return None };
            if !self.callback.contains_inclusive(it.span) || !continues_optional(it) {
                return None;
            }
            let whole = Path::of_member(it)?;
            let (read, rest) = whole.members.split_at_checked(length)?;
            let is_same = whole.name == path.name
                && read.iter().zip(&path.members).all(|(a, b)| a.name == b.name);
            match rest {
                [first, second, ..] if is_same && first.is_optional && !second.is_optional => {
                    Some(first.clone())
                }
                _ => None,
            }
        });
        let Some(mut next) = next else { return path };
        // `[a.b]` already reads from `a`, so it is there
        let is_known = self.dependencies.iter().any(|it| {
            it.name == path.name
                && it.members.get(..length).is_some_and(|members| members == path.members)
                && it.members.get(length).is_some_and(|member| !member.is_optional)
        });
        next.is_optional = !(keeps_lists && is_known);
        let mut path = path;
        path.members.push(next);
        path
    }

    /// `compareDeps`: how a dependency differs from the closest one in the list, or `None` if it is there.
    fn compare(&self, path: &Path) -> Option<&'static str> {
        const DIFFERENCES: [&str; 4] = [
            "Inferred dependency not present in source",
            "Inferred different dependency than source",
            "Inferred less specific property than source",
            "Differences in ref.current access",
        ];
        let mut closest = 0;
        for listed in &self.dependencies {
            if listed.name != path.name {
                continue;
            }
            let has_current = |path: &Path| path.members.iter().any(|it| it.name == "current");
            let is_start = path.members.iter().zip(&listed.members).all(|(a, b)| a == b);
            let difference = match path.members.len().cmp(&listed.members.len()) {
                _ if !is_start => 1,
                Ordering::Equal => return None,
                Ordering::Greater if !has_current(path) => return None,
                _ if has_current(path) || has_current(listed) => 3,
                _ => 2,
            };
            closest = closest.max(difference);
        }
        Some(DIFFERENCES[closest])
    }
}

/// Whether a member reads on behind `?.`, as `a?.b.c` does. What a call runs does not count.
fn continues_optional(member: &StaticMemberExpression<'_>) -> bool {
    !member.optional
        && matches!(member.object.without_parentheses(), Expression::StaticMemberExpression(it) if it.optional)
}

/// Whether the published compiler does not know that `box` in `box.current` is a ref.
fn is_unknown_current(member: &StaticMemberExpression<'_>, ctx: &LintContext<'_>) -> bool {
    if member.property.name != "current" {
        return false;
    }
    match member.object.get_inner_expression() {
        Expression::Identifier(id) => {
            !is_ref_name(&id.name)
                && ctx
                    .scoping()
                    .get_reference(id.reference_id())
                    .symbol_id()
                    .is_some_and(|symbol| !is_ref(symbol, ctx))
        }
        _ => true,
    }
}

/// Whether a variable gets a ref from `useRef()`, or gives one to `ref={box}`.
fn is_ref(symbol: SymbolId, ctx: &LintContext<'_>) -> bool {
    let nodes = ctx.nodes();
    let declaration = nodes.kind(ctx.scoping().symbol_declaration(symbol));
    matches!(declaration, AstKind::VariableDeclarator(it)
        if matches!(it.init.as_ref().map(Expression::get_inner_expression), Some(Expression::CallExpression(call))
            if hook_name(call) == Some("useRef")))
        || ctx.scoping().get_resolved_references(symbol).any(|reference| {
            let mut kinds = nodes.ancestor_kinds(reference.node_id());
            matches!(kinds.next(), Some(AstKind::JSXExpressionContainer(_)))
                && matches!(kinds.next(), Some(AstKind::JSXAttribute(it)) if it.is_identifier("ref"))
        })
}

impl Path {
    /// The members behind a path that this one starts with.
    fn members_behind(&self, start: &Self) -> Option<&[Member]> {
        let (same, rest) = self.members.split_at_checked(start.members.len())?;
        let is_same = self.name == start.name
            && same.iter().zip(&start.members).all(|(one, other)| one.name == other.name);
        is_same.then_some(rest)
    }

    /// Reads `a?.b.c` of a message.
    fn parse(text: &str) -> Self {
        let mut parts = text.split('.');
        let first = parts.next().unwrap_or_default();
        let mut is_optional = first.ends_with('?');
        let members = parts
            .map(|part| {
                let member = Member { name: part.trim_end_matches('?').to_string(), is_optional };
                is_optional = part.ends_with('?');
                member
            })
            .collect();
        Self { name: first.trim_end_matches('?').to_string(), members }
    }

    fn of(expression: &Expression<'_>) -> Option<Self> {
        match expression {
            Expression::Identifier(id) => Some(Self { name: id.name.to_string(), members: vec![] }),
            Expression::StaticMemberExpression(it) => Self::of_member(it),
            Expression::ChainExpression(it) => match &it.expression {
                ChainElement::StaticMemberExpression(it) => Self::of_member(it),
                _ => None,
            },
            Expression::ParenthesizedExpression(it) => Self::of(&it.expression),
            Expression::TSNonNullExpression(it) => Self::of(&it.expression),
            _ => None,
        }
    }

    fn of_member(member: &StaticMemberExpression<'_>) -> Option<Self> {
        let mut path = Self::of(&member.object)?;
        let name = member.property.name.to_string();
        path.members.push(Member { name, is_optional: member.optional });
        Some(path)
    }
}

impl std::fmt::Display for Path {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.name)?;
        for member in &self.members {
            write!(f, "{}{}", if member.is_optional { "?." } else { "." }, member.name)?;
        }
        Ok(())
    }
}
