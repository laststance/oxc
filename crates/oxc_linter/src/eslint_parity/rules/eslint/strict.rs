use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::ast::{
    ArrowFunctionBody, ArrowFunctionExpression, BindingPattern, ClassBody, Directive, Expression,
    FormalParameters, Function, FunctionBody, Program, Statement,
};
use oxc_ast_visit::{Visit, walk};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};
use oxc_syntax::scope::ScopeFlags;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        ast_utils::get_function_name_with_kind,
        estree_nodes::{is_function, is_module},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct Strict(Mode);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Mode {
    /// `global` for CommonJS files, and `function` for scripts.
    #[default]
    Safe,
    /// Require one directive at the top of the file.
    Global,
    /// Require one directive in every function at the top level.
    Function,
    /// Disallow every directive.
    Never,
}

const MULTIPLE: &str = "Multiple 'use strict' directives.";

/// Finds the statements at the start that ESLint takes for directives. It also accepts
/// `("use strict")`, which JavaScript does not.
fn use_strict_directives(directives: &[Directive], statements: &[Statement]) -> Vec<Span> {
    let is_use_strict = |directive: &&Directive| directive.expression.value == "use strict";
    let mut found: Vec<Span> =
        directives.iter().take_while(is_use_strict).map(|directive| directive.span).collect();
    if found.len() == directives.len() {
        found.extend(statements.iter().map_while(|statement| match statement {
            Statement::ExpressionStatement(statement) => {
                match statement.expression.without_parentheses() {
                    Expression::StringLiteral(literal) if literal.value == "use strict" => {
                        Some(statement.span)
                    }
                    _ => None,
                }
            }
            _ => None,
        }));
    }
    found
}

fn is_simple_parameter_list(params: &FormalParameters) -> bool {
    params.rest.is_none()
        && params.items.iter().all(|param| {
            param.initializer.is_none()
                && !param.has_modifier()
                && matches!(param.pattern, BindingPattern::BindingIdentifier(_))
        })
}

struct Checker<'c, 'a> {
    ctx: &'c LintContext<'a>,
    /// Message for each directive outside of `function` mode, and whether a fix removes it.
    message: Option<(&'static str, bool)>,
    /// Whether each function around the current node is strict.
    functions: Vec<bool>,
    class_depth: usize,
}

impl<'a> Checker<'_, 'a> {
    fn report(&self, span: Span, message: &'static str, fix: bool) {
        let diagnostic = OxcDiagnostic::warn(message).with_label(span);
        if fix {
            self.ctx.diagnostic_with_fix(diagnostic, |fixer| fixer.delete_range(span));
        } else {
            self.ctx.diagnostic(diagnostic);
        }
    }

    fn report_all(&self, directives: &[Span], message: &'static str, fix: bool) {
        for directive in directives {
            self.report(*directive, message, fix);
        }
    }

    /// @returns Whether the function is strict.
    fn check_function(
        &self,
        node: NodeId,
        params: &FormalParameters,
        body: Option<&FunctionBody>,
    ) -> bool {
        let directives = body.map_or_else(Vec::new, |body| {
            use_strict_directives(&body.directives, &body.statements)
        });
        let is_simple = is_simple_parameter_list(params);
        let is_parent_strict = self.functions.last() == Some(&true);
        let Some((first, others)) = directives.split_first() else {
            // Only `function` mode asks for a directive, and only outside of functions and classes
            if self.message.is_none() && self.functions.is_empty() && self.class_depth == 0 {
                let node = self.ctx.nodes().get_node(node);
                let message = if is_simple {
                    "Use the function form of 'use strict'.".to_string()
                } else {
                    format!(
                        "Wrap {} in a function with 'use strict' directive.",
                        get_function_name_with_kind(node, self.ctx)
                    )
                };
                self.ctx.diagnostic(OxcDiagnostic::warn(message).with_label(node.span()));
            }
            return is_parent_strict;
        };
        match self.message {
            _ if !is_simple => self.report(
                *first,
                "'use strict' directive inside a function with non-simple parameter list throws a syntax error since ES2016.",
                false,
            ),
            Some((message, fix)) => {
                self.report_all(&directives, message, fix);
                return true;
            }
            None if is_parent_strict => {
                self.report(*first, "Unnecessary 'use strict' directive.", true);
            }
            None if self.class_depth > 0 => {
                self.report(*first, "'use strict' is unnecessary inside of classes.", true);
            }
            None => {}
        }
        self.report_all(others, MULTIPLE, true);
        true
    }
}

impl<'a> Visit<'a> for Checker<'_, 'a> {
    fn visit_function(&mut self, function: &Function<'a>, flags: ScopeFlags) {
        let node = function.node_id();
        if !is_function(self.ctx.nodes().kind(node)) {
            walk::walk_function(self, function, flags);
            return;
        }
        let is_strict = self.check_function(node, &function.params, function.body.as_deref());
        self.functions.push(is_strict);
        walk::walk_function(self, function, flags);
        self.functions.pop();
    }

    fn visit_arrow_function_expression(&mut self, arrow: &ArrowFunctionExpression<'a>) {
        let body = match &arrow.body {
            ArrowFunctionBody::FunctionBody(body) => Some(&**body),
            _ => None,
        };
        let is_strict = self.check_function(arrow.node_id(), &arrow.params, body);
        self.functions.push(is_strict);
        walk::walk_arrow_function_expression(self, arrow);
        self.functions.pop();
    }

    fn visit_class_body(&mut self, body: &ClassBody<'a>) {
        self.class_depth += 1;
        walk::walk_class_body(self, body);
        self.class_depth -= 1;
    }
}

fn first_to_last(program: &Program) -> Option<Span> {
    let spans = || {
        program
            .directives
            .iter()
            .map(|directive| directive.span)
            .chain(program.body.iter().map(GetSpan::span))
    };
    Some(Span::new(spans().next()?.start, spans().last()?.end))
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires `"use strict"` in one place, or disallows it.
    ///
    /// ### Why is this bad?
    ///
    /// Strict mode turns some silent mistakes into errors. ES modules and classes always use it, so
    /// a directive there does nothing.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// /* "strict": ["error", "function"] */
    /// function foo() {}
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// /* "strict": ["error", "function"] */
    /// function foo() {
    ///   "use strict";
    /// }
    /// ```
    Strict,
    eslint,
    style,
    fix = fix,
    config = Mode,
    version = "1.100.0",
    short_description = "Require or disallow strict mode directives.",
);

impl Rule for Strict {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Mode>>(value).map(|mode| Self(mode.into_inner()))
    }

    fn run_once(&self, ctx: &LintContext) {
        let program = ctx.nodes().program();
        let directives = use_strict_directives(&program.directives, &program.body);
        let is_commonjs = ctx.source_type().is_commonjs();
        // The message for a directive, and whether a fix removes it
        let message = match self.0 {
            _ if is_module(ctx) => {
                Some(("'use strict' is unnecessary inside of modules.", true))
            }
            Mode::Never => Some(("Strict mode is not permitted.", false)),
            Mode::Global => Some(("Use the global form of 'use strict'.", false)),
            Mode::Safe if is_commonjs => Some(("Use the global form of 'use strict'.", false)),
            Mode::Safe | Mode::Function => None,
        };
        let mut checker = Checker { ctx, message, functions: vec![], class_depth: 0 };

        let is_global =
            !is_module(ctx) && (self.0 == Mode::Global || (self.0 == Mode::Safe && is_commonjs));
        if is_global {
            if directives.is_empty()
                && let Some(span) = first_to_last(program)
            {
                checker.report(span, "Use the global form of 'use strict'.", false);
            }
            checker.report_all(directives.get(1..).unwrap_or_default(), MULTIPLE, true);
        } else {
            let (message, fix) = message.unwrap_or(("Use the function form of 'use strict'.", false));
            checker.report_all(&directives, message, fix);
        }
        checker.visit_program(program);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<Strict>();
}
