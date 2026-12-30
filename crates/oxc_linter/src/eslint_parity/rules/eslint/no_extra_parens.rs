use std::cell::RefCell;

use lazy_regex::{Lazy, Regex, lazy_regex};
use rustc_hash::FxHashSet;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind, Comment,
    ast::{
        Argument, AssignmentTarget, ChainElement, Class, Expression, ForStatementInit,
        ForStatementLeft, MemberExpression, MethodDefinitionType, PropertyDefinitionType,
        PropertyKey,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::{Kind, Token};
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};
use oxc_syntax::operator::{AssignmentOperator, BinaryOperator, LogicalOperator};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::{
        SourceCode,
        utils::ecma_regex::{EcmaRegex, deserialize_pattern},
    },
    rule::{Rule, TupleRuleConfig},
};

/// ESLint's `DECIMAL_INTEGER_PATTERN`. Such a number needs parentheses before `.name`.
static DECIMAL_INTEGER: Lazy<Regex> = lazy_regex!(r"^(?:0|0[0-7]*[89][0-9]*|[1-9](?:_?[0-9])*)$");

#[derive(Debug, Default, Clone)]
pub struct NoExtraParens(Box<Config>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default)]
struct Config(Scope, Options);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Scope {
    /// Checks parentheses around any expression.
    #[default]
    All,
    /// Checks only parentheses around function expressions.
    Functions,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct Options {
    /// `false` allows extra parentheses around assignments in the test of a statement.
    conditional_assign: bool,
    /// `false` allows extra parentheses around assignments in `return` statements.
    return_assign: bool,
    /// `false` allows extra parentheses in nested binary expressions.
    nested_binary_expressions: bool,
    /// `false` allows extra parentheses around binary expressions that are operands of `?:`.
    ternary_operand_binary_expressions: bool,
    /// Allows extra parentheses around no, all, single-line or multi-line JSX.
    #[serde(rename = "ignoreJSX")]
    ignore_jsx: IgnoreJsx,
    /// `false` allows extra parentheses around `?:` in the body of an arrow function.
    enforce_for_arrow_conditionals: bool,
    /// `false` allows extra parentheses around sequences.
    enforce_for_sequence_expressions: bool,
    /// `false` allows extra parentheses around `new` in a member expression.
    enforce_for_new_in_member_expressions: bool,
    /// `false` allows extra parentheses around `.call()` and `.apply()` on a function expression.
    enforce_for_function_prototype_methods: bool,
    /// Allows extra parentheses after a comment that matches this regular expression.
    #[serde(deserialize_with = "deserialize_pattern")]
    #[schemars(with = "Option<String>")]
    allow_parens_after_comment_pattern: Option<EcmaRegex>,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
enum IgnoreJsx {
    #[default]
    None,
    All,
    SingleLine,
    MultiLine,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            conditional_assign: true,
            return_assign: true,
            nested_binary_expressions: true,
            ternary_operand_binary_expressions: true,
            ignore_jsx: IgnoreJsx::None,
            enforce_for_arrow_conditionals: true,
            enforce_for_sequence_expressions: true,
            enforce_for_new_in_member_expressions: true,
            enforce_for_function_prototype_methods: true,
            allow_parens_after_comment_pattern: None,
        }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows parentheses that change nothing.
    ///
    /// ### Why is this bad?
    ///
    /// Extra parentheses add noise. They also suggest that the order of evaluation needs help
    /// where it does not.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// <!-- oxfmt-ignore-start -->
    /// ```js
    /// a = (b * c);
    /// typeof (a);
    /// for (a in (b));
    /// ```
    /// <!-- oxfmt-ignore-end -->
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// (0).toString();
    /// ({}.toString.call());
    /// (function () {})();
    /// ```
    NoExtraParens,
    eslint,
    style,
    tokens,
    fix = conditional_fix,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow unnecessary parentheses.",
);

impl Rule for NoExtraParens {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<TupleRuleConfig<Config>>(value).map(|config| {
            let mut config = config.into_inner();
            // `functions` takes no options
            if config.0 == Scope::Functions {
                config.1 = Options::default();
            }
            Self(Box::new(config))
        })
    }

    fn run_once(&self, ctx: &LintContext) {
        let source_code = ctx.source_code();
        let checker = Checker {
            is_all: self.0.0 == Scope::All,
            options: &self.0.1,
            source_code: &source_code,
            ctx,
            needed: RefCell::default(),
            buffers: RefCell::default(),
        };
        for node in ctx.nodes().iter() {
            // ESTree has no node for parentheses
            if matches!(node.kind(), AstKind::ParenthesizedExpression(_)) {
                continue;
            }
            checker.leave_for_inits(node.span());
            checker.check(node);
        }
        checker.leave_for_inits(Span::empty(u32::MAX));
    }
}

/// Precedence levels that ESLint's `getPrecedence` returns.
const OF_ASSIGNMENT: i8 = 1;
const OF_LOGICAL_OR: i8 = 4;
const OF_UPDATE: i8 = 17;

/// Reports from the `init` of a `for` statement.
///
/// They wait until the whole `init` was visited, because parentheses around an `in` operator
/// can be needed there.
struct Buffer {
    init: NodeId,
    span: Span,
    in_expressions: Vec<NodeId>,
    reports: Vec<NodeId>,
}

struct Checker<'a, 'c> {
    is_all: bool,
    options: &'c Options,
    source_code: &'c SourceCode<'c>,
    ctx: &'c LintContext<'a>,
    /// Starts of tokens that may not come first in their statement. The original calls the set
    /// `tokensToIgnore`.
    needed: RefCell<FxHashSet<u32>>,
    buffers: RefCell<Vec<Buffer>>,
}

impl<'a, 'c> Checker<'a, 'c> {
    fn check(&self, node: &AstNode<'a>) {
        match node.kind() {
            AstKind::ArrayExpression(array) => {
                for element in &array.elements {
                    if let Some(element) = element.as_expression() {
                        self.check_with_precedence(element, OF_ASSIGNMENT);
                    }
                }
            }
            AstKind::ArrowFunctionExpression(function) => {
                if self.is_return_assign_exception(node) {
                    return;
                }
                if let Some(body) = function.body.as_expression() {
                    self.check_arrow_body(body);
                }
            }
            AstKind::AssignmentExpression(assignment) => {
                if let Some(left) = self.simple_target(&assignment.left)
                    && self.has_excess_parens(left)
                    && (!names_a_function(&assignment.left, assignment.operator, &assignment.right)
                        || self.is_parenthesized(left, 2))
                {
                    self.report(left);
                }
                if !self.is_return_assign_exception(node) {
                    self.check_with_precedence(&assignment.right, precedence(node.kind()));
                }
            }
            AstKind::BinaryExpression(binary) => {
                if binary.operator == BinaryOperator::In {
                    self.note_in_expression(node.id());
                }
                self.check_operands(
                    node,
                    Some(&binary.left),
                    &binary.right,
                    binary.operator == BinaryOperator::Exponential,
                );
            }
            AstKind::PrivateInExpression(binary) => {
                self.note_in_expression(node.id());
                self.check_operands(node, None, &binary.right, false);
            }
            AstKind::LogicalExpression(logical) => {
                self.check_operands(node, Some(&logical.left), &logical.right, false);
            }
            AstKind::CallExpression(call) => {
                self.check_call(node, &call.callee, &call.arguments, call.optional);
            }
            AstKind::NewExpression(new) => {
                self.check_call(node, &new.callee, &new.arguments, false);
            }
            AstKind::ConditionalExpression(conditional) => {
                if self.is_return_assign_exception(node) {
                    return;
                }
                let is_allowed = |operand: &Expression<'a>| {
                    !self.options.ternary_operand_binary_expressions
                        && is_binaryish(self.node(operand).kind())
                };
                if !is_allowed(&conditional.test)
                    && !self.is_conditional_assign_exception(&conditional.test)
                {
                    self.check_with_precedence(&conditional.test, OF_LOGICAL_OR);
                }
                for branch in [&conditional.consequent, &conditional.alternate] {
                    if !is_allowed(branch) {
                        self.check_with_precedence(branch, OF_ASSIGNMENT);
                    }
                }
            }
            AstKind::DoWhileStatement(statement) => self.check_test(&statement.test),
            AstKind::WhileStatement(statement) => self.check_test(&statement.test),
            AstKind::IfStatement(statement) => self.check_test(&statement.test),
            AstKind::ExportDefaultDeclaration(export) => {
                if let Some(expression) = export.declaration.as_expression() {
                    self.check_statement_start(expression);
                    self.check_with_precedence(expression, OF_ASSIGNMENT);
                }
            }
            AstKind::ExpressionStatement(statement) => {
                self.check_statement_start(&statement.expression);
                self.check_expression(&statement.expression);
            }
            AstKind::ForInStatement(statement) => {
                self.check_for_left(&statement.left, true);
                self.check_expression(&statement.right);
            }
            AstKind::ForOfStatement(statement) => {
                self.check_for_left(&statement.left, false);
                self.check_with_precedence(&statement.right, OF_ASSIGNMENT);
            }
            AstKind::ForStatement(statement) => {
                if let Some(test) = &statement.test {
                    self.check_test(test);
                }
                if let Some(update) = &statement.update {
                    self.check_expression(update);
                }
                if let Some(init) = &statement.init {
                    self.check_for_init(init);
                }
            }
            AstKind::ImportExpression(import) => {
                let source = self.node(&import.source);
                let count =
                    if matches!(source.kind(), AstKind::SequenceExpression(_)) { 2 } else { 1 };
                if self.rule_applies(source) && self.is_parenthesized(source, count) {
                    self.report(source);
                }
            }
            AstKind::ComputedMemberExpression(member) => {
                self.check_member(node, &member.object, member.optional, true);
                self.check_expression(&member.expression);
            }
            AstKind::StaticMemberExpression(member) => {
                self.check_member(node, &member.object, member.optional, false);
            }
            AstKind::PrivateFieldExpression(member) => {
                self.check_member(node, &member.object, member.optional, false);
            }
            AstKind::MethodDefinition(method) => {
                if method.r#type == MethodDefinitionType::MethodDefinition {
                    self.check_computed_key(&method.key);
                }
            }
            AstKind::PropertyDefinition(property) => {
                if property.r#type == PropertyDefinitionType::PropertyDefinition {
                    self.check_computed_key(&property.key);
                    if let Some(value) = &property.value {
                        self.check_with_precedence(value, OF_ASSIGNMENT);
                    }
                }
            }
            AstKind::ObjectProperty(property) => {
                self.check_computed_key(&property.key);
                self.check_with_precedence(&property.value, OF_ASSIGNMENT);
            }
            AstKind::ObjectMethodProperty(property) => self.check_computed_key(&property.key),
            AstKind::BindingProperty(property) => self.check_computed_key(&property.key),
            AstKind::AssignmentTargetPropertyProperty(property) => {
                self.check_computed_key(&property.name);
                if let Some(target) = property.binding.as_assignment_target() {
                    self.check_target(target);
                }
            }
            AstKind::AssignmentTargetPropertyIdentifier(property) => {
                if let Some(init) = &property.init {
                    self.check_with_precedence(init, OF_ASSIGNMENT);
                }
            }
            AstKind::ArrayAssignmentTarget(array) => {
                for element in &array.elements {
                    if let Some(target) = element
                        .as_assignment_target_maybe_default()
                        .and_then(|e| e.as_assignment_target())
                    {
                        self.check_target(target);
                    }
                }
            }
            AstKind::AssignmentTargetRest(rest) => self.check_target(&rest.target),
            AstKind::AssignmentTargetWithDefault(pattern) => {
                self.check_target(&pattern.binding);
                self.check_with_precedence(&pattern.init, OF_ASSIGNMENT);
            }
            // A binding name cannot stand in parentheses, so only the default value counts
            AstKind::AssignmentPattern(pattern) => {
                self.check_with_precedence(&pattern.right, OF_ASSIGNMENT);
            }
            AstKind::FormalParameter(parameter) => {
                if let Some(initializer) = &parameter.initializer {
                    self.check_with_precedence(initializer, OF_ASSIGNMENT);
                }
            }
            AstKind::ReturnStatement(statement) => {
                if self.is_return_assign_exception(node) {
                    return;
                }
                if let Some(argument) = &statement.argument {
                    let argument = self.node(argument);
                    if self.has_excess_parens_after_keyword(node, argument)
                        && !matches!(argument.kind(), AstKind::RegExpLiteral(_))
                    {
                        self.report(argument);
                    }
                }
            }
            AstKind::ThrowStatement(statement) => {
                let argument = self.node(&statement.argument);
                if self.has_excess_parens_after_keyword(node, argument) {
                    self.report(argument);
                }
            }
            AstKind::YieldExpression(expression) => {
                if let Some(argument) = &expression.argument {
                    let argument = self.node(argument);
                    if (precedence(argument.kind()) >= precedence(node.kind())
                        && self.has_excess_parens_after_keyword(node, argument))
                        || self.has_double_excess_parens(argument)
                    {
                        self.report(argument);
                    }
                }
            }
            AstKind::SequenceExpression(sequence) => {
                for expression in &sequence.expressions {
                    self.check_with_precedence(expression, precedence(node.kind()));
                }
            }
            AstKind::SwitchCase(case) => {
                if let Some(test) = &case.test {
                    self.check_expression(test);
                }
            }
            AstKind::SwitchStatement(statement) => self.check_expression(&statement.discriminant),
            AstKind::WithStatement(statement) => self.check_expression(&statement.object),
            AstKind::UnaryExpression(unary) => {
                self.check_with_precedence(&unary.argument, precedence(node.kind()));
            }
            AstKind::AwaitExpression(expression) => {
                self.check_with_precedence(&expression.argument, precedence(node.kind()));
            }
            AstKind::UpdateExpression(update) => {
                let argument = self.ctx.nodes().get_node(update.argument.node_id());
                // A postfix operator on the next line would belong to the next statement
                let is_same_line = update.prefix
                    || self.source_code.last_token(update.span).is_some_and(|operator| {
                        self.source_code.is_same_line(argument.span().end, operator.start())
                    });
                let is_extra = if is_same_line {
                    self.has_excess_parens_with_precedence(argument, precedence(node.kind()))
                } else {
                    self.has_double_excess_parens(argument)
                };
                if is_extra {
                    self.report(argument);
                }
            }
            AstKind::VariableDeclarator(declarator) => {
                if let Some(init) = &declarator.init
                    && !matches!(self.node(init).kind(), AstKind::RegExpLiteral(_))
                {
                    self.check_with_precedence(init, OF_ASSIGNMENT);
                }
            }
            AstKind::Class(class) => self.check_class(class),
            AstKind::SpreadElement(spread) => {
                self.check_with_precedence(&spread.argument, OF_ASSIGNMENT);
            }
            AstKind::TemplateLiteral(template) => {
                for expression in &template.expressions {
                    self.check_expression(expression);
                }
            }
            _ => {}
        }
    }

    // Lookups

    /// Node of an expression without the parentheses around it.
    fn node(&self, expression: &Expression<'a>) -> &'c AstNode<'a> {
        self.ctx.nodes().get_node(expression.without_parentheses().node_id())
    }

    /// Parent in ESTree, which has no node for parentheses.
    fn parent(&self, node: &AstNode<'a>) -> Option<&'c AstNode<'a>> {
        self.ctx
            .nodes()
            .ancestors(node.id())
            .find(|ancestor| !matches!(ancestor.kind(), AstKind::ParenthesizedExpression(_)))
    }

    /// Node of a target that can stand in parentheses.
    fn simple_target(&self, target: &AssignmentTarget<'a>) -> Option<&'c AstNode<'a>> {
        (matches!(target, AssignmentTarget::AssignmentTargetIdentifier(_))
            || target.is_member_expression())
        .then(|| self.ctx.nodes().get_node(target.node_id()))
    }

    fn is_single_line(&self, span: Span) -> bool {
        self.source_code.is_same_line(span.start, span.end)
    }

    /// Start of the `(` that belongs to the syntax around `node`, as in `if (node)`.
    fn parent_syntax_paren(&self, node: &AstNode<'a>) -> Option<u32> {
        let is_node =
            |expression: &Expression<'a>| expression.without_parentheses().node_id() == node.id();
        let paren_after = |offset| self.source_code.token_after_of(offset, Kind::LParen);
        let of_call =
            |callee: &Expression<'a>, type_arguments: Option<Span>, arguments: &[Argument<'a>]| {
                let [argument] = arguments else { return None };
                argument.as_expression().filter(|argument| is_node(argument))?;
                let end =
                    type_arguments.map_or(callee.without_parentheses().span().end, |span| span.end);
                paren_after(end)
            };
        let parent = self.parent(node)?;
        let is_second_token = match parent.kind() {
            AstKind::CallExpression(call) => {
                let type_arguments = call.type_arguments.as_ref().map(|arguments| arguments.span);
                return of_call(&call.callee, type_arguments, &call.arguments).map(Token::start);
            }
            AstKind::NewExpression(new) => {
                let type_arguments = new.type_arguments.as_ref().map(|arguments| arguments.span);
                return of_call(&new.callee, type_arguments, &new.arguments).map(Token::start);
            }
            AstKind::DoWhileStatement(statement) => {
                return is_node(&statement.test)
                    .then(|| paren_after(statement.body.span().end))
                    .flatten()
                    .map(Token::start);
            }
            AstKind::IfStatement(statement) => is_node(&statement.test),
            AstKind::WhileStatement(statement) => is_node(&statement.test),
            AstKind::ImportExpression(import) => is_node(&import.source),
            AstKind::SwitchStatement(statement) => is_node(&statement.discriminant),
            AstKind::WithStatement(statement) => is_node(&statement.object),
            _ => false,
        };
        let tokens = self.source_code.tokens_in(parent.span());
        tokens.get(1).filter(|_| is_second_token).map(Token::start)
    }

    /// Whether at least `times` pairs of parentheses surround the node.
    fn is_parenthesized(&self, node: &AstNode<'a>, times: usize) -> bool {
        let Span { mut start, mut end, .. } = node.span();
        let mut syntax_paren = None;
        for _ in 0..times {
            let (Some(left), Some(right)) =
                (self.source_code.token_before(start), self.source_code.token_after(end))
            else {
                return false;
            };
            if left.kind() != Kind::LParen || right.kind() != Kind::RParen {
                return false;
            }
            let syntax_paren = *syntax_paren.get_or_insert_with(|| self.parent_syntax_paren(node));
            if syntax_paren == Some(left.start()) {
                return false;
            }
            (start, end) = (left.start(), right.end());
        }
        true
    }

    fn rule_applies(&self, node: &AstNode<'a>) -> bool {
        match node.kind() {
            AstKind::JSXElement(_) | AstKind::JSXFragment(_) => {
                let is_ignored = match self.options.ignore_jsx {
                    IgnoreJsx::None => false,
                    IgnoreJsx::All => true,
                    IgnoreJsx::SingleLine => self.is_single_line(node.span()),
                    IgnoreJsx::MultiLine => !self.is_single_line(node.span()),
                };
                if self.options.ignore_jsx != IgnoreJsx::None && is_ignored {
                    return false;
                }
            }
            AstKind::SequenceExpression(_) if !self.options.enforce_for_sequence_expressions => {
                return false;
            }
            kind if !self.options.enforce_for_function_prototype_methods
                && is_function_prototype_call(kind) =>
            {
                return false;
            }
            _ => {}
        }
        self.is_all
            || matches!(node.kind(), AstKind::Function(function) if function.is_expression())
            || matches!(node.kind(), AstKind::ArrowFunctionExpression(_))
    }

    fn has_excess_parens(&self, node: &AstNode<'a>) -> bool {
        self.rule_applies(node) && self.is_parenthesized(node, 1)
    }

    fn has_double_excess_parens(&self, node: &AstNode<'a>) -> bool {
        self.rule_applies(node) && self.is_parenthesized(node, 2)
    }

    fn has_excess_parens_with_precedence(&self, node: &AstNode<'a>, limit: i8) -> bool {
        self.has_excess_parens(node)
            && (precedence(node.kind()) >= limit || self.is_parenthesized(node, 2))
    }

    /// Allows one pair of parentheses that starts on the line of a keyword like `return`.
    ///
    /// Without that pair, a line break would end the statement right after the keyword.
    fn has_excess_parens_after_keyword(&self, statement: &AstNode<'a>, node: &AstNode<'a>) -> bool {
        let is_same_line = self
            .source_code
            .first_token(statement.span())
            .is_some_and(|keyword| self.source_code.is_same_line(keyword.end(), node.span().start));
        if is_same_line {
            self.has_excess_parens(node)
        } else {
            self.has_double_excess_parens(node)
        }
    }

    // Checks

    fn check_expression(&self, expression: &Expression<'a>) {
        let node = self.node(expression);
        if self.has_excess_parens(node) {
            self.report(node);
        }
    }

    fn check_with_precedence(&self, expression: &Expression<'a>, limit: i8) {
        let node = self.node(expression);
        if self.has_excess_parens_with_precedence(node, limit) {
            self.report(node);
        }
    }

    fn check_target(&self, target: &AssignmentTarget<'a>) {
        if let Some(target) = self.simple_target(target)
            && self.has_excess_parens(target)
        {
            self.report(target);
        }
    }

    fn check_computed_key(&self, key: &PropertyKey<'a>) {
        if let Some(key) = key.as_expression() {
            self.check_with_precedence(key, OF_ASSIGNMENT);
        }
    }

    fn is_conditional_assign_exception(&self, test: &Expression<'a>) -> bool {
        !self.options.conditional_assign
            && matches!(test.without_parentheses(), Expression::AssignmentExpression(_))
    }

    fn check_test(&self, test: &Expression<'a>) {
        if !self.is_conditional_assign_exception(test) {
            self.check_expression(test);
        }
    }

    fn is_return_assign_exception(&self, node: &AstNode<'a>) -> bool {
        if self.options.return_assign {
            return false;
        }
        let is_in_return = |kind: AstKind| match kind {
            AstKind::ReturnStatement(_) => true,
            AstKind::ArrowFunctionExpression(function) => function.body.is_expression(),
            _ => false,
        };
        if !is_in_return(node.kind())
            && !self.ctx.nodes().ancestor_kinds(node.id()).any(is_in_return)
        {
            return false;
        }
        match node.kind() {
            AstKind::ReturnStatement(statement) => {
                statement.argument.as_ref().is_some_and(contains_assignment)
            }
            AstKind::ArrowFunctionExpression(function) => {
                function.body.as_expression().is_some_and(contains_assignment)
            }
            AstKind::AssignmentExpression(_) => true,
            AstKind::ConditionalExpression(conditional) => {
                is_assignment(&conditional.consequent) || is_assignment(&conditional.alternate)
            }
            _ => false,
        }
    }

    fn check_arrow_body(&self, body: &Expression<'a>) {
        let body = self.node(body);
        if matches!(body.kind(), AstKind::ConditionalExpression(_))
            && !self.options.enforce_for_arrow_conditionals
        {
            return;
        }
        // `() => ({}).a` needs its parentheses, or `{` would open a block
        if let Some(first) = self.first_token_after_parens(body.span())
            && first.kind() == Kind::LCurly
            && self
                .source_code
                .token_before(first.start())
                .is_some_and(|t| t.kind() == Kind::LParen)
        {
            self.needed.borrow_mut().insert(first.start());
        }
        if self.has_excess_parens_with_precedence(body, OF_ASSIGNMENT) {
            self.report(body);
        }
    }

    fn check_operands(
        &self,
        node: &AstNode<'a>,
        left: Option<&Expression<'a>>,
        right: &Expression<'a>,
        is_exponentiation: bool,
    ) {
        let limit = precedence(node.kind());
        let is_skipped = |operand: &AstNode<'a>| {
            !self.options.nested_binary_expressions && is_binaryish(operand.kind())
        };
        if let Some(left) = left.map(|left| self.node(left))
            && !is_skipped(left)
            && self.has_excess_parens(left)
        {
            let own = precedence(left.kind());
            // `(-a) ** b` is a syntax error without its parentheses
            let is_unary_base = is_exponentiation
                && matches!(left.kind(), AstKind::AwaitExpression(_) | AstKind::UnaryExpression(_));
            if (!is_unary_base
                && !mixes_logical_and_coalesce(left.kind(), node.kind())
                && (own > limit || (own == limit && !is_exponentiation)))
                || self.is_parenthesized(left, 2)
            {
                self.report(left);
            }
        }
        let right = self.node(right);
        if !is_skipped(right) && self.has_excess_parens(right) {
            let own = precedence(right.kind());
            if (!mixes_logical_and_coalesce(right.kind(), node.kind())
                && (own > limit || (own == limit && is_exponentiation)))
                || self.is_parenthesized(right, 2)
            {
                self.report(right);
            }
        }
    }

    fn check_call(
        &self,
        node: &AstNode<'a>,
        callee: &Expression<'a>,
        arguments: &[Argument<'a>],
        is_optional: bool,
    ) {
        let callee = self.node(callee);
        let is_new = matches!(node.kind(), AstKind::NewExpression(_));
        if self.has_excess_parens_with_precedence(callee, precedence(node.kind())) {
            let is_needed = is_iife(node.kind())
                // `(new A)()` calls the result of `new A`
                || (matches!(callee.kind(), AstKind::NewExpression(_))
                    && !self.is_new_with_parens(callee)
                    && (!is_new || self.is_new_with_parens(node)))
                // `new (a().b)()` creates an `a().b`
                || (is_new && is_member(callee.kind()) && contains_call(callee.kind()))
                // `(a?.b)()` throws if `a` is missing
                || (!is_optional && matches!(callee.kind(), AstKind::ChainExpression(_)));
            if self.has_double_excess_parens(callee) || !is_needed {
                self.report(callee);
            }
        }
        for argument in arguments {
            if let Some(argument) = argument.as_expression() {
                self.check_with_precedence(argument, OF_ASSIGNMENT);
            }
        }
    }

    /// Whether a `new` expression ends with parentheses of its own.
    fn is_new_with_parens(&self, node: &AstNode<'a>) -> bool {
        let AstKind::NewExpression(new) = node.kind() else { return false };
        if !new.arguments.is_empty() {
            return true;
        }
        let Some(last) = self.source_code.last_token(new.span) else { return false };
        last.kind() == Kind::RParen
            && self
                .source_code
                .token_before(last.start())
                .is_some_and(|token| token.kind() == Kind::LParen)
            && new.callee.without_parentheses().span().end < new.span.end
    }

    fn check_class(&self, class: &Class<'a>) {
        let Some(heritage) = &class.heritage else { return };
        let super_class = self.node(&heritage.expression);
        // Only a left-hand side expression can follow `extends` without parentheses
        let is_extra = if precedence(super_class.kind()) > OF_UPDATE {
            self.has_excess_parens(super_class)
        } else {
            self.has_double_excess_parens(super_class)
        };
        if is_extra {
            self.report(super_class);
        }
    }

    fn first_token_after_parens(&self, span: Span) -> Option<&'c Token> {
        self.source_code.tokens_in(span).iter().find(|token| token.kind() != Kind::LParen)
    }

    /// First token after `offset` that is not `)`.
    fn token_after_closing_parens(&self, offset: u32) -> Option<&'c Token> {
        let from = self.source_code.tokens().partition_point(|token| token.start() < offset);
        self.source_code.tokens()[from..].iter().find(|token| token.kind() != Kind::RParen)
    }

    /// Marks a token that would turn an expression statement into something else.
    fn check_statement_start(&self, expression: &Expression<'a>) {
        let span = self.node(expression).span();
        let is_parenthesized = self.is_parenthesized(self.node(expression), 1);
        let first = if is_parenthesized {
            self.source_code.token_before(span.start)
        } else {
            self.source_code.first_token(span)
        };
        let Some(first) = first.filter(|first| first.kind() == Kind::LParen) else { return };
        let from = self.source_code.tokens().partition_point(|token| token.start() < first.end());
        let Some(second) =
            self.source_code.tokens()[from..].iter().find(|token| token.kind() != Kind::LParen)
        else {
            return;
        };
        let is_needed = match second.kind() {
            Kind::LCurly | Kind::Function | Kind::Class => true,
            Kind::Let if self.is_let_keyword() => {
                self.token_after_closing_parens(second.end()).is_some_and(|after| {
                    after.kind() == Kind::LBrack || is_identifier_token(after.kind())
                })
            }
            Kind::Async => self
                .source_code
                .token_after(second.end())
                .is_some_and(|third| third.kind() == Kind::Function),
            _ => false,
        };
        if is_needed {
            self.needed.borrow_mut().insert(second.start());
        }
    }

    /// Whether the parser of the original calls a variable named `let` a keyword.
    ///
    /// typescript-eslint never does, and espree does since ECMAScript 2015.
    fn is_let_keyword(&self) -> bool {
        let settings = self.ctx.settings().json.as_ref();
        let ecma_version =
            settings.and_then(|json| json.get("languageOptions")?.get("ecmaVersion")?.as_u64());
        !self.ctx.source_type().is_typescript() && ecma_version.is_none_or(|version| version > 5)
    }

    fn check_for_left(&self, left: &ForStatementLeft<'a>, is_for_in: bool) {
        let Some(target) = left.as_assignment_target() else { return };
        let node = self.ctx.nodes().get_node(target.node_id());
        if let Some(first) = self.first_token_after_parens(node.span())
            && first.kind() == Kind::Let
            // `for (let of` and `for (let[` start a declaration
            && (!is_for_in
                || self
                    .token_after_closing_parens(first.end())
                    .is_some_and(|after| after.kind() == Kind::LBrack))
        {
            self.needed.borrow_mut().insert(first.start());
        }
        if self.has_excess_parens(node) {
            self.report(node);
        }
    }

    fn check_for_init(&self, init: &ForStatementInit<'a>) {
        let node = match init.as_expression() {
            Some(expression) => self.node(expression),
            None => self.ctx.nodes().get_node(init.node_id()),
        };
        if init.is_expression()
            && let Some(first) = self.first_token_after_parens(node.span())
            && first.kind() == Kind::Let
            && self
                .token_after_closing_parens(first.end())
                .is_some_and(|after| after.kind() == Kind::LBrack)
        {
            self.needed.borrow_mut().insert(first.start());
        }
        self.buffers.borrow_mut().push(Buffer {
            init: node.id(),
            span: node.span(),
            in_expressions: vec![],
            reports: vec![],
        });
        if self.has_excess_parens(node) {
            self.report(node);
        }
    }

    fn check_member(
        &self,
        node: &AstNode<'a>,
        object: &Expression<'a>,
        optional: bool,
        computed: bool,
    ) {
        let object = self.node(object);
        let is_wrap_allowed = self.is_in_new_callee(node) && contains_call(node.kind());
        let has_excess_parens = if is_wrap_allowed {
            self.has_double_excess_parens(object)
        } else {
            self.has_excess_parens(object) && !self.is_ignored_prototype_method(node)
        };
        if !has_excess_parens {
            return;
        }
        let kind = object.kind();
        let needs_parens_before_dot = match kind {
            AstKind::NumericLiteral(number) => {
                DECIMAL_INTEGER.is_match(self.source_code.text_of(number.span))
            }
            AstKind::RegExpLiteral(_) => true,
            _ => false,
        };
        // The original reports an object twice if two of these hold
        if precedence(kind) >= precedence(node.kind()) && (computed || !needs_parens_before_dot) {
            self.report(object);
        }
        if matches!(kind, AstKind::CallExpression(_)) {
            self.report(object);
        }
        if self.options.enforce_for_new_in_member_expressions && self.is_new_with_parens(object) {
            self.report(object);
        }
        if optional && matches!(kind, AstKind::ChainExpression(_)) {
            self.report(object);
        }
    }

    /// Whether the member expression is the `.call` in a call that the options ignore.
    fn is_ignored_prototype_method(&self, node: &AstNode<'a>) -> bool {
        !self.options.enforce_for_function_prototype_methods
            && self.parent(node).is_some_and(|parent| {
                is_function_prototype_call(parent.kind())
                    && matches!(parent.kind(), AstKind::CallExpression(call)
                        if call.callee.without_parentheses().node_id() == node.id())
            })
    }

    fn is_in_new_callee(&self, node: &AstNode<'a>) -> bool {
        let mut node = node;
        while is_member(node.kind()) {
            let Some(parent) = self.parent(node) else { return false };
            if let AstKind::NewExpression(new) = parent.kind()
                && new.callee.without_parentheses().node_id() == node.id()
            {
                return true;
            }
            let is_object = member_object(parent.kind())
                .is_some_and(|object| object.without_parentheses().node_id() == node.id());
            if !is_object {
                return false;
            }
            node = parent;
        }
        false
    }

    // Reports

    fn report(&self, node: &AstNode<'a>) {
        if !self.is_parenthesized(node, 2) {
            if self
                .source_code
                .first_token(node.span())
                .is_some_and(|first| self.needed.borrow().contains(&first.start()))
            {
                return;
            }
            if is_iife(node.kind()) && !self.has_parenthesized_callee(node) {
                return;
            }
            if self.follows_allowed_comment(node) {
                return;
            }
        }
        if let Some(buffer) = self.buffers.borrow_mut().last_mut() {
            buffer.reports.push(node.id());
            return;
        }
        self.finish_report(node);
    }

    /// An optional call counts as not parenthesized, because the original asks its
    /// `ChainExpression` for a `callee`.
    fn has_parenthesized_callee(&self, node: &AstNode<'a>) -> bool {
        matches!(node.kind(), AstKind::CallExpression(call)
            if self.is_parenthesized(self.node(&call.callee), 1))
    }

    fn follows_allowed_comment(&self, node: &AstNode<'a>) -> bool {
        let Some(pattern) = &self.options.allow_parens_after_comment_pattern else { return false };
        let Some(paren) = self.source_code.token_before(node.span().start) else { return false };
        let last = self.source_code.comments_before(paren.start()).last();
        let value = last.map(Comment::content_span).or_else(|| {
            // The original counts the `#!` line as a comment
            let hashbang = self.source_code.hashbang()?;
            let is_first = self.source_code.token_before(paren.start()).is_none();
            is_first.then(|| Span::new(hashbang.start + 2, hashbang.end))
        });
        value.is_some_and(|value| pattern.is_match(self.source_code.text_of(value)))
    }

    fn finish_report(&self, node: &AstNode<'a>) {
        let span = node.span();
        let (Some(left), Some(right)) =
            (self.source_code.token_before(span.start), self.source_code.token_after(span.end))
        else {
            return;
        };
        let diagnostic = OxcDiagnostic::warn("Unnecessary parentheses around expression.")
            .with_label(left.span());
        if !self.is_fixable(node) {
            self.ctx.diagnostic(diagnostic);
            return;
        }
        let inner = self.source_code.text_of(Span::new(left.end(), right.start()));
        let before = if self.requires_leading_space(left) { " " } else { "" };
        let after = if self.requires_trailing_space(span, right) { " " } else { "" };
        self.ctx.diagnostic_with_fix(diagnostic, |fixer| {
            fixer.replace(Span::new(left.start(), right.end()), format!("{before}{inner}{after}"))
        });
    }

    /// Whether the fix keeps the meaning. `("use strict")` would turn into a directive.
    fn is_fixable(&self, node: &AstNode<'a>) -> bool {
        if !matches!(node.kind(), AstKind::StringLiteral(_)) || self.is_parenthesized(node, 2) {
            return true;
        }
        let Some(statement) = self.parent(node) else { return true };
        !(matches!(statement.kind(), AstKind::ExpressionStatement(_))
            && matches!(
                self.ctx.nodes().parent_kind(statement.id()),
                AstKind::Program(_) | AstKind::FunctionBody(_) | AstKind::TSModuleBlock(_)
            ))
    }

    fn requires_leading_space(&self, left_paren: &Token) -> bool {
        let before = self.source_code.token_or_comment_before(left_paren.start());
        let after = self.source_code.token_or_comment_after(left_paren.end());
        let (Some(before), Some(after)) = (before, after) else { return false };
        before.end == left_paren.start()
            && left_paren.end() == after.start
            && !self.can_be_adjacent(before, after)
    }

    fn requires_trailing_space(&self, node: Span, right_paren: &Token) -> bool {
        let Some(after) = self.source_code.token_after(right_paren.end()) else { return false };
        let Some(before) = self.source_code.last_token(node) else { return false };
        !self.source_code.is_space_between(right_paren.end(), after.start())
            && !self.can_be_adjacent(before.span(), after.span())
    }

    /// Whether two tokens keep their meaning without a space between them.
    fn can_be_adjacent(&self, left: Span, right: Span) -> bool {
        let text = |span| self.source_code.text_of(span);
        match (self.token_type(left), self.token_type(right)) {
            (TokenType::Punctuator, TokenType::Punctuator) => !['+', '-'].iter().any(|sign| {
                text(left).trim_matches(*sign).is_empty()
                    && text(right).trim_matches(*sign).is_empty()
            }),
            (TokenType::Punctuator, right) if text(left) == "/" => {
                !matches!(right, TokenType::Block | TokenType::Line | TokenType::RegularExpression)
            }
            (TokenType::Punctuator | TokenType::StringOrTemplate | TokenType::Block, _)
            | (
                _,
                TokenType::Punctuator
                | TokenType::StringOrTemplate
                | TokenType::Block
                | TokenType::Line
                | TokenType::PrivateIdentifier,
            ) => true,
            // `a.5` stays a name and a number, `1.5` does not stay two numbers
            (left, TokenType::Numeric) => {
                left != TokenType::Numeric && text(right).starts_with('.')
            }
            _ => false,
        }
    }

    fn token_type(&self, span: Span) -> TokenType {
        let Some(token) = self.source_code.first_token(span) else {
            return if self.source_code.text_of(span).starts_with("/*") {
                TokenType::Block
            } else {
                TokenType::Line
            };
        };
        match token.kind() {
            Kind::Str
            | Kind::NoSubstitutionTemplate
            | Kind::TemplateHead
            | Kind::TemplateMiddle
            | Kind::TemplateTail => TokenType::StringOrTemplate,
            Kind::RegExp => TokenType::RegularExpression,
            Kind::PrivateIdentifier => TokenType::PrivateIdentifier,
            Kind::JSXText => TokenType::Word,
            kind if kind.is_number() => TokenType::Numeric,
            kind if kind.is_identifier_name() => TokenType::Word,
            _ => TokenType::Punctuator,
        }
    }

    // `for` statements

    fn note_in_expression(&self, node: NodeId) {
        if let Some(buffer) = self.buffers.borrow_mut().last_mut() {
            buffer.in_expressions.push(node);
        }
    }

    /// Ends the buffer of every `init` that does not hold `next`, the next node to visit.
    fn leave_for_inits(&self, next: Span) {
        while self
            .buffers
            .borrow()
            .last()
            .is_some_and(|buffer| !buffer.span.contains_inclusive(next))
        {
            let Some(mut buffer) = self.buffers.borrow_mut().pop() else { return };
            if !buffer.reports.is_empty() {
                for in_expression in &buffer.in_expressions {
                    if let Some(needed) = self.needed_parens(&buffer, *in_expression) {
                        buffer.reports.retain(|report| *report != needed);
                    }
                }
            }
            if let Some(outer) = self.buffers.borrow_mut().last_mut() {
                outer.in_expressions.append(&mut buffer.in_expressions);
                outer.reports.append(&mut buffer.reports);
                continue;
            }
            for report in buffer.reports {
                self.finish_report(self.ctx.nodes().get_node(report));
            }
        }
    }

    /// Finds the node whose parentheses keep an `in` operator from ending the `init`.
    fn needed_parens(&self, buffer: &Buffer, in_expression: NodeId) -> Option<NodeId> {
        let nodes = self.ctx.nodes();
        let mut path = vec![nodes.get_node(in_expression)];
        while let Some(last) = path.last()
            && last.id() != buffer.init
        {
            path.push(self.parent(last)?);
        }
        path.reverse();

        let mut needed = None;
        for (index, node) in path.iter().enumerate() {
            // Other syntax such as `[]` or `{}` already encloses the operator
            if path.get(index + 1).is_some_and(|child| encloses(node.kind(), child)) {
                return None;
            }
            if self.is_parenthesized(node, 1) {
                // These parentheses stay, or one of two pairs stays
                if !buffer.reports.contains(&node.id()) || self.is_parenthesized(node, 2) {
                    return None;
                }
                needed.get_or_insert(node.id());
            }
        }
        needed
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TokenType {
    Punctuator,
    StringOrTemplate,
    Numeric,
    RegularExpression,
    PrivateIdentifier,
    /// Names and keywords.
    Word,
    Block,
    Line,
}

/// ESLint's `getPrecedence`. Unknown nodes, such as `a as b`, come last.
fn precedence(kind: AstKind) -> i8 {
    match kind {
        AstKind::SequenceExpression(_) => 0,
        AstKind::AssignmentExpression(_)
        | AstKind::ArrowFunctionExpression(_)
        | AstKind::YieldExpression(_) => OF_ASSIGNMENT,
        AstKind::ConditionalExpression(_) => 3,
        AstKind::LogicalExpression(logical) => match logical.operator {
            LogicalOperator::Or | LogicalOperator::Coalesce => OF_LOGICAL_OR,
            LogicalOperator::And => 5,
        },
        AstKind::BinaryExpression(binary) => match binary.operator {
            BinaryOperator::BitwiseOR => 6,
            BinaryOperator::BitwiseXOR => 7,
            BinaryOperator::BitwiseAnd => 8,
            BinaryOperator::Equality
            | BinaryOperator::Inequality
            | BinaryOperator::StrictEquality
            | BinaryOperator::StrictInequality => 9,
            BinaryOperator::LessThan
            | BinaryOperator::LessEqualThan
            | BinaryOperator::GreaterThan
            | BinaryOperator::GreaterEqualThan
            | BinaryOperator::In
            | BinaryOperator::Instanceof => 10,
            BinaryOperator::ShiftLeft
            | BinaryOperator::ShiftRight
            | BinaryOperator::ShiftRightZeroFill => 11,
            BinaryOperator::Addition | BinaryOperator::Subtraction => 12,
            BinaryOperator::Multiplication
            | BinaryOperator::Division
            | BinaryOperator::Remainder => 13,
            BinaryOperator::Exponential => 15,
        },
        AstKind::PrivateInExpression(_) => 10,
        AstKind::UnaryExpression(_) | AstKind::AwaitExpression(_) => 16,
        AstKind::UpdateExpression(_) => OF_UPDATE,
        AstKind::CallExpression(_) | AstKind::ChainExpression(_) | AstKind::ImportExpression(_) => {
            18
        }
        AstKind::NewExpression(_) => 19,
        AstKind::TSAsExpression(_)
        | AstKind::TSSatisfiesExpression(_)
        | AstKind::TSTypeAssertion(_)
        | AstKind::TSNonNullExpression(_)
        | AstKind::TSInstantiationExpression(_) => -1,
        _ => 20,
    }
}

fn is_binaryish(kind: AstKind) -> bool {
    matches!(
        kind,
        AstKind::BinaryExpression(_)
            | AstKind::PrivateInExpression(_)
            | AstKind::LogicalExpression(_)
    )
}

/// `??` next to `&&` or `||` is a syntax error without parentheses.
fn mixes_logical_and_coalesce(a: AstKind, b: AstKind) -> bool {
    let (AstKind::LogicalExpression(a), AstKind::LogicalExpression(b)) = (a, b) else {
        return false;
    };
    (a.operator == LogicalOperator::Coalesce) != (b.operator == LogicalOperator::Coalesce)
}

fn is_assignment(expression: &Expression) -> bool {
    matches!(expression.without_parentheses(), Expression::AssignmentExpression(_))
}

fn contains_assignment(expression: &Expression) -> bool {
    match expression.without_parentheses() {
        Expression::AssignmentExpression(_) => true,
        Expression::ConditionalExpression(conditional) => {
            is_assignment(&conditional.consequent) || is_assignment(&conditional.alternate)
        }
        Expression::BinaryExpression(binary) => {
            is_assignment(&binary.left) || is_assignment(&binary.right)
        }
        Expression::LogicalExpression(logical) => {
            is_assignment(&logical.left) || is_assignment(&logical.right)
        }
        Expression::PrivateInExpression(binary) => is_assignment(&binary.right),
        _ => false,
    }
}

fn is_member(kind: AstKind) -> bool {
    member_object(kind).is_some()
}

fn member_object(kind: AstKind<'_>) -> Option<&Expression<'_>> {
    match kind {
        AstKind::ComputedMemberExpression(member) => Some(&member.object),
        AstKind::StaticMemberExpression(member) => Some(&member.object),
        AstKind::PrivateFieldExpression(member) => Some(&member.object),
        _ => None,
    }
}

/// Whether the innermost object of `a.b.c` is a call.
fn contains_call(kind: AstKind) -> bool {
    let Some(mut object) = member_object(kind).map(Expression::without_parentheses) else {
        return false;
    };
    while let Some(member) = object.as_member_expression() {
        object = member.object().without_parentheses();
    }
    matches!(object, Expression::CallExpression(_))
}

/// Whether the node calls a `function` expression, with or without `?.`.
fn is_iife(kind: AstKind) -> bool {
    let callee = match kind {
        AstKind::CallExpression(call) => &call.callee,
        AstKind::ChainExpression(chain) => match &chain.expression {
            ChainElement::CallExpression(call) => &call.callee,
            _ => return false,
        },
        _ => return false,
    };
    matches!(callee.without_parentheses(), Expression::FunctionExpression(_))
}

/// Whether the node is a call such as `function() {}.call()`.
fn is_function_prototype_call(kind: AstKind) -> bool {
    let callee = match kind {
        AstKind::CallExpression(call) => &call.callee,
        AstKind::ChainExpression(chain) => match &chain.expression {
            ChainElement::CallExpression(call) => &call.callee,
            _ => return false,
        },
        _ => return false,
    };
    let member = match callee.without_parentheses() {
        Expression::ChainExpression(chain) => chain.expression.as_member_expression(),
        callee => callee.as_member_expression(),
    };
    let Some(member) = member else { return false };
    let name = match member {
        MemberExpression::ComputedMemberExpression(member) => {
            match member.expression.without_parentheses() {
                Expression::StringLiteral(literal) => Some(literal.value),
                Expression::TemplateLiteral(literal) => literal.single_quasi(),
                _ => None,
            }
        }
        member => member.static_property_name(),
    };
    matches!(member.object().without_parentheses(), Expression::FunctionExpression(_))
        && name.is_some_and(|name| name == "call" || name == "apply")
}

/// Whether the assignment gives its name to an anonymous function or class.
///
/// `(a) = function() {}` leaves the function without a name, so the parentheses matter.
fn names_a_function(
    left: &AssignmentTarget,
    operator: AssignmentOperator,
    right: &Expression,
) -> bool {
    matches!(left, AssignmentTarget::AssignmentTargetIdentifier(_))
        && (operator == AssignmentOperator::Assign || operator.is_logical())
        && match right.without_parentheses() {
            Expression::ArrowFunctionExpression(_) => true,
            Expression::FunctionExpression(function) => function.id.is_none(),
            Expression::ClassExpression(class) => class.id.is_none(),
            _ => false,
        }
}

/// Whether the syntax of a node encloses `child`, so that an `in` operator is safe there.
fn encloses(kind: AstKind, child: &AstNode) -> bool {
    let is_child =
        |expression: &Expression| expression.without_parentheses().node_id() == child.id();
    let is_argument = |arguments: &[Argument]| {
        arguments.iter().any(|argument| match argument {
            Argument::SpreadElement(spread) => spread.node_id() == child.id(),
            argument => argument.as_expression().is_some_and(is_child),
        })
    };
    match kind {
        AstKind::ArrayExpression(_)
        | AstKind::ArrayPattern(_)
        | AstKind::ArrayAssignmentTarget(_)
        | AstKind::BlockStatement(_)
        | AstKind::FunctionBody(_)
        | AstKind::ObjectExpression(_)
        | AstKind::ObjectPattern(_)
        | AstKind::ObjectAssignmentTarget(_)
        | AstKind::TemplateLiteral(_) => true,
        AstKind::ArrowFunctionExpression(_) | AstKind::Function(_) => {
            matches!(child.kind(), AstKind::FormalParameters(_))
        }
        AstKind::CallExpression(call) => is_argument(&call.arguments),
        AstKind::NewExpression(new) => is_argument(&new.arguments),
        AstKind::ComputedMemberExpression(member) => is_child(&member.expression),
        AstKind::ConditionalExpression(conditional) => is_child(&conditional.consequent),
        _ => false,
    }
}

/// Whether the original gives the token the type `Identifier`.
fn is_identifier_token(kind: Kind) -> bool {
    // `await` is a plain name for both parsers
    (kind == Kind::Await || kind.is_identifier())
        && !matches!(
            kind,
            Kind::Let | Kind::Static | Kind::Yield | Kind::True | Kind::False | Kind::Null
        )
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoExtraParens>();
}
