use rustc_hash::FxHashMap;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind, AstType,
    ast::{
        ArrowFunctionExpression, Class, Expression, Function, FunctionType, VariableDeclarationKind,
    },
};
use oxc_ast_visit::Visit;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};
use oxc_syntax::scope::ScopeFlags;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        estree_nodes::{is_expression, parent},
        scope_manager::{DefinitionKind, Identifier, Reference, Variable},
        variables::references,
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, JsonSchema, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct NoUnmodifiedLoopCondition {
    /// Whether each branch of `a ? b : c` counts on its own. Otherwise one changed name in it is
    /// enough.
    check_conditional_expressions: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports a name in the condition of a loop that nothing in the loop changes.
    ///
    /// ### Why is this bad?
    ///
    /// The condition gives the same result in every round, so the loop never ends or never starts.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// while (node) {
    ///   visit(node);
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// while (node) {
    ///   visit(node);
    ///   node = node.parent;
    /// }
    /// ```
    NoUnmodifiedLoopCondition,
    eslint,
    suspicious,
    config = NoUnmodifiedLoopCondition,
    version = "1.100.0",
    short_description = "Disallow unmodified loop conditions.",
);

/// A name in the condition of a loop.
struct Condition {
    /// The outermost operation in the condition that holds the name.
    group: Option<NodeId>,
    /// Range of the loop.
    range: Span,
    /// Range of the part of a `for` loop that runs once.
    init: Option<Span>,
}

impl Condition {
    /// Finds the loop that a name decides about. The original calls this `toLoopCondition`.
    fn of(
        identifier: &Identifier,
        check_conditional_expressions: bool,
        ctx: &LintContext,
    ) -> Option<Self> {
        let mut group = None;
        let mut child = identifier.node;
        loop {
            let node = parent(child, ctx);
            let (range, init, test) = match node.kind() {
                AstKind::WhileStatement(it) => (it.span, None, Some(&it.test)),
                AstKind::DoWhileStatement(it) => (it.span, None, Some(&it.test)),
                AstKind::ForStatement(it) => {
                    (it.span, it.init.as_ref().map(GetSpan::span), it.test.as_ref())
                }
                AstKind::BinaryExpression(_) | AstKind::PrivateInExpression(_) => {
                    group = Some(node.id());
                    child = node.id();
                    continue;
                }
                AstKind::ConditionalExpression(_) if !check_conditional_expressions => {
                    group = Some(node.id());
                    child = node.id();
                    continue;
                }
                kind if ends_search(kind) => return None,
                _ => {
                    child = node.id();
                    continue;
                }
            };
            let is_test = test.is_some_and(|test| is_expression(test, child));
            // An operation with a call or a property can change without a write. The outermost one
            // holds all the others.
            let is_dynamic = group.is_some_and(|group| is_dynamic(ctx.nodes().kind(group)));
            return (is_test && !is_dynamic).then_some(Self { group, range, init });
        }
    }

    fn is_in_loop(&self, reference: &Reference) -> bool {
        let span = reference.identifier.span;
        self.range.contains_inclusive(span)
            && !self.init.is_some_and(|init| init.contains_inclusive(span))
    }

    /// Whether a write runs in the loop, there or in a function that the loop mentions.
    fn is_modified_by(&self, modifier: &Reference, ctx: &LintContext) -> bool {
        if self.is_in_loop(modifier) {
            return true;
        }
        let function =
            ctx.nodes().ancestor_kinds(modifier.identifier.node).find_map(|kind| match kind {
                AstKind::Function(it) if it.r#type == FunctionType::FunctionDeclaration => Some(it),
                _ => None,
            });
        let Some(name) = function.and_then(|function| function.id.as_ref()) else { return false };
        let manager = ctx.scope_manager();
        manager.scopes[modifier.from]
            .upper
            .and_then(|scope| manager.variable_by_name(scope, name.name.as_str()))
            .is_some_and(|variable| {
                references(&manager.variables[variable], ctx)
                    .any(|reference| self.is_in_loop(reference))
            })
    }
}

/// `SENTINEL_PATTERN` of the original: a name inside of such a node decides about no loop around it.
fn ends_search(kind: AstKind) -> bool {
    matches!(
        kind,
        AstKind::CallExpression(_)
            | AstKind::StaticMemberExpression(_)
            | AstKind::ComputedMemberExpression(_)
            | AstKind::PrivateFieldExpression(_)
            | AstKind::NewExpression(_)
            | AstKind::YieldExpression(_)
            // The pattern has no `^`, so it finds this name too
            | AstKind::JSXMemberExpression(_)
            | AstKind::Function(_)
            | AstKind::ArrowFunctionExpression(_)
            | AstKind::Class(_)
            | AstKind::TSTypeParameterDeclaration(_)
            // The search ends there in any case
            | AstKind::Program(_)
    ) || kind.is_statement()
}

/// The original calls this `hasDynamicExpressions`.
fn is_dynamic(root: AstKind) -> bool {
    let mut finder = DynamicFinder { found: false };
    match root {
        AstKind::BinaryExpression(it) => finder.visit_binary_expression(it),
        AstKind::PrivateInExpression(it) => finder.visit_private_in_expression(it),
        AstKind::ConditionalExpression(it) => finder.visit_conditional_expression(it),
        _ => {}
    }
    finder.found
}

struct DynamicFinder {
    found: bool,
}

impl<'a> Visit<'a> for DynamicFinder {
    fn enter_node(&mut self, kind: AstKind<'a>) {
        self.found |= matches!(
            kind,
            AstKind::CallExpression(_)
                | AstKind::StaticMemberExpression(_)
                | AstKind::ComputedMemberExpression(_)
                | AstKind::PrivateFieldExpression(_)
                | AstKind::NewExpression(_)
                | AstKind::TaggedTemplateExpression(_)
                | AstKind::YieldExpression(_)
        );
    }

    fn visit_expression(&mut self, expression: &Expression<'a>) {
        if !self.found {
            oxc_ast_visit::walk::walk_expression(self, expression);
        }
    }

    // The original skips these three
    fn visit_function(&mut self, _: &Function<'a>, _: ScopeFlags) {}
    fn visit_arrow_function_expression(&mut self, _: &ArrowFunctionExpression<'a>) {}
    fn visit_class(&mut self, _: &Class<'a>) {}
}

/// Whether a write can change the variable later. The first value of a `let` or a parameter does not.
fn is_modifier(reference: &Reference, variable: &Variable, ctx: &LintContext) -> bool {
    if reference.is_init {
        let is_var = variable.defs.first().is_some_and(|definition| {
            definition.kind == DefinitionKind::Variable
                && matches!(ctx.nodes().parent_kind(definition.node), AstKind::VariableDeclaration(it)
                    if it.kind == VariableDeclarationKind::Var)
        });
        if !is_var {
            return false;
        }
    }
    reference.is_write
}

impl Rule for NoUnmodifiedLoopCondition {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::error::Error> {
        DefaultRuleConfig::<Self>::from_value(value).map(DefaultRuleConfig::into_inner)
    }

    fn run_once(&self, ctx: &LintContext) {
        let loops = [AstType::WhileStatement, AstType::DoWhileStatement, AstType::ForStatement];
        if !ctx.nodes().contains_any(&AstTypesBitset::from_types(&loops)) {
            return;
        }
        // Names of one operation, and whether the loop changes one of them
        let mut groups: FxHashMap<NodeId, (Vec<Identifier>, bool)> = FxHashMap::default();
        for variable in &ctx.scope_manager().variables {
            for reference in references(variable, ctx) {
                if reference.is_init {
                    continue;
                }
                let identifier = reference.identifier;
                let Some(condition) =
                    Condition::of(&identifier, self.check_conditional_expressions, ctx)
                else {
                    continue;
                };
                let is_modified = references(variable, ctx)
                    .filter(|reference| is_modifier(reference, variable, ctx))
                    .any(|modifier| condition.is_modified_by(modifier, ctx));
                match condition.group {
                    Some(group) => {
                        let (names, is_group_modified) = groups.entry(group).or_default();
                        names.push(identifier);
                        *is_group_modified |= is_modified;
                    }
                    None if !is_modified => report(&identifier, ctx),
                    None => {}
                }
            }
        }
        for (names, is_modified) in groups.into_values() {
            if !is_modified {
                for name in &names {
                    report(name, ctx);
                }
            }
        }
    }
}

fn report(identifier: &Identifier, ctx: &LintContext) {
    ctx.diagnostic(
        OxcDiagnostic::warn(format!("'{}' is not modified in this loop.", identifier.name))
            .with_label(identifier.span),
    );
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUnmodifiedLoopCondition>();
}
