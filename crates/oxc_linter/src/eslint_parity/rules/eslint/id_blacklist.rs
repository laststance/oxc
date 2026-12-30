use std::cell::OnceCell;

use rustc_hash::FxHashSet;

use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        estree_nodes::{is_assigned_member, parent},
        scope_manager::ScopeManager,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct IdBlacklist(Box<FxHashSet<String>>);

/// Whether the node only reads a global that the code does not declare.
///
/// Such names come from outside, so their users cannot change them.
fn is_reference_to_global_variable(node: NodeId, name: &str, scopes: &ScopeManager) -> bool {
    scopes.variable_in(ScopeManager::GLOBAL, name).is_some_and(|variable| {
        let variable = &scopes.variables[variable];
        variable.defs.is_empty()
            && variable
                .references
                .iter()
                .any(|reference| scopes.references[*reference].identifier.node == node)
    })
}

/// Whether a name in this place is one that the author of the code picked.
fn should_check<'a>(
    node: NodeId,
    kind: AstKind<'a>,
    name: &str,
    ctx: &LintContext<'a>,
    scopes: &OnceCell<ScopeManager<'a>>,
) -> bool {
    let around = parent(node, ctx);
    let is_renamed = |local: Span, exported: Span| local != exported;
    match (kind, around.kind()) {
        // Reading a property is fine, because the object can come from elsewhere
        (AstKind::IdentifierName(_), AstKind::StaticMemberExpression(_)) => {
            return is_assigned_member(around.id(), ctx);
        }
        // JSX names are no `Identifier` nodes in ESTree, and the original skips every call
        (
            _,
            AstKind::CallExpression(_)
            | AstKind::NewExpression(_)
            | AstKind::JSXOpeningElement(_)
            | AstKind::JSXClosingElement(_)
            | AstKind::JSXMemberExpression(_),
        )
        // `a` in `var { a: b } = c`
        | (
            AstKind::IdentifierName(_),
            AstKind::BindingProperty(_) | AstKind::AssignmentTargetPropertyProperty(_),
        ) => return false,
        // `a` in `import { a as b }`
        (AstKind::IdentifierName(id), AstKind::ImportSpecifier(specifier)) => {
            return !is_renamed(specifier.local.span, id.span);
        }
        // `a` in `export { a as b } from "mod"`
        (AstKind::IdentifierName(id), AstKind::ExportSpecifier(specifier))
            if id.span == specifier.local.span() =>
        {
            return !is_renamed(id.span, specifier.exported.span());
        }
        // `{ a }` creates a property with that name
        (AstKind::IdentifierReference(_), AstKind::ObjectProperty(property))
            if property.shorthand =>
        {
            return true;
        }
        _ => {}
    }
    !matches!(kind, AstKind::IdentifierReference(_))
        || !is_reference_to_global_variable(
            node,
            name,
            scopes.get_or_init(|| ScopeManager::new(ctx)),
        )
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows names from a list.
    ///
    /// ### Why is this bad?
    ///
    /// Names such as `data` or `cb` say little about what they hold. A team can agree on a list of
    /// names that code must not use.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// /* "id-blacklist": ["error", "data"] */
    /// var data = { ...values };
    /// var element = { data: "foo" };
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// /* "id-blacklist": ["error", "data"] */
    /// var encodingOptions = { ...values };
    /// element.data();
    /// ```
    IdBlacklist,
    eslint,
    restriction,
    config = Vec<String>,
    version = "1.100.0",
    short_description = "Disallow specified identifiers.",
);

impl Rule for IdBlacklist {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        // Every option is one more name
        serde_json::from_value::<Option<FxHashSet<String>>>(value)
            .map(|names| Self(Box::new(names.unwrap_or_default())))
    }

    fn run_once(&self, ctx: &LintContext) {
        if self.0.is_empty() {
            return;
        }
        let scopes = OnceCell::new();
        // One name can be two nodes, like `a` in `{ a }`
        let mut reported = FxHashSet::default();
        let mut report = |name: &str, span: Span| {
            if reported.insert(span) {
                ctx.diagnostic(
                    OxcDiagnostic::warn(format!("Identifier '{name}' is restricted."))
                        .with_label(span),
                );
            }
        };
        for node in ctx.nodes() {
            let kind = node.kind();
            let (name, span) = match kind {
                AstKind::IdentifierName(id) => (id.name.as_str(), id.span),
                AstKind::IdentifierReference(id) => (id.name.as_str(), id.span),
                AstKind::BindingIdentifier(id) => (id.name.as_str(), id.span),
                AstKind::LabelIdentifier(id) => (id.name.as_str(), id.span),
                // ESTree has two identifiers here
                AstKind::ImportMeta(meta) => {
                    let span = meta.span;
                    for (name, span) in [
                        ("import", Span::sized(span.start, 6)),
                        ("meta", Span::new(span.end - 4, span.end)),
                    ] {
                        if self.0.contains(name) {
                            report(name, span);
                        }
                    }
                    continue;
                }
                AstKind::NewTarget(target) => {
                    let span = target.span;
                    for (name, span) in [
                        ("new", Span::sized(span.start, 3)),
                        ("target", Span::new(span.end - 6, span.end)),
                    ] {
                        if self.0.contains(name) {
                            report(name, span);
                        }
                    }
                    continue;
                }
                _ => continue,
            };
            if self.0.contains(name) && should_check(node.id(), kind, name, ctx, &scopes) {
                report(name, span);
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<IdBlacklist>();
}
