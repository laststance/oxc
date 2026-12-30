use oxc_ast::{
    AstKind,
    ast::{Expression, ImportDeclarationSpecifier, ModuleExportName},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;

use crate::{
    AstNode, context::LintContext,
    eslint_parity::utils::laststance_react_next::identifier_property, rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoUseReducer;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows the `useReducer` hook of React.
    ///
    /// ### Why is this bad?
    ///
    /// Reducers written by hand invite bugs that Redux Toolkit rules out.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// const [state, dispatch] = useReducer(reducer, initialState);
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// const state = useAppSelector(selectState);
    /// ```
    NoUseReducer,
    laststance_react_next,
    restriction,
    version = "1.100.0",
    short_description = "Disallow the `useReducer` hook in favor of Redux Toolkit.",
);

impl Rule for NoUseReducer {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            AstKind::CallExpression(call) => {
                let callee = call.callee.without_parentheses();
                let is_use_reducer = match callee {
                    Expression::Identifier(callee) => callee.name == "useReducer",
                    // `React.useReducer`, `React[useReducer]` and `React.#useReducer`
                    _ => callee.as_member_expression().is_some_and(|member| {
                        let property = match callee {
                            Expression::PrivateFieldExpression(private) => {
                                Some(private.field.name.as_str())
                            }
                            _ => identifier_property(callee),
                        };
                        matches!(
                            member.object().without_parentheses(),
                            Expression::Identifier(object) if object.name == "React"
                        ) && property == Some("useReducer")
                    }),
                };
                if is_use_reducer {
                    report(call.span, ctx);
                }
            }
            AstKind::ImportDeclaration(import) if import.source.value == "react" => {
                // Only the first such specifier of one declaration
                let specifier = import.specifiers.iter().flatten().find_map(|specifier| {
                    let ImportDeclarationSpecifier::ImportSpecifier(specifier) = specifier else {
                        return None;
                    };
                    // `import { "useReducer" as x }` has no name in ESTree
                    (!matches!(specifier.imported, ModuleExportName::StringLiteral(_))
                        && specifier.imported.name() == "useReducer")
                        .then_some(specifier.span)
                });
                if let Some(span) = specifier {
                    report(span, ctx);
                }
            }
            _ => {}
        }
    }
}

fn report(span: Span, ctx: &LintContext<'_>) {
    ctx.diagnostic(
        OxcDiagnostic::warn(
            "Avoid useReducer hook. Instead, recommend using Redux Toolkit to eliminate the possibility of introducing bugs.",
        )
        .with_label(span),
    );
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUseReducer>();
}
