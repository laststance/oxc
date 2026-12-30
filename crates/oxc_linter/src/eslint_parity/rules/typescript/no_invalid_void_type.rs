use cow_utils::CowUtils;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{
        ClassElement, Declaration, ExportDefaultDeclarationKind, Function, MethodDefinition,
        MethodDefinitionType, PropertyDefinitionType, PropertyKey, Statement, TSType, TSUnionType,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};
use oxc_syntax::number::ToJsString;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        ast_utils::get_static_property_name,
        eslint_react_dom_static_value::{Value, static_value},
        typescript_b::estree_parent,
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct NoInvalidVoidType(Box<Config>);

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
struct Config {
    /// Whether `this: void` is allowed.
    allow_as_this_parameter: bool,
    /// Whether `void` may be a type argument, or the generic types that may have it.
    allow_in_generic_type_arguments: Generics,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(untagged)]
enum Generics {
    All(bool),
    Named(Vec<String>),
}

impl Default for Config {
    fn default() -> Self {
        Self {
            allow_as_this_parameter: false,
            allow_in_generic_type_arguments: Generics::All(true),
        }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `void` where it is not a return type or a type argument.
    ///
    /// ### Why is this bad?
    ///
    /// `void` says that a result is not used. Elsewhere it reads like `undefined` and is not.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// let value: void;
    /// type Union = void | string;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// function run(): void {}
    /// let done: Promise<void>;
    /// ```
    NoInvalidVoidType,
    typescript,
    restriction,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow `void` type outside of generic or return types.",
);

impl Rule for NoInvalidVoidType {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::TSVoidKeyword(void) = node.kind() else { return };
        let span = void.span;
        let parent = estree_parent(node.id(), ctx);
        let grandparent = estree_parent(parent.id(), ctx);
        let allow_this = self.0.allow_as_this_parameter;
        let generics = &self.0.allow_in_generic_type_arguments;
        // An array of names counts as allowed too
        let allow_generic = !matches!(generics, Generics::All(false));

        if matches!(parent.kind(), AstKind::TSTypeParameterInstantiation(_))
            && let AstKind::TSTypeReference(reference) = grandparent.kind()
        {
            match generics {
                Generics::Named(names) => {
                    let name = ctx.source_range(reference.type_name.span()).cow_replace(' ', "");
                    if !names.iter().any(|allowed| allowed.cow_replace(' ', "") == name) {
                        report(ctx, format!("{name} may not have void as a type argument."), span);
                    }
                }
                Generics::All(false) => {
                    let message = if allow_this {
                        "void is only valid as return type or type of `this` parameter."
                    } else {
                        "void is only valid as a return type."
                    };
                    report(ctx, message.to_string(), span);
                }
                Generics::All(true) => {}
            }
            return;
        }
        let in_union = matches!(parent.kind(), AstKind::TSUnionType(_));
        let union_or_generic = if in_union {
            "void is not valid as a constituent in a union type"
        } else {
            "void is only valid as a return type or generic type argument."
        };
        if allow_generic
            && let AstKind::TSTypeParameter(parameter) = parent.kind()
            && let Some(TSType::TSVoidKeyword(default)) =
                parameter.default.as_ref().map(TSType::without_parenthesized)
        {
            if default.span != span {
                report(ctx, union_or_generic.to_string(), span);
            }
            return;
        }
        if let AstKind::TSUnionType(union) = parent.kind()
            && (is_valid_union(union) || has_overloads(parent.id(), ctx))
        {
            return;
        }
        let is_annotation = matches!(parent.kind(), AstKind::TSTypeAnnotation(_));
        if allow_this && is_annotation && matches!(grandparent.kind(), AstKind::TSThisParameter(_))
        {
            return;
        }
        let is_valid_parent = is_annotation
            || (matches!(generics, Generics::All(true))
                && matches!(parent.kind(), AstKind::TSTypeParameterInstantiation(_)));
        if is_valid_parent && !is_invalid_owner(grandparent) {
            return;
        }
        let message = match (allow_generic, allow_this) {
            (true, true) => {
                "void is only valid as a return type or generic type argument or the type of a `this` parameter."
            }
            (true, false) => union_or_generic,
            (false, true) => "void is only valid as return type or type of `this` parameter.",
            (false, false) => "void is only valid as a return type.",
        };
        report(ctx, message.to_string(), span);
    }
}

fn report(ctx: &LintContext, message: String, span: Span) {
    ctx.diagnostic(OxcDiagnostic::warn(message).with_label(span));
}

/// Whether ESTree names this owner of a type annotation in the original's list: a property, a call,
/// or an identifier.
fn is_invalid_owner(owner: &AstNode) -> bool {
    match owner.kind() {
        AstKind::TSPropertySignature(_)
        | AstKind::CallExpression(_)
        | AstKind::TSThisParameter(_)
        | AstKind::TSIndexSignatureName(_) => true,
        // Abstract members have other node types in ESTree
        AstKind::PropertyDefinition(property) => {
            property.r#type == PropertyDefinitionType::PropertyDefinition
        }
        AstKind::AccessorProperty(accessor) => !accessor.r#type.is_abstract(),
        AstKind::VariableDeclarator(declarator) => declarator.id.is_binding_identifier(),
        AstKind::FormalParameter(parameter) => parameter.pattern.is_binding_identifier(),
        AstKind::CatchParameter(parameter) => parameter.pattern.is_binding_identifier(),
        _ => false,
    }
}

/// Whether each member is `void`, `never`, or a generic type with `void` as an argument.
fn is_valid_union(union: &TSUnionType) -> bool {
    union.types.iter().all(|member| match member.without_parenthesized() {
        TSType::TSVoidKeyword(_) | TSType::TSNeverKeyword(_) => true,
        TSType::TSTypeReference(reference) => {
            reference.type_arguments.as_ref().is_some_and(|list| {
                list.params
                    .iter()
                    .any(|param| matches!(param.without_parenthesized(), TSType::TSVoidKeyword(_)))
            })
        }
        _ => false,
    })
}

/// Name of a method, as `getStaticMemberAccessValue` reads it. `None` stands for an unknown name.
fn method_name<'a>(method: &'a MethodDefinition<'a>, ctx: &LintContext<'a>) -> Option<String> {
    if let PropertyKey::PrivateIdentifier(id) = &method.key {
        return Some(id.name.to_string());
    }
    get_static_property_name(&method.key).or_else(|| {
        match static_value(method.key.as_expression()?, ctx)? {
            Value::String(text) | Value::BigInt(text) => Some(text),
            Value::Number(number) => Some(number.to_js_string()),
            Value::Boolean(value) => Some(value.to_string()),
            Value::Null => Some("null".to_string()),
            Value::Undefined => Some("undefined".to_string()),
            // A symbol is equal to itself only, and to no text
            Value::Builtin(path) => Some(format!("\0{path}")),
            _ => None,
        }
    })
}

/// Whether the function or method around a union has overload signatures.
fn has_overloads(union: NodeId, ctx: &LintContext) -> bool {
    let declaring = ctx.nodes().ancestors(union).find(|ancestor| match ancestor.kind() {
        AstKind::Function(function) => function.is_declaration() && function.body.is_some(),
        AstKind::MethodDefinition(method) => method.value.body.is_some(),
        _ => false,
    });
    let Some(declaring) = declaring else { return false };
    let name = match declaring.kind() {
        AstKind::Function(function) => function.id.as_ref().map(|id| id.name.to_string()),
        AstKind::MethodDefinition(method) => method_name(method, ctx),
        _ => return false,
    };
    let parent = estree_parent(declaring.id(), ctx);
    let is_signature = |function: &Function| function.body.is_none();
    match parent.kind() {
        AstKind::ExportDefaultDeclaration(_) => {
            statements(estree_parent(parent.id(), ctx)).iter().any(|statement| {
                matches!(statement, Statement::ExportDefaultDeclaration(export)
                    if matches!(&export.declaration, ExportDefaultDeclarationKind::FunctionDeclaration(function) if is_signature(function)))
            })
        }
        AstKind::ExportDeclaration(_) => {
            statements(estree_parent(parent.id(), ctx)).iter().any(|statement| {
                matches!(statement, Statement::ExportDeclaration(export)
                    if matches!(&export.declaration, Declaration::FunctionDeclaration(function)
                        if is_signature(function)
                            && function.id.as_ref().map(|id| id.name.to_string()) == name))
            })
        }
        AstKind::ClassBody(body) => body.body.iter().any(|element| {
            matches!(element, ClassElement::MethodDefinition(method)
                if method.r#type == MethodDefinitionType::MethodDefinition
                    && is_signature(&method.value)
                    && method_name(method, ctx) == name)
        }),
        _ => statements(parent).iter().any(|statement| {
            matches!(statement, Statement::FunctionDeclaration(function)
                if is_signature(function)
                    && function.id.as_ref().map(|id| id.name.to_string()) == name)
        }),
    }
}

/// Statements of a node that ESTree gives a `body` list.
fn statements<'b, 'a>(node: &'b AstNode<'a>) -> &'a [Statement<'a>]
where
    'a: 'b,
{
    match node.kind() {
        AstKind::Program(program) => &program.body,
        AstKind::BlockStatement(block) => &block.body,
        AstKind::FunctionBody(body) => &body.statements,
        AstKind::StaticBlock(block) => &block.body,
        AstKind::TSModuleBlock(block) => &block.body,
        // The original crashes for any other parent
        _ => &[],
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoInvalidVoidType>();
}
