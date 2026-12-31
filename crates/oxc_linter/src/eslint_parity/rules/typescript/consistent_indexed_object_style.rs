use rustc_hash::FxHashSet;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{
        TSIndexSignature, TSMappedType, TSMappedTypeModifierOperator, TSSignature, TSType,
        TSTypeName, TSTypeOperatorOperator,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::scope_manager::{DefinitionKind, ScopeManager, VariableIndex},
    fixer::RuleFixer,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct ConsistentIndexedObjectStyle(Style);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
enum Style {
    /// `Record<K, V>`
    #[default]
    Record,
    /// `{ [key: K]: V }`
    IndexSignature,
}

/// Follows a type through the declarations it names, to find out whether it comes back to one.
struct Circle<'a, 'c> {
    ctx: &'c LintContext<'a>,
    scopes: &'c ScopeManager<'a>,
    /// The variable of the declaration that a fix would turn into a `Record`.
    declared: VariableIndex,
    visited: FxHashSet<NodeId>,
}

impl<'a> Circle<'a, '_> {
    /// Whether a type or a declaration is, or names, the one in question.
    fn node(&mut self, node: NodeId) -> bool {
        if !self.visited.insert(node) {
            return false;
        }
        match self.ctx.nodes().kind(node) {
            AstKind::TSTypeAliasDeclaration(alias) => self.ty(&alias.type_annotation),
            AstKind::TSInterfaceDeclaration(interface) => {
                interface.body.body.iter().any(|member| self.member(member))
            }
            AstKind::TSTypeLiteral(literal) => {
                literal.members.iter().any(|member| self.member(member))
            }
            AstKind::TSTypeAnnotation(annotation) => self.ty(&annotation.type_annotation),
            AstKind::TSIndexSignature(signature) => {
                self.node(signature.type_annotation.node_id.get())
            }
            AstKind::TSIndexedAccessType(access) => {
                self.ty(&access.index_type) || self.ty(&access.object_type)
            }
            AstKind::TSMappedType(mapped) => {
                mapped.type_annotation.as_ref().is_some_and(|value| self.ty(value))
            }
            AstKind::TSConditionalType(conditional) => [
                &conditional.check_type,
                &conditional.extends_type,
                &conditional.false_type,
                &conditional.true_type,
            ]
            .into_iter()
            .any(|part| self.ty(part)),
            AstKind::TSUnionType(union) => union.types.iter().any(|part| self.ty(part)),
            AstKind::TSIntersectionType(intersection) => {
                intersection.types.iter().any(|part| self.ty(part))
            }
            AstKind::TSTypeParameterInstantiation(arguments) => {
                arguments.params.iter().any(|part| self.ty(part))
            }
            AstKind::TSTypeReference(reference) => {
                let named = match &reference.type_name {
                    TSTypeName::IdentifierReference(name) => self.name(name.name.as_str()),
                    _ => false,
                };
                named
                    || reference
                        .type_arguments
                        .as_ref()
                        .is_some_and(|arguments| self.node(arguments.node_id.get()))
            }
            _ => false,
        }
    }

    /// Type of the member, which the fix copies.
    fn ty(&mut self, node: &TSType<'a>) -> bool {
        self.node(node.without_parenthesized().node_id())
    }

    /// Span of the whole member, which the fix replaces.
    fn member(&mut self, member: &TSSignature<'a>) -> bool {
        match member {
            TSSignature::TSIndexSignature(signature) => self.node(signature.node_id.get()),
            _ => false,
        }
    }

    /// Name of the key, which the fix keeps in `[key: T]`.
    fn name(&mut self, name: &str) -> bool {
        let declared = &self.scopes.variables[self.declared];
        if name == declared.name && !declared.references.is_empty() {
            return true;
        }
        let Some(variable) = self.scopes.variable_by_name(declared.scope, name) else {
            return false;
        };
        let definitions = self.scopes.variables[variable].defs.clone();
        definitions
            .iter()
            .any(|definition| definition.kind == DefinitionKind::Type && self.node(definition.node))
    }
}

/// Alias around a type, unless a type annotation comes first.
fn parent_declaration<'c, 'a>(
    node: &AstNode<'a>,
    ctx: &'c LintContext<'a>,
) -> Option<&'c AstNode<'a>> {
    ctx.nodes()
        .ancestors(node.id())
        .take_while(|around| !matches!(around.kind(), AstKind::TSTypeAnnotation(_)))
        .find(|around| matches!(around.kind(), AstKind::TSTypeAliasDeclaration(_)))
}

/// Whether a fix would lose a comment of `node` that sits in none of the parts it keeps.
fn has_unpreserved_comments(node: Span, kept: &[Span], ctx: &LintContext) -> bool {
    ctx.source_code()
        .comments_in(node)
        .iter()
        .any(|comment| !kept.iter().any(|kept| kept.contains_inclusive(comment.span)))
}

/// Attaches a fix, which is only a suggestion if it loses a comment.
fn report_with<'a>(
    diagnostic: OxcDiagnostic,
    span: Span,
    text: String,
    suggestion: &'static str,
    is_suggestion: bool,
    ctx: &LintContext<'a>,
) {
    let fix = |fixer: RuleFixer<'_, 'a>| fixer.replace(span, text).with_message(suggestion);
    if is_suggestion {
        ctx.diagnostic_with_suggestion(diagnostic, fix);
    } else {
        ctx.diagnostic_with_fix(diagnostic, fix);
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires types that map keys to values to be written as `Record` or as an index signature.
    ///
    /// ### Why is this bad?
    ///
    /// Two ways to write one type make code harder to read.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// type Foo = { [key: string]: unknown };
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// type Foo = Record<string, unknown>;
    /// ```
    ConsistentIndexedObjectStyle,
    typescript,
    style,
    tokens,
    fix_suggestion,
    config = Style,
    version = "1.100.0",
    short_description = "Require or disallow the `Record` type.",
);

impl Rule for ConsistentIndexedObjectStyle {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Style>>(value)
            .map(|style| Self(style.into_inner()))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        if !matches!(
            node.kind(),
            AstKind::TSTypeReference(_)
                | AstKind::TSInterfaceDeclaration(_)
                | AstKind::TSTypeLiteral(_)
                | AstKind::TSMappedType(_)
        ) {
            return;
        }
        if self.0 == Style::IndexSignature {
            check_record(node, ctx);
            return;
        }
        match node.kind() {
            AstKind::TSInterfaceDeclaration(interface) => {
                let [TSSignature::TSIndexSignature(member)] = interface.body.body.as_slice() else {
                    return;
                };
                let generics =
                    interface.type_parameters.as_ref().map_or_else(String::new, |parameters| {
                        let parameters: Vec<_> = parameters
                            .params
                            .iter()
                            .map(|parameter| ctx.source_range(parameter.span))
                            .collect();
                        format!("<{}>", parameters.join(", "))
                    });
                let prefix = format!("type {}{generics} = ", interface.id.name);
                let is_safe = interface.extends.is_empty()
                    && !matches!(
                        ctx.nodes().parent_kind(node.id()),
                        AstKind::ExportDefaultDeclaration(_)
                    );
                check_member(node, member, Some(node.id()), &prefix, ";", is_safe, ctx);
            }
            AstKind::TSTypeLiteral(literal) => {
                let [TSSignature::TSIndexSignature(member)] = literal.members.as_slice() else {
                    return;
                };
                let parent = parent_declaration(node, ctx).map(AstNode::id);
                check_member(node, member, parent, "", "", true, ctx);
            }
            AstKind::TSMappedType(mapped) => check_mapped(node, mapped, ctx),
            _ => {}
        }
    }
}

/// Whether the declaration that a type belongs to comes back to itself through the type.
///
/// @param `declaration` - The alias or interface around the type.
/// @param `start` - Looks at the type, or at the declaration around it.
fn is_circular<'a>(
    declaration: NodeId,
    ctx: &LintContext<'a>,
    start: impl FnOnce(&mut Circle<'a, '_>) -> bool,
) -> bool {
    let name = match ctx.nodes().kind(declaration) {
        AstKind::TSTypeAliasDeclaration(alias) => alias.id.name.as_str(),
        AstKind::TSInterfaceDeclaration(interface) => interface.id.name.as_str(),
        _ => return false,
    };
    let scopes = ctx.scope_manager();
    let Some(declared) = scopes.variable_by_name(scopes.scope_of(declaration, ctx), name) else {
        return false;
    };
    let mut circle = Circle { ctx, scopes, declared, visited: FxHashSet::default() };
    start(&mut circle)
}

/// Reports an interface or a type literal that has nothing but an index signature.
fn check_member<'a>(
    node: &AstNode<'a>,
    member: &TSIndexSignature<'a>,
    declaration: Option<NodeId>,
    prefix: &str,
    postfix: &str,
    is_safe: bool,
    ctx: &LintContext<'a>,
) {
    // The parser gives `[];` and `[key: string];` an empty type in place of the missing one
    let (key, value) = (&member.parameter.type_annotation, &member.type_annotation);
    if key.span.is_empty() || value.span.is_empty() {
        return;
    }
    let (key, value) = (&key.type_annotation, &value.type_annotation);
    if let Some(declaration) = declaration {
        let circular = is_circular(declaration, ctx, |circle| circle.node(node.id()));
        if circular {
            return;
        }
    }
    let diagnostic = OxcDiagnostic::warn("A record is preferred over an index signature.")
        .with_label(node.span());
    if !is_safe {
        ctx.diagnostic(diagnostic);
        return;
    }
    let key = key.without_parenthesized().span();
    let value = value.without_parenthesized().span();
    let record = format!("Record<{}, {}>", ctx.source_range(key), ctx.source_range(value));
    let record = if member.readonly { format!("Readonly<{record}>") } else { record };
    report_with(
        diagnostic,
        node.span(),
        format!("{prefix}{record}{postfix}"),
        "Change into a record instead of an index signature.",
        has_unpreserved_comments(node.span(), &[key, value], ctx),
        ctx,
    );
}

/// Reports a mapped type that a `Record` says as well.
fn check_mapped<'a>(node: &AstNode<'a>, mapped: &TSMappedType<'a>, ctx: &LintContext<'a>) {
    let scopes = ctx.scope_manager();
    // If the key is used to compute the value, a `Record` cannot say the same
    let key = scopes.variable_in(scopes.scope_of(node.id(), ctx), mapped.key.name.as_str());
    if key.is_some_and(|key| {
        scopes.variables[key]
            .references
            .iter()
            .any(|&reference| scopes.references[reference].is_type_reference())
    }) {
        return;
    }
    // A mapped type keeps the modifiers of `keyof`, a `Record` does not
    if matches!(
        &mapped.constraint,
        TSType::TSTypeOperatorType(operator) if operator.operator == TSTypeOperatorOperator::Keyof
    ) {
        return;
    }
    if let Some(declaration) = parent_declaration(node, ctx) {
        // The visit starts at whatever is around the mapped type
        let mut parent = ctx.nodes().parent_node(node.id());
        while matches!(parent.kind(), AstKind::TSParenthesizedType(_)) {
            parent = ctx.nodes().parent_node(parent.id());
        }
        let parent = parent.id();
        let circular = is_circular(declaration.id(), ctx, |circle| circle.node(parent));
        if circular {
            return;
        }
    }
    let constraint = mapped.constraint.without_parenthesized().span();
    let value = mapped.type_annotation.as_ref().map(|value| value.without_parenthesized().span());
    let diagnostic = OxcDiagnostic::warn("A record is preferred over an index signature.")
        .with_label(mapped.span);
    // There is no built-in `Mutable`, so `-readonly` has no `Record` form
    if mapped.readonly == Some(TSMappedTypeModifierOperator::Minus) {
        ctx.diagnostic(diagnostic);
        return;
    }
    let value_text = value.map_or("any", |value| ctx.source_range(value));
    let mut record = format!("Record<{}, {value_text}>", ctx.source_range(constraint));
    match mapped.optional {
        Some(TSMappedTypeModifierOperator::True | TSMappedTypeModifierOperator::Plus) => {
            record = format!("Partial<{record}>");
        }
        Some(TSMappedTypeModifierOperator::Minus) => record = format!("Required<{record}>"),
        None => {}
    }
    if mapped.readonly.is_some() {
        record = format!("Readonly<{record}>");
    }
    let kept: Vec<Span> = std::iter::once(constraint).chain(value).collect();
    report_with(
        diagnostic,
        mapped.span,
        record,
        "Change into a record instead of an index signature.",
        has_unpreserved_comments(mapped.span, &kept, ctx),
        ctx,
    );
}

/// Reports `Record<K, V>` when index signatures are asked for.
fn check_record<'a>(node: &AstNode<'a>, ctx: &LintContext<'a>) {
    let AstKind::TSTypeReference(reference) = node.kind() else { return };
    let TSTypeName::IdentifierReference(name) = &reference.type_name else { return };
    if name.name != "Record" {
        return;
    }
    let Some(arguments) = &reference.type_arguments else { return };
    let [key, value] = arguments.params.as_slice() else { return };
    let key = key.without_parenthesized();
    let is_key_type = matches!(
        key,
        TSType::TSStringKeyword(_) | TSType::TSNumberKeyword(_) | TSType::TSSymbolKeyword(_)
    );
    let value = value.without_parenthesized().span();
    let text =
        format!("{{ [key: {}]: {} }}", ctx.source_range(key.span()), ctx.source_range(value));
    report_with(
        OxcDiagnostic::warn("An index signature is preferred over a record.")
            .with_label(reference.span),
        reference.span,
        text,
        "Change into an index signature instead of a record.",
        !is_key_type || has_unpreserved_comments(reference.span, &[key.span(), value], ctx),
        ctx,
    );
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<ConsistentIndexedObjectStyle>();
}
