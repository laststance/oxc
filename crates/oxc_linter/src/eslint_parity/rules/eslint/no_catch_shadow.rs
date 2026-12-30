use oxc_ast::{AstKind, ast::BindingPattern};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext, eslint_parity::utils::scope_manager::ScopeManager, rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoCatchShadow;



declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows a `catch` parameter that has the name of a variable around it.
    ///
    /// ### Why is this bad?
    ///
    /// Internet Explorer 8 and older let the parameter overwrite the outer variable. In every
    /// browser, one name for two things is easy to misread.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// var err = "x";
    ///
    /// try {
    ///   throw "problem";
    /// } catch (err) {}
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// var err = "x";
    ///
    /// try {
    ///   throw "problem";
    /// } catch (e) {}
    /// ```
    NoCatchShadow,
    eslint,
    restriction,
    version = "1.100.0",
    short_description = "Disallow `catch` clause parameters from shadowing variables in the outer scope.",
);

impl Rule for NoCatchShadow {
    fn run_once(&self, ctx: &LintContext) {
        let mut scopes = None;
        for node in ctx.nodes() {
            let AstKind::CatchClause(clause) = node.kind() else { continue };
            let Some(BindingPattern::BindingIdentifier(id)) =
                clause.param.as_ref().map(|param| &param.pattern)
            else {
                continue;
            };
            let scopes = scopes.get_or_insert_with(|| ScopeManager::new(ctx));
            let scope = scopes.scope_of(node.id(), ctx);
            let Some(outer) = scopes.scopes[scope].upper else { continue };
            if scopes.variable_by_name(outer, &id.name).is_some()
                || scopes.configured_global(&id.name, ctx).is_some()
            {
                ctx.diagnostic(
                    OxcDiagnostic::warn(format!(
                        "Value of '{}' may be overwritten in IE 8 and earlier.",
                        id.name
                    ))
                    .with_label(clause.span),
                );
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoCatchShadow>();
}
