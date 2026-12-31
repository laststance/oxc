use oxc_ast::{
    AstKind,
    ast::{ClassElement, MethodDefinitionKind, PropertyDefinitionType, VariableDeclarationKind},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        code_path::{CodePathRule, CurrentPath, analyze_code_paths},
        estree_nodes::{is_expression, parent},
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoUnreachable;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports code that can never run, for example after a `return`.
    ///
    /// ### Why is this bad?
    ///
    /// The code does nothing. Often a statement above it is in the wrong place.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// function load() {
    ///   return data;
    ///   console.log("done");
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// function load() {
    ///   console.log("done");
    ///   return data;
    /// }
    /// ```
    NoUnreachable,
    eslint,
    correctness,
    tokens,
    version = "1.100.0",
    short_description =
        "Disallow unreachable code after `return`, `throw`, `continue`, and `break` statements.",
);

struct Checker<'c, 'a> {
    ctx: &'c LintContext<'a>,
    /// Unreachable statements that follow each other, which make one report.
    range: Option<Span>,
    /// For each constructor around the current place, whether it calls `super()`.
    constructors: Vec<bool>,
}

impl Checker<'_, '_> {
    /// Notes the next statement. `None` stands for one that code can reach.
    fn note(&mut self, unreachable: Option<Span>) {
        if let (Some(span), Some(range)) = (unreachable, self.range) {
            if range.contains_inclusive(span) {
                return;
            }
            // Only comments and spaces lie between them
            let before = self.ctx.source_code().token_before(span.start);
            if before.is_some_and(|token| range.contains_inclusive(token.span())) {
                self.range = Some(Span::new(range.start, span.end));
                return;
            }
        }
        if let Some(range) = std::mem::replace(&mut self.range, unreachable) {
            self.ctx.diagnostic(OxcDiagnostic::warn("Unreachable code.").with_label(range));
        }
    }
}

/// Whether the original looks at this node. Function declarations and imports work anywhere.
fn is_checked(node: AstKind) -> bool {
    match node {
        AstKind::BlockStatement(_)
        // ESTree has a `BlockStatement` here
        | AstKind::FunctionBody(_)
        | AstKind::BreakStatement(_)
        | AstKind::ContinueStatement(_)
        | AstKind::DebuggerStatement(_)
        | AstKind::DoWhileStatement(_)
        | AstKind::ExpressionStatement(_)
        | AstKind::Directive(_)
        | AstKind::ForInStatement(_)
        | AstKind::ForOfStatement(_)
        | AstKind::ForStatement(_)
        | AstKind::IfStatement(_)
        | AstKind::LabeledStatement(_)
        | AstKind::ReturnStatement(_)
        | AstKind::SwitchStatement(_)
        | AstKind::ThrowStatement(_)
        | AstKind::TryStatement(_)
        | AstKind::WhileStatement(_)
        | AstKind::WithStatement(_)
        | AstKind::ExportNamedDeclaration(_)
        | AstKind::ExportFromDeclaration(_)
        | AstKind::ExportDeclaration(_)
        | AstKind::ExportDefaultDeclaration(_)
        | AstKind::ExportAllDeclaration(_) => true,
        AstKind::Class(class) => class.is_declaration(),
        // `var a;` only declares a name, wherever it stands
        AstKind::VariableDeclaration(declaration) => {
            declaration.kind != VariableDeclarationKind::Var || declaration.has_init()
        }
        _ => false,
    }
}

impl<'a> CodePathRule<'a> for Checker<'_, 'a> {
    fn enter_node(&mut self, node: AstKind<'a>, path: &CurrentPath<'_>) {
        if is_checked(node) {
            self.note((!path.is_reachable()).then(|| node.span()));
            return;
        }
        match node {
            AstKind::MethodDefinition(method)
                if method.kind == MethodDefinitionKind::Constructor =>
            {
                self.constructors.push(false);
            }
            AstKind::Super(_) => {
                let id = node.node_id();
                if let Some(calls_super) = self.constructors.last_mut()
                    && matches!(
                        parent(id, self.ctx).kind(),
                        AstKind::CallExpression(call) if is_expression(&call.callee, id)
                    )
                {
                    *calls_super = true;
                }
            }
            _ => {}
        }
    }

    fn leave_node(&mut self, node: AstKind<'a>, _path: &CurrentPath<'_>) {
        match node {
            AstKind::Program(_) => self.note(None),
            AstKind::MethodDefinition(method)
                if method.kind == MethodDefinitionKind::Constructor =>
            {
                let calls_super = self.constructors.pop().unwrap_or(true);
                if calls_super || method.value.body.is_none() {
                    return;
                }
                let body = parent(node.node_id(), self.ctx);
                let AstKind::Class(class) = parent(body.id(), self.ctx).kind() else { return };
                if class.heritage.is_none() {
                    return;
                }
                // Without `super()`, no object with these fields is ever made
                for element in &class.body.body {
                    if let ClassElement::PropertyDefinition(property) = element
                        && property.r#type == PropertyDefinitionType::PropertyDefinition
                        && !property.r#static
                    {
                        self.note(Some(property.span));
                    }
                }
            }
            _ => {}
        }
    }
}

impl Rule for NoUnreachable {
    fn run_once(&self, ctx: &LintContext) {
        let mut checker = Checker { ctx, range: None, constructors: vec![] };
        analyze_code_paths(ctx.nodes().program(), &mut checker);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUnreachable>();
}
