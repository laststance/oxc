use oxc_ast::{
    AstKind,
    ast::{
        Class, ExportDefaultDeclaration, ExportDefaultDeclarationKind, Expression, FunctionType,
        Program, Statement,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::nextjs::{
        NodeValue, default_import_before, element_name, for_each_module_statement, node_value,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoPageCustomFont;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows a Google Fonts link outside of the component that `pages/_document` exports.
    ///
    /// ### Why is this bad?
    ///
    /// The font then loads for one page only, and Next.js does not optimize it.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule, in `pages/index.js`:
    /// ```jsx
    /// <link href="https://fonts.googleapis.com/css?family=Inter" rel="stylesheet" />
    /// ```
    ///
    /// Examples of **correct** code for this rule, in `pages/_document.js`:
    /// ```jsx
    /// export default function Document() {
    ///   return <link href="https://fonts.googleapis.com/css?family=Inter" rel="stylesheet" />
    /// }
    /// ```
    NoPageCustomFont,
    nextjs,
    correctness,
    version = "1.100.0",
    short_description = "Disallow page-only custom fonts.",
);

impl Rule for NoPageCustomFont {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXOpeningElement(element) = node.kind() else { return };
        if element_name(&element.name) != Some("link") {
            return;
        }
        let filename = ctx.file_path().to_string_lossy();
        // Without `pages` in it the whole name is the page, so the rule runs everywhere
        let page = filename.rsplit("pages").next().unwrap_or_default();
        if page.is_empty()
            || !matches!(node_value(element, "href", ctx), NodeValue::Text(href)
                if href.starts_with("https://fonts.googleapis.com/css"))
        {
            return;
        }
        let is_document = page.starts_with("/_document");
        if is_document && is_in_exported_component(node, ctx) {
            return;
        }
        let message = if is_document {
            "Using `<link />` outside of `<Head>` will disable automatic font optimization. This is discouraged. See: https://nextjs.org/docs/messages/no-page-custom-font"
        } else {
            "Custom fonts not added in `pages/_document.js` will only load for a single page. This is discouraged. See: https://nextjs.org/docs/messages/no-page-custom-font"
        };
        ctx.diagnostic(OxcDiagnostic::warn(message).with_label(element.span));
    }
}

/// What the original takes for the name of the exported component.
#[derive(Clone, Copy, PartialEq)]
enum ExportedName<'a> {
    Unknown,
    /// The `id` of an anonymous function or class, which is `null`.
    Null,
    Name(&'a str),
}

#[derive(Clone, Copy, PartialEq)]
enum ExportedKind {
    Function,
    Class,
    Other,
}

/// `parentComponent`: whether an ancestor of the link looks like the default export.
fn is_in_exported_component<'a>(link: &AstNode<'a>, ctx: &LintContext<'a>) -> bool {
    let program = ctx.nodes().program();
    let at = link.span().start;
    let (mut name, kind) = exported_before(program, at);
    // With no name yet, the original takes the first `export default name` of the file
    if matches!(name, ExportedName::Unknown | ExportedName::Null)
        && let Some(first) = first_exported_name(program, ctx.source_text())
    {
        name = ExportedName::Name(first);
    }
    let document = default_import_before(program, "next/document", at);
    ctx.nodes().ancestor_kinds(link.id()).any(|ancestor| {
        if kind == ExportedKind::Class {
            return matches!(ancestor, AstKind::Class(class)
                if class.is_declaration() && extends(class, document));
        }
        let id = match ancestor {
            AstKind::Function(function) => {
                if kind == ExportedKind::Function
                    && function.r#type != FunctionType::FunctionDeclaration
                {
                    return false;
                }
                function.id.as_ref().map(|id| id.name.as_str())
            }
            _ if kind == ExportedKind::Function => return false,
            AstKind::ArrowFunctionExpression(_) => None,
            AstKind::Class(class) => class.id.as_ref().map(|id| id.name.as_str()),
            AstKind::VariableDeclarator(declarator) => {
                return declarator
                    .id
                    .get_binding_identifier()
                    .is_some_and(|id| name == ExportedName::Name(id.name.as_str()));
            }
            AstKind::TSEnumDeclaration(declaration) => Some(declaration.id.name.as_str()),
            AstKind::TSNamespaceDeclaration(declaration) => Some(declaration.id.name.as_str()),
            _ => return false,
        };
        match id {
            Some(id) => name == ExportedName::Name(id),
            None => name == ExportedName::Null,
        }
    })
}

fn extends(class: &Class<'_>, name: Option<&str>) -> bool {
    matches!(class.heritage.as_ref().map(|heritage| heritage.expression.without_parentheses()),
        Some(Expression::Identifier(identifier)) if Some(identifier.name.as_str()) == name)
}

/// Every `export default` of the file, in source order.
fn default_exports<'a, 'b>(program: &'b Program<'a>) -> Vec<&'b ExportDefaultDeclaration<'a>> {
    let mut exports = vec![];
    for_each_module_statement(&program.body, &mut |statement| {
        if let Statement::ExportDefaultDeclaration(export) = statement {
            exports.push(&**export);
        }
    });
    exports
}

/// What the `export default`s before `at` leave behind.
fn exported_before<'a>(program: &Program<'a>, at: u32) -> (ExportedName<'a>, ExportedKind) {
    let mut name = ExportedName::Unknown;
    let mut kind = ExportedKind::Other;
    for export in default_exports(program).into_iter().filter(|export| export.span.start < at) {
        let id = |id: Option<&oxc_ast::ast::BindingIdentifier<'a>>| {
            id.map_or(ExportedName::Null, |id| ExportedName::Name(id.name.as_str()))
        };
        kind = ExportedKind::Other;
        match &export.declaration {
            ExportDefaultDeclarationKind::FunctionDeclaration(function)
                if function.r#type == FunctionType::FunctionDeclaration =>
            {
                kind = ExportedKind::Function;
                name = id(function.id.as_ref());
            }
            ExportDefaultDeclarationKind::ClassDeclaration(class) if class.is_declaration() => {
                kind = ExportedKind::Class;
                let document = default_import_before(program, "next/document", export.span.start);
                if extends(class, document) {
                    name = id(class.id.as_ref());
                }
            }
            _ => {}
        }
    }
    (name, kind)
}

/// Reserved words, which the parser of the original does not call an identifier.
const KEYWORDS: [&str; 45] = [
    "break",
    "case",
    "catch",
    "class",
    "const",
    "continue",
    "debugger",
    "default",
    "delete",
    "do",
    "else",
    "enum",
    "export",
    "extends",
    "false",
    "finally",
    "for",
    "function",
    "if",
    "implements",
    "import",
    "in",
    "instanceof",
    "interface",
    "let",
    "new",
    "null",
    "package",
    "private",
    "protected",
    "public",
    "return",
    "static",
    "super",
    "switch",
    "this",
    "throw",
    "true",
    "try",
    "typeof",
    "var",
    "void",
    "while",
    "with",
    "yield",
];

/// The first word that follows `export default` and is an identifier.
fn first_exported_name<'a>(program: &Program<'a>, source: &'a str) -> Option<&'a str> {
    default_exports(program).into_iter().find_map(|export| {
        let rest = &source[export.declaration.span().start as usize..];
        let end = rest
            .find(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'))
            .unwrap_or(rest.len());
        let word = &rest[..end];
        (word.starts_with(|c: char| !c.is_ascii_digit()) && !KEYWORDS.contains(&word))
            .then_some(word)
    })
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoPageCustomFont>();
}
