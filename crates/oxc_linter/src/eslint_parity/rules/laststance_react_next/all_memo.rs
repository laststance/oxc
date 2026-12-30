use cow_utils::CowUtils;
use rustc_hash::{FxHashMap, FxHashSet};

use oxc_ast::{
    AstKind,
    ast::{
        ArrowFunctionBody, AssignmentTarget, CallExpression, Expression, FunctionType,
        ImportDeclarationSpecifier, Program, Statement,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{
    context::LintContext,
    eslint_parity::utils::laststance_react_next::{
        callee_name, is_jsx, is_pascal_case, returns_jsx_directly,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct AllMemo;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires every function component to be wrapped in `memo`. Next.js `layout.tsx` files and
    /// Storybook stories are left alone.
    ///
    /// ### Why is this bad?
    ///
    /// Without `memo` a component renders again with its parent, even if its props are the same.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// const Card = () => <div />;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// const Card = memo(() => <div />);
    /// ```
    AllMemo,
    laststance_react_next,
    perf,
    fix = fix,
    version = "1.100.0",
    short_description = "Require every function component to be wrapped in `memo`.",
);

/// How the file imports React, which decides how the fix writes `memo`.
#[derive(Default)]
struct ReactImport<'a> {
    memo: Option<&'a str>,
    object: Option<&'a str>,
    /// Start of the first name in braces.
    first_named: Option<u32>,
}

/// A component that needs `memo`.
struct Component {
    id: Span,
    /// The function to wrap, set if the component is `const Name = ...`.
    init: Option<Span>,
    fixable: bool,
}

impl Rule for AllMemo {
    fn run_once(&self, ctx: &LintContext) {
        if is_ignored(ctx) {
            return;
        }
        let program = ctx.nodes().program();
        let import = react_import(program);
        let is_memo_call = |value: &Expression<'_>| -> bool {
            matches!(value.without_parentheses(), Expression::CallExpression(call)
                if is_memo(call, import.memo))
        };
        // In the order in which the names first appear, a later component of a name replaces it
        let mut components: Vec<(&str, Component)> = Vec::new();
        let mut index_of: FxHashMap<&str, usize> = FxHashMap::default();
        let mut wrapped: FxHashSet<&str> = FxHashSet::default();
        for node in ctx.nodes() {
            match node.kind() {
                AstKind::VariableDeclarator(declarator) => {
                    let Some(id) = declarator.id.get_binding_identifier() else { continue };
                    let name = id.name.as_str();
                    if !is_pascal_case(name) {
                        continue;
                    }
                    let Some(init) = &declarator.init else { continue };
                    let init = init.without_parentheses();
                    if is_memo_call(init) {
                        wrapped.insert(name);
                        if let Expression::CallExpression(call) = init {
                            mark_wrapped(call, &mut wrapped);
                        }
                        continue;
                    }
                    if !returns_jsx(init) {
                        continue;
                    }
                    let id = declarator
                        .type_annotation
                        .as_ref()
                        .map_or(id.span, |annotation| id.span.merge(annotation.span));
                    // Only a declaration at the top, exported or not
                    let parent = ctx.nodes().parent_node(ctx.nodes().parent_id(node.id()));
                    let fixable = matches!(
                        parent.kind(),
                        AstKind::Program(_) | AstKind::ExportDeclaration(_)
                    );
                    let component = Component { id, init: Some(init.span()), fixable };
                    add(name, component, &mut components, &mut index_of);
                }
                AstKind::Function(function)
                    if function.r#type == FunctionType::FunctionDeclaration =>
                {
                    let Some(id) = &function.id else { continue };
                    if is_pascal_case(&id.name)
                        && function.body.as_deref().is_some_and(returns_jsx_directly)
                    {
                        let component = Component { id: id.span, init: None, fixable: false };
                        add(id.name.as_str(), component, &mut components, &mut index_of);
                    }
                }
                AstKind::ExportDefaultDeclaration(export) => {
                    if let Some(expression) = export.declaration.as_expression()
                        && let Expression::CallExpression(call) = expression.without_parentheses()
                        && is_memo(call, import.memo)
                    {
                        mark_wrapped(call, &mut wrapped);
                    }
                }
                AstKind::AssignmentExpression(assignment) => {
                    if let AssignmentTarget::AssignmentTargetIdentifier(target) = &assignment.left
                        && is_pascal_case(&target.name)
                        && let Expression::CallExpression(call) =
                            assignment.right.without_parentheses()
                        && is_memo(call, import.memo)
                    {
                        wrapped.insert(target.name.as_str());
                        mark_wrapped(call, &mut wrapped);
                    }
                }
                _ => {}
            }
        }
        report(&components, &wrapped, &import, program, ctx);
    }
}

/// Reports the components without `memo`. The first fix also adds the import.
fn report<'a>(
    components: &[(&str, Component)],
    wrapped: &FxHashSet<&str>,
    import: &ReactImport<'a>,
    program: &Program<'a>,
    ctx: &LintContext<'a>,
) {
    let callee = match (import.memo, import.object) {
        (Some(memo), _) => memo.to_string(),
        (None, Some(object)) => format!("{object}.memo"),
        (None, None) => "memo".to_string(),
    };
    let mut needs_import = import.memo.is_none() && import.object.is_none();
    for (name, component) in components {
        if wrapped.contains(name) {
            continue;
        }
        let diagnostic = OxcDiagnostic::warn(format!(
            "React function component \"{name}\" should be wrapped with React.memo(...)"
        ))
        .with_label(component.id);
        let Some(init) = component.init.filter(|_| component.fixable) else {
            ctx.diagnostic(diagnostic);
            continue;
        };
        let wrap = (init, format!("{callee}({})", ctx.source_range(init)));
        let added = std::mem::take(&mut needs_import).then(|| import_edit(import, program));
        ctx.diagnostic_with_fix(diagnostic, |fixer| {
            // ESLint joins two edits into one, with the text between them
            let (span, text) = match added {
                Some(added) => {
                    let (first, second) =
                        if added.0.start <= wrap.0.start { (added, wrap) } else { (wrap, added) };
                    let between = Span::new(first.0.end, second.0.start);
                    let text = format!("{}{}{}", first.1, ctx.source_range(between), second.1);
                    (first.0.merge(second.0), text)
                }
                None => wrap,
            };
            fixer.replace(span, text)
        });
    }
}

/// `layout.tsx` and `*.stories.*`
fn is_ignored(ctx: &LintContext<'_>) -> bool {
    let path = ctx.file_path().to_string_lossy();
    let path = path.cow_replace('\\', "/");
    path.rsplit('/').next() == Some("layout.tsx") || path.contains(".stories.")
}

/// `collectReactImportInfo`: the imports of `react` at the top of the file.
fn react_import<'a>(program: &Program<'a>) -> ReactImport<'a> {
    let mut found = ReactImport::default();
    for statement in &program.body {
        let Statement::ImportDeclaration(import) = statement else { continue };
        if import.source.value != "react" || import.import_kind.is_type() {
            continue;
        }
        for specifier in import.specifiers.iter().flatten() {
            match specifier {
                ImportDeclarationSpecifier::ImportDefaultSpecifier(specifier) => {
                    found.object.get_or_insert(specifier.local.name.as_str());
                }
                ImportDeclarationSpecifier::ImportNamespaceSpecifier(specifier) => {
                    found.object.get_or_insert(specifier.local.name.as_str());
                }
                ImportDeclarationSpecifier::ImportSpecifier(specifier) => {
                    if specifier.import_kind.is_type() {
                        continue;
                    }
                    found.first_named.get_or_insert(specifier.span.start);
                    // `import { "memo" as m }` counts too
                    if specifier.imported.name() == "memo" {
                        found.memo.get_or_insert(specifier.local.name.as_str());
                    }
                }
            }
        }
    }
    found
}

/// Where the import of `memo` goes, and its text.
fn import_edit(import: &ReactImport<'_>, program: &Program<'_>) -> (Span, String) {
    if let Some(start) = import.first_named {
        return (Span::empty(start), "memo, ".to_string());
    }
    const LINE: &str = "import { memo } from 'react'";
    // ESTree lists directives as statements, Oxc keeps them apart
    let mut last_directive = program.directives.last().map(|directive| directive.span);
    let mut last_import = None;
    for statement in &program.body {
        match statement {
            Statement::ImportDeclaration(import) => last_import = Some(import.span),
            // Any statement that is only a string
            Statement::ExpressionStatement(statement)
                if matches!(
                    statement.expression.without_parentheses(),
                    Expression::StringLiteral(_)
                ) =>
            {
                if last_import.is_none() {
                    last_directive = Some(statement.span);
                }
            }
            _ => break,
        }
    }
    if let Some(anchor) = last_import.or(last_directive) {
        return (Span::empty(anchor.end), format!("\n{LINE}"));
    }
    let start = program.body.first().map_or(0, |statement| statement.span().start);
    (Span::empty(start), format!("{LINE}\n"))
}

/// `memo(...)` under its imported name, or `anything.memo(...)`.
fn is_memo(call: &CallExpression<'_>, imported: Option<&str>) -> bool {
    match call.callee.without_parentheses() {
        Expression::Identifier(callee) => {
            callee.name == "memo" || imported.is_some_and(|name| callee.name == name)
        }
        _ => callee_name(&call.callee) == Some("memo"),
    }
}

/// `markMemoWrapped`: the component that a `memo` call names in its first argument.
fn mark_wrapped<'a>(call: &CallExpression<'a>, wrapped: &mut FxHashSet<&'a str>) {
    let Some(argument) = call.arguments.first().and_then(|argument| argument.as_expression())
    else {
        return;
    };
    match argument.without_parentheses() {
        Expression::Identifier(identifier) => {
            wrapped.insert(identifier.name.as_str());
        }
        Expression::FunctionExpression(function) => {
            wrapped.extend(function.id.as_ref().map(|id| id.name.as_str()));
        }
        _ => {}
    }
}

fn add<'a>(
    name: &'a str,
    component: Component,
    components: &mut Vec<(&'a str, Component)>,
    index_of: &mut FxHashMap<&'a str, usize>,
) {
    if let Some(&index) = index_of.get(name) {
        components[index].1 = component;
    } else {
        index_of.insert(name, components.len());
        components.push((name, component));
    }
}

/// Whether an arrow or function expression returns JSX, not counting returns in an `if`.
fn returns_jsx(function: &Expression<'_>) -> bool {
    match function {
        Expression::ArrowFunctionExpression(arrow) => match &arrow.body {
            ArrowFunctionBody::FunctionBody(body) => returns_jsx_directly(body),
            body => body.as_expression().is_some_and(is_jsx),
        },
        Expression::FunctionExpression(function) => {
            function.body.as_deref().is_some_and(returns_jsx_directly)
        }
        _ => false,
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<AllMemo>();
}
