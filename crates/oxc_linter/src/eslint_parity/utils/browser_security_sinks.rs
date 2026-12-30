//! Calls that run or write a string, and where the string comes from: `utils/dynamic-code-sinks.js` and
//! `utils/payload-source.js` of the plugin, and the safety checker of the devkit.

use std::borrow::Cow;

use cow_utils::CowUtils;

use oxc_ast::{AstKind, ast::*};
use oxc_diagnostics::OxcDiagnostic;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};
use oxc_syntax::operator::BinaryOperator;

use super::{
    browser_security::*, browser_security_scope::*, js_text::js_text, scope_manager::DefinitionKind,
};
use crate::{context::LintContext, eslint_parity::source_code::is_whitespace};

/// A call that runs a string as code.
pub struct DynamicCodeSink<'a> {
    pub kind: SinkKind,
    /// `eval`, `Function` or `execScript`. A timer has none.
    pub name: Option<&'static str>,
    pub label: Cow<'static, str>,
    pub code_arguments: &'a [Argument<'a>],
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SinkKind {
    Direct,
    Indirect,
    Timer,
}

const GLOBAL_RECEIVERS: [&str; 4] = ["window", "self", "globalThis", "global"];

const TIMER_NAMES: [&str; 3] = ["setTimeout", "setInterval", "setImmediate"];

fn dynamic_code_name(name: &str) -> Option<&'static str> {
    ["eval", "Function", "execScript"].into_iter().find(|known| *known == name)
}

fn bare_global<'a>(expression: &'a Expression<'a>, ctx: &LintContext<'a>) -> Option<&'static str> {
    let identifier = identifier(expression)?;
    let name = dynamic_code_name(&identifier.name)?;
    declared_variable(identifier, ctx).is_none().then_some(name)
}

/// Whether the expression is `window`, `self`, `globalThis` or `global`, and nothing shadows it.
fn is_global_receiver<'a>(expression: &'a Expression<'a>, ctx: &LintContext<'a>) -> bool {
    identifier(expression).is_some_and(|identifier| {
        GLOBAL_RECEIVERS.contains(&identifier.name.as_str())
            && declared_variable(identifier, ctx).is_none()
    })
}

fn qualified_global<'a>(
    expression: &'a Expression<'a>,
    ctx: &LintContext<'a>,
) -> Option<&'static str> {
    let member = Member::of(expression)?;
    if !is_global_receiver(member.object, ctx) {
        return None;
    }
    match member.key {
        // A computed key counts only as a quoted string, and `window.#eval` counts as `eval`
        MemberKey::Identifier(name) | MemberKey::Private(name) => dynamic_code_name(name),
        MemberKey::Computed(Expression::StringLiteral(key)) => {
            dynamic_code_name(&js_text(key.value))
        }
        MemberKey::Computed(_) => None,
    }
}

/// `x.constructor.constructor` is `Function`.
fn constructor_chain<'a>(expression: &'a Expression<'a>) -> Option<&'static str> {
    let constructor_access = |expression: &'a Expression<'a>| {
        Member::of(expression).filter(|member| member.is_named_one_of(&["constructor"]))
    };
    let outer = constructor_access(expression)?;
    constructor_access(outer.object).map(|_| "Function")
}

fn aliased_global<'a>(
    expression: &'a Expression<'a>,
    ctx: &LintContext<'a>,
) -> Option<&'static str> {
    let init = resolve_initializer(identifier(expression)?, ctx)?;
    bare_global(init, ctx)
        .or_else(|| qualified_global(init, ctx))
        .or_else(|| constructor_chain(init))
}

fn is_provable_string(expression: &Expression<'_>) -> bool {
    match expression.without_parentheses() {
        Expression::StringLiteral(_) | Expression::TemplateLiteral(_) => true,
        Expression::BinaryExpression(binary) => {
            binary.operator == BinaryOperator::Addition
                && (is_provable_string(&binary.left) || is_provable_string(&binary.right))
        }
        _ => false,
    }
}

fn timer_name<'a>(callee: &'a Expression<'a>, ctx: &LintContext<'a>) -> Option<&'static str> {
    let known = |name: &str| TIMER_NAMES.into_iter().find(|known| *known == name);
    if let Some(identifier) = identifier(callee) {
        let name = known(&identifier.name)?;
        return declared_variable(identifier, ctx).is_none().then_some(name);
    }
    let member = Member::of(callee)?;
    if !is_global_receiver(member.object, ctx) {
        return None;
    }
    known(&member.property_name()?)
}

/// Reads a `CallExpression` or `NewExpression` as a sink.
///
/// @param `is_call` - A timer only counts as a call, never with `new`.
pub fn dynamic_code_sink<'a>(
    callee: &'a Expression<'a>,
    arguments: &'a [Argument<'a>],
    is_call: bool,
    ctx: &LintContext<'a>,
) -> Option<DynamicCodeSink<'a>> {
    let sink = |kind, name: &'static str| DynamicCodeSink {
        kind,
        name: Some(name),
        label: Cow::Borrowed(if name == "Function" { "Function constructor" } else { name }),
        code_arguments: arguments,
    };
    if let Some(name) = bare_global(callee, ctx) {
        return Some(sink(SinkKind::Direct, name));
    }
    let sequence = || match callee.without_parentheses() {
        Expression::SequenceExpression(sequence) => bare_global(sequence.expressions.last()?, ctx),
        _ => None,
    };
    if let Some(name) = qualified_global(callee, ctx)
        .or_else(|| constructor_chain(callee))
        .or_else(sequence)
        .or_else(|| aliased_global(callee, ctx))
    {
        return Some(sink(SinkKind::Indirect, name));
    }
    if !is_call {
        return None;
    }
    let timer = timer_name(callee, ctx)?;
    if !arguments.first()?.as_expression().is_some_and(is_provable_string) {
        return None;
    }
    Some(DynamicCodeSink {
        kind: SinkKind::Timer,
        name: None,
        label: Cow::Owned(format!("{timer} with string")),
        code_arguments: &arguments[..1],
    })
}

/// The kind of object whose messages an event handler reads.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PayloadSource {
    WebSocket,
    Worker,
    FileReader,
    PostMessage,
}

/// What a name was constructed as.
enum Receiver {
    Constructed(PayloadSource),
    /// Declared, but not as one known object.
    Shadowed,
}

/// `createReceiverResolver` of the devkit. `None` means that no code declares the name.
fn resolve_receiver(
    identifier: &IdentifierReference<'_>,
    ctx: &LintContext<'_>,
) -> Option<Receiver> {
    let variable = variable_of(identifier, ctx).filter(|variable| !variable.defs.is_empty())?;
    let source = initializer_of(variable, ctx).and_then(|(_, init)| constructed_source(init));
    Some(source.map_or(Receiver::Shadowed, Receiver::Constructed))
}

/// `new WebSocket(…)` and its like.
fn constructed_source(expression: &Expression<'_>) -> Option<PayloadSource> {
    let Expression::NewExpression(new) = expression.without_parentheses() else { return None };
    let Expression::Identifier(callee) = new.callee.without_parentheses() else { return None };
    match callee.name.as_str() {
        "WebSocket" => Some(PayloadSource::WebSocket),
        "Worker" | "SharedWorker" => Some(PayloadSource::Worker),
        "FileReader" => Some(PayloadSource::FileReader),
        _ => None,
    }
}

fn receiver_source<'a>(
    receiver: &'a Expression<'a>,
    ctx: &LintContext<'a>,
) -> Option<PayloadSource> {
    let Some(identifier) = identifier(receiver) else { return constructed_source(receiver) };
    match resolve_receiver(identifier, ctx) {
        None => {
            matches!(identifier.name.as_str(), "window" | "self" | "globalThis" | "parent" | "top")
                .then_some(PayloadSource::PostMessage)
        }
        Some(Receiver::Shadowed) => None,
        Some(Receiver::Constructed(source)) => Some(source),
    }
}

/// The source of the event handler that a `node` registers, with the handler itself.
fn registered_handler<'a>(
    kind: AstKind<'a>,
    ctx: &LintContext<'a>,
) -> Option<(PayloadSource, &'a Expression<'a>)> {
    let (source, handler) = match kind {
        AstKind::AssignmentExpression(assignment) => {
            let target = Member::of_target(&assignment.left)?;
            let property = target.property_name()?;
            let source = receiver_source(target.object, ctx)?;
            let is_handler = match source {
                PayloadSource::FileReader => matches!(property.as_ref(), "onload" | "onloadend"),
                _ => property == "onmessage",
            };
            if !is_handler {
                return None;
            }
            (source, &assignment.right)
        }
        AstKind::CallExpression(call) => {
            let callee = Member::of(&call.callee)?;
            if !callee.is_named_one_of(&["addEventListener"]) {
                return None;
            }
            let Some(Expression::StringLiteral(event)) = call
                .arguments
                .first()
                .and_then(Argument::as_expression)
                .map(Expression::without_parentheses)
            else {
                return None;
            };
            let source = receiver_source(callee.object, ctx)?;
            let event = js_text(event.value);
            let is_handled = match source {
                PayloadSource::FileReader => matches!(event.as_ref(), "load" | "loadend"),
                _ => event == "message",
            };
            if !is_handled {
                return None;
            }
            (source, call.arguments.get(1)?.as_expression()?)
        }
        _ => return None,
    };
    let handler = handler.without_parentheses();
    has_plain_first_parameter(handler).then_some((source, handler))
}

/// Whether this is a function whose first ESTree parameter is an `Identifier`.
fn has_plain_first_parameter(handler: &Expression<'_>) -> bool {
    let parameters = match handler {
        Expression::ArrowFunctionExpression(arrow) => &arrow.params,
        Expression::FunctionExpression(function) => {
            // TypeScript's `this` is the first parameter in ESTree
            if function.this_param.is_some() {
                return true;
            }
            &function.params
        }
        _ => return false,
    };
    parameters.items.first().is_some_and(|parameter| {
        matches!(parameter.pattern, BindingPattern::BindingIdentifier(_))
            && parameter.initializer.is_none()
            && parameter.accessibility.is_none()
            && !parameter.readonly
            && !parameter.r#override
    })
}

/// `payloadRoot` of the devkit: the identifier that a member chain starts from.
pub fn payload_root<'a>(expression: &'a Expression<'a>) -> Option<&'a IdentifierReference<'a>> {
    let mut current = expression;
    while let Some(member) = Member::of(current) {
        current = member.object;
    }
    identifier(current)
}

/// Tells which handler's message a value reads.
///
/// The rules build it once per file, because it has to know every handler up front.
pub struct PayloadResolver<'a, 'c> {
    ctx: &'c LintContext<'a>,
    /// Handlers, the smallest first, so the innermost one wins.
    handlers: Vec<(PayloadSource, NodeId, Span)>,
}

impl<'a, 'c> PayloadResolver<'a, 'c> {
    pub fn new(ctx: &'c LintContext<'a>) -> Self {
        let mut handlers: Vec<_> = ctx
            .nodes()
            .iter()
            .filter_map(|node| registered_handler(node.kind(), ctx))
            .map(|(source, handler)| (source, handler.node_id(), handler.span()))
            .collect();
        handlers.sort_by_key(|(_, _, span)| span.size());
        Self { ctx, handlers }
    }

    /// The source of the value, or `None` if it is no handler's message.
    pub fn source_of(&self, expression: &'a Expression<'a>) -> Option<PayloadSource> {
        let expression = expression.without_parentheses();
        self.handler_payload(expression)
            .or_else(|| self.reader_result(expression))
            .or_else(|| self.port_payload(expression))
    }

    /// The functions that declare the name a value starts from as a parameter.
    fn root_parameters(&self, expression: &'a Expression<'a>) -> impl Iterator<Item = NodeId> {
        payload_root(expression)
            .and_then(|root| variable_of(root, self.ctx))
            .into_iter()
            .flat_map(|variable| &variable.defs)
            .filter(|definition| definition.kind == DefinitionKind::Parameter)
            .map(|definition| definition.node)
    }

    fn handler_payload(&self, expression: &'a Expression<'a>) -> Option<PayloadSource> {
        let span = expression.span();
        let mut around =
            self.handlers.iter().filter(|(_, _, handler)| handler.contains_inclusive(span));
        let first = around.next()?;
        std::iter::once(first)
            .chain(around)
            .find(|(_, handler, _)| {
                self.root_parameters(expression).any(|function| function == *handler)
            })
            .map(|(source, _, _)| *source)
    }

    /// `reader.result`, with anything read from it.
    fn reader_result(&self, expression: &'a Expression<'a>) -> Option<PayloadSource> {
        let mut current = Member::of(expression)?;
        while let Some(object) = Member::of(current.object) {
            current = object;
        }
        if !current.is_named_one_of(&["result"]) {
            return None;
        }
        matches!(
            resolve_receiver(identifier(current.object)?, self.ctx),
            Some(Receiver::Constructed(PayloadSource::FileReader))
        )
        .then_some(PayloadSource::FileReader)
    }

    /// The message of a `SharedWorker`'s port.
    fn port_payload(&self, expression: &'a Expression<'a>) -> Option<PayloadSource> {
        self.root_parameters(expression)
            .any(|function| self.is_port_handler(function))
            .then_some(PayloadSource::Worker)
    }

    /// `port.onmessage = fn` or `port.addEventListener("message", fn)` of a worker.
    fn is_port_handler(&self, function: NodeId) -> bool {
        match es_parent(function, self.ctx).kind() {
            AstKind::AssignmentExpression(assignment) => {
                assignment.right.without_parentheses().node_id() == function
                    && Member::of_target(&assignment.left).is_some_and(|target| {
                        target.is_named_one_of(&["onmessage"]) && self.is_worker_port(target.object)
                    })
            }
            AstKind::CallExpression(call) => {
                let argument = |index: usize| {
                    call.arguments
                        .get(index)
                        .and_then(Argument::as_expression)
                        .map(Expression::without_parentheses)
                };
                argument(1).is_some_and(|handler| handler.node_id() == function)
                    && Member::of(&call.callee).is_some_and(|callee| {
                        callee.is_named_one_of(&["addEventListener"])
                            && argument(0)
                                .and_then(static_string)
                                .is_some_and(|name| name == "message")
                            && self.is_worker_port(callee.object)
                    })
            }
            _ => false,
        }
    }

    fn is_worker_port(&self, expression: &'a Expression<'a>) -> bool {
        Member::of(expression).is_some_and(|port| {
            port.is_named_one_of(&["port"])
                && match identifier(port.object) {
                    Some(owner) => matches!(
                        resolve_receiver(owner, self.ctx),
                        Some(Receiver::Constructed(PayloadSource::Worker))
                    ),
                    None => constructed_source(port.object) == Some(PayloadSource::Worker),
                }
        })
    }
}

/// Reports each HTML sink that receives a handler's message.
///
/// The four `no-…-innerhtml` rules of one message source each call it once per file.
///
/// @param `source` - The handler whose messages count.
/// @param `accepts` - An extra condition on the value that reaches the sink.
/// @param `message` - Builds the report text from the name of the sink.
pub fn report_message_sinks<'a>(
    source: PayloadSource,
    accepts: impl Fn(&'a Expression<'a>) -> bool,
    message: impl Fn(&str) -> String,
    ctx: &LintContext<'a>,
) {
    let payloads = PayloadResolver::new(ctx);
    let reaches = |value: &'a Expression<'a>| {
        payloads.source_of(value) == Some(source) && accepts(value.without_parentheses())
    };
    let report = |span: Span, sink: &str| {
        ctx.diagnostic(OxcDiagnostic::warn(message(sink)).with_label(span));
    };
    for node in ctx.nodes().iter() {
        match node.kind() {
            AstKind::AssignmentExpression(assignment) => {
                let Some(target) = Member::of_target(&assignment.left) else { continue };
                let Some(sink) = target.property_name() else { continue };
                if matches!(sink.as_ref(), "innerHTML" | "outerHTML") && reaches(&assignment.right)
                {
                    report(assignment.span, &sink);
                }
            }
            AstKind::CallExpression(call) => {
                let Some(callee) = Member::of(&call.callee) else { continue };
                let Some(sink) = callee.property_name() else { continue };
                if matches!(sink.as_ref(), "insertAdjacentHTML" | "write" | "writeln")
                    && call.arguments.iter().filter_map(Argument::as_expression).any(&reaches)
                {
                    report(call.span, &sink);
                }
            }
            _ => {}
        }
    }
}

/// Whether the devkit's safety checker accepts a node: it has a comment such as `@safe`, or it
/// sits in a call that looks like a database client.
///
/// @param `annotations` - Comment words from the config, besides the usual ones.
pub fn is_input_safe(node_id: NodeId, annotations: &[String], ctx: &LintContext<'_>) -> bool {
    has_safe_annotation(node_id, annotations, ctx) || is_in_orm_call(node_id, ctx)
}

/// The comments that have no token between them and `start`.
fn comments_before<'a>(start: u32, ctx: &LintContext<'a>) -> impl Iterator<Item = &'a str> {
    let source = ctx.source_text();
    let comments = ctx.semantic().comments();
    let mut index = comments.partition_point(|comment| comment.span.end <= start);
    let mut at = start as usize;
    std::iter::from_fn(move || {
        let comment = comments.get(index.checked_sub(1)?)?;
        if !source[comment.span.end as usize..at].chars().all(is_whitespace) {
            return None;
        }
        index -= 1;
        at = comment.span.start as usize;
        Some(comment.content_span().source_text(source))
    })
}

fn has_safe_annotation(node_id: NodeId, annotations: &[String], ctx: &LintContext<'_>) -> bool {
    let has_annotation = |comment: &str| {
        let comment = comment.cow_to_lowercase();
        // `@safe` also matches the longer words of the devkit's list
        [
            "@safe",
            "@validated",
            "@sanitized",
            "@trusted",
            "@escaped",
            "@clean",
            "@verified",
            "@timing-safe",
        ]
        .iter()
        .any(|annotation| comment.contains(annotation))
            || annotations
                .iter()
                .any(|annotation| comment.contains(annotation.cow_to_lowercase().as_ref()))
    };
    let mut current = node_id;
    loop {
        let node = ctx.nodes().get_node(current);
        // ESLint's `Program` spans the whole file, so no comment stands before it
        if matches!(node.kind(), AstKind::Program(_)) {
            return false;
        }
        if comments_before(node.kind().span().start, ctx).any(has_annotation) {
            return true;
        }
        if matches!(
            node.kind(),
            AstKind::Function(_)
                | AstKind::ArrowFunctionExpression(_)
                | AstKind::MethodDefinition(_)
        ) {
            return false;
        }
        current = es_parent(current, ctx).id();
    }
}

/// Whether a call around the node is, by its text or name, a database query.
fn is_in_orm_call(node_id: NodeId, ctx: &LintContext<'_>) -> bool {
    let mut current = node_id;
    loop {
        let node = ctx.nodes().get_node(current);
        if let AstKind::CallExpression(call) = node.kind()
            && (has_orm_pattern(ctx.source_range(call.span)) || is_orm_receiver(&call.callee))
        {
            return true;
        }
        if matches!(node.kind(), AstKind::Program(_)) {
            return false;
        }
        current = es_parent(current, ctx).id();
    }
}

fn has_orm_pattern(text: &str) -> bool {
    [
        "prisma.",
        ".findUnique(",
        ".findFirst(",
        ".findMany(",
        ".create(",
        ".createMany(",
        ".update(",
        ".updateMany(",
        ".upsert(",
        ".delete(",
        ".deleteMany(",
        ".aggregate(",
        ".groupBy(",
        ".count(",
        ".createQueryBuilder(",
        ".getRepository(",
        ".find(",
        ".findOne(",
        ".findOneBy(",
        ".save(",
        ".remove(",
        ".softDelete(",
        "Model.findAll",
        "Model.findOne",
        "Model.findByPk",
        "Model.create",
        "Model.update",
        "Model.destroy",
        ".where(",
        ".andWhere(",
        ".orWhere(",
        ".whereIn(",
        ".whereNotIn(",
        ".whereBetween(",
        ".insert(",
        ".returning(",
        ".findById(",
        ".findByIdAndUpdate(",
        ".findByIdAndDelete(",
        ".find({",
        ".findOne({",
        ".updateOne({",
        ".updateMany({",
        ".deleteOne({",
        ".deleteMany({",
    ]
    .iter()
    .any(|pattern| text.contains(pattern))
}

/// Whether the dotted path of the callee starts with `prisma`, `db` and their like.
fn is_orm_receiver<'a>(callee: &'a Expression<'a>) -> bool {
    let Some(member) = Member::of(callee) else { return false };
    let mut parts = Vec::new();
    let mut current = member;
    let root = loop {
        match current.key {
            MemberKey::Identifier(name) => parts.push(name),
            // A computed name counts too
            MemberKey::Computed(key) => parts.extend(identifier(key).map(|key| key.name.as_str())),
            MemberKey::Private(_) => {}
        }
        match Member::of(current.object) {
            Some(object) => current = object,
            None => break current.object,
        }
    };
    parts.extend(identifier(root).map(|root| root.name.as_str()));
    parts.reverse();
    let path = parts.join(".");
    let path = path.cow_to_lowercase();
    ["prisma", "sequelize", "knex", "db", "repository", "model"]
        .iter()
        .any(|orm| path.starts_with(orm))
}
