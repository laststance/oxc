use std::cell::OnceCell;

use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{Expression, FunctionType, JSXAttributeValue, JSXText, ReturnStatement},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::{Kind, Token};
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::{
        SourceCode,
        source_code::is_whitespace,
        utils::{
            eslint_tokens::is_punctuator,
            js_text::jsx_child_text,
            react_jsx::{is_node_first_in_line, line_start, token_before_in_line},
        },
    },
    rule::{Rule, TupleRuleConfig},
};

#[derive(Debug, Default, Clone)]
pub struct JsxIndent(Box<Config>);

/// The size of one level, and which extra places to check.
#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default)]
struct Config(Size, Options);

/// Number of spaces per level, or `"tab"`.
#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(untagged)]
enum Size {
    Spaces(i64),
    Tab(Tab),
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Tab {
    Tab,
}

impl Default for Size {
    fn default() -> Self {
        Self::Spaces(4)
    }
}

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
struct Options {
    /// Also check the closing brace of an expression in an attribute.
    check_attributes: bool,
    /// Require one more level for JSX on the right of `&&`, `||` or `??`.
    indent_logical_expressions: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Enforces how far JSX is indented.
    ///
    /// ### Why is this bad?
    ///
    /// Uneven indentation hides how elements nest.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <App>
    ///   <Hello />
    /// </App>;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <App>
    ///     <Hello />
    /// </App>;
    /// ```
    JsxIndent,
    react,
    style,
    tokens,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Enforce JSX indentation.",
);

/// A `? :` expression with its three parts, each as ESTree has it, without parentheses.
struct Conditional {
    span: Span,
    parts: [(Span, u32); 3],
}

/// What the checks of one file share.
struct Checker<'c, 'a> {
    ctx: &'c LintContext<'a>,
    source_code: SourceCode<'c>,
    size: i64,
    is_tab: bool,
    options: Options,
    /// Read only for code with a `:` before a tag, then kept.
    conditionals: OnceCell<Vec<Conditional>>,
}

impl<'a> Checker<'_, 'a> {
    /// `getNodeIndent`: the tabs or spaces that start the line of an offset.
    fn indent_at(&self, offset: u32) -> i64 {
        let from = line_start(&self.source_code, offset);
        self.count_indent(&self.source_code.text()[from as usize..])
    }

    /// The tabs or spaces that start a text.
    fn count_indent(&self, text: &str) -> i64 {
        let indent_char = if self.is_tab { '\t' } else { ' ' };
        let count = text.len() - text.trim_start_matches(indent_char).len();
        i64::try_from(count).unwrap_or_default()
    }

    /// The indentation that a fix writes.
    fn indent_text(&self, needed: i64) -> String {
        // The original crashes on a negative indent
        let width = usize::try_from(needed).unwrap_or_default().min(1000);
        if self.is_tab { "\t" } else { " " }.repeat(width)
    }

    fn message(&self, needed: i64, found: i64) -> OxcDiagnostic {
        let kind = if self.is_tab { "tab" } else { "space" };
        let characters = if needed == 1 { "character" } else { "characters" };
        OxcDiagnostic::warn(format!(
            "Expected indentation of {needed} {kind} {characters} but found {found}."
        ))
    }

    /// `checkNodesIndent`: reports a node or token that starts its line in the wrong column.
    ///
    /// @param logical_right - Whether one more level is fine, as right of `&&`.
    fn check(&self, span: Span, needed: i64, logical_right: bool) {
        let found = self.indent_at(span.start);
        if found == needed
            || (logical_right && found - needed == self.size)
            || !is_node_first_in_line(&self.source_code, span.start)
        {
            return;
        }
        self.ctx.diagnostic_with_fix(self.message(needed, found).with_label(span), |fixer| {
            let from = line_start(&self.source_code, span.start);
            fixer.replace(Span::new(from, span.start), self.indent_text(needed))
        });
    }

    /// The parent that ESTree gives a node, which skips parentheses.
    fn parent(&self, id: NodeId) -> &AstNode<'a> {
        let nodes = self.ctx.nodes();
        let mut parent = nodes.parent_node(id);
        while matches!(parent.kind(), AstKind::ParenthesizedExpression(_)) {
            parent = nodes.parent_node(parent.id());
        }
        parent
    }

    /// `isRightInLogicalExp` for a node inside `element`.
    fn is_right_of_logical(&self, element: &AstNode<'a>) -> bool {
        !self.options.indent_logical_expressions
            && matches!(
                self.parent(element.id()).kind(),
                AstKind::LogicalExpression(logical)
                    if logical.right.without_parentheses().span() == element.span()
            )
    }

    /// Where the node starts that the original compares an opening tag with.
    fn previous_start(&self, element: &AstNode<'a>) -> Option<u32> {
        let source_code = &self.source_code;
        let start = element.span().start;
        let token = source_code.token_before(start)?;
        Some(match token.kind() {
            // Text before a tag belongs to the parent element
            Kind::JSXText => self.parent(element.id()).span().start,
            // The smallest node around a comma, which also holds the tag
            Kind::Comma => self
                .ctx
                .nodes()
                .ancestors(element.id())
                .find(|ancestor| ancestor.span().start <= token.start())
                .map_or(start, |ancestor| ancestor.span().start),
            Kind::Colon => {
                let mut token = token;
                loop {
                    token = source_code.token_before(token.start())?;
                    if !is_punctuator(token.kind()) || token.kind() == Kind::Slash {
                        break;
                    }
                }
                self.conditional_part_start(token.start())
            }
            _ => token.start(),
        })
    }

    /// Start of the branch or test of the innermost `? :` around an offset. Without one, the
    /// original climbs to the program. It starts at the first token for the JavaScript parser, and
    /// at the start of the file for the TypeScript parser.
    fn conditional_part_start(&self, offset: u32) -> u32 {
        let conditionals = self.conditionals.get_or_init(|| {
            self.ctx
                .nodes()
                .iter()
                .filter_map(|node| {
                    let AstKind::ConditionalExpression(conditional) = node.kind() else {
                        return None;
                    };
                    let part = |expression: &Expression| {
                        (expression.span(), expression.without_parentheses().span().start)
                    };
                    Some(Conditional {
                        span: conditional.span,
                        parts: [
                            part(&conditional.test),
                            part(&conditional.consequent),
                            part(&conditional.alternate),
                        ],
                    })
                })
                .collect()
        });
        // Nodes come in source order, so the last one that holds the offset is the innermost
        let before = conditionals.partition_point(|conditional| conditional.span.start <= offset);
        conditionals[..before]
            .iter()
            .rev()
            .filter(|conditional| offset < conditional.span.end)
            .find_map(|conditional| {
                conditional
                    .parts
                    .iter()
                    .find(|(span, _)| span.start <= offset && offset < span.end)
                    .map(|(_, start)| *start)
            })
            .unwrap_or_else(|| {
                if self.ctx.source_type().is_typescript() {
                    return 0;
                }
                self.source_code.tokens().first().map_or(0, Token::start)
            })
    }

    /// `handleOpeningElement`, for an opening tag of an element or fragment.
    fn check_opening(&self, node: &AstNode<'a>) {
        let span = node.span();
        let element = self.parent(node.id());
        let Some(previous) = self.previous_start(element) else { return };
        let is_alternate = matches!(
            self.parent(element.id()).kind(),
            AstKind::ConditionalExpression(conditional)
                if conditional.alternate.without_parentheses().span() == element.span()
        ) && self
            .source_code
            .token_before(span.start)
            .is_some_and(|token| token.kind() != Kind::LParen);
        let logical_right = self.is_right_of_logical(element);
        let same_line = self.source_code.is_same_line(previous, span.start);
        let step = if same_line || logical_right || is_alternate { 0 } else { self.size };
        self.check(span, self.indent_at(previous).saturating_add(step), logical_right);
    }

    /// `handleLiteral`: checks every line of the text between two tags.
    fn check_text(&self, text: &JSXText<'a>, parent_start: u32) {
        let needed = self.indent_at(parent_start).saturating_add(self.size);
        let value = jsx_child_text(text, self.ctx);
        // `/\n( *)[\t ]*\S/g`, or the same with tabs
        let found: Vec<i64> = value
            .split('\n')
            .skip(1)
            .filter(|line| {
                line.trim_start_matches([' ', '\t'])
                    .chars()
                    .next()
                    .is_some_and(|char| !is_whitespace(char))
            })
            .map(|line| self.count_indent(line))
            .collect();
        if found.iter().all(|indent| *indent == needed) {
            return;
        }
        for indent in found {
            self.ctx.diagnostic_with_fix(
                self.message(needed, indent).with_label(text.span),
                |fixer| {
                    let indent = self.indent_text(needed);
                    let mut lines = self.source_code.text_of(text.span).split('\n');
                    let mut fixed = lines.next().unwrap_or_default().to_string();
                    for line in lines {
                        fixed.push('\n');
                        let rest = line.trim_start_matches([' ', '\t']);
                        if rest.chars().next().is_some_and(|char| !is_whitespace(char)) {
                            fixed.push_str(&indent);
                            fixed.push_str(rest);
                        } else {
                            fixed.push_str(line);
                        }
                    }
                    fixer.replace(text.span, fixed)
                },
            );
        }
    }

    /// Checks that the last line of `return (…)` with JSX lines up with its first.
    fn check_return(&self, node: &AstNode<'a>, statement: &ReturnStatement<'a>) {
        let is_jsx = statement.argument.as_ref().is_some_and(|argument| {
            matches!(
                argument.without_parentheses(),
                Expression::JSXElement(_) | Expression::JSXFragment(_)
            )
        });
        // Arrow functions do not count
        let in_function = || {
            self.ctx.nodes().ancestors(node.id()).any(|ancestor| {
                matches!(
                    ancestor.kind(),
                    AstKind::Function(function) if matches!(
                        function.r#type,
                        FunctionType::FunctionDeclaration | FunctionType::FunctionExpression
                    )
                )
            })
        };
        if !is_jsx || !in_function() {
            return;
        }
        let span = statement.span;
        let needed = self.indent_at(span.start);
        let from = line_start(&self.source_code, span.start);
        let lines = self.source_code.text_of(Span::new(from, span.end));
        let found = self.count_indent(lines.rsplit('\n').next().unwrap_or_default());
        if needed == found {
            return;
        }
        self.ctx.diagnostic_with_fix(self.message(needed, found).with_label(span), |fixer| {
            let text = self.source_code.text_of(span);
            let Some(last_break) = text.rfind('\n') else {
                return fixer.replace(Span::new(from, span.start), self.indent_text(needed));
            };
            let last_line = &text[last_break + 1..];
            let rest = last_line.trim_start_matches([' ', '\t']);
            let fixed = if rest.chars().next().is_some_and(|char| !is_whitespace(char)) {
                format!("\n{}{rest}", self.indent_text(needed))
            } else {
                text[last_break..].to_string()
            };
            #[expect(clippy::cast_possible_truncation, reason = "files are under 4 GiB")]
            let start = span.start + last_break as u32;
            fixer.replace(Span::new(start, span.end), fixed)
        });
    }
}

impl Rule for JsxIndent {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<TupleRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run_once(&self, ctx: &LintContext) {
        let Config(size, options) = *self.0;
        let checker = Checker {
            ctx,
            source_code: ctx.source_code(),
            size: match size {
                Size::Spaces(size) => size,
                Size::Tab(_) => 1,
            },
            is_tab: matches!(size, Size::Tab(_)),
            options,
            conditionals: OnceCell::new(),
        };
        for node in ctx.nodes() {
            match node.kind() {
                AstKind::JSXOpeningElement(_) | AstKind::JSXOpeningFragment(_) => {
                    checker.check_opening(node);
                }
                AstKind::JSXClosingElement(_) | AstKind::JSXClosingFragment(_) => {
                    let element = checker.parent(node.id());
                    let needed = checker.indent_at(element.span().start);
                    checker.check(node.span(), needed, checker.is_right_of_logical(element));
                }
                AstKind::JSXExpressionContainer(container) => {
                    let parent = checker.parent(node.id());
                    let needed =
                        checker.indent_at(parent.span().start).saturating_add(checker.size);
                    let logical_right =
                        matches!(parent.kind(), AstKind::JSXElement(_) | AstKind::JSXFragment(_))
                            && checker.is_right_of_logical(parent);
                    checker.check(container.span, needed, logical_right);
                }
                AstKind::JSXAttribute(attribute) if options.check_attributes => {
                    let Some(JSXAttributeValue::ExpressionContainer(value)) = &attribute.value
                    else {
                        continue;
                    };
                    let brace = value.span.end - 1;
                    let Some(token) = token_before_in_line(&checker.source_code, brace) else {
                        continue;
                    };
                    let name = attribute.name.span().start;
                    let needed = if checker.source_code.is_same_line(name, token.start()) {
                        0
                    } else {
                        checker.indent_at(name)
                    };
                    checker.check(token.span(), needed, false);
                }
                AstKind::JSXText(text) => {
                    checker.check_text(text, checker.parent(node.id()).span().start);
                }
                AstKind::ReturnStatement(statement) => checker.check_return(node, statement),
                _ => {}
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<JsxIndent>();
}
