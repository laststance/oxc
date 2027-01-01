//! Code path analysis with the segments that ESLint rules see.
//!
//! ESLint splits a function into segments while it walks the tree, and rules look at the segments of
//! the moment. `oxc_cfg` builds a graph up front, with other blocks for `try`, loops and dead code.
//! A rule that must report exactly the same needs the same segments, so this is a port of
//! `eslint/lib/linter/code-path-analysis`. Method names follow the original.
//!
//! A rule implements [`CodePathRule`] and calls `ctx.code_paths().tell(..)`. All rules on a file
//! share one analysis, see [`CodePaths`]. The rules of Hooks carry an old copy of the original, see
//! [`Dialect`].

use rustc_hash::FxHashSet;
use smallvec::SmallVec;

use oxc_ast::{AstKind, ast::*};
use oxc_ast_visit::Visit;
use oxc_index::{IndexVec, define_index_type};
use oxc_syntax::operator::{AssignmentOperator, LogicalOperator};

use crate::eslint_parity::utils::estree_nodes::{
    default_value, is_argument, is_expression, is_function,
};

define_index_type! {
    pub struct SegmentId = u32;
}

/// Which copy of the original to follow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dialect {
    /// The one in ESLint itself.
    Eslint,
    /// The copy in `eslint-plugin-react-hooks` and `@eslint-react/eslint-plugin`.
    ///
    /// There, `yield` does not leave the function, only code in a `try` block can throw, and `&&`
    /// does not count as a source of `null`.
    ReactHooks,
}

/// Segments that run side by side. There are two inside of `finally`, one for the normal path and
/// one for the path that leaves the function.
type SegmentList = SmallVec<SegmentId, 2>;

#[derive(Debug)]
struct Segment {
    prev: Vec<SegmentId>,
    next: Vec<SegmentId>,
    /// Includes segments that no code can reach.
    all_prev: Vec<SegmentId>,
    reachable: bool,
    /// Segments without any node are skipped when later segments connect.
    used: bool,
    /// Segments before this one that lead back to it from further down.
    looped_prev: Vec<SegmentId>,
}

#[derive(Debug, Default)]
pub struct Segments(
    IndexVec<SegmentId, Segment>,
    /// Loops that closed and that the rule has not heard of, each as its first and last segment.
    Vec<(SegmentId, SegmentId)>,
);

/// One segment that a [`SegmentWalk`] visits.
#[derive(Debug)]
pub struct WalkedSegment<'s> {
    pub segment: SegmentId,
    /// Reachable segments before it.
    pub prev: &'s [SegmentId],
}

/// The segments that `CodePath#traverseSegments` visits, in its order.
///
/// ESLint walks a loop again when it closes, see [`CodePathRule::on_segment_loop`]. Nothing happens
/// before [`SegmentWalk::visit`], so a rule that needs no walk pays for none.
#[derive(Debug)]
pub struct SegmentWalk<'s> {
    segments: &'s Segments,
    first: SegmentId,
    /// The end of the loop. Nothing behind it is visited.
    last: Option<SegmentId>,
}

impl SegmentWalk<'_> {
    /// Calls `visit` for each segment.
    ///
    /// @param `visit` - Returns whether to leave out the segments that only this one leads to,
    /// which is `controller.skip()` in the original.
    pub fn visit(&self, mut visit: impl FnMut(&WalkedSegment) -> bool) {
        let mut skipped = FxHashSet::default();
        for segment in self.segments.order_from(self.first) {
            let Segment { prev, looped_prev, .. } = &self.segments.0[segment];
            let is_behind_skipped = !skipped.is_empty()
                && !prev.is_empty()
                && prev.iter().all(|prev| skipped.contains(prev) || looped_prev.contains(prev));
            if is_behind_skipped
                || visit(&WalkedSegment { segment, prev })
                || self.last == Some(segment)
            {
                skipped.insert(segment);
            }
        }
    }
}

/// How a new segment connects to the ones before it.
#[derive(Clone, Copy)]
enum Connection {
    Next,
    Unreachable,
    Disconnected,
}

impl Segments {
    /// Reachable segments that run right before this one.
    pub fn prev(&self, segment: SegmentId) -> &[SegmentId] {
        &self.0[segment].prev
    }

    /// Segments that run right after this one.
    pub fn next(&self, segment: SegmentId) -> &[SegmentId] {
        &self.0[segment].next
    }

    /// Like [`Segments::prev`], with the segments that no code can reach.
    pub fn all_prev(&self, segment: SegmentId) -> &[SegmentId] {
        &self.0[segment].all_prev
    }

    pub fn is_reachable(&self, segment: SegmentId) -> bool {
        self.0[segment].reachable
    }

    fn new_root(&mut self) -> SegmentId {
        self.0.push(Segment {
            prev: vec![],
            next: vec![],
            all_prev: vec![],
            reachable: true,
            used: false,
            looped_prev: vec![],
        })
    }

    /// Notes that a segment holds a node. Only then do the segments before it lead to it.
    fn mark_used(&mut self, segment: SegmentId) {
        if self.0[segment].used {
            return;
        }
        self.0[segment].used = true;
        if self.is_reachable(segment) {
            for index in 0..self.0[segment].all_prev.len() {
                let prev = self.0[segment].all_prev[index];
                self.0[prev].next.push(segment);
            }
        }
    }

    fn create(&mut self, all_prev: &[SegmentId], connection: Connection) -> SegmentId {
        let reachable = !matches!(connection, Connection::Unreachable)
            && all_prev.iter().any(|segment| self.is_reachable(*segment));
        let all_prev = match connection {
            Connection::Disconnected => vec![],
            _ => self.flatten_unused(all_prev),
        };
        let prev = all_prev.iter().copied().filter(|prev| self.is_reachable(*prev)).collect();
        let used = matches!(connection, Connection::Unreachable);
        self.0.push(Segment { prev, next: vec![], all_prev, reachable, used, looped_prev: vec![] })
    }

    /// Replaces segments that hold no node by the segments before them.
    fn flatten_unused(&self, segments: &[SegmentId]) -> Vec<SegmentId> {
        let used = segments.iter().map(|segment| match &self.0[*segment] {
            Segment { used: true, .. } => std::slice::from_ref(segment),
            Segment { all_prev, .. } => all_prev,
        });
        let count = used.clone().map(<[_]>::len).sum();
        let mut done = Vec::with_capacity(count);
        // Most lists are short enough to search them. A `switch` with thousands of cases has long ones
        let mut long = (count > 16).then(FxHashSet::default);
        for segment in used.flatten() {
            let is_new = match &mut long {
                Some(long) => long.insert(*segment),
                None => !done.contains(segment),
            };
            if is_new {
                done.push(*segment);
            }
        }
        done
    }

    /// Connects the end of a loop with its start.
    fn make_looped(&mut self, from: &[SegmentId], to: &[SegmentId]) {
        let from = self.flatten_unused(from);
        let to = self.flatten_unused(to);
        for (from, to) in from.into_iter().zip(to) {
            if self.is_reachable(to) {
                self.0[from].next.push(to);
            }
            if self.is_reachable(from) {
                self.0[to].prev.push(from);
            }
            self.0[to].all_prev.push(from);
            if self.0[to].all_prev.len() >= 2 {
                self.0[to].looped_prev.push(from);
            }
            if self.is_reachable(from) && self.is_reachable(to) {
                self.1.push((to, from));
            }
        }
    }

    /// The segments from `first` on, each one behind those that lead to it.
    fn order_from(&self, first: SegmentId) -> Vec<SegmentId> {
        let mut order = vec![];
        let mut visited = FxHashSet::default();
        let mut stack = vec![(first, 0)];
        while let Some(&(segment, index)) = stack.last() {
            let Segment { prev, next, looped_prev, .. } = &self.0[segment];
            if index == 0 {
                if visited.contains(&segment)
                    || (segment != first
                        && !prev
                            .iter()
                            .all(|prev| visited.contains(prev) || looped_prev.contains(prev)))
                {
                    stack.pop();
                    continue;
                }
                visited.insert(segment);
                order.push(segment);
            }
            if let Some(&following) = next.get(index) {
                stack.last_mut().unwrap().1 += 1;
                stack.push((following, 0));
            } else {
                stack.pop();
            }
        }
        order
    }

    fn disconnect(&mut self, prev: &[SegmentId], next: &[SegmentId]) {
        fn remove(from: &mut Vec<SegmentId>, segment: SegmentId) {
            match from.iter().position(|other| *other == segment) {
                Some(index) => {
                    from.remove(index);
                }
                // `splice(-1, 1)` in the original removes the last one
                None => {
                    from.pop();
                }
            }
        }
        for (prev, next) in prev.iter().zip(next) {
            remove(&mut self.0[*prev].next, *next);
            remove(&mut self.0[*next].prev, *prev);
            remove(&mut self.0[*next].all_prev, *prev);
        }
    }
}

/// Which entries of a fork context a new segment follows.
#[derive(Clone, Copy)]
enum Follow {
    All,
    Last,
}

/// Paths that split and meet again later.
#[derive(Debug, Clone, Default)]
struct ForkContext {
    count: usize,
    list: Vec<SegmentList>,
}

impl ForkContext {
    fn new_empty(parent: &Self, fork_leaving_path: bool) -> Self {
        Self { count: parent.count * if fork_leaving_path { 2 } else { 1 }, list: vec![] }
    }

    fn head(&self) -> SegmentList {
        self.list.last().cloned().unwrap_or_default()
    }

    fn is_reachable(&self, segments: &Segments) -> bool {
        self.list
            .last()
            .is_some_and(|head| head.iter().any(|segment| segments.is_reachable(*segment)))
    }

    fn make(&self, follow: Follow, connection: Connection, segments: &mut Segments) -> SegmentList {
        let start = match follow {
            Follow::All => 0,
            Follow::Last => self.list.len().saturating_sub(1),
        };
        (0..self.count)
            .map(|index| {
                let all_prev: SegmentList =
                    self.list[start..].iter().map(|entry| entry[index]).collect();
                segments.create(&all_prev, connection)
            })
            .collect()
    }

    fn make_next(&self, follow: Follow, segments: &mut Segments) -> SegmentList {
        self.make(follow, Connection::Next, segments)
    }

    fn merge_extra(&self, mut list: SegmentList, segments: &mut Segments) -> SegmentList {
        while list.len() > self.count {
            let half = list.len() / 2;
            list = (0..half)
                .map(|index| segments.create(&[list[index], list[index + half]], Connection::Next))
                .collect();
        }
        list
    }

    fn add(&mut self, list: SegmentList, segments: &mut Segments) {
        let list = self.merge_extra(list, segments);
        self.list.push(list);
    }

    fn replace_head(&mut self, list: SegmentList, segments: &mut Segments) {
        let list = self.merge_extra(list, segments);
        self.list.pop();
        self.list.push(list);
    }

    fn add_all(&mut self, other: &Self) {
        self.list.extend(other.list.iter().cloned());
    }

    fn is_empty(&self) -> bool {
        self.list.is_empty()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChoiceKind {
    And,
    Or,
    Coalesce,
    Test,
    Loop,
}

impl ChoiceKind {
    fn of(operator: LogicalOperator) -> Self {
        match operator {
            LogicalOperator::And => Self::And,
            LogicalOperator::Or => Self::Or,
            LogicalOperator::Coalesce => Self::Coalesce,
        }
    }
}

/// `&&`, `||`, `??`, `if` and `? :`.
#[derive(Debug)]
struct ChoiceContext {
    kind: ChoiceKind,
    /// Whether the outer choice takes over the true and false paths.
    is_forking_as_result: bool,
    on_true: ForkContext,
    on_false: ForkContext,
    on_nullish: ForkContext,
    processed: bool,
}

#[derive(Debug)]
struct BreakContext<'a> {
    breakable: bool,
    label: Option<&'a str>,
    broken: ForkContext,
}

#[derive(Debug, Default)]
struct SwitchContext {
    has_case: bool,
    default: SegmentList,
    default_body: Option<SegmentList>,
    found_empty_default: bool,
    last_is_default: bool,
    fork_count: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TryPosition {
    Try,
    Catch,
    Finally,
}

#[derive(Debug)]
struct TryContext {
    has_finalizer: bool,
    position: TryPosition,
    returned: ForkContext,
    thrown: ForkContext,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LoopKind {
    While,
    DoWhile,
    For,
    ForIn,
}

#[derive(Debug)]
struct LoopContext<'a> {
    kind: LoopKind,
    label: Option<&'a str>,
    /// Index of the break context that belongs to this loop.
    break_context: usize,
    /// Whether the test is a literal that is always true.
    test: bool,
    continue_dest: Option<SegmentList>,
    // do-while
    entry: SegmentList,
    continued: ForkContext,
    // for
    end_of_init: SegmentList,
    test_segments: Option<SegmentList>,
    end_of_test: Option<SegmentList>,
    update: Option<SegmentList>,
    end_of_update: Option<SegmentList>,
    // for-in and for-of
    prev: SegmentList,
    left: SegmentList,
    end_of_left: SegmentList,
}

/// State of one function, class field, static block or program.
#[derive(Debug)]
struct State<'a> {
    initial_segment: SegmentId,
    forks: Vec<ForkContext>,
    choices: Vec<ChoiceContext>,
    breaks: Vec<BreakContext<'a>>,
    switches: Vec<SwitchContext>,
    tries: Vec<TryContext>,
    loops: Vec<LoopContext<'a>>,
    /// Number of choices that each optional chain opened.
    chains: Vec<usize>,
    current: SegmentList,
    dialect: Dialect,
    ends: PathEnds,
}

/// Segments that leave a code path.
#[derive(Debug, Clone, Default)]
pub struct PathEnds {
    returned: Vec<SegmentId>,
    thrown: Vec<SegmentId>,
    all: Vec<SegmentId>,
}

impl PathEnds {
    /// Segments that end with a `return`, or by reaching the end.
    pub fn returned(&self) -> &[SegmentId] {
        &self.returned
    }

    /// Segments that end with an error.
    pub fn thrown(&self) -> &[SegmentId] {
        &self.thrown
    }

    /// Every last segment, which ESLint calls `codePath.finalSegments`.
    pub fn all(&self) -> &[SegmentId] {
        &self.all
    }

    fn add_returned(&mut self, list: &[SegmentId]) {
        self.returned.extend(list);
        self.all.extend(list.iter().filter(|segment| !self.thrown.contains(segment)));
    }

    fn add_thrown(&mut self, list: &[SegmentId]) {
        self.thrown.extend(list);
        self.all.extend(list.iter().filter(|segment| !self.returned.contains(segment)));
    }
}

impl<'a> State<'a> {
    fn new(segments: &mut Segments, dialect: Dialect) -> Self {
        let initial_segment = segments.new_root();
        let root = ForkContext { count: 1, list: vec![SegmentList::from([initial_segment])] };
        Self {
            initial_segment,
            forks: vec![root],
            choices: vec![],
            breaks: vec![],
            switches: vec![],
            tries: vec![],
            loops: vec![],
            chains: vec![],
            current: SegmentList::new(),
            dialect,
            ends: PathEnds::default(),
        }
    }

    fn fork(&self) -> &ForkContext {
        self.forks.last().unwrap()
    }

    fn head(&self) -> SegmentList {
        self.fork().head()
    }

    fn replace_head(&mut self, list: SegmentList, segments: &mut Segments) {
        self.forks.last_mut().unwrap().replace_head(list, segments);
    }

    fn new_fork(&self) -> ForkContext {
        ForkContext::new_empty(self.fork(), false)
    }

    fn parent_fork(&self) -> &ForkContext {
        &self.forks[self.forks.len() - 2]
    }

    fn push_fork_context(&mut self, fork_leaving_path: bool) {
        self.forks.push(ForkContext::new_empty(self.fork(), fork_leaving_path));
    }

    fn pop_fork_context(&mut self, segments: &mut Segments) {
        let last = self.forks.pop().unwrap();
        let next = last.make_next(Follow::All, segments);
        self.replace_head(next, segments);
    }

    fn fork_path(&mut self, segments: &mut Segments) {
        let next = self.parent_fork().make_next(Follow::Last, segments);
        self.forks.last_mut().unwrap().add(next, segments);
    }

    fn fork_bypass_path(&mut self, segments: &mut Segments) {
        let head = self.parent_fork().head();
        self.forks.last_mut().unwrap().add(head, segments);
    }

    fn push_choice_context(&mut self, kind: ChoiceKind, is_forking_as_result: bool) {
        self.choices.push(ChoiceContext {
            kind,
            is_forking_as_result,
            on_true: self.new_fork(),
            on_false: self.new_fork(),
            on_nullish: self.new_fork(),
            processed: false,
        });
    }

    fn pop_choice_context(&mut self, segments: &mut Segments) -> ChoiceContext {
        let mut context = self.choices.pop().unwrap();
        let head = self.head();
        match context.kind {
            ChoiceKind::And | ChoiceKind::Or | ChoiceKind::Coalesce => {
                if !context.processed {
                    context.on_true.add(head.clone(), segments);
                    context.on_false.add(head.clone(), segments);
                    context.on_nullish.add(head, segments);
                }
                if context.is_forking_as_result {
                    let parent = self.choices.last_mut().unwrap();
                    parent.on_true.add_all(&context.on_true);
                    parent.on_false.add_all(&context.on_false);
                    parent.on_nullish.add_all(&context.on_nullish);
                    parent.processed = true;
                    return context;
                }
            }
            ChoiceKind::Test => {
                let end =
                    if context.processed { &mut context.on_false } else { &mut context.on_true };
                end.list.clear();
                end.add(head, segments);
            }
            ChoiceKind::Loop => return context,
        }
        let mut combined = context.on_true.clone();
        combined.add_all(&context.on_false);
        let next = combined.make_next(Follow::All, segments);
        self.replace_head(next, segments);
        context
    }

    fn make_logical_right(&mut self, segments: &mut Segments) {
        let fork = self.forks.last_mut().unwrap();
        let context = self.choices.last_mut().unwrap();
        if context.processed {
            // The left side already split, so only one of its paths goes on to the right
            let source = match context.kind {
                ChoiceKind::And => &mut context.on_true,
                ChoiceKind::Or => &mut context.on_false,
                _ => &mut context.on_nullish,
            };
            let next = source.make_next(Follow::All, segments);
            fork.replace_head(next, segments);
            source.list.clear();
            context.processed = false;
        } else {
            let head = fork.head();
            match context.kind {
                ChoiceKind::And => {
                    context.on_false.add(head.clone(), segments);
                    if self.dialect == Dialect::Eslint {
                        context.on_nullish.add(head, segments);
                    }
                }
                ChoiceKind::Or => context.on_true.add(head, segments),
                _ => {
                    context.on_true.add(head.clone(), segments);
                    context.on_false.add(head, segments);
                }
            }
            let next = fork.make_next(Follow::Last, segments);
            fork.replace_head(next, segments);
        }
    }

    fn make_if_consequent(&mut self, segments: &mut Segments) {
        let head = self.head();
        let context = self.choices.last_mut().unwrap();
        if !context.processed {
            context.on_true.add(head.clone(), segments);
            context.on_false.add(head.clone(), segments);
            context.on_nullish.add(head, segments);
        }
        context.processed = false;
        let next = context.on_true.make_next(Follow::All, segments);
        self.replace_head(next, segments);
    }

    fn make_if_alternate(&mut self, segments: &mut Segments) {
        let head = self.head();
        let context = self.choices.last_mut().unwrap();
        context.on_true.list.clear();
        context.on_true.add(head, segments);
        context.processed = true;
        let next = context.on_false.make_next(Follow::All, segments);
        self.replace_head(next, segments);
    }

    fn pop_chain_context(&mut self, segments: &mut Segments) {
        for _ in 0..self.chains.pop().unwrap() {
            self.pop_choice_context(segments);
        }
    }

    fn make_optional_node(&mut self) {
        if let Some(count) = self.chains.last_mut() {
            *count += 1;
            self.push_choice_context(ChoiceKind::Coalesce, false);
        }
    }

    fn make_optional_right(&mut self, segments: &mut Segments) {
        if !self.chains.is_empty() {
            self.make_logical_right(segments);
        }
    }

    fn push_switch_context(&mut self, has_case: bool, label: Option<&'a str>) {
        self.switches.push(SwitchContext { has_case, ..SwitchContext::default() });
        self.push_break_context(true, label);
    }

    fn pop_switch_context(&mut self, segments: &mut Segments) {
        let context = self.switches.pop().unwrap();
        let mut broken = self.pop_break_context(segments).broken;
        if context.fork_count == 0 {
            // There is only one path, unless a `break` in the `default` made another
            if !broken.is_empty() {
                let next = self.fork().make_next(Follow::Last, segments);
                broken.add(next, segments);
                let next = broken.make_next(Follow::All, segments);
                self.replace_head(next, segments);
            }
            return;
        }
        let last = self.head();
        self.fork_bypass_path(segments);
        let last_case = self.head();
        broken.add(last, segments);
        if !context.last_is_default {
            // A `default` in the middle runs after all tests failed
            if let Some(default_body) = &context.default_body {
                segments.disconnect(&context.default, default_body);
                segments.make_looped(&last_case, default_body);
            } else {
                broken.add(last_case, segments);
            }
        }
        self.forks.truncate(self.forks.len() - context.fork_count);
        let next = broken.make_next(Follow::All, segments);
        self.replace_head(next, segments);
    }

    fn make_switch_case_body(&mut self, is_empty: bool, is_default: bool, segments: &mut Segments) {
        if !self.switches.last().unwrap().has_case {
            return;
        }
        let next = self.fork().make_next(Follow::All, segments);
        let parent_head = self.head();
        self.push_fork_context(false);
        self.forks.last_mut().unwrap().add(next, segments);
        let head = self.head();
        let context = self.switches.last_mut().unwrap();
        if is_default {
            context.default = parent_head;
            if is_empty {
                context.found_empty_default = true;
            } else {
                context.default_body = Some(head);
            }
        } else if !is_empty && context.found_empty_default {
            context.found_empty_default = false;
            context.default_body = Some(head);
        }
        context.last_is_default = is_default;
        context.fork_count += 1;
    }

    fn push_try_context(&mut self, has_finalizer: bool) {
        self.tries.push(TryContext {
            has_finalizer,
            position: TryPosition::Try,
            returned: self.new_fork(),
            thrown: self.new_fork(),
        });
    }

    fn pop_try_context(&mut self, segments: &mut Segments) {
        let context = self.tries.pop().unwrap();
        if context.position == TryPosition::Catch {
            // There is no `finally`
            self.pop_fork_context(segments);
            return;
        }
        if context.returned.is_empty() && context.thrown.is_empty() {
            return;
        }
        // `finally` ran twice, once for the normal path and once for the path that leaves
        let head = self.head();
        self.forks.pop();
        let (normal, leaving) = head.split_at(head.len() / 2);
        if !context.returned.is_empty() {
            self.add_returned(SegmentList::from(leaving), segments);
        }
        if !context.thrown.is_empty() {
            self.add_thrown(SegmentList::from(leaving), segments);
        }
        self.replace_head(SegmentList::from(normal), segments);
    }

    fn make_catch_block(&mut self, segments: &mut Segments) {
        let head = self.head();
        let empty = self.new_fork();
        let context = self.tries.last_mut().unwrap();
        context.position = TryPosition::Catch;
        let mut thrown = std::mem::replace(&mut context.thrown, empty);
        thrown.add(head, segments);
        let thrown = thrown.make_next(Follow::All, segments);
        self.push_fork_context(false);
        self.fork_bypass_path(segments);
        self.forks.last_mut().unwrap().add(thrown, segments);
    }

    fn make_finally_block(&mut self, segments: &mut Segments) {
        let head_of_leaving = self.head();
        if self.tries.last().unwrap().position == TryPosition::Catch {
            self.pop_fork_context(segments);
        }
        let context = self.tries.last_mut().unwrap();
        context.position = TryPosition::Finally;
        if context.returned.is_empty() && context.thrown.is_empty() {
            return;
        }
        // The first half goes on after `finally`, the second half leaves the function
        let fork = self.forks.last().unwrap();
        let mut list = fork.make_next(Follow::Last, segments);
        for index in 0..fork.count {
            let mut prev = vec![head_of_leaving[index]];
            prev.extend(context.returned.list.iter().map(|entry| entry[index]));
            prev.extend(context.thrown.list.iter().map(|entry| entry[index]));
            list.push(segments.create(&prev, Connection::Next));
        }
        self.push_fork_context(true);
        self.forks.last_mut().unwrap().add(list, segments);
    }

    fn make_yield(&mut self, segments: &mut Segments) {
        if self.fork().is_reachable(segments) {
            let head = self.head();
            self.add_returned(head.clone(), segments);
            self.add_thrown(head, segments);
            let next = self.fork().make_next(Follow::Last, segments);
            self.replace_head(next, segments);
        }
    }

    /// Splits the path at the first node in a `try` block that can throw.
    fn make_first_throwable_path_in_try_or_catch_block(&mut self, segments: &mut Segments) {
        if !self.fork().is_reachable(segments) {
            return;
        }
        let Some(context) = self.throw_context() else { return };
        let is_in_try = self.tries[context].position == TryPosition::Try;
        if (self.dialect == Dialect::ReactHooks && !is_in_try)
            || !self.tries[context].thrown.is_empty()
        {
            return;
        }
        let head = self.head();
        self.tries[context].thrown.add(head, segments);
        let next = self.fork().make_next(Follow::Last, segments);
        self.replace_head(next, segments);
    }

    fn push_loop_context(&mut self, kind: LoopKind, label: Option<&'a str>) {
        let continued = self.new_fork();
        self.push_break_context(true, label);
        if kind != LoopKind::ForIn {
            self.push_choice_context(ChoiceKind::Loop, false);
        }
        self.loops.push(LoopContext {
            kind,
            label,
            break_context: self.breaks.len() - 1,
            test: false,
            continue_dest: None,
            entry: SegmentList::new(),
            continued,
            end_of_init: SegmentList::new(),
            test_segments: None,
            end_of_test: None,
            update: None,
            end_of_update: None,
            prev: SegmentList::new(),
            left: SegmentList::new(),
            end_of_left: SegmentList::new(),
        });
    }

    fn pop_loop_context(&mut self, segments: &mut Segments) {
        let context = self.loops.pop().unwrap();
        let mut broken = self.pop_break_context(segments).broken;
        let head = self.head();
        match context.kind {
            LoopKind::While | LoopKind::For => {
                self.pop_choice_context(segments);
                segments.make_looped(&head, &context.continue_dest.unwrap());
            }
            LoopKind::DoWhile => {
                let mut choice = self.pop_choice_context(segments);
                if !choice.processed {
                    choice.on_true.add(head.clone(), segments);
                    choice.on_false.add(head, segments);
                }
                if !context.test {
                    broken.add_all(&choice.on_false);
                }
                for from in &choice.on_true.list {
                    segments.make_looped(from, &context.entry);
                }
            }
            LoopKind::ForIn => {
                broken.add(head.clone(), segments);
                segments.make_looped(&head, &context.left);
            }
        }
        let next = if broken.is_empty() {
            self.fork().make(Follow::Last, Connection::Unreachable, segments)
        } else {
            broken.make_next(Follow::All, segments)
        };
        self.replace_head(next, segments);
    }

    fn make_while_test(&mut self, test: bool, segments: &mut Segments) {
        let next = self.fork().make_next(Follow::All, segments);
        let context = self.loops.last_mut().unwrap();
        context.test = test;
        context.continue_dest = Some(next.clone());
        self.replace_head(next, segments);
    }

    fn make_while_body(&mut self, segments: &mut Segments) {
        let head = self.head();
        let context = self.loops.last().unwrap();
        let choice = self.choices.last_mut().unwrap();
        if !choice.processed {
            choice.on_true.add(head.clone(), segments);
            choice.on_false.add(head, segments);
        }
        if !context.test {
            self.breaks[context.break_context].broken.add_all(&choice.on_false);
        }
        let next = choice.on_true.make_next(Follow::All, segments);
        self.replace_head(next, segments);
    }

    fn make_do_while_body(&mut self, segments: &mut Segments) {
        let body = self.fork().make_next(Follow::Last, segments);
        self.loops.last_mut().unwrap().entry.clone_from(&body);
        self.replace_head(body, segments);
    }

    fn make_do_while_test(&mut self, test: bool, segments: &mut Segments) {
        let head = self.head();
        let context = self.loops.last_mut().unwrap();
        context.test = test;
        if !context.continued.is_empty() {
            context.continued.add(head, segments);
            let next = context.continued.make_next(Follow::All, segments);
            self.replace_head(next, segments);
        }
    }

    fn make_for_test(&mut self, test: bool, segments: &mut Segments) {
        let head = self.head();
        let next = self.fork().make_next(Follow::Last, segments);
        let context = self.loops.last_mut().unwrap();
        context.test = test;
        context.end_of_init = head;
        context.test_segments = Some(next.clone());
        context.continue_dest = Some(next.clone());
        self.replace_head(next, segments);
    }

    fn finalize_test_segments_of_for(&mut self, segments: &mut Segments) {
        let head = self.head();
        let context = self.loops.last_mut().unwrap();
        let choice = self.choices.last_mut().unwrap();
        if !choice.processed {
            choice.on_true.add(head.clone(), segments);
            choice.on_false.add(head.clone(), segments);
            choice.on_nullish.add(head, segments);
        }
        if !context.test {
            self.breaks[context.break_context].broken.add_all(&choice.on_false);
        }
        context.end_of_test = Some(choice.on_true.make_next(Follow::All, segments));
    }

    fn make_for_update(&mut self, segments: &mut Segments) {
        if self.loops.last().unwrap().test_segments.is_some() {
            self.finalize_test_segments_of_for(segments);
        } else {
            self.loops.last_mut().unwrap().end_of_init = self.forks.last().unwrap().head();
        }
        let update = self.fork().make(Follow::Last, Connection::Disconnected, segments);
        let context = self.loops.last_mut().unwrap();
        context.update = Some(update.clone());
        context.continue_dest = Some(update.clone());
        self.replace_head(update, segments);
    }

    fn make_for_body(&mut self, segments: &mut Segments) {
        let head = self.head();
        let context = self.loops.last_mut().unwrap();
        if context.update.is_some() {
            if let Some(test) = &context.test_segments {
                segments.make_looped(&head, test);
            }
            context.end_of_update = Some(head);
        } else if context.test_segments.is_some() {
            self.finalize_test_segments_of_for(segments);
        } else {
            context.end_of_init = head;
        }
        let mut prev = self.new_fork();
        let context = self.loops.last_mut().unwrap();
        let body = if let Some(body) = context.end_of_test.clone() {
            body
        } else {
            // Without a test, the body follows the init and the update
            prev.add(context.end_of_init.clone(), segments);
            if let Some(update) = context.end_of_update.clone() {
                prev.add(update, segments);
            }
            prev.make_next(Follow::All, segments)
        };
        context.continue_dest.get_or_insert_with(|| body.clone());
        self.replace_head(body, segments);
    }

    fn make_for_in_of_left(&mut self, segments: &mut Segments) {
        let head = self.head();
        let left = self.fork().make(Follow::Last, Connection::Disconnected, segments);
        let context = self.loops.last_mut().unwrap();
        context.prev = head;
        context.left.clone_from(&left);
        context.continue_dest = Some(left.clone());
        self.replace_head(left, segments);
    }

    fn make_for_in_of_right(&mut self, segments: &mut Segments) {
        let head = self.head();
        let mut fork = self.new_fork();
        let context = self.loops.last_mut().unwrap();
        fork.add(context.prev.clone(), segments);
        context.end_of_left = head;
        let right = fork.make_next(Follow::Last, segments);
        self.replace_head(right, segments);
    }

    fn make_for_in_of_body(&mut self, segments: &mut Segments) {
        let head = self.head();
        let mut fork = self.new_fork();
        let context = self.loops.last().unwrap();
        fork.add(context.end_of_left.clone(), segments);
        let body = fork.make_next(Follow::Last, segments);
        segments.make_looped(&head, &context.left);
        self.breaks[context.break_context].broken.add(head, segments);
        self.replace_head(body, segments);
    }

    fn push_break_context(&mut self, breakable: bool, label: Option<&'a str>) {
        let broken = self.new_fork();
        self.breaks.push(BreakContext { breakable, label, broken });
    }

    fn pop_break_context(&mut self, segments: &mut Segments) -> BreakContext<'a> {
        let mut context = self.breaks.pop().unwrap();
        if !context.breakable && !context.broken.is_empty() {
            let head = self.head();
            context.broken.add(head, segments);
            let next = context.broken.make_next(Follow::All, segments);
            self.replace_head(next, segments);
        }
        context
    }

    fn make_unreachable(&mut self, segments: &mut Segments) {
        let next = self.fork().make(Follow::Last, Connection::Unreachable, segments);
        self.replace_head(next, segments);
    }

    fn make_break(&mut self, label: Option<&'a str>, segments: &mut Segments) {
        if !self.fork().is_reachable(segments) {
            return;
        }
        let head = self.head();
        let context = self.breaks.iter_mut().rfind(|context| match label {
            Some(label) => context.label == Some(label),
            None => context.breakable,
        });
        if let Some(context) = context {
            context.broken.add(head, segments);
        }
        self.make_unreachable(segments);
    }

    fn make_continue(&mut self, label: Option<&'a str>, segments: &mut Segments) {
        if !self.fork().is_reachable(segments) {
            return;
        }
        let head = self.head();
        let context = self
            .loops
            .iter_mut()
            .rfind(|context| label.is_none_or(|label| context.label == Some(label)));
        if let Some(context) = context {
            if let Some(dest) = &context.continue_dest {
                segments.make_looped(&head, dest);
                if context.kind == LoopKind::ForIn {
                    self.breaks[context.break_context].broken.add(head, segments);
                }
            } else {
                context.continued.add(head, segments);
            }
        }
        self.make_unreachable(segments);
    }

    fn make_return(&mut self, segments: &mut Segments) {
        if self.fork().is_reachable(segments) {
            let head = self.head();
            self.add_returned(head, segments);
            self.make_unreachable(segments);
        }
    }

    fn make_throw(&mut self, segments: &mut Segments) {
        if self.fork().is_reachable(segments) {
            let head = self.head();
            self.add_thrown(head, segments);
            self.make_unreachable(segments);
        }
    }

    /// Closest `try` whose `finally` runs before a `return` takes effect.
    fn add_returned(&mut self, list: SegmentList, segments: &mut Segments) {
        let context = self
            .tries
            .iter_mut()
            .rfind(|context| context.has_finalizer && context.position != TryPosition::Finally);
        match context {
            Some(context) => context.returned.add(list, segments),
            None => self.ends.add_returned(&list),
        }
    }

    fn add_thrown(&mut self, list: SegmentList, segments: &mut Segments) {
        match self.throw_context() {
            Some(context) => self.tries[context].thrown.add(list, segments),
            None => self.ends.add_thrown(&list),
        }
    }

    /// Closest `try` that handles an error thrown here.
    fn throw_context(&self) -> Option<usize> {
        self.tries.iter().rposition(|context| match context.position {
            TryPosition::Try => true,
            TryPosition::Catch => context.has_finalizer,
            TryPosition::Finally => false,
        })
    }
}

/// What a rule does while the code paths are built.
///
/// Every method has the same order as in ESLint: segments start before `enter_node`, and a code path
/// ends after `leave_node`.
pub trait CodePathRule<'a> {
    fn on_code_path_start(&mut self, _node: AstKind<'a>) {}
    fn on_code_path_end(&mut self) {}
    /// Same moment as `on_code_path_end`, for rules that look at the finished code path.
    fn on_code_path_finish(&mut self, _node: AstKind<'a>, _path: &FinishedPath<'_>) {}
    /// @param `segments` - Gives access to the segments before this one.
    fn on_segment_start(&mut self, _segment: SegmentId, _segments: &Segments) {}
    fn on_segment_end(&mut self, _segment: SegmentId) {}
    /// A loop closed. ESLint calls this `onCodePathSegmentLoop`.
    ///
    /// The rules of Hooks never ask about loops, so [`Dialect::ReactHooks`] leaves this out.
    ///
    /// @param `walk` - From the start of the loop to its end.
    fn on_segment_loop(&mut self, _walk: &SegmentWalk<'_>) {}
    /// @param `path` - The code path that the node belongs to.
    fn enter_node(&mut self, _node: AstKind<'a>, _path: &CurrentPath<'_>) {}
    fn leave_node(&mut self, _node: AstKind<'a>, _path: &CurrentPath<'_>) {}
}

/// The segments that a rule sees at a node.
pub struct CurrentPath<'s> {
    pub current_segments: &'s [SegmentId],
    pub segments: &'s Segments,
}

impl CurrentPath<'_> {
    pub fn is_reachable(&self) -> bool {
        self.current_segments.iter().any(|segment| self.segments.is_reachable(*segment))
    }
}

/// A code path that the walk has left.
pub struct FinishedPath<'s> {
    pub initial_segment: SegmentId,
    pub ends: &'s PathEnds,
    /// Holds the segments of the code paths around it too.
    pub segments: &'s Segments,
}

impl FinishedPath<'_> {
    /// All segments that code can reach, which is `codePath.traverseSegments` without options.
    pub fn walk(&self) -> SegmentWalk<'_> {
        SegmentWalk { segments: self.segments, first: self.initial_segment, last: None }
    }
}

/// All that the analysis tells a rule about a file, in its order.
///
/// ESLint 10 analyzes the whole file before a rule hears of it. So a rule sees the finished segments
/// from the start, with the links that a loop gives them later, and every rule sees the same. That is
/// why one analysis is enough. `LintContext::code_paths` keeps it for the file.
pub struct CodePaths<'a> {
    nodes: Vec<AstKind<'a>>,
    steps: Vec<Step>,
    /// In the order of [`Step::Current`].
    current: Vec<SegmentList>,
    /// In the order of [`Step::Loop`], each as its first and last segment.
    loops: Vec<(SegmentId, SegmentId)>,
    /// In the order of [`Step::EndPath`].
    ended: Vec<EndedPath>,
    segments: Segments,
}

struct EndedPath {
    /// Place in `CodePaths::nodes`.
    node: u32,
    initial_segment: SegmentId,
    ends: PathEnds,
}

/// One moment of the analysis. Numbers are places in `CodePaths::nodes`.
#[derive(Debug, Clone, Copy)]
enum Step {
    Enter(u32),
    Leave(u32),
    StartPath(u32),
    EndPath,
    StartSegment(SegmentId),
    EndSegment(SegmentId),
    Loop,
    /// The code path has other current segments from here on.
    Current,
}

impl<'a> CodePaths<'a> {
    /// Analyzes a program the way ESLint does.
    ///
    /// @param `node_count` - Nodes of the program, or a guess. It only saves copies.
    pub fn new(program: &Program<'a>, node_count: usize) -> Self {
        let mut recorder = Recorder {
            nodes: Vec::with_capacity(node_count),
            steps: Vec::with_capacity(node_count * 2 + node_count / 4),
            ..Recorder::default()
        };
        let mut analyzer = Analyzer::new(&mut recorder, Dialect::Eslint);
        analyzer.visit_program(program);
        let segments = analyzer.segments;
        let Recorder { nodes, steps, current, loops, ended, .. } = recorder;
        Self { nodes, steps, current, loops, ended, segments }
    }

    /// Tells a rule about every node and segment.
    pub fn tell(&self, rule: &mut impl CodePathRule<'a>) {
        let segments = &self.segments;
        let mut lists = self.current.iter();
        let mut loops = self.loops.iter();
        let mut ended = self.ended.iter();
        // The segments of the code paths around the innermost one
        let mut outer: Vec<&[SegmentId]> = vec![];
        let mut current: &[SegmentId] = &[];
        for step in &self.steps {
            match *step {
                Step::Enter(node) => {
                    let path = CurrentPath { current_segments: current, segments };
                    rule.enter_node(self.nodes[node as usize], &path);
                }
                Step::Leave(node) => {
                    let path = CurrentPath { current_segments: current, segments };
                    rule.leave_node(self.nodes[node as usize], &path);
                }
                Step::Current => current = lists.next().map_or(&[], SegmentList::as_slice),
                Step::StartSegment(segment) => rule.on_segment_start(segment, segments),
                Step::EndSegment(segment) => rule.on_segment_end(segment),
                Step::Loop => {
                    if let Some(&(first, last)) = loops.next() {
                        rule.on_segment_loop(&SegmentWalk { segments, first, last: Some(last) });
                    }
                }
                Step::StartPath(node) => {
                    outer.push(std::mem::take(&mut current));
                    rule.on_code_path_start(self.nodes[node as usize]);
                }
                Step::EndPath => {
                    if let Some(EndedPath { node, initial_segment, ends }) = ended.next() {
                        let path =
                            FinishedPath { initial_segment: *initial_segment, ends, segments };
                        rule.on_code_path_finish(self.nodes[*node as usize], &path);
                        rule.on_code_path_end();
                    }
                    current = outer.pop().unwrap_or_default();
                }
            }
        }
    }
}

/// Analyzes a program for one rule, for an original that has its own copy of the analysis.
pub fn analyze_code_paths_like<'a>(
    dialect: Dialect,
    program: &Program<'a>,
    rule: &mut impl CodePathRule<'a>,
) {
    match dialect {
        Dialect::Eslint => CodePaths::new(program, 0).tell(rule),
        // This copy walks the file only once, so its rules see segments that still change
        Dialect::ReactHooks => Analyzer::new(rule, dialect).visit_program(program),
    }
}

/// Writes down what the analysis tells, for [`CodePaths`].
#[derive(Default)]
struct Recorder<'a> {
    nodes: Vec<AstKind<'a>>,
    steps: Vec<Step>,
    current: Vec<SegmentList>,
    loops: Vec<(SegmentId, SegmentId)>,
    ended: Vec<EndedPath>,
    /// Places in `nodes` of the nodes around the next one.
    open_nodes: Vec<u32>,
    /// Places in `nodes` of the nodes that opened a code path, each with the place in `current` of
    /// the last list written down for that path.
    open_paths: Vec<(u32, Option<usize>)>,
}

impl<'a> Recorder<'a> {
    #[expect(clippy::cast_possible_truncation, reason = "a file has less than 4 GiB of nodes")]
    fn add_node(&mut self, node: AstKind<'a>) -> u32 {
        self.nodes.push(node);
        self.nodes.len() as u32 - 1
    }

    /// Writes down the current segments if they changed since the last node.
    fn note_current(&mut self, path: &CurrentPath<'_>) {
        let Some((_, last)) = self.open_paths.last_mut() else { return };
        if last.is_some_and(|last| self.current[last].as_slice() == path.current_segments) {
            return;
        }
        *last = Some(self.current.len());
        self.current.push(SegmentList::from(path.current_segments));
        self.steps.push(Step::Current);
    }
}

impl<'a> CodePathRule<'a> for Recorder<'a> {
    fn on_code_path_start(&mut self, node: AstKind<'a>) {
        let node = self.add_node(node);
        self.open_paths.push((node, None));
        self.steps.push(Step::StartPath(node));
    }

    fn on_code_path_finish(&mut self, _node: AstKind<'a>, path: &FinishedPath<'_>) {
        let Some((node, _)) = self.open_paths.pop() else { return };
        let ends = path.ends.clone();
        self.ended.push(EndedPath { node, initial_segment: path.initial_segment, ends });
        self.steps.push(Step::EndPath);
    }

    fn on_segment_start(&mut self, segment: SegmentId, _segments: &Segments) {
        self.steps.push(Step::StartSegment(segment));
    }

    fn on_segment_end(&mut self, segment: SegmentId) {
        self.steps.push(Step::EndSegment(segment));
    }

    fn on_segment_loop(&mut self, walk: &SegmentWalk<'_>) {
        if let Some(last) = walk.last {
            self.loops.push((walk.first, last));
            self.steps.push(Step::Loop);
        }
    }

    fn enter_node(&mut self, node: AstKind<'a>, path: &CurrentPath<'_>) {
        self.note_current(path);
        let node = self.add_node(node);
        self.open_nodes.push(node);
        self.steps.push(Step::Enter(node));
    }

    fn leave_node(&mut self, _node: AstKind<'a>, path: &CurrentPath<'_>) {
        self.note_current(path);
        if let Some(node) = self.open_nodes.pop() {
            self.steps.push(Step::Leave(node));
        }
    }
}

struct Analyzer<'a, 'r, R> {
    rule: &'r mut R,
    segments: Segments,
    paths: Vec<State<'a>>,
    /// Nodes around the current one, without parentheses.
    ancestors: Vec<AstKind<'a>>,
    dialect: Dialect,
}

impl<'a, 'r, R: CodePathRule<'a>> Analyzer<'a, 'r, R> {
    fn new(rule: &'r mut R, dialect: Dialect) -> Self {
        Self { rule, segments: Segments::default(), paths: vec![], ancestors: vec![], dialect }
    }

    fn state(&mut self) -> (&mut State<'a>, &mut Segments) {
        (self.paths.last_mut().unwrap(), &mut self.segments)
    }

    /// ESLint tells about a loop when it closes, which is before the segments after it start.
    fn tell_loops(&mut self) {
        // Most nodes close no loop
        if self.segments.1.is_empty() {
            return;
        }
        for (first, last) in std::mem::take(&mut self.segments.1) {
            if self.dialect == Dialect::Eslint {
                let walk = SegmentWalk { segments: &self.segments, first, last: Some(last) };
                self.rule.on_segment_loop(&walk);
            }
        }
    }

    fn forward_current_to_head(&mut self) {
        self.tell_loops();
        let Some(state) = self.paths.last_mut() else { return };
        // This runs twice for each node, and most of them stay on the same path
        if state.fork().list.last().is_some_and(|head| *head == state.current) {
            return;
        }
        let head = state.head();
        let current = std::mem::replace(&mut state.current, head.clone());
        for (index, segment) in current.iter().enumerate() {
            if head.get(index) != Some(segment) && self.segments.is_reachable(*segment) {
                self.rule.on_segment_end(*segment);
            }
        }
        for (index, segment) in head.iter().enumerate() {
            if current.get(index) != Some(segment) {
                self.segments.mark_used(*segment);
                if self.segments.is_reachable(*segment) {
                    self.rule.on_segment_start(*segment, &self.segments);
                }
            }
        }
    }

    fn start_code_path(&mut self, node: AstKind<'a>) {
        self.forward_current_to_head();
        self.paths.push(State::new(&mut self.segments, self.dialect));
        self.rule.on_code_path_start(node);
    }

    fn end_code_path(&mut self, node: AstKind<'a>) {
        let mut state = self.paths.pop().unwrap();
        // Code that reaches the end returns
        if state.current.first().is_some_and(|segment| self.segments.is_reachable(*segment)) {
            state.ends.add_returned(&state.current);
        }
        for segment in &state.current {
            if self.segments.is_reachable(*segment) {
                self.rule.on_segment_end(*segment);
            }
        }
        let path = FinishedPath {
            initial_segment: state.initial_segment,
            ends: &state.ends,
            segments: &self.segments,
        };
        self.rule.on_code_path_finish(node, &path);
        self.rule.on_code_path_end();
    }

    /// Changes the state because of where the node sits in its parent.
    fn preprocess(&mut self, node: AstKind<'a>, parent: AstKind<'a>) {
        let id = node.node_id();
        let is_node = |expression: &Expression| is_expression(expression, id);
        let (state, segments) = self.state();
        match parent {
            AstKind::CallExpression(call)
                if call.optional
                    && call.arguments.first().is_some_and(|it| is_argument(it, id)) =>
            {
                state.make_optional_right(segments);
            }
            AstKind::StaticMemberExpression(member)
                if member.optional && member.property.node_id() == id =>
            {
                state.make_optional_right(segments);
            }
            AstKind::PrivateFieldExpression(member)
                if member.optional && member.field.node_id() == id =>
            {
                state.make_optional_right(segments);
            }
            AstKind::ComputedMemberExpression(member)
                if member.optional && is_node(&member.expression) =>
            {
                state.make_optional_right(segments);
            }
            AstKind::LogicalExpression(expression) if is_node(&expression.right) => {
                state.make_logical_right(segments);
            }
            AstKind::AssignmentExpression(expression)
                if expression.operator.is_logical() && is_node(&expression.right) =>
            {
                state.make_logical_right(segments);
            }
            AstKind::ConditionalExpression(expression) => {
                if is_node(&expression.consequent) {
                    state.make_if_consequent(segments);
                } else if is_node(&expression.alternate) {
                    state.make_if_alternate(segments);
                }
            }
            AstKind::IfStatement(statement) => {
                if statement.consequent.node_id() == id {
                    state.make_if_consequent(segments);
                } else if statement.alternate.as_ref().is_some_and(|it| it.node_id() == id) {
                    state.make_if_alternate(segments);
                }
            }
            AstKind::SwitchCase(case)
                if case.consequent.first().is_some_and(|it| it.node_id() == id) =>
            {
                state.make_switch_case_body(false, case.test.is_none(), segments);
            }
            AstKind::TryStatement(statement) => {
                if statement.handler.as_ref().is_some_and(|it| it.node_id() == id) {
                    state.make_catch_block(segments);
                } else if statement.finalizer.as_ref().is_some_and(|it| it.node_id() == id) {
                    state.make_finally_block(segments);
                }
            }
            AstKind::WhileStatement(statement) => {
                if is_node(&statement.test) {
                    state.make_while_test(is_always_true(node), segments);
                } else {
                    state.make_while_body(segments);
                }
            }
            AstKind::DoWhileStatement(statement) => {
                if is_node(&statement.test) {
                    state.make_do_while_test(is_always_true(node), segments);
                } else {
                    state.make_do_while_body(segments);
                }
            }
            AstKind::ForStatement(statement) => {
                if statement.test.as_ref().is_some_and(is_node) {
                    state.make_for_test(is_always_true(node), segments);
                } else if statement.update.as_ref().is_some_and(is_node) {
                    state.make_for_update(segments);
                } else if statement.body.node_id() == id {
                    state.make_for_body(segments);
                }
            }
            AstKind::ForInStatement(statement) => {
                if is_node(&statement.right) {
                    state.make_for_in_of_right(segments);
                } else if statement.body.node_id() == id {
                    state.make_for_in_of_body(segments);
                } else {
                    state.make_for_in_of_left(segments);
                }
            }
            AstKind::ForOfStatement(statement) => {
                if is_node(&statement.right) {
                    state.make_for_in_of_right(segments);
                } else if statement.body.node_id() == id {
                    state.make_for_in_of_body(segments);
                } else {
                    state.make_for_in_of_left(segments);
                }
            }
            _ if default_value(parent).is_some_and(is_node) => {
                state.push_fork_context(false);
                state.fork_bypass_path(segments);
                state.fork_path(segments);
            }
            _ => {}
        }
    }

    /// Whether the outer choice takes over the paths of this logical expression.
    fn is_forking_by_true_or_false(&self, node: AstKind<'a>) -> bool {
        let id = node.node_id();
        let is_node = |expression: &Expression| is_expression(expression, id);
        match self.ancestors.last() {
            Some(AstKind::ConditionalExpression(parent)) => is_node(&parent.test),
            Some(AstKind::IfStatement(parent)) => is_node(&parent.test),
            Some(AstKind::WhileStatement(parent)) => is_node(&parent.test),
            Some(AstKind::DoWhileStatement(parent)) => is_node(&parent.test),
            Some(AstKind::ForStatement(parent)) => parent.test.as_ref().is_some_and(is_node),
            Some(AstKind::LogicalExpression(_)) => true,
            Some(AstKind::AssignmentExpression(parent)) => parent.operator.is_logical(),
            _ => false,
        }
    }

    /// Label right before the statement.
    fn label(&self) -> Option<&'a str> {
        match self.ancestors.last() {
            Some(AstKind::LabeledStatement(parent)) => Some(parent.label.name.as_str()),
            _ => None,
        }
    }

    fn is_field_value(&self, node: AstKind<'a>) -> bool {
        matches!(
            self.ancestors.last(),
            Some(AstKind::PropertyDefinition(parent)) if parent
                .value
                .as_ref()
                .is_some_and(|value| is_expression(value, node.node_id()))
        )
    }

    fn process_enter(&mut self, node: AstKind<'a>) {
        if self.is_field_value(node) {
            self.start_code_path(node);
        }
        if starts_code_path(node) {
            self.start_code_path(node);
        }
        let is_forking = self.is_forking_by_true_or_false(node);
        let label = self.label();
        let parent = self.ancestors.last().copied();
        let (state, segments) = self.state();
        match node {
            AstKind::ChainExpression(_) => state.chains.push(0),
            AstKind::CallExpression(call) if call.optional => state.make_optional_node(),
            AstKind::StaticMemberExpression(member) if member.optional => {
                state.make_optional_node();
            }
            AstKind::ComputedMemberExpression(member) if member.optional => {
                state.make_optional_node();
            }
            AstKind::PrivateFieldExpression(member) if member.optional => {
                state.make_optional_node();
            }
            AstKind::LogicalExpression(expression) => {
                state.push_choice_context(ChoiceKind::of(expression.operator), is_forking);
            }
            AstKind::AssignmentExpression(expression) => {
                let kind = match expression.operator {
                    AssignmentOperator::LogicalAnd => Some(ChoiceKind::And),
                    AssignmentOperator::LogicalOr => Some(ChoiceKind::Or),
                    AssignmentOperator::LogicalNullish => Some(ChoiceKind::Coalesce),
                    _ => None,
                };
                if let Some(kind) = kind {
                    state.push_choice_context(kind, is_forking);
                }
            }
            AstKind::ConditionalExpression(_) | AstKind::IfStatement(_) => {
                state.push_choice_context(ChoiceKind::Test, false);
            }
            AstKind::SwitchStatement(statement) => {
                let has_case = statement.cases.iter().any(|case| case.test.is_some());
                state.push_switch_context(has_case, label);
            }
            AstKind::TryStatement(statement) => {
                state.push_try_context(statement.finalizer.is_some());
            }
            AstKind::SwitchCase(case) => {
                if let Some(AstKind::SwitchStatement(statement)) = parent
                    && statement.cases[0].node_id() != case.node_id()
                {
                    state.fork_path(segments);
                }
            }
            AstKind::WhileStatement(_) => state.push_loop_context(LoopKind::While, label),
            AstKind::DoWhileStatement(_) => state.push_loop_context(LoopKind::DoWhile, label),
            AstKind::ForStatement(_) => state.push_loop_context(LoopKind::For, label),
            AstKind::ForInStatement(_) | AstKind::ForOfStatement(_) => {
                state.push_loop_context(LoopKind::ForIn, label);
            }
            // A loop or `switch` takes the label too, and a `break` finds that one first
            AstKind::LabeledStatement(statement) => {
                state.push_break_context(false, Some(statement.label.name.as_str()));
            }
            _ => {}
        }
        self.forward_current_to_head();
        if let AstKind::AssignmentTargetPropertyIdentifier(_) = node {
            // ESTree has a key and a value here. Leaving the key can already split the path.
            let (state, segments) = self.state();
            state.make_first_throwable_path_in_try_or_catch_block(segments);
        }
    }

    fn process_exit(&mut self, node: AstKind<'a>) {
        let is_reference = self.is_identifier_reference(node);
        let mut forward = true;
        let (state, segments) = self.state();
        match node {
            AstKind::ChainExpression(_) => state.pop_chain_context(segments),
            AstKind::IfStatement(_)
            | AstKind::ConditionalExpression(_)
            | AstKind::LogicalExpression(_) => {
                state.pop_choice_context(segments);
            }
            AstKind::AssignmentExpression(expression) if expression.operator.is_logical() => {
                state.pop_choice_context(segments);
            }
            AstKind::SwitchStatement(_) => state.pop_switch_context(segments),
            AstKind::SwitchCase(case) => {
                if case.consequent.is_empty() {
                    state.make_switch_case_body(true, case.test.is_none(), segments);
                }
                forward = !state.fork().is_reachable(segments);
            }
            AstKind::TryStatement(_) => state.pop_try_context(segments),
            AstKind::BreakStatement(statement) => {
                self.forward_current_to_head();
                let (state, segments) = self.state();
                state.make_break(statement.label.as_ref().map(|it| it.name.as_str()), segments);
                forward = false;
            }
            AstKind::ContinueStatement(statement) => {
                self.forward_current_to_head();
                let (state, segments) = self.state();
                state.make_continue(statement.label.as_ref().map(|it| it.name.as_str()), segments);
                forward = false;
            }
            AstKind::ReturnStatement(_) => {
                self.forward_current_to_head();
                let (state, segments) = self.state();
                state.make_return(segments);
                forward = false;
            }
            AstKind::ThrowStatement(_) => {
                self.forward_current_to_head();
                let (state, segments) = self.state();
                state.make_throw(segments);
                forward = false;
            }
            _ if is_reference => {
                state.make_first_throwable_path_in_try_or_catch_block(segments);
                forward = false;
            }
            AstKind::YieldExpression(_) if state.dialect == Dialect::Eslint => {
                state.make_yield(segments);
            }
            AstKind::CallExpression(_)
            | AstKind::YieldExpression(_)
            | AstKind::ImportExpression(_)
            | AstKind::StaticMemberExpression(_)
            | AstKind::ComputedMemberExpression(_)
            | AstKind::PrivateFieldExpression(_)
            | AstKind::NewExpression(_)
            // Both hold two identifiers in ESTree
            | AstKind::ImportMeta(_)
            | AstKind::NewTarget(_) => {
                state.make_first_throwable_path_in_try_or_catch_block(segments);
            }
            AstKind::WhileStatement(_)
            | AstKind::DoWhileStatement(_)
            | AstKind::ForStatement(_)
            | AstKind::ForInStatement(_)
            | AstKind::ForOfStatement(_) => state.pop_loop_context(segments),
            AstKind::LabeledStatement(_) => {
                state.pop_break_context(segments);
            }
            _ if default_value(node).is_some() => state.pop_fork_context(segments),
            _ => {}
        }
        if forward {
            self.forward_current_to_head();
        } else {
            // `continue` closes a loop without a step forward
            self.tell_loops();
        }
    }

    fn postprocess(&mut self, node: AstKind<'a>) {
        if starts_code_path(node) {
            self.end_code_path(node);
        }
        if let AstKind::CallExpression(call) = node
            && call.optional
            && call.arguments.is_empty()
        {
            let (state, segments) = self.state();
            state.make_optional_right(segments);
        }
        if self.is_field_value(node) {
            self.end_code_path(node);
        }
    }

    /// Whether ESLint takes the node for an identifier that can throw when it runs.
    ///
    /// The original also counts parameters and property names after a dot.
    fn is_identifier_reference(&self, node: AstKind<'a>) -> bool {
        let Some(parent) = self.ancestors.last() else { return false };
        match node {
            AstKind::IdentifierReference(_) => !matches!(
                parent,
                AstKind::ArrayAssignmentTarget(_)
                    | AstKind::AssignmentTargetRest(_)
                    | AstKind::JSXOpeningElement(_)
                    | AstKind::JSXClosingElement(_)
                    | AstKind::JSXMemberExpression(_)
            ),
            // The name of a function counts too. `declare function a()` is another node type in
            // ESTree. Any other function name is in the path of that function, where no `try` is open
            AstKind::BindingIdentifier(_) => !matches!(
                parent,
                AstKind::ArrayPattern(_)
                    | AstKind::BindingRestElement(_)
                    | AstKind::CatchParameter(_)
                    | AstKind::ImportSpecifier(_)
                    | AstKind::ImportDefaultSpecifier(_)
                    | AstKind::ImportNamespaceSpecifier(_)
                    | AstKind::Class(_)
                    | AstKind::VariableDeclarator(_)
            ),
            AstKind::IdentifierName(_) => match parent {
                AstKind::ObjectProperty(property) => property.shorthand,
                AstKind::BindingProperty(property) => property.shorthand,
                // So are abstract members
                AstKind::PropertyDefinition(property) => {
                    property.r#type == PropertyDefinitionType::TSAbstractPropertyDefinition
                }
                AstKind::MethodDefinition(method) => {
                    method.r#type == MethodDefinitionType::TSAbstractMethodDefinition
                }
                AstKind::ObjectMethodProperty(_)
                | AstKind::AssignmentTargetPropertyProperty(_)
                | AstKind::ImportSpecifier(_) => false,
                _ => true,
            },
            _ => false,
        }
    }

    fn current_path<'s>(state: &'s State<'a>, segments: &'s Segments) -> CurrentPath<'s> {
        CurrentPath { current_segments: &state.current, segments }
    }
}

impl<'a, R: CodePathRule<'a>> Visit<'a> for Analyzer<'a, '_, R> {
    fn enter_node(&mut self, node: AstKind<'a>) {
        if matches!(node, AstKind::ParenthesizedExpression(_)) {
            return;
        }
        if let Some(parent) = self.ancestors.last().copied() {
            self.preprocess(node, parent);
        }
        self.process_enter(node);
        let state = self.paths.last().unwrap();
        self.rule.enter_node(node, &Self::current_path(state, &self.segments));
        self.ancestors.push(node);
    }

    fn leave_node(&mut self, node: AstKind<'a>) {
        if matches!(node, AstKind::ParenthesizedExpression(_)) {
            return;
        }
        self.ancestors.pop();
        self.process_exit(node);
        let state = self.paths.last().unwrap();
        self.rule.leave_node(node, &Self::current_path(state, &self.segments));
        self.postprocess(node);
    }
}

fn starts_code_path(node: AstKind) -> bool {
    is_function(node) || matches!(node, AstKind::Program(_) | AstKind::StaticBlock(_))
}

/// Whether the node is a literal that is always true. Everything else can end a loop.
fn is_always_true(node: AstKind) -> bool {
    match node {
        AstKind::BooleanLiteral(literal) => literal.value,
        AstKind::NumericLiteral(literal) => literal.value != 0.0,
        AstKind::BigIntLiteral(literal) => literal.value != "0",
        AstKind::RegExpLiteral(_) => true,
        AstKind::StringLiteral(literal) => !literal.value.is_empty(),
        _ => false,
    }
}

#[test]
fn test() {
    crate::eslint_parity::port_cases::test("code_path");
}
