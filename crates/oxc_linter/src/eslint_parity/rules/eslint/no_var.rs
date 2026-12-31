use oxc_ast::{
    AstKind,
    ast::{VariableDeclaration, VariableDeclarator},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        estree_nodes::{default_value, is_expression, is_function, parent},
        scope_manager::{Reference, ScopeIndex, ScopeKind, ScopeManager, Variable},
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoVar;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires `let` or `const` instead of `var`.
    ///
    /// ### Why is this bad?
    ///
    /// A `var` belongs to the whole function, not to the block around it. That makes it easy to
    /// overwrite a variable by mistake.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// var count = 0;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// let count = 0;
    /// const limit = 10;
    /// ```
    NoVar,
    eslint,
    restriction,
    fix = fix,
    version = "1.100.0",
    short_description = "Require `let` or `const` instead of `var`.",
);

fn is_loop(kind: AstKind) -> bool {
    matches!(
        kind,
        AstKind::ForStatement(_)
            | AstKind::ForInStatement(_)
            | AstKind::ForOfStatement(_)
            | AstKind::WhileStatement(_)
            | AstKind::DoWhileStatement(_)
    )
}

/// Decides whether `let` can take the place of one `var`.
struct Check<'c, 'a> {
    ctx: &'c LintContext<'a>,
    scopes: &'c ScopeManager<'a>,
    node: &'c AstNode<'a>,
    declaration: &'a VariableDeclaration<'a>,
}

impl<'c, 'a> Check<'c, 'a> {
    fn references<'v>(
        &self,
        variable: &'v Variable<'a>,
    ) -> impl Iterator<Item = &'c Reference<'a>> + use<'v, 'c, 'a> {
        let scopes = self.scopes;
        variable.references.iter().map(|reference| &scopes.references[*reference])
    }

    /// Closest function around a scope, or the global scope.
    fn enclosing_function(&self, scope: ScopeIndex) -> ScopeIndex {
        let mut scope = scope;
        while !matches!(self.scopes.scopes[scope].kind, ScopeKind::Function | ScopeKind::Global) {
            let Some(upper) = self.scopes.scopes[scope].upper else { break };
            scope = upper;
        }
        scope
    }

    fn is_referenced_in_closure(&self, variable: &Variable<'a>) -> bool {
        let function = self.enclosing_function(variable.scope);
        self.references(variable)
            .any(|reference| self.enclosing_function(reference.from) != function)
    }

    /// Range of the block or statement that a `let` in this place would belong to.
    fn block(&self) -> Option<Span> {
        self.ctx
            .nodes()
            .ancestor_kinds(self.node.id())
            .find(|kind| {
                matches!(
                    kind,
                    AstKind::Program(_)
                        | AstKind::BlockStatement(_)
                        | AstKind::FunctionBody(_)
                        | AstKind::SwitchStatement(_)
                        | AstKind::ForStatement(_)
                        | AstKind::ForInStatement(_)
                        | AstKind::ForOfStatement(_)
                )
            })
            .map(|kind| kind.span())
    }

    /// Whether the first value reads the variable itself, as in `var a = a`.
    fn has_self_reference(&self, declarator: &'a VariableDeclarator<'a>) -> bool {
        let Some(init) = &declarator.init else { return false };
        let init = init.without_parentheses();
        let is_function_value = is_function(AstKind::from_expression(init));
        self.scopes.declared_variables(declarator.node_id.get()).iter().any(|variable| {
            let variable = &self.scopes.variables[*variable];
            let Some(id) = variable.identifiers.first() else { return false };
            let default = default_value(self.ctx.nodes().parent_kind(id.node))
                .map(|value| value.without_parentheses().span());
            self.references(variable).any(|reference| {
                let span = reference.identifier.span;
                !reference.is_init
                    && (span.start < id.span.start
                        || default.is_some_and(|default| default.contains_inclusive(span))
                        || (!is_function_value && init.span().contains_inclusive(span)))
            })
        })
    }

    /// Whether a function that uses the variable is called before the declaration.
    fn has_early_call(&self, variable: &Variable<'a>, declared_at: u32) -> bool {
        let scopes = &self.scopes.scopes;
        self.references(variable)
            .filter(|reference| {
                !reference.is_init && reference.identifier.span.start >= declared_at
            })
            .any(|reference| {
                let mut scope = scopes[reference.from].variable_scope;
                while scope != variable.scope {
                    let Some(upper) = scopes[scope].upper else { return false };
                    if let AstKind::Function(function) = self.ctx.nodes().kind(scopes[scope].block)
                        && function.is_function_declaration()
                        && let Some(id) = &function.id
                        && let Some(function) = self.scopes.variable_in(upper, &id.name)
                        && self.is_called_before(&self.scopes.variables[function], declared_at)
                    {
                        return true;
                    }
                    scope = scopes[upper].variable_scope;
                }
                false
            })
    }

    fn is_called_before(&self, function: &Variable<'a>, position: u32) -> bool {
        self.references(function).any(|reference| {
            let node: NodeId = reference.identifier.node;
            reference.identifier.span.start < position
                && matches!(
                    parent(node, self.ctx).kind(),
                    AstKind::CallExpression(call) if is_expression(&call.callee, node)
                )
        })
    }

    fn can_fix(&self) -> bool {
        let Self { ctx, scopes, node, declaration } = self;
        let around = ctx.nodes().parent_kind(node.id());
        if matches!(around, AstKind::SwitchCase(_))
            || declaration.declarations.iter().any(|declarator| self.has_self_reference(declarator))
        {
            return false;
        }
        let block = self.block();
        let own_scope = scopes.scope_of(node.id(), ctx);
        let is_in_loop = ctx
            .nodes()
            .ancestor_kinds(node.id())
            .take_while(|kind| !is_function(*kind))
            .any(is_loop);
        for index in scopes.declared_variables(node.id()) {
            let variable = &scopes.variables[*index];
            let Some(first) = variable.defs.first() else { return false };
            let declared_at = ctx.nodes().get_node(first.node).span().start;
            let is_unsafe = scopes.scopes[variable.scope].kind == ScopeKind::Global
                || variable.defs.len() >= 2
                || variable.name == "let"
                || self.references(variable).any(|reference| {
                    let span = reference.identifier.span;
                    block.is_none_or(|block| !block.contains_inclusive(span))
                        || (!reference.is_init && span.start < declared_at)
                })
                || self.has_early_call(variable, declared_at)
                // A `catch` parameter with the same name is closer
                || scopes.variable_by_name(own_scope, variable.name) != Some(*index)
                || (is_in_loop && self.is_referenced_in_closure(variable));
            if is_unsafe {
                return false;
            }
        }
        let is_loop_variable = match around {
            AstKind::ForInStatement(statement) => statement.left.span() == declaration.span,
            AstKind::ForOfStatement(statement) => statement.left.span() == declaration.span,
            _ => false,
        };
        if is_loop_variable {
            return true;
        }
        // Each round of a loop would start with a new `undefined`
        if is_in_loop && declaration.declarations.iter().any(|declarator| declarator.init.is_none())
        {
            return false;
        }
        match around {
            AstKind::ForStatement(statement) => {
                statement.init.as_ref().is_some_and(|init| init.span() == declaration.span)
            }
            // `if (a) var b = 1;` has no block for a `let`
            kind => matches!(
                kind,
                AstKind::Program(_)
                    | AstKind::BlockStatement(_)
                    | AstKind::FunctionBody(_)
                    | AstKind::StaticBlock(_)
                    | AstKind::TSModuleBlock(_)
            ),
        }
    }
}

impl Rule for NoVar {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::VariableDeclaration(declaration) = node.kind() else { return };
        if !declaration.kind.is_var() {
            return;
        }
        // `declare global { var a: string }` has no other way
        let mut around = ctx.nodes().ancestor_kinds(node.id());
        if matches!(around.next(), Some(AstKind::TSModuleBlock(_)))
            && matches!(around.next(), Some(AstKind::TSGlobalDeclaration(_)))
        {
            return;
        }
        let diagnostic = OxcDiagnostic::warn("Unexpected var, use let or const instead.")
            .with_label(declaration.span);
        let check = Check { ctx, scopes: ctx.scope_manager(), node, declaration };
        if !check.can_fix() {
            ctx.diagnostic(diagnostic);
            return;
        }
        let text = ctx.source_range(declaration.span);
        // Only `declare` can come before the keyword
        let at = if declaration.declare { text.find("var").unwrap_or(0) } else { 0 };
        ctx.diagnostic_with_fix(diagnostic, |fixer| {
            fixer.replace(declaration.span, format!("{}let{}", &text[..at], &text[at + 3..]))
        });
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoVar>();
}
