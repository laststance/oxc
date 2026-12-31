use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{AstKind, ast::*};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::{Kind, Token};
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{ast_utils::get_static_property_name, eslint_a::is_global_reference},
    fixer::{RuleFix, RuleFixer},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct PreserveCaughtError(Box<Config>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Config {
    /// Report `catch {}` without a parameter too, if it throws a new error.
    require_catch_parameter: bool,
    /// More error classes that take `{ cause }`.
    error_class_names: Vec<ErrorClass>,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(untagged)]
enum ErrorClass {
    /// The options are the second argument.
    Name(String),
    #[serde(rename_all = "camelCase")]
    At {
        name: String,
        /// Which argument takes the options, counted from 1.
        argument_position: u32,
    },
}

const BUILT_IN_ERRORS: [&str; 8] = [
    "Error",
    "EvalError",
    "RangeError",
    "ReferenceError",
    "SyntaxError",
    "TypeError",
    "URIError",
    "AggregateError",
];

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires a new error thrown in `catch` to take the caught error as its `cause`.
    ///
    /// ### Why is this bad?
    ///
    /// Without `cause`, the stack and the message of the first error are lost, and so is the
    /// reason for the failure.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// try {
    ///   run();
    /// } catch (error) {
    ///   throw new Error("Failed to run");
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// try {
    ///   run();
    /// } catch (error) {
    ///   throw new Error("Failed to run", { cause: error });
    /// }
    /// ```
    PreserveCaughtError,
    eslint,
    suspicious,
    tokens,
    suggestion,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow losing the caught error when a custom error is thrown.",
);

/// The message of the only suggestion.
const INCLUDE_CAUSE: &str =
    "Include the original caught error as the `cause` of the symptom error.";

/// The `new Error()` or `Error()` that a `throw` statement throws.
struct Thrown<'c, 'a> {
    span: Span,
    callee: &'c Expression<'a>,
    arguments: &'c [Argument<'a>],
}

/// The `catch` that a statement is in, unless a function or a static block comes first.
fn parent_catch<'c, 'a>(
    node: &AstNode<'a>,
    ctx: &'c LintContext<'a>,
) -> Option<(&'c AstNode<'a>, &'c CatchClause<'a>)> {
    for around in ctx.nodes().ancestors(node.id()) {
        match around.kind() {
            AstKind::CatchClause(clause) => return Some((around, clause)),
            AstKind::Function(_)
            | AstKind::ArrowFunctionExpression(_)
            | AstKind::StaticBlock(_) => return None,
            _ => {}
        }
    }
    None
}

/// Whether the options already name a cause, as far as that can be told.
enum Cause<'c, 'a> {
    /// The options are too hard to read.
    Unknown,
    Missing,
    /// The last property named `cause`, and whether it is the only one.
    Given(&'c ObjectPropertyKind<'a>, bool),
}

fn cause_of<'c, 'a>(arguments: &'c [Argument<'a>], options_at: usize) -> Cause<'c, 'a> {
    // A spread up to there moves the arguments around
    if arguments.iter().position(Argument::is_spread).is_some_and(|at| at <= options_at) {
        return Cause::Unknown;
    }
    let Some(options) = arguments.get(options_at).and_then(Argument::as_expression) else {
        return Cause::Missing;
    };
    let Expression::ObjectExpression(options) = options.without_parentheses() else {
        return Cause::Unknown;
    };
    if options.properties.iter().any(ObjectPropertyKind::is_spread) {
        return Cause::Unknown;
    }
    let mut causes = options.properties.iter().filter(|property| {
        let key = match property {
            ObjectPropertyKind::ObjectProperty(property) => &property.key,
            ObjectPropertyKind::MethodProperty(method) => &method.key,
            ObjectPropertyKind::SpreadProperty(_) => return false,
        };
        get_static_property_name(key).is_some_and(|name| name == "cause")
    });
    let Some(first) = causes.next() else { return Cause::Missing };
    match causes.next_back() {
        Some(last) => Cause::Given(last, false),
        None => Cause::Given(first, true),
    }
}

/// The last `)` that closes around `token` before `end`, or `token` itself.
fn after_parentheses<'c>(token: &'c Token, end: u32, ctx: &'c LintContext) -> &'c Token {
    let source_code = ctx.source_code();
    let mut token = token;
    while let Some(next) = source_code.token_after(token.end())
        && next.end() <= end
        && next.kind() == Kind::RParen
    {
        token = next;
    }
    token
}

/// Puts arguments into a call that has none.
fn add_arguments(thrown: &Thrown, text: &str, ctx: &LintContext) -> Option<RuleFix> {
    let source_code = ctx.source_code();
    let closing = source_code.last_token(thrown.span)?;
    let callee = source_code.last_token(thrown.callee.without_parentheses().span())?;
    let opening = source_code
        .tokens_in(Span::new(callee.end(), closing.start().max(callee.end())))
        .iter()
        .find(|token| token.kind() == Kind::LParen);
    let fixer = RuleFixer::new(FixKind::Suggestion, ctx);
    Some(if let Some(paren) = opening {
        fixer.insert_text_after_range(paren.span(), text.to_string())
    } else {
        let at = after_parentheses(callee, closing.end(), ctx);
        fixer.insert_text_after_range(at.span(), format!("({text})"))
    })
}

/// Puts arguments behind the last one of a call.
fn append_arguments(thrown: &Thrown, text: String, ctx: &LintContext) -> Option<RuleFix> {
    let source_code = ctx.source_code();
    let last = thrown.arguments.last()?.as_expression()?.without_parentheses();
    let last = source_code.last_token(last.span())?;
    let closing = source_code.last_token(thrown.span)?;
    let before_closing = source_code.token_before(closing.start())?;
    let at = after_parentheses(last, before_closing.end(), ctx);
    let fixer = RuleFixer::new(FixKind::Suggestion, ctx);
    Some(fixer.insert_text_after_range(at.span(), text))
}

/// Puts `cause` into options that are written out.
fn add_to_options(options: &Argument, name: &str, ctx: &LintContext) -> Option<RuleFix> {
    let Expression::ObjectExpression(options) = options.as_expression()?.without_parentheses()
    else {
        return None;
    };
    let fixer = RuleFixer::new(FixKind::Suggestion, ctx);
    Some(if let Some(last) = options.properties.last() {
        fixer.insert_text_after_range(last.span(), format!(", cause: {name}"))
    } else {
        let brace = Span::sized(options.span.start, 1);
        fixer.insert_text_after_range(brace, format!("cause: {name}"))
    })
}

/// The fix that adds the caught error as the cause.
fn include_cause(
    thrown: &Thrown,
    name: &str,
    built_in: Option<&str>,
    options_at: usize,
    ctx: &LintContext,
) -> Option<RuleFix> {
    let arguments = thrown.arguments;
    let cause = format!("{{ cause: {name} }}");
    match built_in {
        Some("AggregateError") => match arguments {
            [] => add_arguments(thrown, &format!("[], \"\", {cause}"), ctx),
            [_] => append_arguments(thrown, format!(", \"\", {cause}"), ctx),
            [_, _] => append_arguments(thrown, format!(", {cause}"), ctx),
            [_, _, options, ..] => add_to_options(options, name, ctx),
        },
        Some(_) => match arguments {
            [] => add_arguments(thrown, &format!("\"\", {cause}"), ctx),
            [_] => append_arguments(thrown, format!(", {cause}"), ctx),
            [_, options, ..] => add_to_options(options, name, ctx),
        },
        // What a class of the config takes before its options is unknown
        None if arguments.len() < options_at => None,
        None => match arguments.get(options_at) {
            Some(options) => add_to_options(options, name, ctx),
            None if arguments.is_empty() => add_arguments(thrown, &cause, ctx),
            None => append_arguments(thrown, format!(", {cause}"), ctx),
        },
    }
}

impl PreserveCaughtError {
    /// Which argument takes the options, counted from 0, for a class of the config.
    fn configured(&self, name: &str) -> Option<usize> {
        self.0.error_class_names.iter().rev().find_map(|class| match class {
            ErrorClass::Name(class) => (class == name).then_some(1),
            ErrorClass::At { name: class, argument_position } => {
                (class == name).then(|| argument_position.saturating_sub(1) as usize)
            }
        })
    }

    fn check<'a>(&self, node: &AstNode<'a>, argument: &Expression<'a>, ctx: &LintContext<'a>) {
        let Some((catch_node, clause)) = parent_catch(node, ctx) else { return };
        let (span, callee, arguments) = match argument.without_parentheses() {
            Expression::NewExpression(new) => (new.span, &new.callee, &new.arguments),
            Expression::CallExpression(call) => (call.span, &call.callee, &call.arguments),
            _ => return,
        };
        let thrown = Thrown { span, callee, arguments };
        let callee = thrown.callee.without_parentheses();
        let built_in = match callee {
            Expression::Identifier(id)
                if BUILT_IN_ERRORS.contains(&id.name.as_str())
                    && is_global_reference(ctx.scope_manager(), &id.name, id.node_id()) =>
            {
                Some(id.name.as_str())
            }
            _ => None,
        };
        let options_at = match built_in {
            Some("AggregateError") => 2,
            Some(_) => 1,
            None => {
                let class = match callee {
                    Expression::Identifier(id) => id.name.as_str(),
                    Expression::StaticMemberExpression(member) => member.property.name.as_str(),
                    _ => return,
                };
                let Some(options_at) = self.configured(class) else { return };
                options_at
            }
        };

        let Some(parameter) = &clause.param else {
            if self.0.require_catch_parameter {
                ctx.diagnostic(
                    OxcDiagnostic::warn(
                        "The caught error is not accessible because the catch clause lacks the error parameter. Start referencing the caught error using the catch parameter.",
                    )
                    .with_label(node.kind().span()),
                );
            }
            return;
        };
        let BindingPattern::BindingIdentifier(id) = &parameter.pattern else {
            ctx.diagnostic(
                OxcDiagnostic::warn(
                    "Re-throws cannot preserve the caught error as a part of it is being lost due to destructuring.",
                )
                .with_label(clause.span),
            );
            return;
        };
        let name = id.name.as_str();

        match cause_of(thrown.arguments, options_at) {
            Cause::Unknown => {}
            Cause::Missing => {
                let diagnostic = OxcDiagnostic::warn(
                    "There is no `cause` attached to the symptom error being thrown.",
                )
                .with_label(node.kind().span());
                match include_cause(&thrown, name, built_in, options_at, ctx) {
                    Some(fix) => ctx
                        .diagnostic_with_suggestions(diagnostic, [fix.with_message(INCLUDE_CAUSE)]),
                    None => ctx.diagnostic(diagnostic),
                }
            }
            Cause::Given(property, is_only) => {
                let (value, is_plain) = match property {
                    ObjectPropertyKind::ObjectProperty(property) => {
                        (property.value.without_parentheses().span(), !property.shorthand)
                    }
                    ObjectPropertyKind::MethodProperty(method) => (method.value.span, false),
                    ObjectPropertyKind::SpreadProperty(_) => return,
                };
                let is_caught = matches!(
                    property,
                    ObjectPropertyKind::ObjectProperty(property)
                        if matches!(
                            property.value.without_parentheses(),
                            Expression::Identifier(id) if id.name == name
                        )
                );
                if !is_caught {
                    let diagnostic = OxcDiagnostic::warn(
                        "The symptom error is being thrown with an incorrect `cause`.",
                    )
                    .with_label(value);
                    // With two causes, a change to one of them could confuse
                    if !is_only {
                        ctx.diagnostic(diagnostic);
                        return;
                    }
                    ctx.diagnostic_with_suggestion(diagnostic, |fixer| {
                        let fix = if is_plain {
                            fixer.replace(value, name.to_string())
                        } else {
                            fixer.replace(property.span(), format!("cause: {name}"))
                        };
                        fix.with_message(INCLUDE_CAUSE)
                    });
                    return;
                }
                if is_shadowed(node, catch_node, name, ctx) {
                    ctx.diagnostic(
                        OxcDiagnostic::warn(
                            "The caught error is being attached as `cause`, but is shadowed by a closer scoped redeclaration.",
                        )
                        .with_label(node.kind().span()),
                    );
                }
            }
        }
    }
}

/// Whether another declaration of the name sits between the statement and the `catch`.
fn is_shadowed(node: &AstNode, catch: &AstNode, name: &str, ctx: &LintContext) -> bool {
    let scopes = ctx.scope_manager();
    let mut scope = Some(scopes.scope_of(node.id(), ctx));
    while let Some(current) = scope {
        if scopes.variable_in(current, name).is_some() {
            return scopes.scopes[current].block != catch.id();
        }
        scope = scopes.scopes[current].upper;
    }
    true
}

impl Rule for PreserveCaughtError {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        if let AstKind::ThrowStatement(statement) = node.kind() {
            self.check(node, &statement.argument, ctx);
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<PreserveCaughtError>();
}
