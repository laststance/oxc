//! `analyzeChain.ts`, finds checks that build on each other and joins them with `?.`.

use oxc_ast::{
    AstKind,
    ast::{BinaryOperator, ChainElement, Expression, IfStatement, LogicalOperator},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_parser::{Kind, Token};
use oxc_span::{GetSpan, Span};
use oxc_type_aware::checker::TypeFlags;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        ts_api_utils::union_constituents,
        type_utils::is_type_flag_set,
        typescript::{
            OperatorPrecedence, constrained_type_of, get_operator_precedence_for_node,
            needs_preceding_semicolon, unparenthesized,
        },
    },
    fixer::{RuleFix, RuleFixer},
};

use super::{
    Config, MESSAGE, SUGGESTION,
    compare_nodes::{Comparison, NodeComparer},
    has_nullish_type,
    operands::{LastOperand, NullishComparison, ValidOperand, node_of},
};

/// What the operands are part of.
#[derive(Clone, Copy)]
pub enum Place<'a> {
    Logical(Span),
    /// `if (a) { a.b(); }`, where the body is the last operand.
    If(&'a IfStatement<'a>),
}

/// The end of a chain, whose value can be anything.
#[derive(Clone, Copy)]
struct End<'a> {
    compared: &'a Expression<'a>,
    is_yoda: bool,
    node: &'a Expression<'a>,
    comparison: Option<NullishComparison>,
}

impl<'a> From<ValidOperand<'a>> for End<'a> {
    fn from(it: ValidOperand<'a>) -> Self {
        Self {
            compared: it.compared,
            is_yoda: it.is_yoda,
            node: it.node,
            comparison: Some(it.comparison),
        }
    }
}

pub struct ChainAnalyzer<'c, 'a> {
    pub place: Place<'a>,
    pub operator: LogicalOperator,
    pub options: &'c Config,
    pub comparer: &'c NodeComparer<'c, 'a>,
    pub ctx: &'c LintContext<'a>,
}

impl<'a> ChainAnalyzer<'_, 'a> {
    /// Reports every chain in the operands.
    ///
    /// @returns Whether there was one.
    pub fn analyze(&self, chain: &[ValidOperand<'a>], last: Option<LastOperand<'a>>) -> bool {
        if chain.len() + usize::from(last.is_some()) <= 1 {
            return false;
        }
        // `x !== null && x !== undefined` are two operands, but one check
        let mut groups: Vec<Vec<ValidOperand<'a>>> = vec![];
        let mut has_found = false;
        let mut report = |groups: &mut Vec<Vec<ValidOperand<'a>>>, end: Option<End<'a>>| {
            has_found |= self.report_groups(groups, end, chain.len());
            groups.clear();
        };
        let mut index = 0;
        while index < chain.len() {
            let operand = chain[index];
            let previous = groups.last().and_then(|group| group.last()).copied();
            let Some(group) = self.check_operand(chain, index) else {
                let end = previous.filter(|previous| {
                    self.compare(previous.compared, operand.compared) == Comparison::Subset
                        && self.can_end_chain(operand)
                });
                report(&mut groups, end.map(|_| operand.into()));
                index += 1;
                continue;
            };
            index += group.len();
            let comparison = previous.map_or(Comparison::Subset, |previous| {
                self.compare(previous.compared, group[group.len() - 1].compared)
            });
            match comparison {
                Comparison::Subset => groups.push(group),
                // The operand can start the next chain
                Comparison::Invalid => {
                    report(&mut groups, None);
                    groups.push(group);
                }
                // The same check again adds nothing
                Comparison::Equal => {}
            }
        }
        let previous = groups.last().and_then(|group| group.last()).copied();
        let end = previous.zip(last).and_then(|(previous, last)| self.resolve_end(previous, last));
        report(&mut groups, end);
        has_found
    }

    fn compare(&self, a: &'a Expression<'a>, b: &'a Expression<'a>) -> Comparison {
        self.comparer.compare(node_of(a), node_of(b))
    }

    /// `includesType`.
    fn has_type(&self, node: &'a Expression<'a>, flags: TypeFlags) -> bool {
        let ty = self.ctx.types().type_of(node);
        is_type_flag_set(ty, flags | TypeFlags::Any | TypeFlags::Unknown)
    }

    /// `analyzeAndChainOperand` and `analyzeOrChainOperand`.
    ///
    /// @returns The operand, with the next one if both together are one check. `None` if `?.` would
    /// give another result.
    fn check_operand(
        &self,
        chain: &[ValidOperand<'a>],
        index: usize,
    ) -> Option<Vec<ValidOperand<'a>>> {
        use NullishComparison as N;
        let operand = chain[index];
        let is_and = self.operator == LogicalOperator::And;
        let (other_check, other_value) = match (is_and, operand.comparison) {
            (true, N::Boolean | N::NotEqualNullOrUndefined)
            | (false, N::NotBoolean | N::EqualNullOrUndefined) => return Some(vec![operand]),
            (true, N::NotStrictEqualNull) => (N::NotStrictEqualUndefined, TypeFlags::Undefined),
            (true, N::NotStrictEqualUndefined) => (N::NotStrictEqualNull, TypeFlags::Null),
            (false, N::StrictEqualNull) => (N::StrictEqualUndefined, TypeFlags::Undefined),
            (false, N::StrictEqualUndefined) => (N::StrictEqualNull, TypeFlags::Null),
            _ => return None,
        };
        if let Some(next) = chain.get(index + 1)
            && next.comparison == other_check
            && self.compare(operand.compared, next.compared) == Comparison::Equal
        {
            return Some(vec![operand, *next]);
        }
        // `?.` also stops at the value that nobody checks here
        (!self.has_type(operand.compared, other_value)).then(|| vec![operand])
    }

    /// Whether the operand gives the right result for `undefined`, the value of a chain that stops.
    fn can_end_chain(&self, operand: ValidOperand<'a>) -> bool {
        let is_falsy = matches!(
            operand.comparison,
            NullishComparison::Boolean
                | NullishComparison::NotEqualNullOrUndefined
                | NullishComparison::StrictEqualNull
                | NullishComparison::NotStrictEqualUndefined
        );
        is_falsy == (self.operator == LogicalOperator::And)
    }

    /// Whether a comparison such as `a.b === 1` can end the chain, and which side is the chain.
    fn resolve_end(&self, previous: ValidOperand<'a>, last: LastOperand<'a>) -> Option<End<'a>> {
        let extends =
            |node: &'a Expression<'a>| self.compare(previous.compared, node) == Comparison::Subset;
        let is_yoda = match last.is_yoda {
            Some(is_yoda) if extends(last.compared) => is_yoda,
            Some(_) => return None,
            None => match (extends(last.compared), extends(last.value)) {
                (true, false) => false,
                (false, true) => true,
                _ => return None,
            },
        };
        let (compared, value) = if last.is_yoda.is_none() && is_yoda {
            (last.value, last.compared)
        } else {
            (last.compared, last.value)
        };
        self.is_valid_end(value, last.operator).then_some(End {
            compared,
            is_yoda,
            node: last.node,
            comparison: None,
        })
    }

    /// `isValidAndLastChainOperand` and `isValidOrLastChainOperand`.
    fn is_valid_end(&self, value: &'a Expression<'a>, operator: BinaryOperator) -> bool {
        let ty = constrained_type_of(self.ctx.types(), value);
        let is_loose = matches!(operator, BinaryOperator::Equality | BinaryOperator::Inequality);
        let is_equality =
            matches!(operator, BinaryOperator::Equality | BinaryOperator::StrictEquality);
        let nullish =
            if is_loose { TypeFlags::Undefined | TypeFlags::Null } else { TypeFlags::Undefined };
        if is_equality == (self.operator == LogicalOperator::And) {
            let maybe_undefined = TypeFlags::Any
                | TypeFlags::Unknown
                | TypeFlags::InstantiableNonPrimitive
                | TypeFlags::Void;
            !is_type_flag_set(ty, maybe_undefined | nullish)
        } else {
            union_constituents(&ty).iter().all(|part| is_type_flag_set(*part, nullish))
        }
    }

    /// `maybeReportThenReset`.
    fn report_groups(
        &self,
        groups: &mut Vec<Vec<ValidOperand<'a>>>,
        end: Option<End<'a>>,
        count: usize,
    ) -> bool {
        if end.is_none() {
            // A pair cannot end a chain as a whole, but its first check might
            while let Some(group) = groups.last_mut() {
                if group.len() > 1 {
                    group.truncate(1);
                } else if self.can_end_chain(group[0]) {
                    break;
                } else {
                    groups.pop();
                }
            }
        }
        let operands: Vec<End<'a>> =
            groups.iter().flatten().map(|operand| End::from(*operand)).collect();
        // Nothing can replace an `if` with a part of it
        let can_replace = matches!(self.place, Place::Logical(_)) || operands.len() == count;
        if groups.len() + usize::from(end.is_some()) <= 1 || !can_replace {
            return false;
        }
        let checks = if end.is_some() { &operands[..] } else { &operands[..operands.len() - 1] };
        if !self.options.require_nullish
            || checks.iter().any(|operand| has_nullish_type(operand.node, self.ctx))
        {
            self.report(&operands, end);
        }
        true
    }

    fn report(&self, operands: &[End<'a>], end: Option<End<'a>>) {
        let mut chain = operands.to_vec();
        chain.extend(end);
        let last = chain[chain.len() - 1];
        let is_suggestion = !self
            .options
            .allow_potentially_unsafe_fixes_that_modify_the_return_type_i_know_what_im_doing
            && (end.is_some() || {
                let is_comparison = match last.comparison {
                    Some(NullishComparison::NotBoolean) => self.operator == LogicalOperator::Or,
                    Some(
                        NullishComparison::EqualNullOrUndefined
                        | NullishComparison::NotEqualNullOrUndefined
                        | NullishComparison::StrictEqualUndefined
                        | NullishComparison::NotStrictEqualUndefined,
                    ) => true,
                    _ => false,
                };
                // Without `undefined` in the type before, `?.` would add it
                !is_comparison
                    && !chain.iter().any(|it| self.has_type(it.node, TypeFlags::Undefined))
            });
        let names: Vec<AstKind<'a>> = chain.iter().map(|it| node_of(it.compared)).collect();
        let (code, ranges) = optional_chain(&names, self.ctx);
        let code = self.with_comparison(last, code);
        let span = match self.place {
            Place::If(statement) => statement.span,
            Place::Logical(boundary) => self.report_span(chain[0].node, last.node, boundary),
        };
        let diagnostic = OxcDiagnostic::warn(MESSAGE).with_label(span);
        let fix = |fixer: RuleFixer<'_, 'a>| match self.place {
            Place::If(statement) => {
                let code = if_replacement(statement.span, &code, &ranges, self.ctx);
                fixer.replace(statement.span, code)
            }
            Place::Logical(boundary) => self.replace_logical(span, boundary, code, fixer),
        };
        if is_suggestion {
            self.ctx.diagnostic_with_suggestion(diagnostic, |fixer| {
                fix(fixer).with_message(SUGGESTION)
            });
        } else {
            self.ctx.diagnostic_with_fix(diagnostic, fix);
        }
    }

    /// Adds what the last operand does with the value, as in `!a?.b` or `a?.b !== 1`.
    fn with_comparison(&self, last: End<'a>, chain: String) -> String {
        let Expression::BinaryExpression(it) = last.node else {
            return if last.comparison == Some(NullishComparison::NotBoolean) {
                format!("!{chain}")
            } else {
                chain
            };
        };
        let (left, right) = (unparenthesized(&it.left), unparenthesized(&it.right));
        // The chain is the operand of `typeof` then
        let with_unary = |side: &Expression<'a>| match side {
            Expression::UnaryExpression(it) => format!("{} {chain}", it.operator.as_str()),
            _ => chain.clone(),
        };
        let text = |side: &Expression<'a>| self.ctx.source_range(side.span()).to_string();
        let (left, right) = if last.is_yoda {
            (text(left), with_unary(right))
        } else {
            (with_unary(left), text(right))
        };
        format!("{left} {} {right}", it.operator.as_str())
    }

    /// `getReportRange`, from the first to the last operand with the parentheses around them.
    fn report_span(&self, first: &Expression<'a>, last: &Expression<'a>, boundary: Span) -> Span {
        let source = self.ctx.source_code();
        let (mut start, mut end) = (first.span().start, last.span().end);
        while start > boundary.start
            && let Some(token) = source.token_before(start)
            && token.kind() == Kind::LParen
            && token.start() >= boundary.start
        {
            start = token.start();
        }
        while end < boundary.end
            && let Some(token) = source.token_after(end)
            && token.kind() == Kind::RParen
            && token.end() <= boundary.end
        {
            end = token.end();
        }
        Span::new(start, end)
    }

    /// Replaces the operands. In `a && (a.b && c)` only one half of the parentheses goes away with
    /// them, so the other half needs a partner.
    fn replace_logical(
        &self,
        span: Span,
        boundary: Span,
        mut code: String,
        fixer: RuleFixer<'_, 'a>,
    ) -> RuleFix {
        let is_replaced = |token: &Token| token.start() >= span.start && token.end() <= span.end;
        let mut open: Vec<&Token> = vec![];
        let mut dangling: Vec<Span> = vec![];
        for token in self.ctx.source_code().tokens_in(boundary) {
            match token.kind() {
                Kind::LParen => open.push(token),
                Kind::RParen => {
                    let Some(partner) = open.pop() else { continue };
                    match (is_replaced(partner), is_replaced(token)) {
                        (true, false) => dangling.push(Span::new(token.start(), token.end())),
                        (false, true) => code.push(')'),
                        _ => {}
                    }
                }
                _ => {}
            }
        }
        let fixer = fixer.for_multifix();
        let mut fix = fixer.new_fix_with_capacity(dangling.len() + 1);
        fix.push(fixer.replace(span, code));
        for parenthesis in dangling {
            fix.push(fixer.delete_range(parenthesis));
        }
        fix.with_message(SUGGESTION)
    }
}

/// `getIfStatementReplacement`. Comments that are not in the new code go in front of it.
fn if_replacement(statement: Span, chain: &str, ranges: &[Span], ctx: &LintContext<'_>) -> String {
    let mut code = String::new();
    for comment in ctx.source_code().comments_in(statement) {
        if !ranges.iter().any(|range| range.contains_inclusive(comment.span)) {
            code.push_str(ctx.source_range(comment.span));
            code.push('\n');
        }
    }
    if chain.starts_with('(') && needs_preceding_semicolon(statement, ctx) {
        code.push(';');
    }
    code.push_str(chain);
    code.push(';');
    code
}

/// One link of a chain, such as `.b` or `(1)`.
struct Part {
    is_non_null: bool,
    is_optional: bool,
    needs_dot: bool,
    needs_parentheses: bool,
    text: String,
    /// Where the text comes from.
    ranges: Vec<Span>,
}

/// `getOptionalChain`, joins nodes that each extend the one before.
///
/// Every node adds the links that the ones before do not have. The first new link gets `?.`, since
/// the code checked the value in front of it.
///
/// @returns The code, and the ranges it is copied from.
pub fn optional_chain<'a>(nodes: &[AstKind<'a>], ctx: &LintContext<'a>) -> (String, Vec<Span>) {
    let mut parts: Vec<Part> = vec![];
    for node in nodes {
        let mut next = vec![];
        flatten(*node, &mut next, ctx);
        let known = parts.len().min(next.len());
        let mut added = next.split_off(known);
        if known > 0
            && let Some(first) = added.first_mut()
        {
            first.is_optional = true;
        }
        parts.extend(added);
    }
    let mut code = String::new();
    for part in &parts {
        if part.is_optional {
            code.push_str("?.");
        } else {
            if part.is_non_null {
                code.push('!');
            }
            if part.needs_dot {
                code.push('.');
            }
        }
        if part.needs_parentheses {
            code.push('(');
            code.push_str(&part.text);
            code.push(')');
        } else {
            code.push_str(&part.text);
        }
    }
    (code, parts.into_iter().flat_map(|part| part.ranges).collect())
}

/// `flattenChainExpression`.
fn flatten<'a>(node: AstKind<'a>, parts: &mut Vec<Part>, ctx: &LintContext<'a>) {
    let text = |span: Span| ctx.source_range(span).to_string();
    let mut add_object = |object: &'a Expression<'a>| {
        let object = unparenthesized(object);
        flatten(AstKind::from_expression(object), parts, ctx);
        matches!(object, Expression::TSNonNullExpression(_))
    };
    let part = match node {
        AstKind::ChainExpression(it) => {
            let element = match &it.expression {
                ChainElement::CallExpression(it) => AstKind::CallExpression(it),
                ChainElement::TSNonNullExpression(it) => AstKind::TSNonNullExpression(it),
                ChainElement::ComputedMemberExpression(it) => AstKind::ComputedMemberExpression(it),
                ChainElement::StaticMemberExpression(it) => AstKind::StaticMemberExpression(it),
                ChainElement::PrivateFieldExpression(it) => AstKind::PrivateFieldExpression(it),
            };
            flatten(element, parts, ctx);
            return;
        }
        AstKind::TSNonNullExpression(it) => {
            add_object(&it.expression);
            return;
        }
        AstKind::CallExpression(it) => {
            let is_non_null = add_object(&it.callee);
            let types = it.type_arguments.as_ref().map(|it| it.span);
            let before = types.unwrap_or_else(|| unparenthesized(&it.callee).span()).end;
            let start =
                ctx.source_code().token_after_of(before, Kind::LParen).map_or(before, Token::start);
            let arguments = Span::new(start, it.span.end);
            Part {
                is_non_null,
                is_optional: it.optional,
                needs_dot: false,
                needs_parentheses: false,
                text: types.map_or_else(String::new, text) + &text(arguments),
                ranges: types.into_iter().chain([arguments]).collect(),
            }
        }
        AstKind::ComputedMemberExpression(it) => {
            let property = unparenthesized(&it.expression).span();
            Part {
                is_non_null: add_object(&it.object),
                is_optional: it.optional,
                needs_dot: false,
                needs_parentheses: false,
                text: format!("[{}]", text(property)),
                ranges: vec![property],
            }
        }
        AstKind::StaticMemberExpression(it) => Part {
            is_non_null: add_object(&it.object),
            is_optional: it.optional,
            needs_dot: true,
            needs_parentheses: false,
            text: it.property.name.to_string(),
            ranges: vec![it.property.span],
        },
        AstKind::PrivateFieldExpression(it) => Part {
            is_non_null: add_object(&it.object),
            is_optional: it.optional,
            needs_dot: true,
            needs_parentheses: false,
            text: text(it.field.span),
            ranges: vec![it.field.span],
        },
        node => {
            let precedence = get_operator_precedence_for_node(node);
            Part {
                is_non_null: false,
                is_optional: false,
                needs_dot: false,
                needs_parentheses: precedence != OperatorPrecedence::Invalid
                    && precedence < OperatorPrecedence::Member,
                text: text(node.span()),
                ranges: vec![node.span()],
            }
        }
    };
    parts.push(part);
}
