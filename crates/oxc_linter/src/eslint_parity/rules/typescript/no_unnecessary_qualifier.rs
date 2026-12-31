use oxc_ast::{
    AstKind,
    ast::{Expression, TSNamespaceDeclarationBody, TSTypeName},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};
use oxc_type_aware::{
    ast::{Node, Symbol, SymbolFlags},
    checker::Checker,
    core::P,
};

use crate::{
    context::LintContext,
    eslint_parity::utils::{ts_api_utils::is_symbol_flag_set, typescript::unparenthesized},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoUnnecessaryQualifier;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows the name of an enum or a namespace in front of its members, inside of it.
    ///
    /// ### Why is this bad?
    ///
    /// The member is in reach by its own name there.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// enum Size {
    ///   Small,
    ///   Default = Size.Small,
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// enum Size {
    ///   Small,
    ///   Default = Small,
    /// }
    /// ```
    NoUnnecessaryQualifier,
    typescript,
    style,
    fix,
    types,
    version = "1.100.0",
    short_description = "Disallow unnecessary namespace qualifiers.",
);

impl Rule for NoUnnecessaryQualifier {
    fn run_once(&self, ctx: &LintContext) {
        if !ctx.nodes().iter().any(|node| is_namespace(node.kind())) {
            return;
        }
        // Nothing inside of a reported name gets a second report
        let mut reported = Span::empty(0);
        for node in ctx.nodes() {
            let (span, qualifier, name) = match node.kind() {
                AstKind::StaticMemberExpression(it) => {
                    let object = unparenthesized(&it.object);
                    if !is_entity_name(object) {
                        continue;
                    }
                    (it.span, AstKind::from_expression(object), &it.property)
                }
                AstKind::TSQualifiedName(it) => (it.span, name_node(&it.left), &it.right),
                _ => continue,
            };
            if !reported.is_empty() && reported.contains_inclusive(span) {
                continue;
            }
            if is_unnecessary(node.id(), qualifier, name.span, ctx) {
                reported = span;
                report(qualifier.span(), name.span, ctx);
            }
        }
    }
}

fn report(qualifier: Span, name: Span, ctx: &LintContext<'_>) {
    let message =
        format!("Qualifier is unnecessary since '{}' is in scope.", ctx.source_range(name));
    ctx.diagnostic_with_fix(OxcDiagnostic::warn(message).with_label(qualifier), |fixer| {
        fixer.delete_range(Span::new(qualifier.start, name.start))
    });
}

fn is_namespace(node: AstKind<'_>) -> bool {
    matches!(
        node,
        AstKind::TSEnumDeclaration(_)
            | AstKind::TSNamespaceDeclaration(_)
            | AstKind::TSExternalModuleDeclaration(_)
            | AstKind::TSGlobalDeclaration(_)
    )
}

/// `a` or `a.b.c`.
fn is_entity_name(expression: &Expression<'_>) -> bool {
    match expression {
        Expression::Identifier(_) => true,
        Expression::StaticMemberExpression(it) => is_entity_name(unparenthesized(&it.object)),
        _ => false,
    }
}

fn name_node<'a>(name: &'a TSTypeName<'a>) -> AstKind<'a> {
    match name {
        TSTypeName::IdentifierReference(it) => AstKind::IdentifierReference(it),
        TSTypeName::QualifiedName(it) => AstKind::TSQualifiedName(it),
        TSTypeName::ThisExpression(it) => AstKind::ThisExpression(it),
    }
}

/// Enums and namespaces around a node, as TypeScript nodes.
///
/// ESTree has one node for `namespace a.b`, where TypeScript has two. That node stands for `a`, and
/// an `export` in front of it stands for `b`.
fn namespaces_around(node: NodeId, ctx: &LintContext<'_>) -> Vec<P<Node>> {
    let types = ctx.types();
    let mut namespaces = vec![];
    for ancestor in ctx.nodes().ancestors(node).filter(|it| is_namespace(it.kind())) {
        let parent = ctx.nodes().parent_kind(ancestor.id());
        if matches!(ancestor.kind(), AstKind::TSNamespaceDeclaration(_))
            && matches!(parent, AstKind::TSNamespaceDeclaration(_))
        {
            continue;
        }
        namespaces.push(types.ts_node(ancestor.kind()));
        if let (AstKind::TSNamespaceDeclaration(it), AstKind::ExportDeclaration(_)) =
            (ancestor.kind(), parent)
        {
            let mut innermost = it;
            while let TSNamespaceDeclarationBody::TSNamespaceDeclaration(inner) = &innermost.body {
                innermost = inner;
            }
            namespaces.push(types.ts_node(AstKind::TSNamespaceDeclaration(innermost)));
        }
    }
    namespaces
}

fn is_unnecessary<'a>(
    node: NodeId,
    qualifier: AstKind<'a>,
    name: Span,
    ctx: &LintContext<'a>,
) -> bool {
    let namespaces = namespaces_around(node, ctx);
    if namespaces.is_empty() {
        return false;
    }
    let types = ctx.types();
    let Some(namespace) = types.symbol_at(qualifier) else { return false };
    if !is_in_scope(&mut types.checker(), namespace, &namespaces) {
        return false;
    }
    let qualifier = types.ts_node(qualifier);
    let accessed = types.ts_node_of_span(name, oxc_type_aware::ast::Kind::Identifier);
    let mut checker = types.checker();
    let Some(accessed) =
        accessed.and_then(|accessed| checker.get_symbol_at_location_exported(accessed))
    else {
        return false;
    };
    // Another symbol with the same name can be closer
    let text = ctx.source_range(name);
    let symbols = checker.get_symbols_in_scope_exported(qualifier, accessed.flags());
    let found = symbols.iter().copied().find(|symbol| symbol.name() == text);
    found.is_some_and(|found| checker.get_export_symbol_of_symbol(found) == accessed)
}

fn is_in_scope(checker: &mut Checker, symbol: P<Symbol>, namespaces: &[P<Node>]) -> bool {
    if symbol.declarations().iter().any(|declaration| namespaces.contains(declaration)) {
        return true;
    }
    if !is_symbol_flag_set(symbol, SymbolFlags::Alias) {
        return false;
    }
    let aliased = checker.get_aliased_symbol(symbol);
    is_in_scope(checker, aliased, namespaces)
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUnnecessaryQualifier>();
}
