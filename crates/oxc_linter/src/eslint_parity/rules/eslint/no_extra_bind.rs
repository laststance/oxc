use oxc_ast::{
    AstKind,
    ast::{Expression, Function, JSXElementName, PropertyDefinition, StaticBlock, ThisExpression},
};
use oxc_ast_visit::{Visit, walk};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Kind;
use oxc_semantic::ScopeFlags;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{estree_nodes::parent, js_text::js_text},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoExtraBind;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `.bind()` on a function that never reads `this`.
    ///
    /// ### Why is this bad?
    ///
    /// The call makes a new function that does the same as the old one.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// const x = function () { return 1; }.bind(bar);
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const x = function () { return this.a; }.bind(bar);
    /// ```
    NoExtraBind,
    eslint,
    suspicious,
    tokens,
    fix,
    version = "1.100.0",
    short_description = "Disallow unnecessary calls to `.bind()`.",
);

impl Rule for NoExtraBind {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let function = match node.kind() {
            AstKind::ArrowFunctionExpression(_) => None,
            AstKind::Function(function) => Some(function),
            _ => return,
        };
        let Some((member, property, call)) = bind_call(node, ctx) else { return };
        // An arrow function has no `this` of its own, so it never needs a binding
        if let Some(function) = function {
            let mut finder = ThisFinder { found: false };
            finder.visit_formal_parameters(&function.params);
            if let Some(body) = &function.body {
                finder.visit_function_body(body);
            }
            if finder.found {
                return;
            }
        }
        report(member, property, call, ctx);
    }
}

/// Finds a `this` that belongs to the function it starts in.
struct ThisFinder {
    found: bool,
}

impl<'a> Visit<'a> for ThisFinder {
    fn visit_this_expression(&mut self, _: &ThisExpression) {
        self.found = true;
    }

    fn visit_function(&mut self, function: &Function<'a>, flags: ScopeFlags) {
        // Only a function without a body has no `this` of its own
        if function.body.is_none() {
            walk::walk_function(self, function, flags);
        }
    }

    fn visit_property_definition(&mut self, property: &PropertyDefinition<'a>) {
        // The key runs outside of the field, the value does not
        self.visit_decorators(&property.decorators);
        self.visit_property_key(&property.key);
        if let Some(annotation) = &property.type_annotation {
            self.visit_ts_type_annotation(annotation);
        }
    }

    fn visit_static_block(&mut self, _: &StaticBlock<'a>) {}

    // `<this.Foo />` names a component, ESTree has no `ThisExpression` there
    fn visit_jsx_element_name(&mut self, _: &JSXElementName<'a>) {}
}

/// The member, the span of its property, and the call, if `node` is bound right away.
fn bind_call<'c, 'a>(
    node: &AstNode<'a>,
    ctx: &'c LintContext<'a>,
) -> Option<(&'c AstNode<'a>, Span, &'c AstNode<'a>)> {
    let member = parent(node.id(), ctx);
    let (name, property) = match member.kind() {
        AstKind::StaticMemberExpression(member) => {
            (Some(member.property.name.to_string()), member.property.span)
        }
        AstKind::ComputedMemberExpression(member) => {
            let property = member.expression.without_parentheses();
            let name = match property {
                Expression::StringLiteral(literal) => Some(js_text(literal.value).into_owned()),
                Expression::TemplateLiteral(literal) => {
                    literal.single_quasi().map(|quasi| js_text(quasi).into_owned())
                }
                _ => None,
            };
            (name, property.span())
        }
        _ => return None,
    };
    if name.as_deref() != Some("bind") {
        return None;
    }
    let mut callee = member;
    let around = parent(callee.id(), ctx);
    if matches!(around.kind(), AstKind::ChainExpression(_)) {
        callee = around;
    }
    let call = parent(callee.id(), ctx);
    let AstKind::CallExpression(expression) = call.kind() else { return None };
    let is_callee = expression.callee.without_parentheses().node_id() == callee.id();
    let has_one_argument = expression.arguments.len() == 1 && !expression.arguments[0].is_spread();
    (is_callee && has_one_argument).then_some((member, property, call))
}

fn report(member: &AstNode, property: Span, call: &AstNode, ctx: &LintContext) {
    let diagnostic =
        OxcDiagnostic::warn("The function binding is unnecessary.").with_label(property);
    match fix(member, call, ctx) {
        Some((from_name, arguments)) => ctx.diagnostic_with_fix(diagnostic, |fixer| {
            let fixer = fixer.for_multifix();
            let mut fix = fixer.new_fix_with_capacity(2);
            fix.push(fixer.delete_range(from_name));
            fix.push(fixer.delete_range(arguments));
            fix.with_message("Remove the `.bind()` call.")
        }),
        None => ctx.diagnostic(diagnostic),
    }
}

/// The two ranges to delete: `.bind`, and the argument with its parentheses. Parentheses around the
/// function or the member stay.
fn fix(member: &AstNode, call: &AstNode, ctx: &LintContext) -> Option<(Span, Span)> {
    let AstKind::CallExpression(expression) = call.kind() else { return None };
    // Dropping anything else could drop a side effect
    if !matches!(
        expression.arguments.first()?.as_expression()?.without_parentheses(),
        Expression::BooleanLiteral(_)
            | Expression::NullLiteral(_)
            | Expression::NumericLiteral(_)
            | Expression::BigIntLiteral(_)
            | Expression::RegExpLiteral(_)
            | Expression::StringLiteral(_)
            | Expression::Identifier(_)
            | Expression::ThisExpression(_)
            | Expression::FunctionExpression(_)
    ) {
        return None;
    }
    let object = member.kind().as_member_expression_kind()?.object().without_parentheses().span();
    let source_code = ctx.source_code();
    let after =
        |offset: u32| source_code.find_token_after(offset, |token| token.kind() != Kind::RParen);
    let from_name = after(object.end)?.start();
    let arguments = after(member.span().end)?.start();
    let name_end = source_code.last_token(member.span())?.end();
    let call_end = source_code.last_token(call.span())?.end();
    if source_code.comments_exist_between(from_name, call_end) {
        return None;
    }
    Some((Span::new(from_name, name_end), Span::new(arguments, call_end)))
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoExtraBind>();
}
