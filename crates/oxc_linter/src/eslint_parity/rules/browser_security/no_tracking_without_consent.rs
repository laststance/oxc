use cow_utils::CowUtils;
use rustc_hash::FxHashMap;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{Expression, Statement},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};
use oxc_str::CompactStr;
use oxc_syntax::operator::{BinaryOperator, LogicalOperator, UnaryOperator};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        browser_security::{Member, MemberKey, estree_ancestors},
        browser_security_scope::{find_variable, initializer_of, scope_of},
        browser_security_sensitive::is_analytics_call,
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct NoTrackingWithoutConsent(Box<Config>);

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct Config {
    /// Words that mark an identifier as a consent flag. Replaces the default vocabulary.
    consent_identifiers: Vec<CompactStr>,
    /// Method names on an analytics client that count as a tracking call.
    analytics_methods: Vec<CompactStr>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            consent_identifiers: ["consent", "gdpr", "optin", "cookiesaccepted", "trackingallowed"]
                .map(CompactStr::from)
                .to_vec(),
            analytics_methods: ["track", "identify", "page"].map(CompactStr::from).to_vec(),
        }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires a consent check around an analytics call.
    ///
    /// ### Why is this bad?
    ///
    /// Privacy law asks for consent before a visitor is tracked.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// analytics.track("view");
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// if (hasConsent) {
    ///   analytics.track("view");
    /// }
    /// ```
    NoTrackingWithoutConsent,
    browser_security,
    correctness,
    config = Config,
    version = "1.100.0",
    short_description = "Require consent before analytics tracking.",
);

/// Lowercase letters and digits only, so `Opt-In` and `optIn` read alike.
fn normalize(name: &str) -> String {
    name.cow_to_lowercase()
        .chars()
        .filter(|char| char.is_ascii_lowercase() || char.is_ascii_digit())
        .collect()
}

/// Looks for a consent flag in a test, remembering what each expression turned out to be.
struct ConsentSearch<'a, 'c> {
    words: &'c [String],
    ctx: &'c LintContext<'a>,
    /// `None` while an expression is being looked at, which ends a cycle.
    seen: FxHashMap<Span, Option<bool>>,
}

impl<'a> ConsentSearch<'a, '_> {
    /// Whether a variable of this name holds something that mentions consent, or is named so.
    ///
    /// @param node - Where the name stands.
    fn name_mentions(&mut self, name: &str, node: NodeId) -> bool {
        let normalized = normalize(name);
        if self.words.iter().any(|word| normalized.contains(word.as_str())) {
            return true;
        }
        let ctx = self.ctx;
        find_variable(name, scope_of(node, ctx), ctx)
            .and_then(|variable| initializer_of(variable, ctx))
            .is_some_and(|(_, init)| self.mentions(init))
    }

    /// `mentionsConsent`.
    fn mentions(&mut self, expression: &'a Expression<'a>) -> bool {
        let expression = expression.without_parentheses();
        if let Some(known) = self.seen.get(&expression.span()) {
            return *known == Some(true);
        }
        self.seen.insert(expression.span(), None);
        let result = self.read(expression);
        self.seen.insert(expression.span(), Some(result));
        result
    }

    fn read(&mut self, expression: &'a Expression<'a>) -> bool {
        if let Some(member) = Member::of(expression) {
            return self.mentions(member.object)
                // The original looks the property name up as a variable too
                || match member.key {
                    MemberKey::Identifier(name) => self.name_mentions(name, expression.node_id()),
                    MemberKey::Private(_) | MemberKey::Computed(_) => false,
                };
        }
        match expression {
            Expression::Identifier(identifier) => {
                self.name_mentions(&identifier.name, identifier.node_id.get())
            }
            Expression::CallExpression(call) => self.mentions(&call.callee),
            Expression::UnaryExpression(unary) => self.mentions(&unary.argument),
            Expression::AwaitExpression(awaited) => self.mentions(&awaited.argument),
            Expression::LogicalExpression(logical) => {
                let left = self.mentions(&logical.left);
                let right = self.mentions(&logical.right);
                // With `||` either side alone lets the call through, so both have to ask
                if logical.operator == LogicalOperator::Or { left && right } else { left || right }
            }
            Expression::BinaryExpression(binary) => {
                self.mentions(&binary.left) || self.mentions(&binary.right)
            }
            Expression::PrivateInExpression(private) => self.mentions(&private.right),
            _ => false,
        }
    }
}

/// Whether the test asks about consent, and whether it asks for its absence.
fn analyze_test<'a>(
    test: &'a Expression<'a>,
    words: &[String],
    ctx: &LintContext<'a>,
) -> (bool, bool) {
    let mut negated = false;
    let mut current = test.without_parentheses();
    while let Expression::UnaryExpression(unary) = current
        && unary.operator == UnaryOperator::LogicalNot
    {
        negated = !negated;
        current = unary.argument.without_parentheses();
    }
    // `flag === false` asks the same as `!flag`
    if let Expression::BinaryExpression(binary) = current {
        let equality =
            matches!(binary.operator, BinaryOperator::StrictEquality | BinaryOperator::Equality);
        let inequality = matches!(
            binary.operator,
            BinaryOperator::StrictInequality | BinaryOperator::Inequality
        );
        let left = binary.left.without_parentheses();
        let right = binary.right.without_parentheses();
        let (literal, other) = if left.is_literal() { (left, right) } else { (right, left) };
        if let Expression::BooleanLiteral(literal) = literal
            && (equality || inequality)
        {
            if equality != literal.value {
                negated = !negated;
            }
            current = other;
        }
    }
    let mut search = ConsentSearch { words, ctx, seen: FxHashMap::default() };
    (search.mentions(current), negated)
}

/// Whether the branch always leaves the function or throws.
fn exits(statement: &Statement<'_>) -> bool {
    let is_exit = |statement: &Statement<'_>| {
        matches!(statement, Statement::ReturnStatement(_) | Statement::ThrowStatement(_))
    };
    match statement {
        Statement::BlockStatement(block) => block.body.iter().any(is_exit),
        statement => is_exit(statement),
    }
}

/// Whether something around the call only lets it run with consent.
fn is_consent_granted<'a>(node_id: NodeId, words: &[String], ctx: &LintContext<'a>) -> bool {
    let mut child = ctx.nodes().kind(node_id).span();
    for parent in estree_ancestors(node_id, ctx) {
        let analyze = |test: &'a Expression<'a>| analyze_test(test, words, ctx);
        // `if (!consent) return;` above the call, in the same block
        let guarded_by_early_exit = |statements: &'a [Statement<'a>]| {
            statements.iter().take_while(|statement| statement.span().start < child.start).any(
                |statement| {
                    let Statement::IfStatement(statement) = statement else { return false };
                    let (consent, negated) = analyze(&statement.test);
                    consent && negated && exits(&statement.consequent)
                },
            )
        };
        let granted = match parent {
            AstKind::IfStatement(statement) => {
                let (consent, negated) = analyze(&statement.test);
                // The consequent needs the plain test, anything else the negated one
                consent && (child == statement.consequent.span()) != negated
            }
            AstKind::ConditionalExpression(conditional) => {
                let (consent, negated) = analyze(&conditional.test);
                consent && (child == conditional.consequent.without_parentheses().span()) != negated
            }
            AstKind::LogicalExpression(logical) => {
                logical.operator == LogicalOperator::And
                    && child == logical.right.without_parentheses().span()
                    && analyze(&logical.left) == (true, false)
            }
            AstKind::BlockStatement(block) => guarded_by_early_exit(&block.body),
            AstKind::FunctionBody(body) => guarded_by_early_exit(&body.statements),
            AstKind::Program(program) => guarded_by_early_exit(&program.body),
            _ => false,
        };
        if granted {
            return true;
        }
        child = parent.span();
    }
    false
}

impl Rule for NoTrackingWithoutConsent {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::CallExpression(call) = node.kind() else { return };
        if !is_analytics_call(call, &self.0.analytics_methods) {
            return;
        }
        let words: Vec<String> =
            self.0.consent_identifiers.iter().map(|word| normalize(word)).collect();
        if is_consent_granted(node.id(), &words, ctx) {
            return;
        }
        ctx.diagnostic(
            OxcDiagnostic::warn("🔒 CWE-359 OWASP:A02-Security CVSS:5.3 | Analytics tracking without consent check - violates privacy regulations | MEDIUM\n   Fix: Wrap tracking calls in consent check: if (hasConsent) { analytics.track(...) } | https://cwe.mitre.org/data/definitions/359.html")
                .with_label(call.span),
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoTrackingWithoutConsent>();
}
