use oxc_ast::{
    AstKind,
    ast::{Expression, TSEnumDeclaration, TSEnumMember, TSNamespaceDeclarationBody},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::GetSpan;
use oxc_type_aware::{
    ast::{Kind as TsKind, Node},
    checker::TypeFlags,
    core::P,
};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        scope_manager::{DefinitionKind, ScopeIndex},
        ts_api_utils::is_type_flag_set,
        typescript::unparenthesized,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoMixedEnums;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows enums with members that are numbers and members that are strings.
    ///
    /// ### Why is this bad?
    ///
    /// Only the numbers also give the name of a member back, so code that lists the members of such
    /// an enum gets more than it expects.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// enum Status {
    ///   Unknown,
    ///   Open = 'open',
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// enum Status {
    ///   Unknown = 'unknown',
    ///   Open = 'open',
    /// }
    /// ```
    NoMixedEnums,
    typescript,
    pedantic,
    types,
    version = "1.100.0",
    short_description = "Disallow enums from having both number and string members.",
);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Values {
    Number,
    String,
    Unknown,
}

impl Rule for NoMixedEnums {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::TSEnumDeclaration(declaration) = node.kind() else { return };
        let Some(first) = declaration.body.members.first() else { return };
        let expected = values_of_import(node.id(), declaration, ctx)
            .or_else(|| {
                let sibling = previous_declaration(node.id(), declaration, ctx)?;
                Some(values_of(sibling.body.members.first()?, ctx))
            })
            .unwrap_or_else(|| values_of(first, ctx));
        if expected == Values::Unknown {
            return;
        }
        for member in &declaration.body.members {
            let values = values_of(member, ctx);
            if values == Values::Unknown {
                return;
            }
            if values != expected {
                let span = member
                    .initializer
                    .as_ref()
                    .map_or(member.span, |initializer| unparenthesized(initializer).span());
                let message = "Mixing number and string enums can be confusing.";
                ctx.diagnostic(OxcDiagnostic::warn(message).with_label(span));
                return;
            }
        }
    }
}

fn values_of<'a>(member: &'a TSEnumMember<'a>, ctx: &LintContext<'a>) -> Values {
    let Some(initializer) = &member.initializer else { return Values::Number };
    match unparenthesized(initializer) {
        Expression::NumericLiteral(_) => Values::Number,
        Expression::StringLiteral(_) | Expression::TemplateLiteral(_) => Values::String,
        literal if literal.is_literal() => Values::Unknown,
        initializer => values_of_node(ctx.types().ts_expression(initializer), ctx),
    }
}

fn values_of_node(node: P<Node>, ctx: &LintContext<'_>) -> Values {
    let ty = ctx.types().checker().get_type_at_location(node);
    if is_type_flag_set(ty, TypeFlags::StringLike) { Values::String } else { Values::Number }
}

/// Values of the enum in another file that this one adds members to.
fn values_of_import(
    node: NodeId,
    declaration: &TSEnumDeclaration<'_>,
    ctx: &LintContext<'_>,
) -> Option<Values> {
    let scopes = ctx.scope_manager();
    let mut scope = Some(scopes.scope_of(node, ctx));
    while let Some(index) = scope {
        let definitions = scopes
            .variable_in(index, declaration.id.name.as_str())
            .map_or(&[][..], |variable| &scopes.variables[variable].defs);
        for definition in definitions {
            if definition.kind != DefinitionKind::ImportBinding {
                continue;
            }
            let ty = ctx.types().type_at(ctx.nodes().kind(definition.node));
            let first = ty
                .symbol()
                .and_then(|symbol| symbol.value_declaration())
                .filter(|declaration| declaration.kind() == TsKind::EnumDeclaration)
                .and_then(|declaration| declaration.members().first().copied());
            if let Some(first) = first {
                return Some(values_of_node(first, ctx));
            }
        }
        scope = scopes.scopes[index].upper;
    }
    None
}

/// The first declaration of the same enum before this one.
fn previous_declaration<'a>(
    node: NodeId,
    declaration: &TSEnumDeclaration<'a>,
    ctx: &LintContext<'a>,
) -> Option<&'a TSEnumDeclaration<'a>> {
    let scopes = ctx.scope_manager();
    enclosing_scopes(node, ctx).into_iter().find_map(|scope| {
        let variable = scopes.variable_in(scope, declaration.id.name.as_str())?;
        scopes.variables[variable].defs.iter().find_map(|definition| {
            match ctx.nodes().kind(definition.node) {
                AstKind::TSEnumDeclaration(it)
                    if it.span.start < declaration.span.start && !it.body.members.is_empty() =>
                {
                    Some(it)
                }
                _ => None,
            }
        })
    })
}

/// Scopes that can hold other declarations of an enum or a namespace.
///
/// Only exported ones become one with those in another `namespace` block of the same name.
fn enclosing_scopes(node: NodeId, ctx: &LintContext<'_>) -> Vec<ScopeIndex> {
    let scopes = ctx.scope_manager();
    let Some(enclosing) = scopes.scopes[scopes.scope_of(node, ctx)].upper else { return vec![] };
    let parent = ctx.nodes().parent_node(node);
    if !matches!(parent.kind(), AstKind::ExportDeclaration(_)) {
        return vec![enclosing];
    }
    let namespace = ctx
        .nodes()
        .ancestors(parent.id())
        .find(|ancestor| namespace_name(ancestor.kind()).is_some())
        .filter(|namespace| scopes.scope_of(namespace.id(), ctx) == enclosing);
    let Some(namespace) = namespace else { return vec![enclosing] };
    // `a.b` is one namespace in ESTree
    let outermost = outermost_namespace(namespace.id(), ctx);
    let name = namespace_name(ctx.nodes().kind(outermost));
    let around = enclosing_scopes(outermost, ctx);
    ctx.nodes()
        .iter()
        .filter(|other| {
            matches!(
                other.kind(),
                AstKind::TSNamespaceDeclaration(_)
                    | AstKind::TSExternalModuleDeclaration(_)
                    | AstKind::TSGlobalDeclaration(_)
            )
        })
        .filter(|other| {
            outermost_namespace(other.id(), ctx) == other.id()
                && namespace_name(other.kind()) == name
        })
        .map(|other| scopes.scope_of(other.id(), ctx))
        .filter(|scope| scopes.scopes[*scope].upper.is_some_and(|upper| around.contains(&upper)))
        .collect()
}

fn outermost_namespace(mut namespace: NodeId, ctx: &LintContext<'_>) -> NodeId {
    loop {
        let parent = ctx.nodes().parent_node(namespace);
        if !matches!(parent.kind(), AstKind::TSNamespaceDeclaration(_)) {
            return namespace;
        }
        namespace = parent.id();
    }
}

/// `a.b`, `"module"` or `global`, or `None` for a node that is no namespace.
fn namespace_name(node: AstKind<'_>) -> Option<String> {
    Some(match node {
        AstKind::TSNamespaceDeclaration(it) => match &it.body {
            TSNamespaceDeclarationBody::TSNamespaceDeclaration(inner) => {
                let inner = namespace_name(AstKind::TSNamespaceDeclaration(inner))?;
                format!("{}.{inner}", it.id.name)
            }
            TSNamespaceDeclarationBody::TSModuleBlock(_) => it.id.name.to_string(),
        },
        AstKind::TSExternalModuleDeclaration(it) => format!("\"{}\"", it.id.value.display()),
        AstKind::TSGlobalDeclaration(_) => "global".to_string(),
        _ => return None,
    })
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoMixedEnums>();
}
