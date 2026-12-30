use oxc_ast::{
    AstKind,
    ast::{Expression, MethodDefinitionType, PropertyDefinitionType},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::{Kind, Token};
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::{SourceCode, utils::eslint_blocks::is_punctuator},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoExtraSemi;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows semicolons that end nothing.
    ///
    /// ### Why is this bad?
    ///
    /// They are leftovers of typos and edits, and confuse readers.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// var x = 5;;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// var x = 5;
    /// ```
    NoExtraSemi,
    eslint,
    suspicious,
    tokens,
    fix = fix,
    version = "1.100.0",
    short_description = "Disallow unnecessary semicolons.",
);

impl Rule for NoExtraSemi {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            AstKind::EmptyStatement(statement) => {
                // A loop or an `if` needs the empty statement as its body
                if !matches!(
                    ctx.nodes().parent_kind(node.id()),
                    AstKind::ForStatement(_)
                        | AstKind::ForInStatement(_)
                        | AstKind::ForOfStatement(_)
                        | AstKind::WhileStatement(_)
                        | AstKind::DoWhileStatement(_)
                        | AstKind::IfStatement(_)
                        | AstKind::LabeledStatement(_)
                        | AstKind::WithStatement(_)
                ) {
                    let source_code = ctx.source_code();
                    report(statement.span, &source_code, ctx);
                }
            }
            AstKind::ClassBody(body) => {
                let source_code = ctx.source_code();
                let first = source_code.tokens_in(body.span).get(1);
                check_class_tokens(first, &source_code, ctx);
            }
            // ESTree gives abstract members their own node types, which the original skips
            AstKind::MethodDefinition(method)
                if method.r#type == MethodDefinitionType::MethodDefinition =>
            {
                check_after(method.span, ctx);
            }
            AstKind::PropertyDefinition(property)
                if property.r#type == PropertyDefinitionType::PropertyDefinition =>
            {
                check_after(property.span, ctx);
            }
            AstKind::StaticBlock(block) => check_after(block.span, ctx),
            _ => {}
        }
    }
}

/// Checks what follows a class member, which the original does for each one it listens to.
fn check_after(member: Span, ctx: &LintContext<'_>) {
    let source_code = ctx.source_code();
    check_class_tokens(source_code.token_after(member.end), &source_code, ctx);
}

/// Reports the semicolons in a run of punctuators in a class body,
/// `checkForPartOfClassBody` in the original.
fn check_class_tokens(first: Option<&Token>, source_code: &SourceCode<'_>, ctx: &LintContext<'_>) {
    let mut token = first;
    while let Some(found) =
        token.filter(|token| is_punctuator(token.kind()) && token.kind() != Kind::RCurly)
    {
        if found.kind() == Kind::Semicolon {
            report(found.span(), source_code, ctx);
        }
        token = source_code.token_after(found.end());
    }
}

/// Reports a semicolon.
fn report(semicolon: Span, source_code: &SourceCode<'_>, ctx: &LintContext<'_>) {
    let diagnostic = OxcDiagnostic::warn("Unnecessary semicolon.").with_label(semicolon);
    let before = source_code.token_before(semicolon.start);
    let after = source_code.token_after(semicolon.end);
    // Removing it must not turn the string that follows into a directive
    if after.is_some_and(|after| after.kind() == Kind::Str && starts_statement(after.start(), ctx))
    {
        ctx.diagnostic(diagnostic);
        return;
    }
    // The original replaces the neighbors too, so that no other fix touches them
    let range = Span::new(
        before.map_or(semicolon.start, Token::start),
        after.map_or(semicolon.end, Token::end),
    );
    let text = format!(
        "{}{}",
        source_code.text_of(Span::new(range.start, semicolon.start)),
        source_code.text_of(Span::new(semicolon.end, range.end))
    );
    ctx.diagnostic_with_fix(diagnostic, |fixer| fixer.replace(range, text));
}

/// Whether the string at `offset` is a whole statement of the program or of a function.
fn starts_statement(offset: u32, ctx: &LintContext<'_>) -> bool {
    ctx.nodes().iter().any(|node| {
        let AstKind::ExpressionStatement(statement) = node.kind() else { return false };
        matches!(statement.expression.without_parentheses(), Expression::StringLiteral(literal)
            if literal.span().start == offset)
            && matches!(
                ctx.nodes().parent_kind(node.id()),
                AstKind::Program(_) | AstKind::FunctionBody(_)
            )
    })
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoExtraSemi>();
}
