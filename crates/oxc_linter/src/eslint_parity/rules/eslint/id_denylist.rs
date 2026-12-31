use rustc_hash::FxHashSet;

use oxc_ast::{AstKind, ast::ModuleExportName};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        ast_utils::is_global_name,
        estree_nodes::{is_assigned_member, is_heritage_member, parent},
        identifier_names::{identifiers_of, is_import_attribute_key},
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct IdDenylist(Box<FxHashSet<String>>);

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
    /// Examples of **incorrect** code for this rule with `["data"]`:
    /// ```js
    /// const data = load();
    /// ```
    ///
    /// Examples of **correct** code for this rule with `["data"]`:
    /// ```js
    /// const users = load();
    /// ```
    IdDenylist,
    eslint,
    restriction,
    config = Vec<String>,
    version = "1.100.0",
    short_description = "Disallow specified identifiers.",
);

/// Whether the name is one that the author of the code picked in this place.
fn should_check<'a>(node: &AstNode<'a>, name: &str, ctx: &LintContext<'a>) -> bool {
    // `import.meta` and `new.target` never get here
    if is_import_attribute_key(node, ctx) {
        return false;
    }
    let around = parent(node.id(), ctx);
    match (node.kind(), around.kind()) {
        // Reading a property is fine, because the object can come from elsewhere
        (AstKind::IdentifierName(_), AstKind::StaticMemberExpression(_))
        | (AstKind::PrivateIdentifier(_), AstKind::PrivateFieldExpression(_)) => {
            return is_assigned_member(around.id(), ctx);
        }
        // `b` in `implements a.b`
        (AstKind::IdentifierName(_), AstKind::TSQualifiedName(_))
            if is_heritage_member(around, ctx) =>
        {
            return false;
        }
        (_, AstKind::CallExpression(_) | AstKind::NewExpression(_)) => return false,
        // The key in `var { a: b } = c`, where the object comes from elsewhere
        (AstKind::IdentifierName(_), AstKind::BindingProperty(property))
            if property.key.span() == node.span() =>
        {
            return false;
        }
        (AstKind::IdentifierName(_), AstKind::AssignmentTargetPropertyProperty(property))
            if property.name.span() == node.span() =>
        {
            return false;
        }
        // `a` in `import { a as b }`
        (AstKind::IdentifierName(id), AstKind::ImportSpecifier(specifier)) => {
            return specifier.local.span == id.span;
        }
        // `a` in `export { a as b } from "mod"`
        (_, AstKind::ExportSpecifier(specifier))
            if matches!(parent(around.id(), ctx).kind(), AstKind::ExportFromDeclaration(_)) =>
        {
            if let ModuleExportName::IdentifierName(local) = &specifier.local
                && local.span == node.span()
                && specifier.exported.span() != local.span
            {
                return false;
            }
        }
        _ => {}
    }
    !matches!(node.kind(), AstKind::IdentifierReference(_)) || !is_global_name(name, node.id(), ctx)
}

impl Rule for IdDenylist {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        // Every option is one more name
        serde_json::from_value::<Option<FxHashSet<String>>>(value)
            .map(|names| Self(Box::new(names.unwrap_or_default())))
    }

    fn run_once(&self, ctx: &LintContext) {
        if self.0.is_empty() {
            return;
        }
        // One name can be two nodes, like `a` in `{ a }`
        let mut reported: FxHashSet<Span> = FxHashSet::default();
        for node in ctx.nodes() {
            for identifier in identifiers_of(node, ctx) {
                if self.0.contains(identifier.name)
                    && !reported.contains(&identifier.span)
                    && should_check(node, identifier.name, ctx)
                {
                    reported.insert(identifier.span);
                    let hash = if identifier.is_private { "#" } else { "" };
                    ctx.diagnostic(
                        OxcDiagnostic::warn(format!(
                            "Identifier '{hash}{}' is restricted.",
                            identifier.name
                        ))
                        .with_label(identifier.span),
                    );
                }
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<IdDenylist>();
}
