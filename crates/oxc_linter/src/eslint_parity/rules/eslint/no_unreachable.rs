use oxc_ast::{
    AstKind, AstType,
    ast::{ClassElement, MethodDefinitionKind, PropertyDefinitionType, VariableDeclarationKind},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        code_path::{CodePathRule, CurrentPath},
        estree_nodes::{is_active_statement, is_expression, parent},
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
        // ESTree has a `BlockStatement` for a `FunctionBody`
        AstKind::BlockStatement(_)
        | AstKind::FunctionBody(_)
        | AstKind::BreakStatement(_)
        | AstKind::ReturnStatement(_) => true,
        // `var a;` only declares a name, wherever it stands
        AstKind::VariableDeclaration(declaration) => {
            declaration.kind != VariableDeclarationKind::Var || declaration.has_init()
        }
        node => is_active_statement(node),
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
        // Code only becomes unreachable behind one of these, or in the fields of a class
        let has_cause = [
            AstType::ReturnStatement,
            AstType::ThrowStatement,
            AstType::BreakStatement,
            AstType::ContinueStatement,
            AstType::WhileStatement,
            AstType::DoWhileStatement,
            AstType::ForStatement,
            AstType::Class,
        ]
        .into_iter()
        .any(|kind| ctx.nodes().contains(kind));
        if !has_cause {
            return;
        }
        let mut checker = Checker { ctx, range: None, constructors: vec![] };
        ctx.code_paths().tell(&mut checker);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUnreachable>();
}
