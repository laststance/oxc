use oxc_allocator::Allocator;
use oxc_ast::{
    AstKind,
    ast::{Argument, Expression},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_regular_expression::{
    LiteralParser, Options,
    ast::{Disjunction, LookAroundAssertionKind, Pattern, Term},
};
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        js_text::units,
        reference_tracker::{TraceMap, global_references},
        regexpp::{LATEST_ECMA_VERSION, Mode, parse_pattern},
        static_value::{static_value, to_string},
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoUselessBackreference;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports a backreference such as `\1` that can only match the empty text.
    ///
    /// ### Why is this bad?
    ///
    /// JavaScript skips a backreference to a group that did not match yet. The pattern then accepts
    /// more than its author expects.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// /\1(a)/;
    /// /(a)|\1b/;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// /(a)\1/;
    /// /(?<quote>["']).*\k<quote>/;
    /// ```
    NoUselessBackreference,
    eslint,
    correctness,
    version = "1.100.0",
    short_description = "Disallow useless backreferences in regular expressions.",
);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PartKind {
    Pattern,
    Alternative,
    Lookahead {
        is_negative: bool,
    },
    Lookbehind {
        is_negative: bool,
    },
    /// Any group, or a quantifier.
    Other,
}

/// A part of the pattern that holds other parts.
#[derive(Debug, Clone, Copy)]
struct Part {
    kind: PartKind,
    parent: Option<usize>,
}

struct Group<'p> {
    name: Option<&'p str>,
    span: Span,
    part: usize,
}

enum Target<'p> {
    Number(u32),
    Name(&'p str),
}

struct Backreference<'p> {
    target: Target<'p>,
    span: Span,
    parent: usize,
}

/// Groups and backreferences of a pattern, with what lies around them.
#[derive(Default)]
struct GroupTree<'p> {
    parts: Vec<Part>,
    groups: Vec<Group<'p>>,
    references: Vec<Backreference<'p>>,
}

impl<'p> GroupTree<'p> {
    fn new(pattern: &'p Pattern<'_>) -> Self {
        let mut tree = Self::default();
        tree.add_holder(PartKind::Pattern, None, &pattern.body);
        tree
    }

    fn add(&mut self, kind: PartKind, parent: Option<usize>) -> usize {
        self.parts.push(Part { kind, parent });
        self.parts.len() - 1
    }

    /// Adds a part with alternatives, and everything in it.
    fn add_holder(
        &mut self,
        kind: PartKind,
        parent: Option<usize>,
        body: &'p Disjunction<'_>,
    ) -> usize {
        let holder = self.add(kind, parent);
        self.add_alternatives(holder, body);
        holder
    }

    fn add_alternatives(&mut self, holder: usize, body: &'p Disjunction<'_>) {
        for alternative in &body.body {
            let part = self.add(PartKind::Alternative, Some(holder));
            for term in &alternative.body {
                self.add_term(term, part);
            }
        }
    }

    fn add_term(&mut self, term: &'p Term<'_>, parent: usize) {
        match term {
            Term::LookAroundAssertion(assertion) => {
                let kind = match assertion.kind {
                    LookAroundAssertionKind::Lookahead => {
                        PartKind::Lookahead { is_negative: false }
                    }
                    LookAroundAssertionKind::NegativeLookahead => {
                        PartKind::Lookahead { is_negative: true }
                    }
                    LookAroundAssertionKind::Lookbehind => {
                        PartKind::Lookbehind { is_negative: false }
                    }
                    LookAroundAssertionKind::NegativeLookbehind => {
                        PartKind::Lookbehind { is_negative: true }
                    }
                };
                self.add_holder(kind, Some(parent), &assertion.body);
            }
            Term::Quantifier(quantifier) => {
                let part = self.add(PartKind::Other, Some(parent));
                self.add_term(&quantifier.body, part);
            }
            Term::CapturingGroup(group) => {
                let part = self.add(PartKind::Other, Some(parent));
                let name = group.name.as_ref().map(oxc_str::Str::as_str);
                // Before its inner groups, because that is how JavaScript counts
                self.groups.push(Group { name, span: group.span, part });
                self.add_alternatives(part, &group.body);
            }
            Term::IgnoreGroup(group) => {
                self.add_holder(PartKind::Other, Some(parent), &group.body);
            }
            Term::IndexedReference(reference) => self.references.push(Backreference {
                target: Target::Number(reference.index),
                span: reference.span,
                parent,
            }),
            Term::NamedReference(reference) => self.references.push(Backreference {
                target: Target::Name(reference.name.as_str()),
                span: reference.span,
                parent,
            }),
            _ => {}
        }
    }

    /// A part and everything around it, the pattern last.
    fn path(&self, part: usize) -> Vec<usize> {
        std::iter::successors(Some(part), |part| self.parts[*part].parent).collect()
    }

    /// Why the reference never sees text from the group.
    fn problem(&self, reference: &Backreference, group: &Group) -> Option<Problem> {
        let reference_path = self.path(reference.parent);
        if reference_path.contains(&group.part) {
            return Some(Problem::Nested);
        }
        let group_path = self.path(group.part);
        let common = group_path
            .iter()
            .rev()
            .zip(reference_path.iter().rev())
            .take_while(|(group, reference)| group == reference)
            .count();
        let (cut, common) = group_path.split_at(group_path.len() - common);
        let kind = |part: &usize| self.parts[*part].kind;
        // Text inside of a lookbehind is matched from right to left
        let is_backward = common.iter().map(kind).find_map(|kind| match kind {
            PartKind::Lookahead { .. } => Some(false),
            PartKind::Lookbehind { .. } => Some(true),
            _ => None,
        }) == Some(true);
        if cut.last().map(kind) == Some(PartKind::Alternative) {
            Some(Problem::Disjunctive)
        } else if !is_backward && reference.span.end <= group.span.start {
            Some(Problem::Forward)
        } else if is_backward && group.span.end <= reference.span.start {
            Some(Problem::Backward)
        } else if cut.iter().map(kind).any(|kind| {
            matches!(
                kind,
                PartKind::Lookahead { is_negative: true }
                    | PartKind::Lookbehind { is_negative: true }
            )
        }) {
            Some(Problem::IntoNegativeLookaround)
        } else {
            None
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Problem {
    Nested,
    Forward,
    Backward,
    Disjunctive,
    IntoNegativeLookaround,
}

impl Problem {
    fn reason(self) -> &'static str {
        match self {
            Self::Nested => "from within that group",
            Self::Forward => "which appears later in the pattern",
            Self::Backward => "which appears before in the same lookbehind",
            Self::Disjunctive => "which is in another alternative",
            Self::IntoNegativeLookaround => "which is in a negative lookaround",
        }
    }
}

/// Reports the useless backreferences of one pattern.
///
/// @param `source` - The text that the spans in the pattern belong to.
/// @param `reported` - The literal or the call that creates the pattern.
fn check_pattern(pattern: &Pattern, source: &str, reported: Span, ctx: &LintContext) {
    let tree = GroupTree::new(pattern);
    for reference in &tree.references {
        // Several groups can share a name, in alternatives that exclude each other
        let groups =
            tree.groups.iter().enumerate().filter(|(index, group)| match reference.target {
                Target::Number(number) => *index + 1 == number as usize,
                Target::Name(name) => group.name == Some(name),
            });
        let problems: Option<Vec<(Problem, &Group)>> = groups
            .map(|(_, group)| tree.problem(reference, group).map(|problem| (problem, group)))
            .collect();
        let Some(mut problems) = problems else { continue };
        // A group in the same alternative tells more than one in another
        if problems.iter().any(|(problem, _)| *problem != Problem::Disjunctive) {
            problems.retain(|(problem, _)| *problem != Problem::Disjunctive);
        }
        let Some((problem, group)) = problems.first() else { continue };
        let other_groups = match problems.len() - 1 {
            0 => String::new(),
            1 => " and another group".to_string(),
            count => format!(" and other {count} groups"),
        };
        ctx.diagnostic(
            OxcDiagnostic::warn(format!(
                "Backreference '{}' will be ignored. It references group '{}'{other_groups} {}.",
                reference.span.source_text(source),
                group.span.source_text(source),
                problem.reason()
            ))
            .with_label(reported),
        );
    }
}

/// `getStringIfConstant` for an argument of `RegExp()`.
fn constant_argument<'a>(
    argument: Option<&'a Argument<'a>>,
    ctx: &LintContext<'a>,
) -> Option<String> {
    let expression: &Expression = argument?.as_expression()?;
    static_value(expression, ctx).and_then(|value| to_string(&value))
}

impl Rule for NoUselessBackreference {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        if let AstKind::RegExpLiteral(literal) = node.kind()
            && let Some(pattern) = &literal.regex.pattern.pattern
        {
            check_pattern(pattern, ctx.source_text(), literal.span, ctx);
        }
    }

    fn run_once(&self, ctx: &LintContext) {
        for reference in global_references(ctx, &[("RegExp", TraceMap::CALL_OR_CONSTRUCT)]) {
            let node = ctx.nodes().get_node(reference.node);
            let arguments = match node.kind() {
                AstKind::CallExpression(call) => &call.arguments,
                AstKind::NewExpression(new) => &new.arguments,
                _ => continue,
            };
            let Some(pattern) = constant_argument(arguments.first(), ctx) else { continue };
            // Only a backslash can start a backreference
            if !pattern.contains('\\') {
                continue;
            }
            let flags = constant_argument(arguments.get(1), ctx).unwrap_or_default();
            let mode = Mode::of(&flags);
            // Invalid patterns are not the business of this rule
            if parse_pattern(&units(&pattern), mode, LATEST_ECMA_VERSION).is_err() {
                continue;
            }
            // Other flags do not change how the pattern is read
            let flags = match mode {
                Mode { unicode: true, .. } => Some("u"),
                Mode { unicode_sets: true, .. } => Some("v"),
                _ => None,
            };
            let allocator = Allocator::default();
            // `regexpp` tells which patterns are valid, and Oxc's parser gives the groups
            if let Ok(parsed) =
                LiteralParser::new(&allocator, &pattern, flags, Options::default()).parse()
            {
                check_pattern(&parsed, &pattern, node.span(), ctx);
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUselessBackreference>();
}
