use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{Argument, BindingPattern, Expression, JSXAttributeName, TemplateLiteral},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::GetSpan;
use oxc_str::CompactStr;
use oxc_syntax::operator::BinaryOperator;

use crate::{
    AstNode,
    context::{ContextHost, LintContext},
    eslint_parity::utils::{
        browser_security::{
            IgnorePattern, Member, estree_ancestors, is_test_file, js_regex, static_string,
        },
        browser_security_navigation::Seen,
        browser_security_scope::{
            is_unshadowed_global, module_binding, references, resolve_initializer, writes,
        },
        browser_security_untrusted::{carries_untrusted_text, is_arithmetic},
        js_text::js_text,
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct NoUnescapedUrlParameter(Box<Options>);

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct Config {
    /// Skips test files.
    allow_in_tests: bool,
    /// Modules whose exports give text that is already encoded.
    trusted_libraries: Vec<CompactStr>,
    /// Patterns for code that is safe to ignore.
    ignore_patterns: Vec<CompactStr>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            allow_in_tests: false,
            trusted_libraries: ["url", "querystring"].map(CompactStr::from).to_vec(),
            ignore_patterns: vec![],
        }
    }
}

#[derive(Debug, Clone)]
struct Options {
    allow_in_tests: bool,
    trusted: Vec<CompactStr>,
    ignore: Vec<IgnorePattern>,
}

/// `compileUserPatterns`: a pattern that could run for ever is searched for as text.
fn compile(pattern: &str) -> IgnorePattern {
    let backtracks = [
        r"\([^()+*}]*[+*}][^()]*\)\s*[+*]",
        r"\([^()|]*\|[^()]*\)\s*[+*]",
        r"\)[+*]\s*\([^()]*\)[+*]",
    ]
    .iter()
    .any(|shape| js_regex(shape).is_match(pattern));
    if backtracks { IgnorePattern::text(pattern) } else { IgnorePattern::new(pattern) }
}

impl Options {
    fn new(config: Config) -> Self {
        Self {
            allow_in_tests: config.allow_in_tests,
            ignore: config.ignore_patterns.iter().map(|pattern| compile(pattern)).collect(),
            trusted: config.trusted_libraries,
        }
    }
}

impl Default for Options {
    fn default() -> Self {
        Self::new(Config::default())
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires text from outside to be encoded before it goes into the path or query of a URL.
    ///
    /// ### Why is this bad?
    ///
    /// A `&`, `#` or `/` in the text changes what the URL asks for.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// fetch(`/search?q=${location.hash}`);
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// fetch(`/search?q=${encodeURIComponent(location.hash)}`);
    /// ```
    NoUnescapedUrlParameter,
    browser_security,
    correctness,
    config = Config,
    version = "1.100.0",
    short_description = "Require encoding of untrusted URL parameters.",
);

/// The written text of a string that is built up, and where the other parts go.
#[derive(Default)]
struct Shape<'a> {
    text: String,
    holes: Vec<(&'a Expression<'a>, usize)>,
}

impl<'a> Shape<'a> {
    fn add_template(&mut self, template: &'a TemplateLiteral<'a>) {
        for (index, quasi) in template.quasis.iter().enumerate() {
            match quasi.value.cooked {
                Some(cooked) => self.text.push_str(&js_text(cooked)),
                None => self.text.push_str("null"),
            }
            if let Some(expression) = template.expressions.get(index) {
                self.holes.push((expression.without_parentheses(), self.text.len()));
            }
        }
    }

    fn add(&mut self, expression: &'a Expression<'a>, ctx: &LintContext<'a>) {
        let expression = expression.without_parentheses();
        match expression {
            Expression::TemplateLiteral(template) => return self.add_template(template),
            Expression::BinaryExpression(binary)
                if binary.operator == BinaryOperator::Addition && !is_arithmetic(binary) =>
            {
                self.add(&binary.left, ctx);
                self.add(&binary.right, ctx);
                return;
            }
            _ => {}
        }
        if let Some(text) = static_string(expression) {
            self.text.push_str(&text);
            return;
        }
        if let Expression::Identifier(identifier) = expression
            && let Some(Expression::StringLiteral(literal)) = resolve_initializer(identifier, ctx)
        {
            self.text.push_str(&js_text(literal.value));
            return;
        }
        self.holes.push((expression, self.text.len()));
    }

    /// How long `scheme://` or `//` is at the start, if the text names a host.
    fn authority_length(&self) -> Option<usize> {
        let after_scheme = match self.text.split_once(':') {
            Some((scheme, _))
                if scheme.starts_with(|c: char| c.is_ascii_alphabetic())
                    && scheme.chars().all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c)) =>
            {
                scheme.len() + 1
            }
            _ => 0,
        };
        self.text[after_scheme..].starts_with("//").then_some(after_scheme + 2)
    }

    /// Whether the part at `offset` lands after the host, where encoding matters.
    fn is_encoding_position(&self, offset: usize) -> bool {
        let from = self.authority_length().unwrap_or(0);
        self.text[from..].find(['/', '?', '#']).is_some_and(|index| from + index < offset)
    }
}

/// Whether the node is where a URL is read: an attribute, `fetch`, `new URL` and the like.
fn is_url_sink(node_id: NodeId, ctx: &LintContext<'_>) -> bool {
    let span = ctx.nodes().kind(node_id).span();
    let is_argument = |arguments: &[Argument<'_>], index: usize| {
        arguments
            .get(index)
            .and_then(Argument::as_expression)
            .is_some_and(|argument| argument.without_parentheses().span() == span)
    };
    match estree_ancestors(node_id, ctx).next() {
        Some(AstKind::JSXExpressionContainer(container)) => {
            matches!(ctx.nodes().parent_kind(container.node_id.get()),
                AstKind::JSXAttribute(attribute)
                    if matches!(&attribute.name, JSXAttributeName::Identifier(name)
                        if matches!(name.name.as_str(),
                            "href" | "src" | "action" | "formAction" | "poster")))
        }
        Some(AstKind::NewExpression(new)) => {
            is_argument(&new.arguments, 0)
                && (is_unshadowed_global(&new.callee, "URL", ctx)
                    || is_unshadowed_global(&new.callee, "Request", ctx))
        }
        Some(AstKind::CallExpression(call)) => {
            if is_argument(&call.arguments, 0)
                && (is_unshadowed_global(&call.callee, "fetch", ctx)
                    || module_binding(&call.callee, ctx)
                        .is_some_and(|binding| matches!(binding.module.as_ref(), "axios" | "ky")))
            {
                return true;
            }
            // `XMLHttpRequest.open(method, url)`
            is_argument(&call.arguments, 1)
                && Member::of(&call.callee).is_some_and(|callee| callee.is_named_one_of(&["open"]))
        }
        _ => false,
    }
}

/// Whether the string goes to a URL sink, directly or through one variable.
fn reaches_url_sink(node_id: NodeId, ctx: &LintContext<'_>) -> bool {
    if is_url_sink(node_id, ctx) {
        return true;
    }
    let Some(AstKind::VariableDeclarator(declarator)) = estree_ancestors(node_id, ctx).next()
    else {
        return false;
    };
    let scopes = ctx.scope_manager();
    matches!(declarator.id, BindingPattern::BindingIdentifier(_))
        && scopes.declared_variables(declarator.node_id()).iter().any(|variable| {
            let variable = &scopes.variables[*variable];
            writes(variable, ctx).count() == 1
                && references(variable, ctx).any(|reference| {
                    !reference.is_write && is_url_sink(reference.identifier.node, ctx)
                })
        })
}

impl NoUnescapedUrlParameter {
    fn is_ignored(&self, text: &str) -> bool {
        self.0.ignore.iter().any(|pattern| pattern.is_match(text))
    }

    fn check<'a>(&self, node: &AstNode<'a>, shape: &Shape<'a>, ctx: &LintContext<'a>) {
        // A relative string is only a URL if it goes where URLs go
        if shape.authority_length().is_none() && !reaches_url_sink(node.id(), ctx) {
            return;
        }
        for (expression, offset) in &shape.holes {
            if !shape.is_encoding_position(*offset) {
                continue;
            }
            let is_trusted = matches!(expression, Expression::CallExpression(call)
            if module_binding(&call.callee, ctx).is_some_and(|binding| {
                self.0.trusted.iter().any(|library| library.as_str() == binding.module)
            }));
            if is_trusted {
                continue;
            }
            let span = expression.span();
            let text = ctx.source_range(span);
            if self.is_ignored(text)
                || !carries_untrusted_text(expression, ctx, &mut Seen::default())
            {
                continue;
            }
            ctx.diagnostic(
                OxcDiagnostic::warn(format!(
                    "🔒 CWE-79 OWASP:A05-Injection CVSS:6.1 | Unescaped URL parameter detected: {text} | HIGH [SOC2,PCI-DSS,GDPR,ISO27001]\n   Fix: Wrap it: encodeURIComponent({text}) — or build the query with URLSearchParams. | https://cwe.mitre.org/data/definitions/79.html"
                ))
                .with_label(span),
            );
        }
    }
}

impl Rule for NoUnescapedUrlParameter {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(Options::new(config.into_inner()))))
    }

    fn should_run(&self, ctx: &ContextHost) -> bool {
        !(self.0.allow_in_tests && is_test_file(ctx.file_path(), ctx.cwd()))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let mut shape = Shape::default();
        match node.kind() {
            AstKind::TemplateLiteral(template) => shape.add_template(template),
            AstKind::BinaryExpression(binary) if binary.operator == BinaryOperator::Addition => {
                if is_arithmetic(binary) {
                    return;
                }
                shape.add(&binary.left, ctx);
                shape.add(&binary.right, ctx);
            }
            _ => return,
        }
        // Only the outermost `+` is read, and a tag decides what its template means
        match estree_ancestors(node.id(), ctx).next() {
            Some(AstKind::BinaryExpression(parent))
                if parent.operator == BinaryOperator::Addition =>
            {
                return;
            }
            Some(AstKind::TaggedTemplateExpression(_))
                if matches!(node.kind(), AstKind::TemplateLiteral(_)) =>
            {
                return;
            }
            _ => {}
        }
        self.check(node, &shape, ctx);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUnescapedUrlParameter>();
}
