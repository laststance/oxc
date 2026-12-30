use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{AstKind, ast::*};
use oxc_ast_visit::Visit;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Kind;
use oxc_span::{GetSpan, Span};
use oxc_syntax::scope::ScopeFlags;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{eslint_blocks::is_parenthesised, estree_nodes::parent},
    fixer::{RuleFix, RuleFixer},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct PreferArrowCallback(Config);

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Config {
    /// Leave functions with a name alone.
    allow_named_functions: bool,
    /// Leave functions that use `this` alone, unless they are bound to it.
    allow_unbound_this: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self { allow_named_functions: false, allow_unbound_this: true }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires arrow functions for callbacks.
    ///
    /// ### Why is this bad?
    ///
    /// An arrow function is shorter and keeps the `this` of the code around it, so it needs no
    /// `.bind(this)`.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// foo(function (a) { return a; });
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// foo(a => a);
    /// ```
    PreferArrowCallback,
    eslint,
    style,
    tokens,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Require using arrow functions for callbacks.",
);

/// What a function uses that an arrow function would not have on its own.
#[derive(Default)]
struct Uses {
    this: bool,
    super_: bool,
    new_target: bool,
}

impl<'a> Visit<'a> for Uses {
    fn visit_this_expression(&mut self, _this: &ThisExpression) {
        self.this = true;
    }

    fn visit_super(&mut self, _super: &Super) {
        self.super_ = true;
    }

    fn visit_new_target(&mut self, _new_target: &NewTarget) {
        self.new_target = true;
    }

    fn visit_function(&mut self, _function: &Function<'a>, _flags: ScopeFlags) {}

    // ESLint reads `<this.Foo />` as names only
    fn visit_jsx_element_name(&mut self, _name: &JSXElementName<'a>) {}
}

/// How a function is handed on.
struct Callback {
    /// Set if `.bind(this)` comes right after the function.
    is_lexical_this: bool,
}

/// Whether the function is an argument of a call, also behind `||`, `?:` and `.bind()`.
fn callback_of(node: &AstNode, ctx: &LintContext) -> Option<Callback> {
    let mut current = node.span();
    let mut around = parent(node.id(), ctx);
    let mut is_bound = None;
    loop {
        let is_current =
            |expression: &Expression| expression.without_parentheses().span() == current;
        match around.kind() {
            AstKind::LogicalExpression(_) | AstKind::ChainExpression(_) => {}
            AstKind::ConditionalExpression(conditional) => {
                if is_current(&conditional.test) {
                    return None;
                }
            }
            // The original also takes `fn[bind]`
            AstKind::StaticMemberExpression(_) | AstKind::ComputedMemberExpression(_) => {
                let (object, name) = match around.kind() {
                    AstKind::StaticMemberExpression(member) => {
                        (&member.object, Some(member.property.name.as_str()))
                    }
                    AstKind::ComputedMemberExpression(member) => (
                        &member.object,
                        match member.expression.without_parentheses() {
                            Expression::Identifier(id) => Some(id.name.as_str()),
                            _ => None,
                        },
                    ),
                    _ => return None,
                };
                if !is_current(object) || name != Some("bind") {
                    return None;
                }
                let mut callee = around;
                if matches!(parent(callee.id(), ctx).kind(), AstKind::ChainExpression(_)) {
                    callee = parent(callee.id(), ctx);
                }
                let call = parent(callee.id(), ctx);
                let AstKind::CallExpression(expression) = call.kind() else { return None };
                if expression.callee.without_parentheses().span() != callee.span() {
                    return None;
                }
                // Only the first `.bind()` says what `this` is
                is_bound.get_or_insert_with(|| {
                    matches!(
                        expression.arguments.as_slice(),
                        [argument] if matches!(
                            argument.as_expression().map(Expression::without_parentheses),
                            Some(Expression::ThisExpression(_))
                        )
                    )
                });
                around = call;
            }
            AstKind::CallExpression(call) => {
                return (!is_current(&call.callee))
                    .then(|| Callback { is_lexical_this: is_bound.unwrap_or(false) });
            }
            AstKind::NewExpression(new) => {
                return (!is_current(&new.callee))
                    .then(|| Callback { is_lexical_this: is_bound.unwrap_or(false) });
            }
            _ => return None,
        }
        current = around.span();
        around = parent(around.id(), ctx);
    }
}

/// Whether the variable of this name in the scope of the node is used.
fn is_used(node: &AstNode, name: &str, ctx: &LintContext) -> bool {
    let scopes = ctx.scope_manager();
    let Some(scope) = scopes.acquire(node.id()) else { return false };
    scopes
        .variable_in(scope, name)
        .is_some_and(|variable| !scopes.variables[variable].references.is_empty())
}

/// Whether the function reads the `arguments` that every function has.
fn uses_arguments(node: &AstNode, ctx: &LintContext) -> bool {
    let scopes = ctx.scope_manager();
    let scope = scopes.scope_of(node.id(), ctx);
    scopes.variable_in(scope, "arguments").is_some_and(|variable| {
        let variable = &scopes.variables[variable];
        variable.identifiers.is_empty() && !variable.references.is_empty()
    })
}

/// Whether plain parameters repeat a name, which an arrow function cannot do.
fn has_duplicate_parameters(function: &Function) -> bool {
    if function.params.rest.is_some() {
        return false;
    }
    let mut names = Vec::with_capacity(function.params.items.len());
    for parameter in &function.params.items {
        let BindingPattern::BindingIdentifier(id) = &parameter.pattern else { return false };
        if parameter.initializer.is_some() {
            return false;
        }
        names.push(id.name.as_str());
    }
    let count = names.len();
    names.sort_unstable();
    names.dedup();
    names.len() != count
}

/// Rewrites the function as an arrow function, and takes `.bind(this)` away.
fn arrow_fix(
    node: &AstNode,
    function: &Function,
    callback: &Callback,
    ctx: &LintContext,
) -> Option<RuleFix> {
    let source_code = ctx.source_code();
    let span = function.span;
    let body = function.body.as_ref()?;
    let tokens = source_code.tokens_in(span);
    let keyword = tokens.get(usize::from(function.r#async))?;
    let parameters = match &function.type_parameters {
        Some(types) => source_code.first_token(types.span)?,
        None => source_code.token_after_of(keyword.end(), Kind::LParen)?,
    };
    if function.r#async
        && source_code.line_of(keyword.end()) < source_code.line_of(parameters.start())
    {
        return None;
    }

    let fixer = RuleFixer::new(crate::fixer::FixKind::SafeFix, ctx);
    let mut fix = fixer.new_fix_with_capacity(6);
    let around = parent(node.id(), ctx);
    // The node that the arrow function takes the place of
    let mut replaced = node;
    if callback.is_lexical_this {
        let object = match around.kind() {
            AstKind::StaticMemberExpression(member) => member.object.span(),
            AstKind::ComputedMemberExpression(member) => member.object.span(),
            _ => return None,
        };
        let call = parent(around.id(), ctx);
        let first =
            source_code.find_token_after(object.end, |token| token.kind() != Kind::RParen)?;
        let last = source_code.last_token(call.span())?;
        // `(function () {}.bind)(this)` keeps its `)`
        if is_parenthesised(&source_code, around.span())
            || source_code.comments_exist_between(first.end(), last.start())
        {
            return None;
        }
        fix.push(fixer.delete_range(Span::new(first.start(), last.end())));
        replaced = call;
    }

    let before_body = source_code.token_before(body.span.start)?;
    if source_code.comments_exist_between(keyword.end(), parameters.start()) {
        // Only the keyword and the name go, so that the comments stay
        fix.push(fixer.delete_range(keyword.span()));
        if let Some(id) = &function.id {
            fix.push(fixer.delete_range(id.span));
        }
    } else {
        fix.push(fixer.delete_range(Span::new(keyword.start(), parameters.start())));
    }

    // In a `.tsx` file `<T>` would be a JSX tag. The original asks the parser options, which have
    // JSX for a TypeScript file only if it ends in `.tsx`.
    if ctx.file_extension().is_some_and(|extension| extension == "tsx")
        && let Some(types) = &function.type_parameters
        && let [parameter] = types.params.as_slice()
        && parameter.constraint.is_none()
        && parameter.default.is_none()
        && source_code
            .token_before(source_code.last_token(types.span)?.start())
            .is_some_and(|token| token.kind() != Kind::Comma)
    {
        fix.push(fixer.insert_text_after_range(parameter.span, ","));
    }
    fix.push(fixer.insert_text_after_range(before_body.span(), " =>"));

    if matches!(parent(replaced.id(), ctx).kind(), AstKind::ChainExpression(_)) {
        replaced = parent(replaced.id(), ctx);
    }
    // `a || () => {}` does not parse
    if !matches!(
        parent(replaced.id(), ctx).kind(),
        AstKind::CallExpression(_) | AstKind::ConditionalExpression(_)
    ) && !is_parenthesised(&source_code, replaced.span())
        && !is_parenthesised(&source_code, span)
    {
        fix.push(fixer.insert_text_before_range(replaced.span(), "("));
        fix.push(fixer.insert_text_after_range(replaced.span(), ")"));
    }
    Some(fix.with_message("Use an arrow function."))
}

impl Rule for PreferArrowCallback {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::Function(function) = node.kind() else { return };
        if function.r#type != FunctionType::FunctionExpression
            || function.generator
            || (self.0.allow_named_functions && function.id.is_some())
        {
            return;
        }
        // Only a callback can be reported, which the syntax alone tells
        let Some(callback) = callback_of(node, ctx) else { return };
        let mut uses = Uses::default();
        uses.visit_formal_parameters(&function.params);
        if let Some(body) = &function.body {
            uses.visit_function_body(body);
        }
        if uses.super_
            || uses.new_target
            || (self.0.allow_unbound_this && uses.this && !callback.is_lexical_this)
        {
            return;
        }
        // A function that calls itself by name needs the name
        if function.id.as_ref().is_some_and(|id| is_used(node, &id.name, ctx))
            || uses_arguments(node, ctx)
        {
            return;
        }
        let diagnostic =
            OxcDiagnostic::warn("Unexpected function expression.").with_label(function.span);
        let can_fix = (callback.is_lexical_this || !uses.this)
            && !has_duplicate_parameters(function)
            && function.this_param.is_none();
        match can_fix.then(|| arrow_fix(node, function, &callback, ctx)).flatten() {
            Some(fix) => ctx.diagnostic_with_fix(diagnostic, |_| fix),
            None => ctx.diagnostic(diagnostic),
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<PreferArrowCallback>();
}
