use std::cell::OnceCell;

use rustc_hash::FxHashSet;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{Expression, ImportDeclarationSpecifier, JSXElement, JSXFragment, ModuleExportName},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::Span;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        react::{Version, fragment_name, pragma, react_version},
        react_jsx::variable_in_context,
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct JsxFragments(Mode);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Mode {
    /// Use `<></>`.
    #[default]
    Syntax,
    /// Use `<React.Fragment>`.
    Element,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Enforces the short or the long form of React fragments.
    ///
    /// ### Why is this bad?
    ///
    /// Two ways to write the same thing are inconsistent.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <React.Fragment><Foo /></React.Fragment>;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <><Foo /></>;
    /// ```
    JsxFragments,
    react,
    style,
    fix = fix,
    config = Mode,
    version = "1.100.0",
    short_description = "Enforce shorthand or standard form for React fragments.",
);

/// What the checks of one file share.
struct File<'c, 'a> {
    ctx: &'c LintContext<'a>,
    pragma: &'c str,
    fragment: &'c str,
    /// Read when the first fragment asks for it.
    version: OnceCell<Version>,
}

impl<'a> File<'_, 'a> {
    /// Whether the React version of the file has `<Fragment>`, which came with 16.2.
    fn has_fragments(&self) -> bool {
        *self.version.get_or_init(|| react_version(self.ctx)) >= (16, 2, 0)
    }

    /// Reports any fragment in a React version without them.
    fn is_unsupported(&self, span: Span) -> bool {
        if self.has_fragments() {
            return false;
        }
        self.ctx.diagnostic(
            OxcDiagnostic::warn(
                "Fragments are only supported starting from React v16.2. Please disable the `react/jsx-fragments` rule in `eslint` settings or upgrade your version of React.",
            )
            .with_label(span),
        );
        true
    }

    fn check_shorthand(&self, fragment: &JSXFragment<'a>) {
        let Self { ctx, pragma, fragment: name, .. } = self;
        let message = format!("Prefer {pragma}.{name} over fragment shorthand");
        let inside =
            Span::new(fragment.opening_fragment.span.end, fragment.closing_fragment.span.start);
        ctx.diagnostic_with_fix(OxcDiagnostic::warn(message).with_label(fragment.span), |fixer| {
            let inside = ctx.source_range(inside);
            fixer.replace(fragment.span, format!("<{pragma}.{name}>{inside}</{pragma}.{name}>"))
        });
    }

    /// `refersToReactFragment`: whether a variable holds `React`, `React.Fragment` or the module.
    fn refers_to_fragment(&self, node: NodeId, name: &str) -> bool {
        let scopes = self.ctx.scope_manager();
        let Some(variable) = variable_in_context(scopes, node, name, self.ctx) else {
            return false;
        };
        let Some(definition) = scopes.variables[variable].defs.first() else { return false };
        let AstKind::VariableDeclarator(declarator) = self.ctx.nodes().kind(definition.node) else {
            return false;
        };
        let Some(init) = &declarator.init else { return false };
        let is_require = |callee: &Expression, argument: Option<&Expression>| {
            matches!(callee.without_parentheses(), Expression::Identifier(callee) if callee.name == "require")
                && matches!(
                    argument.map(Expression::without_parentheses),
                    Some(Expression::StringLiteral(module)) if module.value == "react"
                )
        };
        let is_pragma = |expression: &Expression| {
            matches!(
                expression.without_parentheses(),
                Expression::Identifier(identifier) if identifier.name == self.pragma
            )
        };
        match init.without_parentheses() {
            Expression::Identifier(identifier) => identifier.name == self.pragma,
            Expression::StaticMemberExpression(member) => {
                is_pragma(&member.object) && member.property.name == self.fragment
            }
            Expression::ComputedMemberExpression(member) => {
                is_pragma(&member.object)
                    && matches!(
                        member.expression.without_parentheses(),
                        Expression::Identifier(property) if property.name == self.fragment
                    )
            }
            Expression::CallExpression(call) => is_require(
                &call.callee,
                call.arguments.first().and_then(|argument| argument.as_expression()),
            ),
            Expression::NewExpression(call) => is_require(
                &call.callee,
                call.arguments.first().and_then(|argument| argument.as_expression()),
            ),
            _ => false,
        }
    }

    fn check_element(
        &self,
        element: &JSXElement<'a>,
        node: NodeId,
        names: &FxHashSet<String>,
        mode: Mode,
    ) {
        let opening = &element.opening_element;
        let written = opening.name.to_string();
        if !names.contains(&written) && !self.refers_to_fragment(node, &written) {
            return;
        }
        if self.is_unsupported(element.span)
            || mode == Mode::Element
            || !opening.attributes.is_empty()
        {
            return;
        }
        let Self { ctx, pragma, fragment, .. } = self;
        let message = format!("Prefer fragment shorthand over {pragma}.{fragment}");
        let inside = element
            .closing_element
            .as_ref()
            .map(|closing| Span::new(opening.span.end, closing.span.start));
        ctx.diagnostic_with_fix(OxcDiagnostic::warn(message).with_label(element.span), |fixer| {
            let inside = inside.map_or("", |span| ctx.source_range(span));
            fixer.replace(element.span, format!("<>{inside}</>"))
        });
    }
}

impl Rule for JsxFragments {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Mode>>(value).map(|mode| Self(mode.into_inner()))
    }

    fn run_once(&self, ctx: &LintContext) {
        let file = File {
            ctx,
            pragma: pragma(ctx),
            fragment: fragment_name(ctx),
            version: OnceCell::new(),
        };
        if self.0 == Mode::Element {
            for node in ctx.nodes() {
                if let AstKind::JSXFragment(fragment) = node.kind()
                    && !file.is_unsupported(fragment.span)
                {
                    file.check_shorthand(fragment);
                }
            }
        } else if !file.has_fragments() {
            for node in ctx.nodes() {
                if let AstKind::JSXFragment(fragment) = node.kind() {
                    file.is_unsupported(fragment.span);
                }
            }
        }

        // Elements are checked after all imports are known
        let mut names = FxHashSet::default();
        names.insert(format!("{}.{}", file.pragma, file.fragment));
        for node in ctx.nodes() {
            let AstKind::ImportDeclaration(import) = node.kind() else { continue };
            if import.source.value != "react" {
                continue;
            }
            for specifier in import.specifiers.iter().flatten() {
                if let ImportDeclarationSpecifier::ImportSpecifier(specifier) = specifier
                    && !matches!(specifier.imported, ModuleExportName::StringLiteral(_))
                    && specifier.imported.name() == file.fragment
                {
                    names.insert(specifier.local.name.to_string());
                }
            }
        }
        for node in ctx.nodes() {
            if let AstKind::JSXElement(element) = node.kind() {
                file.check_element(element, node.id(), &names, self.0);
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<JsxFragments>();
}
