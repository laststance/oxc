use std::borrow::Cow;

use schemars::JsonSchema;
use serde::Deserialize;
use smallvec::SmallVec;

use oxc_ast::{AstKind, ast::*};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;
use oxc_syntax::{node::NodeId, operator::BinaryOperator};

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        browser_security::{Member, MemberKey, es_parent, identifier, is_test_file, static_string},
        browser_security_scope::{
            declarator_of, is_static_expression, references, resolve_initializer, scope_of,
            variable_of, writes, written_expression,
        },
        browser_security_sinks::PayloadResolver,
        js_text::js_text,
        scope_manager::DefinitionKind,
    },
    rule::{DefaultRuleConfig, Rule},
};

const DANGEROUS_PROPERTIES: [&str; 3] = ["innerHTML", "outerHTML", "srcdoc"];

#[derive(Debug, Default, Clone, Deserialize)]
pub struct NoInnerhtml(Box<Config>);

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct Config {
    /// Report nothing in test files.
    allow_in_tests: bool,
    /// Calls whose result is safe to insert, as `name` or `object.name`.
    trusted_sanitizers: Vec<String>,
    /// Allow values that are written in the code.
    allow_literal_strings: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            allow_in_tests: false,
            trusted_sanitizers: [
                "DOMPurify.sanitize",
                "sanitize",
                "sanitizeHtml",
                "xss",
                "purify",
                "escapeHtml",
                "escapeHTML",
                "escape",
            ]
            .map(String::from)
            .to_vec(),
            allow_literal_strings: true,
        }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows putting dynamic content into `innerHTML`, `outerHTML`, `srcdoc` and the methods
    /// that parse HTML.
    ///
    /// ### Why is this bad?
    ///
    /// Markup from data can carry script, which then runs on the page.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// element.innerHTML = userInput;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// element.textContent = userInput;
    /// element.innerHTML = DOMPurify.sanitize(userInput);
    /// ```
    NoInnerhtml,
    browser_security,
    restriction,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow dynamic content in `innerHTML` and other HTML sinks.",
);

impl Rule for NoInnerhtml {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run_once(&self, ctx: &LintContext<'_>) {
        if self.0.allow_in_tests && is_test_file(ctx.file_path(), ctx.cwd()) {
            return;
        }
        let mut check = Check {
            ctx,
            config: &self.0,
            payloads: PayloadResolver::new(ctx),
            resolving: SmallVec::new(),
        };
        for node in ctx.nodes().iter() {
            match node.kind() {
                AstKind::AssignmentExpression(assignment) => check.assignment(assignment),
                AstKind::CallExpression(call) => check.call(call),
                _ => {}
            }
        }
    }
}

/// What can flow into a sink: an expression, `...spread`, or the method of an object.
#[derive(Clone, Copy)]
enum Value<'a> {
    Expression(&'a Expression<'a>),
    Spread,
    Method,
}

impl<'a> Value<'a> {
    fn of(argument: &'a Argument<'a>) -> Self {
        argument
            .as_expression()
            .map_or(Self::Spread, |argument| Self::Expression(argument.without_parentheses()))
    }
}

/// The state of one file. `run_once` makes it and walks the sinks with it.
struct Check<'a, 'c> {
    ctx: &'c LintContext<'a>,
    config: &'c Config,
    payloads: PayloadResolver<'a, 'c>,
    /// Initializers and functions that are being judged, to stop cycles.
    resolving: SmallVec<NodeId, 8>,
}

impl<'a> Check<'a, '_> {
    /// The property that a member access names, following a key that a variable holds.
    fn property_name(&self, member: &Member<'a>) -> Option<Cow<'a, str>> {
        if let Some(name) = member.property_name() {
            return Some(name);
        }
        let MemberKey::Computed(key) = member.key else { return None };
        static_string(resolve_initializer(identifier(key)?, self.ctx)?)
    }

    fn assignment(&mut self, assignment: &'a AssignmentExpression<'a>) {
        let Some(member) = Member::of_target(&assignment.left) else { return };
        let Some(sink) = self.property_name(&member) else { return };
        if !DANGEROUS_PROPERTIES.contains(&sink.as_ref()) {
            return;
        }
        self.report_sink(
            assignment.span,
            &sink,
            Value::Expression(assignment.right.without_parentheses()),
            // A sibling rule only reads plain member names
            !member.is_computed(),
            Some(member.object),
        );
    }

    fn call(&mut self, call: &'a CallExpression<'a>) {
        let Some(member) = Member::of(&call.callee) else { return };
        let Some(method) = self.property_name(&member) else { return };
        if method == "assign"
            && identifier(member.object).is_some_and(|object| object.name == "Object")
        {
            self.object_assign(call);
            return;
        }
        let method = method.as_ref();
        if !matches!(
            method,
            "insertAdjacentHTML" | "write" | "writeln" | "createContextualFragment"
        ) {
            return;
        }
        if matches!(method, "write" | "writeln") && !is_document(member.object) {
            return;
        }
        let Some(tainted) = call.arguments.last() else { return };
        self.report_sink(
            call.span,
            method,
            Value::of(tainted),
            method != "createContextualFragment",
            (method == "insertAdjacentHTML").then_some(member.object),
        );
    }

    /// `Object.assign(element, { innerHTML: value })`
    fn object_assign(&mut self, call: &'a CallExpression<'a>) {
        let receiver = call.arguments.first().and_then(Argument::as_expression);
        for argument in call.arguments.iter().skip(1) {
            let Some(Expression::ObjectExpression(object)) =
                argument.as_expression().map(Expression::without_parentheses)
            else {
                continue;
            };
            for property in &object.properties {
                let (key, value) = match property {
                    ObjectPropertyKind::ObjectProperty(property) => {
                        (&property.key, Value::Expression(property.value.without_parentheses()))
                    }
                    ObjectPropertyKind::MethodProperty(property) => (&property.key, Value::Method),
                    ObjectPropertyKind::SpreadProperty(_) => continue,
                };
                // The original reads `[innerHTML]` as the name `innerHTML`
                let name = match key {
                    PropertyKey::StaticIdentifier(name) => Some(Cow::Borrowed(name.name.as_str())),
                    PropertyKey::StaticStringLiteral(name) => Some(js_text(name.value)),
                    _ => match key.as_expression().map(Expression::without_parentheses) {
                        Some(Expression::Identifier(name)) => {
                            Some(Cow::Borrowed(name.name.as_str()))
                        }
                        Some(Expression::StringLiteral(name)) => Some(js_text(name.value)),
                        _ => None,
                    },
                };
                if let Some(name) = name
                    && DANGEROUS_PROPERTIES.contains(&name.as_ref())
                {
                    self.report_sink(call.span, &name, value, false, receiver);
                }
            }
        }
    }

    fn report_sink(
        &mut self,
        span: Span,
        sink: &str,
        value: Value<'a>,
        sibling_can_see: bool,
        receiver: Option<&'a Expression<'a>>,
    ) {
        if let Value::Expression(expression) = value {
            if sibling_can_see && self.payloads.source_of(expression).is_some() {
                return;
            }
            if self.config.allow_literal_strings && self.is_written_in_code(expression) {
                return;
            }
            if cannot_carry_markup(expression) {
                return;
            }
        }
        if receiver.is_some_and(|receiver| is_inert_holder(self.ctx, receiver)) {
            return;
        }
        let source = match value {
            Value::Expression(expression) => {
                if self.is_sanitized(expression) {
                    return;
                }
                match expression {
                    Expression::Identifier(name) => {
                        Cow::Owned(format!("variable \"{}\"", name.name))
                    }
                    Expression::TemplateLiteral(_) => {
                        Cow::Borrowed("template literal with expressions")
                    }
                    Expression::CallExpression(_) => Cow::Borrowed("function call result"),
                    _ => Cow::Borrowed("dynamic content"),
                }
            }
            Value::Spread | Value::Method => Cow::Borrowed("dynamic content"),
        };
        self.ctx.diagnostic(
            OxcDiagnostic::warn(format!(
                "🔒 CWE-79 OWASP:A05-Injection CVSS:6.1 | Assigning to {sink} with {source} can execute malicious scripts. This is a critical XSS vulnerability. | CRITICAL [SOC2,PCI-DSS,GDPR,ISO27001]\n   Fix: Sanitize with DOMPurify.sanitize() before it reaches {sink}; where the value is plain text, set textContent instead. | https://owasp.org/www-community/attacks/xss/"
            ))
            .with_label(span),
        );
    }

    /// Whether nothing at run time can change the text of the value.
    fn is_written_in_code(&self, expression: &'a Expression<'a>) -> bool {
        let scope = scope_of(expression.node_id(), self.ctx);
        static_string(expression).is_some()
            || self.is_constant_template_call(expression)
            || is_static_expression(expression, scope, self.ctx)
            || self.every_write_is_static(expression)
    }

    /// `template()` where `template` was built from constant strings only.
    fn is_constant_template_call(&self, expression: &'a Expression<'a>) -> bool {
        let Expression::CallExpression(call) = expression else { return false };
        if !call.arguments.is_empty() {
            return false;
        }
        let constant = |arguments: &'a [Argument<'a>]| {
            !arguments.is_empty()
                && arguments
                    .iter()
                    .all(|argument| argument.as_expression().and_then(static_string).is_some())
        };
        let callee = call.callee.without_parentheses();
        if let Expression::CallExpression(factory) = callee {
            return constant(&factory.arguments);
        }
        identifier(callee)
            .and_then(|callee| resolve_initializer(callee, self.ctx))
            .is_some_and(|init| {
                matches!(init, Expression::CallExpression(factory) if constant(&factory.arguments))
            })
    }

    fn every_write_is_static(&self, expression: &'a Expression<'a>) -> bool {
        let Some(variable) = identifier(expression).and_then(|name| variable_of(name, self.ctx))
        else {
            return false;
        };
        let mut writes = writes(variable, self.ctx)
            .filter_map(|write| written_expression(write, self.ctx))
            .peekable();
        writes.peek().is_some()
            && writes.all(|write| {
                is_static_expression(write, scope_of(write.node_id(), self.ctx), self.ctx)
            })
    }

    /// Whether every part of the value is a literal, cannot hold markup, or went through a
    /// sanitizer.
    fn is_sanitized(&mut self, expression: &'a Expression<'a>) -> bool {
        match expression.without_parentheses() {
            Expression::BinaryExpression(binary) => {
                self.is_safe_part(&binary.left) && self.is_safe_part(&binary.right)
            }
            Expression::TemplateLiteral(template) => {
                !template.expressions.is_empty()
                    && template.expressions.iter().all(|part| self.is_safe_part(part))
            }
            Expression::Identifier(name) => {
                let Some(init) = resolve_initializer(name, self.ctx) else { return false };
                let declarator = es_parent(init.node_id(), self.ctx);
                let is_plain = matches!(
                    declarator.kind(),
                    AstKind::VariableDeclarator(declarator)
                        if matches!(declarator.id, BindingPattern::BindingIdentifier(_))
                );
                if !is_plain || self.resolving.contains(&init.node_id()) {
                    return false;
                }
                self.resolving.push(init.node_id());
                let sanitized = self.is_sanitized(init);
                self.resolving.pop();
                sanitized
            }
            Expression::ChainExpression(chain) => match &chain.expression {
                ChainElement::CallExpression(call) => self.is_sanitized_call(call),
                _ => false,
            },
            Expression::AwaitExpression(expression) => self.is_sanitized(&expression.argument),
            Expression::LogicalExpression(logical) => {
                self.is_safe_part(&logical.left) && self.is_safe_part(&logical.right)
            }
            Expression::ConditionalExpression(conditional) => {
                self.is_safe_part(&conditional.consequent)
                    && self.is_safe_part(&conditional.alternate)
            }
            Expression::CallExpression(call) => self.is_sanitized_call(call),
            _ => false,
        }
    }

    fn is_safe_part(&mut self, part: &'a Expression<'a>) -> bool {
        let part = part.without_parentheses();
        static_string(part).is_some() || cannot_carry_markup(part) || self.is_sanitized(part)
    }

    fn is_sanitized_call(&mut self, call: &'a CallExpression<'a>) -> bool {
        // A function of this file is judged by its body, whatever its name is
        if let Some(callee) = identifier(&call.callee)
            && let Some(function) = local_function(self.ctx, callee)
        {
            if self.resolving.contains(&function.node_id()) {
                return false;
            }
            self.resolving.push(function.node_id());
            let sanitized = is_proven_escaper(function)
                || function.returned().is_some_and(|value| self.is_sanitized(value));
            self.resolving.pop();
            return sanitized;
        }
        if self.is_trusted(&call.callee) {
            return true;
        }
        identifier(&call.callee)
            .and_then(|callee| resolve_initializer(callee, self.ctx))
            .is_some_and(|init| self.is_trusted(init))
    }

    /// Whether the callee is a configured sanitizer.
    fn is_trusted(&self, callee: &'a Expression<'a>) -> bool {
        let trusted =
            |name: &str| self.config.trusted_sanitizers.iter().any(|sanitizer| sanitizer == name);
        if let Some(name) = identifier(callee) {
            return trusted(&name.name);
        }
        let Some(member) = Member::of(callee) else { return false };
        let Some(property) = member.property_name() else { return false };
        trusted(&property)
            || identifier(member.object)
                .is_some_and(|object| trusted(&format!("{}.{property}", object.name)))
    }
}

/// Numbers and booleans hold no markup.
fn cannot_carry_markup(expression: &Expression<'_>) -> bool {
    match expression {
        Expression::UnaryExpression(_)
        | Expression::UpdateExpression(_)
        | Expression::PrivateInExpression(_) => true,
        Expression::BinaryExpression(binary) => binary.operator != BinaryOperator::Addition,
        _ => false,
    }
}

/// `document`, `doc`, `iframeDocument`, `frame.contentDocument` and their like.
fn is_document<'a>(object: &'a Expression<'a>) -> bool {
    if let Some(name) = identifier(object) {
        let name = name.name.as_str();
        let stem = name.strip_suffix("ument").unwrap_or(name);
        return stem
            .strip_suffix("doc")
            .or_else(|| stem.strip_suffix("Doc"))
            // Anything before it has to end in a lowercase letter
            .is_some_and(|before| {
                before.is_empty() || before.ends_with(|char: char| char.is_ascii_lowercase())
            });
    }
    Member::of(object).and_then(|member| member.property_name()).is_some_and(|owner| {
        matches!(
            owner.as_ref(),
            "document"
                | "Document"
                | "contentdocument"
                | "contentDocument"
                | "ownerdocument"
                | "ownerDocument"
        )
    })
}

// ----- `local-escaper.js` -----

/// A function of the linted file.
#[derive(Clone, Copy)]
enum LocalFunction<'a> {
    Function(&'a Function<'a>),
    Arrow(&'a ArrowFunctionExpression<'a>),
}

impl<'a> LocalFunction<'a> {
    fn node_id(self) -> NodeId {
        match self {
            Self::Function(function) => function.node_id(),
            Self::Arrow(arrow) => arrow.node_id(),
        }
    }

    fn parameters(self) -> &'a FormalParameters<'a> {
        match self {
            Self::Function(function) => &function.params,
            Self::Arrow(arrow) => &arrow.params,
        }
    }

    /// The value of a function that is nothing but a `return`.
    fn returned(self) -> Option<&'a Expression<'a>> {
        let body = match self {
            Self::Function(function) => function.body.as_deref()?,
            Self::Arrow(arrow) => {
                if let Some(expression) = arrow.get_expression() {
                    return Some(expression.without_parentheses());
                }
                arrow.get_function_body()?
            }
        };
        // ESTree counts `"use strict"` as a statement
        if !body.directives.is_empty() {
            return None;
        }
        let [Statement::ReturnStatement(statement)] = body.statements.as_slice() else {
            return None;
        };
        statement.argument.as_ref().map(Expression::without_parentheses)
    }

    /// The first parameter, if ESTree has it as a plain `Identifier`.
    fn first_parameter(self) -> Option<&'a str> {
        if let Self::Function(function) = self
            && function.this_param.is_some()
        {
            return Some("this");
        }
        let parameter = self.parameters().items.first()?;
        let BindingPattern::BindingIdentifier(name) = &parameter.pattern else { return None };
        (parameter.initializer.is_none()
            && parameter.accessibility.is_none()
            && !parameter.readonly
            && !parameter.r#override)
            .then(|| name.name.as_str())
    }
}

fn local_function<'a>(
    ctx: &LintContext<'a>,
    callee: &IdentifierReference<'a>,
) -> Option<LocalFunction<'a>> {
    let variable = variable_of(callee, ctx)?;
    let declared = variable
        .defs
        .iter()
        .find(|definition| definition.kind == DefinitionKind::FunctionName)
        .and_then(|definition| match ctx.nodes().kind(definition.node) {
            AstKind::Function(function) => Some(LocalFunction::Function(function)),
            _ => None,
        });
    declared.or_else(|| match resolve_initializer(callee, ctx)? {
        Expression::ArrowFunctionExpression(arrow) => Some(LocalFunction::Arrow(arrow)),
        Expression::FunctionExpression(function) => Some(LocalFunction::Function(function)),
        _ => None,
    })
}

/// Whether the function replaces all of `& < > " '` with entities.
fn is_proven_escaper(function: LocalFunction<'_>) -> bool {
    let Some(parameter) = function.first_parameter() else { return false };
    let Some(mut current) = function.returned() else { return false };
    let mut rewritten = 0_u8;
    while let Expression::CallExpression(call) = current
        && let Some(callee) = Member::of(&call.callee)
        && callee.is_named_one_of(&["replace", "replaceAll"])
    {
        let argument = |index: usize| {
            call.arguments
                .get(index)
                .and_then(Argument::as_expression)
                .map(Expression::without_parentheses)
        };
        let Some(character) = argument(0).and_then(matched_character) else { return false };
        let Some(entity) = argument(1).and_then(static_string) else { return false };
        if !is_entity(&entity) {
            return false;
        }
        rewritten |= match character {
            '&' => 1,
            '<' => 2,
            '>' => 4,
            '"' => 8,
            '\'' => 16,
            _ => 0,
        };
        current = callee.object;
    }
    // `String(value)` still reads the value
    if let Expression::CallExpression(call) = current
        && identifier(&call.callee).is_some_and(|callee| callee.name == "String")
        && call.arguments.len() == 1
        && let Some(argument) = call.arguments[0].as_expression()
    {
        current = argument.without_parentheses();
    }
    matches!(current, Expression::Identifier(name) if name.name == parameter) && rewritten == 31
}

/// The one character that a `replace` pattern matches everywhere.
fn matched_character<'a>(pattern: &'a Expression<'a>) -> Option<char> {
    let text = match pattern {
        Expression::RegExpLiteral(literal) => {
            if !literal.regex.flags.contains(RegExpFlags::G) {
                return None;
            }
            Cow::Borrowed(literal.regex.pattern.text.as_str())
        }
        _ => static_string(pattern)?,
    };
    let mut chars = text.chars();
    let first = chars.next()?;
    (chars.next().is_none() && first.len_utf16() == 1).then_some(first)
}

/// `&name;`, `&#12;` or `&#x1f;`
fn is_entity(text: &str) -> bool {
    let Some(name) = text.strip_prefix('&').and_then(|text| text.strip_suffix(';')) else {
        return false;
    };
    if let Some(number) = name.strip_prefix('#') {
        return match number.strip_prefix(['x', 'X']) {
            Some(hex) => !hex.is_empty() && hex.bytes().all(|byte| byte.is_ascii_hexdigit()),
            None => !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit()),
        };
    }
    name.starts_with(|char: char| char.is_ascii_alphabetic())
        && name.bytes().all(|byte| byte.is_ascii_alphanumeric())
}

// ----- `inert-holder.js` -----

const TRANSIT: [&str; 4] = ["content", "body", "head", "documentElement"];

/// Whether markup written into the receiver can never run.
fn is_inert_holder<'a>(ctx: &LintContext<'a>, receiver: &'a Expression<'a>) -> bool {
    let mut base = receiver.without_parentheses();
    while let Some(member) = Member::of(base)
        && member.is_named_one_of(&TRANSIT)
    {
        base = member.object;
    }
    if let Expression::CallExpression(_) = base {
        return holder_kind(ctx, base).is_some();
    }
    let Some(name) = identifier(base) else { return false };
    let Some(init) = bound_value(ctx, name) else { return false };
    match holder_kind(ctx, init) {
        None => false,
        // A `<style>` element never runs markup
        Some(Holder::Style) => true,
        Some(Holder::Element) => variable_of(name, ctx).is_some_and(|variable| {
            references(variable, ctx).all(|reference| {
                reference.is_init || only_reads_strings(ctx, reference.identifier.node)
            })
        }),
    }
}

/// The value of a plain `const name = value` with no other declaration.
fn bound_value<'a>(
    ctx: &LintContext<'a>,
    identifier: &IdentifierReference<'a>,
) -> Option<&'a Expression<'a>> {
    let declarator = declarator_of(variable_of(identifier, ctx)?, ctx)?;
    if !matches!(declarator.id, BindingPattern::BindingIdentifier(_)) {
        return None;
    }
    declarator.init.as_ref().map(Expression::without_parentheses)
}

/// A call of a method with one of these names.
fn method_call<'a>(
    expression: &'a Expression<'a>,
    names: &[&str],
) -> Option<(&'a CallExpression<'a>, &'a Expression<'a>)> {
    let Expression::CallExpression(call) = expression else { return None };
    let callee = Member::of(&call.callee)?;
    callee.is_named_one_of(names).then_some((call, callee.object))
}

fn is_inert_document<'a>(ctx: &LintContext<'a>, expression: &'a Expression<'a>) -> bool {
    if method_call(expression, &["createHTMLDocument", "createDocument"]).is_some() {
        return true;
    }
    let Some((_, mut parser)) = method_call(expression, &["parseFromString"]) else {
        return false;
    };
    if let Some(name) = identifier(parser) {
        let Some(init) = bound_value(ctx, name) else { return false };
        parser = init;
    }
    matches!(parser, Expression::NewExpression(new)
        if identifier(&new.callee).is_some_and(|callee| callee.name == "DOMParser"))
}

enum Holder {
    Style,
    /// A document, a `<template>`, or an element of an inert document.
    Element,
}

fn holder_kind<'a>(ctx: &LintContext<'a>, expression: &'a Expression<'a>) -> Option<Holder> {
    if is_inert_document(ctx, expression) {
        return Some(Holder::Element);
    }
    let (call, owner) = method_call(expression, &["createElement"])?;
    let tag = call.arguments.first().and_then(Argument::as_expression).and_then(static_string);
    match tag.as_deref() {
        Some("template") => return Some(Holder::Element),
        Some("style") => return Some(Holder::Style),
        _ => {}
    }
    let owner_document = match identifier(owner) {
        Some(name) => bound_value(ctx, name)?,
        None => owner,
    };
    is_inert_document(ctx, owner_document).then_some(Holder::Element)
}

/// Whether this use of the holder only reads or writes text inside it.
fn only_reads_strings(ctx: &LintContext<'_>, node_id: NodeId) -> bool {
    let parent = es_parent(node_id, ctx);
    let Some(member) = Member::of_kind(parent.kind()) else { return false };
    let Some(name) = member.property_name() else { return false };
    let name = name.as_ref();
    if matches!(
        name,
        "textContent"
            | "innerText"
            | "innerHTML"
            | "outerHTML"
            | "getAttribute"
            | "hasAttribute"
            | "tagName"
            | "nodeName"
            | "insertAdjacentHTML"
    ) {
        return true;
    }
    if TRANSIT.contains(&name) {
        return only_reads_strings(ctx, parent.id());
    }
    if name != "querySelector" {
        return false;
    }
    let call = es_parent(parent.id(), ctx);
    matches!(call.kind(), AstKind::CallExpression(found)
        if found.callee.without_parentheses().node_id() == parent.id())
        && only_reads_strings(ctx, call.id())
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoInnerhtml>();
}
