use oxc_ast::{AstKind, ast::Class};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};
use oxc_type_aware::{
    TypeServices,
    ast::{Kind as TsKind, Node, Symbol, SymbolFlags},
    checker::{Checker, Type},
    core::P,
};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        ts_api_utils::{construct_signatures, is_symbol_flag_set, is_type_reference},
        type_utils::heritage_clauses,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoUnnecessaryTypeArguments;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows a last type argument that is the same as the default.
    ///
    /// ### Why is this bad?
    ///
    /// The code means the same without it.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// function first<T = string>(values: T[]) {}
    /// first<string>([]);
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// function first<T = string>(values: T[]) {}
    /// first([]);
    /// first<number>([]);
    /// ```
    NoUnnecessaryTypeArguments,
    typescript,
    suspicious,
    fix,
    types,
    version = "1.100.0",
    short_description = "Disallow type arguments that are equal to the default.",
);

impl Rule for NoUnnecessaryTypeArguments {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::TSTypeParameterInstantiation(arguments) = node.kind() else { return };
        let types = ctx.types();
        let Some(user) = user_of(node.id(), ctx) else { return };
        let parameters = {
            let mut checker = types.checker();
            match user {
                User::Name(name, is_type) => parameters_of_name(&mut checker, name, is_type),
                User::Call(call) => parameters_of_call(&mut checker, call),
            }
        };
        // The ones before it have to be there as long as the last one is
        let index = arguments.params.len() - 1;
        let default = parameters
            .and_then(|parameters| parameters.get(index))
            .and_then(|parameter| parameter.as_type_parameter_declaration().default_type);
        let Some(default) = default else { return };
        let argument = arguments.params[index].without_parenthesized();
        let Some(argument_node) =
            type_arguments_of(node.id(), types, ctx).and_then(|nodes| nodes.get(index).copied())
        else {
            return;
        };
        let is_same = {
            let mut checker = types.checker();
            let default = checker.get_type_at_location(default);
            let argument = checker.get_type_at_location(argument_node);
            is_same_type(&mut checker, default, argument)
        };
        if !is_same {
            return;
        }
        let span = argument.span();
        let message = "This is the default value for this type parameter, so it can be omitted.";
        ctx.diagnostic_with_fix(OxcDiagnostic::warn(message).with_label(span), |fixer| {
            let removed = match index.checked_sub(1).map(|index| &arguments.params[index]) {
                Some(previous) => Span::new(previous.without_parenthesized().span().end, span.end),
                None => arguments.span,
            };
            fixer.delete_range(removed)
        });
    }
}

/// The code that gets the type arguments.
enum User {
    /// Name of a class or type, and whether a type is expected there.
    Name(P<Node>, bool),
    Call(P<Node>),
}

/// `B` in `class A extends B<string>`.
fn superclass(class: &Class<'_>, types: &TypeServices) -> Option<P<Node>> {
    heritage_clauses(types.ts_node(AstKind::Class(class)))
        .iter()
        .map(|clause| clause.as_heritage_clause())
        .find(|clause| clause.token == TsKind::ExtendsKeyword)
        .and_then(|clause| clause.types.get().nodes().first().copied())
}

fn user_of(node: NodeId, ctx: &LintContext<'_>) -> Option<User> {
    let types = ctx.types();
    let parent = ctx.nodes().parent_kind(node);
    Some(match parent {
        AstKind::TSTypeReference(_)
        | AstKind::TSClassImplements(_)
        | AstKind::TSInterfaceHeritage(_) => {
            let node = types.ts_node(parent);
            let name = if node.kind() == TsKind::TypeReference {
                node.as_type_reference_node().type_name
            } else {
                node.expression()?
            };
            User::Name(name, true)
        }
        AstKind::Class(class) => User::Name(superclass(class, types)?.expression()?, false),
        AstKind::CallExpression(_)
        | AstKind::NewExpression(_)
        | AstKind::TaggedTemplateExpression(_)
        | AstKind::JSXOpeningElement(_) => User::Call(types.ts_node(parent)),
        _ => return None,
    })
}

fn type_arguments_of(
    node: NodeId,
    types: &TypeServices,
    ctx: &LintContext<'_>,
) -> Option<&'static [P<Node>]> {
    let parent = ctx.nodes().parent_kind(node);
    let owner = match parent {
        AstKind::Class(class) => superclass(class, types)?,
        parent => types.ts_node(parent),
    };
    Some(owner.type_arguments())
}

/// TypeScript does not always use the same object for the same generic type.
fn is_same_type(checker: &mut Checker, a: P<Type>, b: P<Type>) -> bool {
    if a == b {
        return true;
    }
    let mut parts = |ty: P<Type>| match is_type_reference(ty).then(|| ty.target()).flatten() {
        Some(target) => (target, checker.get_type_arguments(ty)),
        None => (ty, &[][..]),
    };
    parts(a) == parts(b)
}

fn parameters_of_call(checker: &mut Checker, call: P<Node>) -> Option<&'static [P<Node>]> {
    match checker.get_resolved_signature_exported(call).declaration() {
        Some(declaration) => type_parameters(declaration),
        None if call.kind() == TsKind::NewExpression => {
            parameters_of_name(checker, call.expression()?, false)
        }
        None => None,
    }
}

fn type_parameters(declaration: P<Node>) -> Option<&'static [P<Node>]> {
    declaration.type_parameter_list().map(|list| list.nodes())
}

/// @param `is_type` - Whether the name stands for a type here, not for a value.
fn parameters_of_name(
    checker: &mut Checker,
    name: P<Node>,
    is_type: bool,
) -> Option<&'static [P<Node>]> {
    let symbol = checker.get_symbol_at_location_exported(name)?;
    let aliased = if is_symbol_flag_set(symbol, SymbolFlags::Alias) {
        checker.get_aliased_symbol(symbol)
    } else {
        symbol
    };
    // A class and an interface can share a name
    let declares_type = |it: &P<Node>| {
        matches!(it.kind(), TsKind::TypeAliasDeclaration | TsKind::InterfaceDeclaration)
    };
    let mut declarations = aliased.declarations().to_vec();
    declarations.sort_by_key(|declaration| !declares_type(declaration));
    if !is_type {
        declarations.reverse();
    }
    declarations.into_iter().find_map(|declaration| match declaration.kind() {
        TsKind::TypeAliasDeclaration
        | TsKind::InterfaceDeclaration
        | TsKind::ClassDeclaration
        | TsKind::ClassExpression => type_parameters(declaration),
        TsKind::VariableDeclaration => type_parameters(constructor_of(checker, symbol)?),
        _ => None,
    })
}

fn constructor_of(checker: &mut Checker, symbol: P<Symbol>) -> Option<P<Node>> {
    let ty = checker.get_type_of_symbol(symbol);
    construct_signatures(checker, ty).first()?.declaration()
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUnnecessaryTypeArguments>();
}
