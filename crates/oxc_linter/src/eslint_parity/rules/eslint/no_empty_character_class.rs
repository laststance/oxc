use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_regular_expression::{
    ast::CharacterClass,
    visit::{Visit, walk::walk_character_class},
};

use crate::{AstNode, context::LintContext, rule::Rule};

#[derive(Debug, Default, Clone)]
pub struct NoEmptyCharacterClass;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows empty character classes in regular expressions.
    ///
    /// ### Why is this bad?
    ///
    /// `[]` matches nothing, so the whole expression is most often a mistake.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// /^abc[]/.test("abcdefg");
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// /^abc[a-z]/.test("abcdefg");
    /// ```
    NoEmptyCharacterClass,
    eslint,
    correctness,
    version = "1.100.0",
    short_description = "Disallow empty character classes in regular expressions.",
);

/// Counts the classes that hold nothing and are not negated.
struct EmptyClasses(usize);

impl Visit<'_> for EmptyClasses {
    fn visit_character_class(&mut self, class: &CharacterClass) {
        if !class.negative && class.body.is_empty() {
            self.0 += 1;
        } else {
            walk_character_class(self, class);
        }
    }
}

impl Rule for NoEmptyCharacterClass {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::RegExpLiteral(literal) = node.kind() else { return };
        // An empty class is always written `[]`
        if !literal.regex.pattern.text.as_str().contains("[]") {
            return;
        }
        let Some(pattern) = &literal.regex.pattern.pattern else { return };
        let mut classes = EmptyClasses(0);
        classes.visit_pattern(pattern);
        // The original reports the literal once for each of them
        for _ in 0..classes.0 {
            ctx.diagnostic(OxcDiagnostic::warn("Empty class.").with_label(literal.span));
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoEmptyCharacterClass>();
}
