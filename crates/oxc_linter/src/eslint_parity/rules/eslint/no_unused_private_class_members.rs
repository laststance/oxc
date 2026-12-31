use rustc_hash::FxHashMap;

use oxc_ast::{
    AstKind,
    ast::{
        AssignmentOperator, ClassBody, ClassElement, MethodDefinitionType, PropertyDefinitionType,
        PropertyKey,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Kind;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};

use crate::{
    context::LintContext,
    eslint_parity::utils::{automatic_semicolons::needs_preceding_semicolon, estree_nodes::parent},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoUnusedPrivateClassMembers;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports `#private` members that the class never reads.
    ///
    /// ### Why is this bad?
    ///
    /// Only the class itself can use such a member, so it is dead code.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// class Counter {
    ///   #count = 0;
    ///   reset() {
    ///     this.#count = 0;
    ///   }
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// class Counter {
    ///   #count = 0;
    ///   get count() {
    ///     return this.#count;
    ///   }
    /// }
    /// ```
    NoUnusedPrivateClassMembers,
    eslint,
    correctness,
    tokens,
    suggestion,
    version = "1.100.0",
    short_description = "Disallow unused private class members.",
);

struct Member<'a> {
    name: &'a str,
    key: Span,
    span: Span,
    is_accessor: bool,
    has_reference: bool,
    is_used: bool,
}

/// The private fields and methods that a class body declares.
fn private_members<'a>(body: &ClassBody<'a>) -> Vec<Member<'a>> {
    let mut members: Vec<Member> = vec![];
    for element in &body.body {
        let (key, span, is_accessor) = match element {
            ClassElement::PropertyDefinition(property)
                if property.r#type == PropertyDefinitionType::PropertyDefinition =>
            {
                (&property.key, property.span, false)
            }
            ClassElement::MethodDefinition(method)
                if method.r#type == MethodDefinitionType::MethodDefinition =>
            {
                (&method.key, method.span, method.kind.is_accessor())
            }
            _ => continue,
        };
        let PropertyKey::PrivateIdentifier(id) = key else { continue };
        let member = Member {
            name: id.name.as_str(),
            key: id.span,
            span,
            is_accessor,
            has_reference: false,
            is_used: false,
        };
        // Of a getter and a setter with one name, the later one counts
        match members.iter_mut().find(|other| other.name == member.name) {
            Some(other) => *other = member,
            None => members.push(member),
        }
    }
    members
}

/// Whether the place only gives the member a value, or throws away what it reads.
///
/// @param `member` - The node of `this.#name`.
fn is_write_only(member: NodeId, ctx: &LintContext) -> bool {
    let span = ctx.nodes().get_node(member).span();
    let around = parent(member, ctx);
    let is_statement =
        || matches!(parent(around.id(), ctx).kind(), AstKind::ExpressionStatement(_));
    match around.kind() {
        AstKind::AssignmentExpression(assignment) => {
            assignment.left.span() == span
                && (assignment.operator == AssignmentOperator::Assign || is_statement())
        }
        AstKind::ForInStatement(statement) => statement.left.span() == span,
        AstKind::ForOfStatement(statement) => statement.left.span() == span,
        AstKind::AssignmentTargetWithDefault(target) => target.binding.span() == span,
        AstKind::AssignmentTargetPropertyProperty(property) => property.binding.span() == span,
        AstKind::UpdateExpression(_) => is_statement(),
        AstKind::AssignmentTargetRest(_) | AstKind::ArrayAssignmentTarget(_) => true,
        _ => false,
    }
}

/// What a suggestion takes away together with the member: its comments and its line.
fn removal_range(member: Span, ctx: &LintContext) -> Option<Span> {
    let source_code = ctx.source_code();
    let line_of = |offset: u32| source_code.line_of(offset);
    let line_start = |offset: u32| source_code.line_starts()[line_of(offset)];
    let starts_on_own_line = |span: Span| {
        source_code
            .token_or_comment_before(span.start)
            .is_none_or(|before| line_of(before.end) != line_of(span.start))
    };
    let previous = source_code.token_before(member.start)?;
    let next = source_code.token_after(member.end)?;
    let shares_line = line_of(previous.end()) == line_of(member.start)
        || line_of(next.start()) == line_of(member.end);

    // Comments that stand on their own lines right above the member
    let mut leading: Option<Span> = None;
    let mut below = member;
    for comment in source_code.comments_before(member.start).iter().rev() {
        if !starts_on_own_line(comment.span)
            || line_of(below.start).saturating_sub(line_of(comment.span.end)) > 1
        {
            break;
        }
        leading = Some(comment.span);
        below = comment.span;
    }
    let leading = leading.filter(|_| !shares_line);
    let trailing = if shares_line {
        None
    } else {
        source_code
            .comments_after(member.end)
            .iter()
            .rfind(|comment| line_of(comment.span.start) == line_of(member.end))
            .map(|comment| comment.span)
    };
    let last = trailing.unwrap_or(member);
    let after = source_code.token_or_comment_after(last.end)?;
    let next_is_on_new_line = line_of(after.start) > line_of(last.end);

    let (mut start, mut end) = (member.start, last.end);
    if let Some(leading) = leading {
        (start, end) = if next_is_on_new_line {
            (line_start(leading.start), line_start(after.start))
        } else {
            (leading.start, after.start)
        };
    } else if starts_on_own_line(member) && next_is_on_new_line {
        (start, end) = (line_start(member.start), line_start(after.start));
    } else if line_of(previous.end()) == line_of(member.start) {
        start = previous.end();
    } else if line_of(after.start) == line_of(last.end) {
        end = after.start;
    }
    Some(Span::new(start, end))
}

fn report(member: &Member, ctx: &LintContext) {
    let name = member.name;
    let diagnostic =
        OxcDiagnostic::warn(format!("'#{name}' is defined but never used.")).with_label(member.key);
    // Code that writes to the member would break without it
    let removal = if member.has_reference { None } else { removal_range(member.span, ctx) };
    let Some(removal) = removal else {
        ctx.diagnostic(diagnostic);
        return;
    };
    let source_code = ctx.source_code();
    // The member before would go on with a `[` or `*` that follows
    let needs_semicolon = source_code.token_after(member.span.end).is_some_and(|next| {
        matches!(next.kind(), Kind::LBrack | Kind::Star | Kind::In | Kind::Instanceof)
    }) && needs_preceding_semicolon(member.span, ctx);
    ctx.diagnostic_with_suggestion(diagnostic, |fixer| {
        let previous = source_code.token_before(member.span.start).filter(|_| needs_semicolon);
        let fix = match previous {
            Some(previous) => {
                let kept = ctx.source_range(Span::new(previous.end(), removal.start));
                fixer.replace(Span::new(previous.end(), removal.end), format!(";{kept}"))
            }
            None => fixer.delete_range(removal),
        };
        fix.with_message(format!("Remove unused private class member '#{name}'."))
    });
}

impl Rule for NoUnusedPrivateClassMembers {
    fn run_once(&self, ctx: &LintContext) {
        let nodes = ctx.nodes();
        let mut classes: FxHashMap<NodeId, Vec<Member>> = FxHashMap::default();
        for node in nodes {
            match node.kind() {
                // Before anything inside of it, because outer nodes come first
                AstKind::ClassBody(body) => {
                    let members = private_members(body);
                    if !members.is_empty() {
                        classes.insert(node.id(), members);
                    }
                }
                AstKind::PrivateIdentifier(id) if !classes.is_empty() => {
                    let around = nodes.parent_node(node.id());
                    let declares = match around.kind() {
                        AstKind::PropertyDefinition(property) => {
                            property.r#type == PropertyDefinitionType::PropertyDefinition
                        }
                        AstKind::MethodDefinition(method) => {
                            method.r#type == MethodDefinitionType::MethodDefinition
                        }
                        _ => false,
                    };
                    if declares {
                        continue;
                    }
                    // The closest class that has the name
                    let member = nodes.ancestor_ids(node.id()).find_map(|class| {
                        let members = classes.get(&class)?;
                        let at = members.iter().position(|member| member.name == id.name)?;
                        Some((class, at))
                    });
                    let Some((class, at)) = member else { continue };
                    let is_member = matches!(around.kind(), AstKind::PrivateFieldExpression(_));
                    let is_write = is_member && is_write_only(around.id(), ctx);
                    if let Some(member) = classes.get_mut(&class).and_then(|it| it.get_mut(at)) {
                        member.has_reference = true;
                        // A getter or a setter can do more than its name says
                        member.is_used |= member.is_accessor || !is_write;
                    }
                }
                _ => {}
            }
        }
        for member in classes.values().flatten().filter(|member| !member.is_used) {
            report(member, ctx);
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUnusedPrivateClassMembers>();
}
