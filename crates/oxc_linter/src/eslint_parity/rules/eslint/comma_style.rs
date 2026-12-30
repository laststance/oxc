use rustc_hash::FxHashMap;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{
        Argument, ArrayAssignmentTargetElement, ArrayExpressionElement, ArrayPatternElement,
        FormalParameters, FunctionType,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::{Kind, Token};
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::{SourceCode, utils::eslint_spacing::pattern_end},
    rule::{Rule, TupleRuleConfig},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct CommaStyle(Box<Config>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default)]
pub struct Config(Style, Option<Options>);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Style {
    /// The comma ends the line of the item before it.
    #[default]
    Last,
    /// The comma starts the line of the item after it.
    First,
}

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default)]
struct Options {
    /// ESTree node types, and whether to skip them.
    exceptions: FxHashMap<String, bool>,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Enforces where the comma goes in a list that spans several lines.
    ///
    /// ### Why is this bad?
    ///
    /// Two comma styles in one code base make lists harder to read and to edit.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// <!-- oxfmt-ignore-start -->
    /// ```js
    /// const list = [1
    ///   , 2];
    /// ```
    /// <!-- oxfmt-ignore-end -->
    ///
    /// Examples of **correct** code for this rule:
    /// <!-- oxfmt-ignore-start -->
    /// ```js
    /// const list = [1,
    ///   2];
    /// ```
    /// <!-- oxfmt-ignore-end -->
    CommaStyle,
    eslint,
    style,
    tokens,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Enforce consistent comma style.",
);

/// The items of a list. `None` is a hole in an array.
struct List {
    /// What ESTree calls the node, which `exceptions` refers to.
    node_type: &'static str,
    /// Whether the node is excluded unless the options say otherwise.
    skipped_by_default: bool,
    is_array: bool,
    items: Vec<Option<Span>>,
}

impl List {
    fn new(node_type: &'static str, skipped: bool, items: Vec<Option<Span>>) -> Self {
        Self { node_type, skipped_by_default: skipped, is_array: false, items }
    }

    fn array(node_type: &'static str, skipped: bool, items: Vec<Option<Span>>) -> Self {
        Self { is_array: true, ..Self::new(node_type, skipped, items) }
    }
}

impl Rule for CommaStyle {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<TupleRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let Some(list) = list_of(node) else { return };
        let Config(_, options) = &*self.0;
        let is_skipped = options
            .as_ref()
            .and_then(|options| options.exceptions.get(list.node_type).copied())
            .unwrap_or(list.skipped_by_default);
        if is_skipped || (list.items.len() < 2 && !list.is_array) {
            return;
        }
        let mut span = node.kind().span();
        // ESTree counts a type annotation as part of a pattern
        if list.node_type == "ArrayPattern" {
            span.end = pattern_end(node, ctx);
        }
        self.check(&list, span, ctx);
    }
}

impl CommaStyle {
    fn check(&self, list: &List, span: Span, ctx: &LintContext) {
        let source_code = ctx.source_code();
        let Some(mut previous) = source_code.first_token(span) else { return };
        for item in &list.items {
            let comma = match item {
                Some(item) => source_code.token_before(item.start),
                None => Some(previous),
            };
            let Some(comma) = comma else { return };
            let current = match item {
                Some(item) => source_code.first_token(*item),
                None => source_code.token_after(comma.end()),
            };
            let Some(current) = current else { return };
            if comma.kind() == Kind::Comma {
                self.check_comma(&source_code, previous, comma, current, ctx);
            }
            previous = match item {
                // The last token of the item, with any `)` around it
                Some(item) => source_code
                    .find_token_after(item.end, |token| token.kind() != Kind::RParen)
                    .and_then(|token| source_code.token_before(token.start()))
                    .or_else(|| source_code.tokens().last())
                    .unwrap_or(current),
                None => current,
            };
        }

        // `[1, 2,]` has two items, so the last comma needs a look of its own
        if list.is_array
            && let Some(last) = source_code.last_token(span)
            && let Some(comma) = source_code.token_before(last.start())
            && comma.kind() == Kind::Comma
            && let Some(before) = source_code.token_before(comma.start())
        {
            self.check_comma(&source_code, before, comma, last, ctx);
        }
    }

    fn check_comma(
        &self,
        source_code: &SourceCode,
        previous: &Token,
        comma: &Token,
        current: &Token,
        ctx: &LintContext,
    ) {
        let style = self.0.0;
        let on_line_of_current = source_code.is_same_line(comma.end(), current.start());
        let on_line_of_previous = source_code.is_same_line(previous.end(), comma.start());
        let (message, new_style) = if on_line_of_current && on_line_of_previous {
            return;
        } else if !on_line_of_current && !on_line_of_previous {
            // A block comment on the line of the comma stays with it
            let keeps_comment =
                source_code.comments_after(comma.end()).first().is_some_and(|comment| {
                    comment.is_block() && source_code.is_same_line(comma.end(), comment.span.start)
                });
            ("Bad line breaking before and after ','.", keeps_comment.then_some(style))
        } else if style == Style::First && !on_line_of_current {
            ("',' should be placed first.", Some(style))
        } else if style == Style::Last && on_line_of_current {
            ("',' should be placed last.", Some(style))
        } else {
            return;
        };

        // After a leading hole `previous` is the comma itself, and JavaScript slices nothing then
        let before_comma = source_code.text().get(previous.end() as usize..comma.start() as usize);
        let text = format!(
            "{}{}",
            before_comma.unwrap_or_default(),
            source_code.text_of(Span::new(comma.end(), current.start())),
        );
        let replacement = match new_style {
            Some(Style::First) => format!("{text},"),
            Some(Style::Last) => format!(",{text}"),
            // The original removes only the first line break
            None => format!(",{}", remove_first_line_break(&text)),
        };
        let range = Span::new(previous.end(), current.start());
        ctx.diagnostic_with_fix(OxcDiagnostic::warn(message).with_label(comma.span()), |fixer| {
            fixer.replace(range, replacement)
        });
    }
}

fn remove_first_line_break(text: &str) -> String {
    let Some(start) = text.find(['\n', '\r', '\u{2028}', '\u{2029}']) else {
        return text.to_string();
    };
    let length = if text[start..].starts_with("\r\n") {
        2
    } else {
        text[start..].chars().next().map_or(0, char::len_utf8)
    };
    format!("{}{}", &text[..start], &text[start + length..])
}

/// ESTree has no parentheses, so an item starts and ends inside them.
fn argument_span(argument: &Argument) -> Span {
    argument
        .as_expression()
        .map_or_else(|| argument.span(), |expression| expression.without_parentheses().span())
}

fn parameters(params: &FormalParameters, this: Option<Span>) -> Vec<Option<Span>> {
    this.into_iter()
        .chain(params.items.iter().map(|param| param.span))
        .chain(params.rest.iter().map(|rest| rest.span))
        .map(Some)
        .collect()
}

fn list_of(node: &AstNode) -> Option<List> {
    let spans = |spans: &mut dyn Iterator<Item = Span>| spans.map(Some).collect::<Vec<_>>();
    Some(match node.kind() {
        AstKind::VariableDeclaration(declaration) => List::new(
            "VariableDeclaration",
            false,
            spans(&mut declaration.declarations.iter().map(|declarator| declarator.span)),
        ),
        AstKind::ObjectExpression(object) => List::new(
            "ObjectExpression",
            false,
            spans(&mut object.properties.iter().map(GetSpan::span)),
        ),
        AstKind::ObjectPattern(pattern) => List::new(
            "ObjectPattern",
            true,
            spans(
                &mut pattern
                    .properties
                    .iter()
                    .map(|property| property.span)
                    .chain(pattern.rest.iter().map(|rest| rest.span)),
            ),
        ),
        AstKind::ObjectAssignmentTarget(target) => List::new(
            "ObjectPattern",
            true,
            spans(
                &mut target
                    .properties
                    .iter()
                    .map(GetSpan::span)
                    .chain(target.rest.iter().map(|rest| rest.span)),
            ),
        ),
        AstKind::ArrayExpression(array) => List::array(
            "ArrayExpression",
            false,
            array
                .elements
                .iter()
                .map(|element| match element {
                    ArrayExpressionElement::Elision(_) => None,
                    _ => Some(element.as_expression().map_or_else(
                        || element.span(),
                        |expression| expression.without_parentheses().span(),
                    )),
                })
                .collect(),
        ),
        AstKind::ArrayPattern(pattern) => List::array(
            "ArrayPattern",
            true,
            pattern
                .elements
                .iter()
                .map(|element| match element {
                    ArrayPatternElement::Elision(_) => None,
                    _ => Some(element.span()),
                })
                .chain(pattern.rest.iter().map(|rest| Some(rest.span)))
                .collect(),
        ),
        AstKind::ArrayAssignmentTarget(target) => List::array(
            "ArrayPattern",
            true,
            target
                .elements
                .iter()
                .map(|element| match element {
                    ArrayAssignmentTargetElement::Elision(_) => None,
                    _ => Some(element.span()),
                })
                .chain(target.rest.iter().map(|rest| Some(rest.span)))
                .collect(),
        ),
        AstKind::Function(function) => {
            let node_type = match function.r#type {
                FunctionType::FunctionDeclaration => "FunctionDeclaration",
                FunctionType::FunctionExpression => "FunctionExpression",
                // ESTree has other names for functions without a body
                _ => return None,
            };
            let this = function.this_param.as_ref().map(|this| this.span);
            List::new(node_type, true, parameters(&function.params, this))
        }
        AstKind::ArrowFunctionExpression(arrow) => {
            List::new("ArrowFunctionExpression", true, parameters(&arrow.params, None))
        }
        AstKind::CallExpression(call) => {
            List::new("CallExpression", true, spans(&mut call.arguments.iter().map(argument_span)))
        }
        AstKind::NewExpression(call) => {
            List::new("NewExpression", true, spans(&mut call.arguments.iter().map(argument_span)))
        }
        AstKind::ImportDeclaration(declaration) => List::new(
            "ImportDeclaration",
            true,
            spans(&mut declaration.specifiers.iter().flatten().map(GetSpan::span)),
        ),
        _ => return None,
    })
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<CommaStyle>();
}
