use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use oxc_ast::{
    AstKind,
    ast::{BinaryExpression, BinaryOperator, CallExpression, Expression},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Token;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        static_value::{Value, static_node_value},
        type_utils::get_type_name,
        typescript::{
            Anchor, argument_node, get_static_member_access_value_of, is_same_tokens,
            is_simple_receiver, member_object, plain_regex_text, skip_chain_expression,
            unparenthesized,
        },
    },
    fixer::RuleFix,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct PreferStringStartsEndsWith(Config);

#[derive(Debug, Default, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Config {
    /// Whether code may compare the first or last character, as in `text[0] === 'a'`.
    allow_single_element_equality: SingleElement,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum SingleElement {
    Always,
    #[default]
    Never,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires `startsWith` and `endsWith` instead of other ways to look at the start or end of a
    /// text.
    ///
    /// ### Why is this bad?
    ///
    /// The other ways need a number for the length of the text, and a wrong number is easy to miss.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// declare const text: string;
    /// text.indexOf('foo') === 0;
    /// text.slice(-3) === 'bar';
    /// /^foo/.test(text);
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// declare const text: string;
    /// text.startsWith('foo');
    /// text.endsWith('bar');
    /// ```
    PreferStringStartsEndsWith,
    typescript,
    style,
    fix,
    tokens,
    types,
    config = Config,
    version = "1.100.0",
    short_description = "Enforce using `String#startsWith` and `String#endsWith` over other equivalent methods of checking substrings.",
);

impl Rule for PreferStringStartsEndsWith {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::error::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn to_configuration(&self) -> Option<Result<serde_json::Value, serde_json::Error>> {
        Some(serde_json::to_value(&self.0))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            AstKind::BinaryExpression(comparison) => self.check_comparison(comparison, ctx),
            AstKind::CallExpression(call) => check_test(call, ctx),
            _ => {}
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Place {
    Start,
    End,
}

impl Place {
    fn method(self) -> &'static str {
        match self {
            Self::Start => "startsWith",
            Self::End => "endsWith",
        }
    }

    fn message(self) -> &'static str {
        match self {
            Self::Start => "Use 'String#startsWith' method instead.",
            Self::End => "Use the 'String#endsWith' method instead.",
        }
    }
}

/// The member expression on the left of a comparison, such as `text.slice` in `text.slice(1) === a`.
struct Access<'a, 'c> {
    comparison: &'a BinaryExpression<'a>,
    object: AstKind<'a>,
    /// The whole member expression.
    span: Span,
    is_optional: bool,
    ctx: &'c LintContext<'a>,
}

impl PreferStringStartsEndsWith {
    fn check_comparison<'a>(&self, comparison: &'a BinaryExpression<'a>, ctx: &LintContext<'a>) {
        let left = skip_chain_expression(&comparison.left);
        let (member, call) = match left {
            AstKind::ComputedMemberExpression(_) => (left, None),
            AstKind::CallExpression(call) => {
                (AstKind::from_expression(unparenthesized(&call.callee)), Some(call))
            }
            _ => return,
        };
        let (object, is_optional, method) = match member {
            AstKind::StaticMemberExpression(it) => {
                (&it.object, it.optional, Some(it.property.name.as_str()))
            }
            AstKind::ComputedMemberExpression(it) => (&it.object, it.optional, None),
            _ => return,
        };
        let object = AstKind::from_expression(unparenthesized(object));
        let access = Access { comparison, object, span: member.span(), is_optional, ctx };
        let Some(call) = call else {
            if let AstKind::ComputedMemberExpression(it) = member {
                self.check_character(
                    &access,
                    AstKind::from_expression(unparenthesized(&it.expression)),
                );
            }
            return;
        };
        let arguments: Vec<AstKind<'a>> = call.arguments.iter().map(argument_node).collect();
        match (method, arguments.as_slice()) {
            (Some("charAt"), [index]) => self.check_character(&access, *index),
            (Some("indexOf"), [_]) => access.check_index_of(call),
            (Some("lastIndexOf"), [text]) => access.check_last_index_of(call, *text),
            (Some("match"), [regex]) => access.check_match(call, *regex),
            _ => {
                let method = get_static_member_access_value_of(member, ctx);
                if matches!(method.as_deref(), Some("slice" | "substring")) {
                    let is_slice = match member {
                        AstKind::StaticMemberExpression(it) => it.property.name == "slice",
                        AstKind::ComputedMemberExpression(it) => {
                            matches!(unparenthesized(&it.expression), Expression::Identifier(it) if it.name == "slice")
                        }
                        _ => false,
                    };
                    access.check_slice(&arguments, is_slice);
                }
            }
        }
    }

    /// Checks `text[0] === 'a'` and `text.charAt(0) === 'a'`.
    fn check_character<'a>(&self, access: &Access<'a, '_>, index: AstKind<'a>) {
        if !access.is_equality() || !access.is_string() {
            return;
        }
        let place = if access.is_last_index(index) {
            Place::End
        } else if access.is_number(index, 0.0) {
            Place::Start
        } else {
            return;
        };
        if self.0.allow_single_element_equality == SingleElement::Always {
            return;
        }
        // Another length would never be equal to one character
        let is_character = matches!(access.value(access.right()),
            Some(Value::String(text)) if text.encode_utf16().count() == 1);
        access.report(place, is_character.then(|| access.fix_with_right(place)));
    }
}

/// Parts of a fix, as places and their new code.
type Changes = Vec<(Span, String)>;

impl<'a> Access<'a, '_> {
    fn right(&self) -> AstKind<'a> {
        AstKind::from_expression(unparenthesized(&self.comparison.right))
    }

    fn value(&self, node: AstKind<'a>) -> Option<Value> {
        static_node_value(node, self.ctx)
    }

    fn is_number(&self, node: AstKind<'a>, expected: f64) -> bool {
        self.value(node).is_some_and(|value| value.is_strictly_equal(&Value::Number(expected)))
    }

    fn is_equality(&self) -> bool {
        self.comparison.operator.is_equality()
    }

    fn is_negative(&self) -> bool {
        matches!(
            self.comparison.operator,
            BinaryOperator::Inequality | BinaryOperator::StrictInequality
        )
    }

    fn is_string(&self) -> bool {
        let types = self.ctx.types();
        let ty = types.type_at(self.object);
        get_type_name(&mut types.checker(), ty) == "string"
    }

    /// Whether the node is the length of `text`, or the same number.
    fn is_length_of(&self, node: AstKind<'a>, text: AstKind<'a>) -> bool {
        let object = match node {
            AstKind::StaticMemberExpression(it) => {
                (it.property.name == "length").then_some(&it.object)
            }
            AstKind::ComputedMemberExpression(it) => {
                let key = AstKind::from_expression(unparenthesized(&it.expression));
                matches!(self.value(key), Some(Value::String(name)) if name == "length")
                    .then_some(&it.object)
            }
            AstKind::PrivateFieldExpression(_) => None,
            _ => {
                let Some(Value::String(text)) = self.value(text) else { return false };
                let length = u32::try_from(text.encode_utf16().count()).unwrap_or(u32::MAX);
                return self
                    .value(node)
                    .is_some_and(|it| it.is_strictly_equal(&Value::Number(f64::from(length))));
            }
        };
        object.is_some_and(|object| {
            is_same_tokens(unparenthesized(object).span(), text.span(), self.ctx)
        })
    }

    /// The two sides of `a - b`.
    fn subtraction(node: AstKind<'a>) -> Option<(AstKind<'a>, AstKind<'a>)> {
        match node {
            AstKind::BinaryExpression(it) if it.operator == BinaryOperator::Subtraction => Some((
                AstKind::from_expression(unparenthesized(&it.left)),
                AstKind::from_expression(unparenthesized(&it.right)),
            )),
            _ => None,
        }
    }

    /// `a` in `-a`.
    fn negated(node: AstKind<'a>) -> Option<AstKind<'a>> {
        match node {
            AstKind::UnaryExpression(it)
                if it.operator == oxc_ast::ast::UnaryOperator::UnaryNegation =>
            {
                Some(AstKind::from_expression(unparenthesized(&it.argument)))
            }
            _ => None,
        }
    }

    /// `text.length - 1`.
    fn is_last_index(&self, index: AstKind<'a>) -> bool {
        Self::subtraction(index).is_some_and(|(length, one)| {
            self.is_length_of(length, self.object) && self.is_number(one, 1.0)
        })
    }

    /// `text.length - part.length`.
    fn is_length_before_end(&self, index: AstKind<'a>, part: AstKind<'a>) -> bool {
        Self::subtraction(index).is_some_and(|(length, part_length)| {
            self.is_length_of(length, self.object) && self.is_length_of(part_length, part)
        })
    }

    /// `-part.length`.
    fn is_negative_length(&self, index: AstKind<'a>, part: AstKind<'a>) -> bool {
        Self::negated(index).is_some_and(|length| self.is_length_of(length, part))
    }

    /// Checks `text.indexOf('a') === 0`.
    fn check_index_of(&self, call: &CallExpression<'a>) {
        if self.is_equality() && self.is_number(self.right(), 0.0) && self.is_string() {
            self.report(Place::Start, Some(self.fix_with_argument(call, Place::Start)));
        }
    }

    /// Checks `text.lastIndexOf('a') === text.length - 1`.
    fn check_last_index_of(&self, call: &CallExpression<'a>, part: AstKind<'a>) {
        if self.is_equality() && self.is_length_before_end(self.right(), part) && self.is_string() {
            self.report(Place::End, Some(self.fix_with_argument(call, Place::End)));
        }
    }

    /// Checks `text.match(/^a/) === null`. The original takes any operator here.
    fn check_match(&self, call: &CallExpression<'a>, regex: AstKind<'a>) {
        if !matches!(self.value(self.right()), Some(Value::Null | Value::Undefined))
            || !self.is_string()
        {
            return;
        }
        let Some((place, text)) = parse_regex(regex, self.ctx) else { return };
        let mut changes: Changes = vec![];
        if !self.is_negative() {
            changes.push((Span::empty(self.comparison.span.start), "!".to_string()));
        }
        changes.push((self.property(), self.method_access(place)));
        changes.push((regex.span(), json_text(&text)));
        changes.push((Span::new(call.span.end, self.comparison.span.end), String::new()));
        report(place, call.span, Some(changes), self.ctx);
    }

    /// Checks `text.slice(0, 3) === 'foo'` and the like.
    fn check_slice(&self, arguments: &[AstKind<'a>], is_slice: bool) {
        if !self.is_equality() || !self.is_string() {
            return;
        }
        let part = self.right();
        let is_before_end = |index: AstKind<'a>| {
            self.is_negative_length(index, part) || self.is_length_before_end(index, part)
        };
        let place = match arguments {
            [start] if is_before_end(*start) => Place::End,
            [start, end] if self.is_number(*start, 0.0) && self.is_length_of(*end, part) => {
                Place::Start
            }
            [start, end]
                if (self.is_length_of(*end, self.object) || self.is_number(*end, 0.0))
                    && is_before_end(*start) =>
            {
                Place::End
            }
            _ => return,
        };
        // `==` can change the type of the other side first
        let is_strict = !matches!(
            self.comparison.operator,
            BinaryOperator::Equality | BinaryOperator::Inequality
        );
        let is_text = matches!(part, AstKind::StringLiteral(_));
        // `substring` reads a negative index as 0
        let has_valid_start = place == Place::Start
            || self.is_length_before_end(arguments[0], part)
            || is_slice && self.is_negative_length(arguments[0], part);
        let can_fix = (is_strict || is_text) && has_valid_start;
        self.report(place, can_fix.then(|| self.fix_with_right(place)));
    }

    /// From the `.` or `[` of the member expression to its end.
    fn property(&self) -> Span {
        let source = self.ctx.source_code();
        let tokens = source.tokens_in(Span::new(self.object.span().end, self.span.end));
        let start = tokens.iter().find(|token| source.value(token) != ")");
        Span::new(start.map_or(self.span.end, Token::start), self.span.end)
    }

    fn method_access(&self, place: Place) -> String {
        format!("{}{}", if self.is_optional { "?." } else { "." }, place.method())
    }

    fn negation(&self) -> Changes {
        if self.is_negative() {
            vec![(Span::empty(self.comparison.span.start), "!".to_string())]
        } else {
            vec![]
        }
    }

    /// `text.slice(0, 3) === 'foo'` becomes `text.startsWith('foo')`.
    fn fix_with_right(&self, place: Place) -> Changes {
        let right = self.right().span();
        let mut changes = self.negation();
        let start = self.property().start;
        changes.push((Span::new(start, right.start), format!("{}(", self.method_access(place))));
        changes.push((Span::new(right.end, self.comparison.span.end), ")".to_string()));
        changes
    }

    /// `text.indexOf('foo') === 0` becomes `text.startsWith('foo')`.
    fn fix_with_argument(&self, call: &CallExpression<'a>, place: Place) -> Changes {
        let mut changes = self.negation();
        changes.push((self.property(), self.method_access(place)));
        changes.push((Span::new(call.span.end, self.comparison.span.end), String::new()));
        changes
    }

    fn report(&self, place: Place, changes: Option<Changes>) {
        report(place, self.comparison.span, changes, self.ctx);
    }
}

fn report(place: Place, span: Span, changes: Option<Changes>, ctx: &LintContext<'_>) {
    let diagnostic = OxcDiagnostic::warn(place.message()).with_label(span);
    let Some(changes) = changes else {
        ctx.diagnostic(diagnostic);
        return;
    };
    ctx.diagnostic_with_fix(diagnostic, |fixer| {
        let fixer = fixer.for_multifix();
        let mut fix: RuleFix = fixer.new_fix_with_capacity(changes.len());
        for (span, code) in changes {
            fix.push(fixer.replace(span, code));
        }
        fix.with_message(format!("Use `{}`.", place.method()))
    });
}

/// `JSON.stringify(text)`.
fn json_text(text: &str) -> String {
    serde_json::Value::from(text).to_string()
}

/// Reads a regular expression that only asks for a text at the start or the end.
fn parse_regex<'a>(node: AstKind<'a>, ctx: &LintContext<'a>) -> Option<(Place, String)> {
    let Value::RegExp(source, flags) = static_node_value(node, ctx)? else { return None };
    let is_start = source.starts_with('^');
    // A `$` after an odd number of backslashes is a plain character
    let is_end = source.strip_suffix('$').is_some_and(|rest| {
        let before = rest.trim_end_matches('\\');
        !before.is_empty() && (rest.len() - before.len()) % 2 == 0
    });
    if is_start == is_end || flags.contains(['i', 'm']) {
        return None;
    }
    let (place, anchor) =
        if is_start { (Place::Start, Anchor::Start) } else { (Place::End, Anchor::End) };
    Some((place, plain_regex_text(&source, &flags, anchor)?))
}

/// Checks `/^foo/.test(text)`.
fn check_test<'a>(call: &'a CallExpression<'a>, ctx: &LintContext<'a>) {
    let [argument] = call.arguments.as_slice() else { return };
    let callee = unparenthesized(&call.callee);
    let is_optional = match callee {
        Expression::StaticMemberExpression(it) if it.property.name == "test" => it.optional,
        Expression::PrivateFieldExpression(it) if it.field.name == "test" => it.optional,
        _ => return,
    };
    let Some(object) = member_object(callee) else { return };
    let object = AstKind::from_expression(unparenthesized(object));
    let Some((place, text)) = parse_regex(object, ctx) else { return };
    let argument = argument_node(argument);
    let span = argument.span();
    let access = if is_optional { "?." } else { "." };
    let mut code = format!("{access}{}({}", place.method(), json_text(&text));
    let mut changes: Changes = vec![];
    if is_simple_receiver(argument) {
        changes.push((Span::new(call.span.start, span.start), String::new()));
    } else {
        changes.push((Span::new(call.span.start, span.start), "(".to_string()));
        code.insert(0, ')');
    }
    // The `)` of the old call closes the new one
    changes.push((Span::empty(span.end), code));
    report(place, call.span, Some(changes), ctx);
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<PreferStringStartsEndsWith>();
}
