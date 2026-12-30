use oxc_ast::{
    AstKind,
    ast::{
        Declaration, ExportDefaultDeclarationKind, ExportSpecifier, Expression, ModuleExportName,
        Program, Statement,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{AstNode, context::LintContext, rule::Rule};

#[derive(Debug, Default, Clone)]
pub struct UseDomExports;

const NO_OTHER_EXPORTS: &str =
    "Files with the \"use dom\" directive may not contain named exports or other default exports.";
const ASYNC_DEFAULT_EXPORT: &str = "The default export must not be an async function.";
const INVALID_DEFAULT_EXPORT: &str = "The default export must be a function.";
const MISSING_DEFAULT_EXPORT: &str =
    "Files with the \"use dom\" directive must export a React component as the default export.";

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires a file with the `"use dom"` directive to export one React component as its
    /// default export, and nothing else but types.
    ///
    /// ### Why is this bad?
    ///
    /// Expo renders a DOM component in a web view. Only its default export can cross over to
    /// the native side.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// 'use dom';
    /// export const title = 'Hello';
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// 'use dom';
    /// export default function App() {}
    /// ```
    UseDomExports,
    expo,
    correctness,
    version = "1.100.0",
    short_description = "Require files with `\"use dom\"` to export one default component.",
);

impl Rule for UseDomExports {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        if let AstKind::Program(program) = node.kind() {
            check(program, ctx);
        }
    }
}

fn report(message: &'static str, span: Span, ctx: &LintContext<'_>) {
    ctx.diagnostic(OxcDiagnostic::warn(message).with_label(span));
}

/// `export { a, b }`, with or without `from`. Only `default` may pass, once.
fn check_specifiers(
    specifiers: &[ExportSpecifier<'_>],
    span: Span,
    has_default: &mut bool,
    ctx: &LintContext<'_>,
) {
    // A quoted `'default'` does not count
    let exports_default = specifiers.iter().any(|specifier| {
        !matches!(specifier.exported, ModuleExportName::StringLiteral(_))
            && specifier.exported.name() == "default"
    });
    if !exports_default || *has_default {
        report(NO_OTHER_EXPORTS, span, ctx);
        return;
    }
    *has_default = true;
    if specifiers.len() > 1 {
        report(NO_OTHER_EXPORTS, span, ctx);
    }
}

fn check<'a>(program: &Program<'a>, ctx: &LintContext<'a>) {
    let mut is_dom = program.directives.iter().any(|d| d.expression.value == "use dom");
    let mut has_default = false;
    for statement in &program.body {
        // The original also accepts the string after the directives, for the statements below it
        if let Statement::ExpressionStatement(expression) = statement
            && let Expression::StringLiteral(literal) = expression.expression.without_parentheses()
            && literal.value == "use dom"
        {
            is_dom = true;
        }
        if !is_dom {
            continue;
        }
        match statement {
            // ESTree calls all three of these `ExportNamedDeclaration`
            Statement::ExportDeclaration(export) => {
                // Types are gone at runtime
                if !matches!(
                    export.declaration,
                    Declaration::TSInterfaceDeclaration(_)
                        | Declaration::TSTypeAliasDeclaration(_)
                        | Declaration::TSNamespaceDeclaration(_)
                        | Declaration::TSExternalModuleDeclaration(_)
                        | Declaration::TSGlobalDeclaration(_)
                ) {
                    report(NO_OTHER_EXPORTS, export.span, ctx);
                }
            }
            Statement::ExportNamedDeclaration(export) => {
                check_specifiers(&export.specifiers, export.span, &mut has_default, ctx);
            }
            Statement::ExportFromDeclaration(export) => {
                check_specifiers(&export.specifiers, export.span, &mut has_default, ctx);
            }
            Statement::ExportDefaultDeclaration(export) => {
                if has_default {
                    report(NO_OTHER_EXPORTS, export.span, ctx);
                    continue;
                }
                has_default = true;
                // Whether the export is an async function, or `None` if it is no function
                let is_async = match &export.declaration {
                    // An overload has no body and is no function to ESTree
                    ExportDefaultDeclarationKind::FunctionDeclaration(function) => {
                        function.body.is_some().then_some(function.r#async)
                    }
                    declaration => {
                        match declaration.as_expression().map(Expression::without_parentheses) {
                            Some(Expression::Identifier(_)) => continue,
                            Some(Expression::FunctionExpression(function)) => {
                                Some(function.r#async)
                            }
                            Some(Expression::ArrowFunctionExpression(arrow)) => Some(arrow.r#async),
                            _ => None,
                        }
                    }
                };
                match is_async {
                    None => report(INVALID_DEFAULT_EXPORT, export.span, ctx),
                    Some(true) => report(ASYNC_DEFAULT_EXPORT, export.span, ctx),
                    Some(false) => {}
                }
            }
            Statement::ExportAllDeclaration(export)
                if matches!(&export.exported, Some(exported)
                    if !matches!(exported, ModuleExportName::StringLiteral(_))
                        && exported.name() == "default") =>
            {
                if has_default {
                    report(NO_OTHER_EXPORTS, statement.span(), ctx);
                    continue;
                }
                has_default = true;
            }
            _ => {}
        }
    }
    if is_dom && !has_default {
        // ESLint puts the whole file in `Program`
        report(
            MISSING_DEFAULT_EXPORT,
            Span::sized(0, ctx.source_text().len().try_into().unwrap()),
            ctx,
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<UseDomExports>();
}
