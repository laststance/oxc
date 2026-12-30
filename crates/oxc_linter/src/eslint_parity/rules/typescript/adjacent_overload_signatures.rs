use std::borrow::Cow;

use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{
        ClassElement, Declaration, ExportDefaultDeclarationKind, Function, MethodDefinitionKind,
        MethodDefinitionType, PropertyKey, Statement, TSMethodSignatureKind, TSSignature,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::typescript_a::{MemberNameType, member_name, requires_quoting},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct AdjacentOverloadSignatures {
    /// Whether to ignore getters and setters, which cannot be overloaded.
    ignore_accessors: bool,
}

/// What two signatures have in common when one overloads the other.
#[derive(PartialEq, Eq)]
struct Method<'a> {
    name: Cow<'a, str>,
    name_type: MemberNameType,
    /// `None` for the kinds of member that have no `static` in ESTree.
    is_static: Option<bool>,
    is_call_signature: bool,
}

impl<'a> Method<'a> {
    fn named(name: &'a str) -> Self {
        Self {
            name: Cow::Borrowed(name),
            name_type: MemberNameType::Normal,
            is_static: None,
            is_call_signature: false,
        }
    }

    /// Method of a class or an interface, with the name that typescript-eslint gives its key.
    fn of_key(key: &PropertyKey<'a>, is_static: bool, ctx: &LintContext<'a>) -> Self {
        let (mut name, mut name_type) = member_name(key, ctx);
        match name_type {
            MemberNameType::Private => name = Cow::Owned(format!("#{name}")),
            // A literal that is an identifier counts the same as that identifier
            MemberNameType::Literal if !requires_quoting(&name) => {
                name_type = MemberNameType::Normal;
            }
            MemberNameType::Literal => name = Cow::Owned(format!("\"{name}\"")),
            MemberNameType::Normal | MemberNameType::Expression => {}
        }
        Self { name, name_type, is_static: Some(is_static), is_call_signature: false }
    }

    fn of_function(function: &Function<'a>) -> Option<Self> {
        function.id.as_ref().map(|id| Self::named(id.name.as_str()))
    }
}

/// Function that a statement declares, exported or not.
fn statement_method<'a>(statement: &Statement<'a>) -> Option<Method<'a>> {
    match statement {
        Statement::FunctionDeclaration(function) => Method::of_function(function),
        Statement::ExportDeclaration(export) => match &export.declaration {
            Declaration::FunctionDeclaration(function) => Method::of_function(function),
            _ => None,
        },
        Statement::ExportDefaultDeclaration(export) => match &export.declaration {
            ExportDefaultDeclarationKind::FunctionDeclaration(function) => {
                Method::of_function(function)
            }
            _ => None,
        },
        _ => None,
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires the overload signatures of a function or a method to stand next to each other.
    ///
    /// ### Why is this bad?
    ///
    /// Overloads that are apart are easy to miss.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// interface Foo {
    ///   run(a: string): void;
    ///   stop(): void;
    ///   run(a: number): void;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// interface Foo {
    ///   run(a: string): void;
    ///   run(a: number): void;
    ///   stop(): void;
    /// }
    /// ```
    AdjacentOverloadSignatures,
    typescript,
    style,
    config = AdjacentOverloadSignatures,
    version = "1.100.0",
    short_description = "Require that function overload signatures be consecutive.",
);

impl Rule for AdjacentOverloadSignatures {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            AstKind::Program(program) => check_statements(&program.body, ctx),
            AstKind::BlockStatement(block) => check_statements(&block.body, ctx),
            AstKind::FunctionBody(body) => check_statements(&body.statements, ctx),
            AstKind::TSModuleBlock(block) => check_statements(&block.body, ctx),
            AstKind::ClassBody(body) => check(
                body.body.iter().map(|element| (element.span(), self.class_method(element, ctx))),
                ctx,
            ),
            AstKind::TSInterfaceBody(body) => self.check_signatures(&body.body, ctx),
            AstKind::TSTypeLiteral(literal) => self.check_signatures(&literal.members, ctx),
            _ => {}
        }
    }
}

impl AdjacentOverloadSignatures {
    fn class_method<'a>(
        &self,
        element: &ClassElement<'a>,
        ctx: &LintContext<'a>,
    ) -> Option<Method<'a>> {
        let ClassElement::MethodDefinition(method) = element else { return None };
        // ESTree names an abstract method apart, and the original does not list it
        if method.r#type != MethodDefinitionType::MethodDefinition
            || self.ignore_accessors
                && matches!(method.kind, MethodDefinitionKind::Get | MethodDefinitionKind::Set)
        {
            return None;
        }
        Some(Method::of_key(&method.key, method.r#static, ctx))
    }

    fn check_signatures<'a>(&self, members: &[TSSignature<'a>], ctx: &LintContext<'a>) {
        let methods = members.iter().map(|member| {
            let method = match member {
                TSSignature::TSMethodSignature(method)
                    if !(self.ignore_accessors
                        && matches!(
                            method.kind,
                            TSMethodSignatureKind::Get | TSMethodSignatureKind::Set
                        )) =>
                {
                    Some(Method::of_key(&method.key, false, ctx))
                }
                TSSignature::TSCallSignatureDeclaration(_) => {
                    Some(Method { is_call_signature: true, ..Method::named("call") })
                }
                TSSignature::TSConstructSignatureDeclaration(_) => Some(Method::named("new")),
                _ => None,
            };
            (member.span(), method)
        });
        check(methods, ctx);
    }
}

fn check_statements<'a>(statements: &[Statement<'a>], ctx: &LintContext<'a>) {
    // Overloads need two functions
    if statements.len() < 3 {
        return;
    }
    check(statements.iter().map(|statement| (statement.span(), statement_method(statement))), ctx);
}

/// Reports a signature that was seen before, but not right before.
fn check<'a>(members: impl Iterator<Item = (Span, Option<Method<'a>>)>, ctx: &LintContext<'a>) {
    let mut seen: Vec<Method<'a>> = Vec::new();
    // Index in `seen` of the member before
    let mut last = None;
    for (span, method) in members {
        let Some(method) = method else {
            last = None;
            continue;
        };
        let found = seen.iter().position(|other| *other == method);
        if let Some(index) = found
            && last != found
        {
            let prefix = if method.is_static == Some(true) { "static " } else { "" };
            ctx.diagnostic(
                OxcDiagnostic::warn(format!(
                    "All {prefix}{} signatures should be adjacent.",
                    seen[index].name
                ))
                .with_label(span),
            );
        }
        last = Some(found.unwrap_or(seen.len()));
        if found.is_none() {
            seen.push(method);
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<AdjacentOverloadSignatures>();
}
