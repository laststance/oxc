use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use oxc_ast::{AstKind, ast::Expression};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};
use oxc_type_aware::{
    ast::Kind as TsKind,
    checker::{Checker, ObjectFlags, Type, TypeFlags},
    core::P,
};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        ts_api_utils::{
            call_signatures, construct_signatures, get_well_known_symbol_property_of_type,
            type_constituents, union_constituents,
        },
        type_utils::{
            TypeOrValueSpecifier, is_builtin_symbol_like, is_promise_like, is_type_flag_set,
            type_matches_some_specifier,
        },
        typescript::{
            OperatorPrecedence, constrained_type_of, get_operator_precedence_for_node,
            unparenthesized,
        },
        typescript_wrapping_fixer::wrap_node,
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct NoMisusedSpread(Box<Config>);

#[derive(Debug, Default, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Config {
    /// Types that are fine to spread.
    allow: Vec<TypeOrValueSpecifier>,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `...` with a value where it gives something else than most people expect.
    ///
    /// ### Why is this bad?
    ///
    /// For example, `{ ...promise }` is an empty object, and `{ ...instance }` loses the methods of
    /// the class.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// declare const promise: Promise<{ name: string }>;
    /// const user = { ...promise };
    ///
    /// const letters = [...'text'];
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// declare const promise: Promise<{ name: string }>;
    /// const user = { ...(await promise) };
    /// ```
    NoMisusedSpread,
    typescript,
    correctness,
    suggestion,
    tokens,
    types,
    config = Config,
    version = "1.100.0",
    short_description =
        "Disallow using the spread operator when it might cause unexpected behavior.",
);

impl Rule for NoMisusedSpread {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::error::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn to_configuration(&self) -> Option<Result<serde_json::Value, serde_json::Error>> {
        Some(serde_json::to_value(&self.0))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            AstKind::JSXSpreadAttribute(it) => {
                self.check_object(node.id(), it.span, &it.argument, ctx);
            }
            AstKind::SpreadElement(it) => match ctx.nodes().parent_kind(node.id()) {
                AstKind::ObjectExpression(_) => {
                    self.check_object(node.id(), it.span, &it.argument, ctx);
                }
                AstKind::ArrayExpression(_) | AstKind::CallExpression(_) => {
                    let ty = constrained_type_of(ctx.types(), &it.argument);
                    if is_string(ty) && !self.is_allowed(ty, ctx) {
                        ctx.diagnostic(OxcDiagnostic::warn(STRING_MESSAGE).with_label(it.span));
                    }
                }
                _ => {}
            },
            _ => {}
        }
    }
}

const STRING_MESSAGE: &str = "Using the spread operator on a string can mishandle special characters, as can `.split(\"\")`.
- `...` produces Unicode code points, which will decompose complex emojis into individual emojis
- .split(\"\") produces UTF-16 code units, which breaks rich characters in many languages
Consider using `Intl.Segmenter` for locale-aware string decomposition.
Otherwise, if you don't need to preserve emojis or other non-Ascii characters, disable this lint rule on this line or configure the 'allow' rule option.";

impl NoMisusedSpread {
    fn is_allowed(&self, ty: P<Type>, ctx: &LintContext<'_>) -> bool {
        type_matches_some_specifier(ctx.types(), ty, &self.0.allow)
    }

    fn check_object<'a>(
        &self,
        node: NodeId,
        span: Span,
        argument: &'a Expression<'a>,
        ctx: &LintContext<'a>,
    ) {
        let types = ctx.types();
        let ty = constrained_type_of(types, argument);
        if self.is_allowed(ty, ctx) {
            return;
        }
        let argument = AstKind::from_expression(unparenthesized(argument));
        let program = types.program;
        let report = |message: &'static str| OxcDiagnostic::warn(message).with_label(span);
        let checker = &mut *types.checker();
        let message = if any_part(ty, &mut |part| is_promise_like(program, checker, part)) {
            let diagnostic = report(
                "Using the spread operator on Promise in an object can cause unexpected behavior. Did you forget to await the promise?",
            );
            let is_tight = get_operator_precedence_for_node(argument) > OperatorPrecedence::Unary;
            let argument = argument.span();
            ctx.diagnostic_with_suggestion(diagnostic, |fixer| {
                let fixer = fixer.for_multifix();
                let mut fix = fixer.new_fix_with_capacity(2);
                if is_tight {
                    fix.push(fixer.insert_text_before_range(argument, "await "));
                } else {
                    fix.push(fixer.insert_text_before_range(argument, "await ("));
                    fix.push(fixer.insert_text_after_range(argument, ")"));
                }
                fix.with_message("Add await operator.")
            });
            return;
        } else if any_part(ty, &mut |part| {
            !call_signatures(checker, part).is_empty()
                && checker.get_properties_of_type(part).is_empty()
        }) {
            "Using the spread operator on a function without additional properties can cause unexpected behavior. Did you forget to call the function?"
        } else if any_part(ty, &mut |part| {
            is_builtin_symbol_like(program, checker, part, &["Map", "ReadonlyMap", "WeakMap"])
        }) {
            let diagnostic = report(
                "Using the spread operator on a Map in an object will result in an empty object. Did you mean to use `Object.fromEntries(map)` instead?",
            );
            let is_iterable = union_constituents(&ty).iter().all(|part| {
                any_part(*part, &mut |part| {
                    is_builtin_symbol_like(program, checker, part, &["Map", "ReadonlyMap"])
                })
            });
            if !is_iterable {
                ctx.diagnostic(diagnostic);
                return;
            }
            // `{ ...map }` as a whole becomes the call
            let parent = ctx.nodes().parent_kind(node);
            let replaced = match parent {
                AstKind::ObjectExpression(it) if it.properties.len() == 1 => parent,
                _ => argument,
            };
            ctx.diagnostic_with_suggestion(diagnostic, |fixer| {
                let code = wrap_node(replaced, argument, ctx, |code| {
                    format!("Object.fromEntries({code})")
                });
                fixer
                    .replace(replaced.span(), code)
                    .with_message("Replace map spread in object with `Object.fromEntries()`")
            });
            return;
        } else if any_part(ty, &mut |part| checker.is_array_type(part) || part.is_tuple_type()) {
            "Using the spread operator on an array in an object will result in a list of indices."
        } else if !is_string(ty)
            && type_constituents(&ty).iter().any(|part| {
                get_well_known_symbol_property_of_type(checker, *part, "iterator").is_some()
            })
        {
            "Using the spread operator on an Iterable in an object can cause unexpected behavior."
        } else if any_part(ty, &mut |part| is_class_instance(checker, part)) {
            "Using the spread operator on class instances will lose their class prototype."
        } else if any_part(ty, &mut is_class) {
            "Using the spread operator on class declarations will spread only their static properties, and will lose their class prototype."
        } else {
            return;
        };
        ctx.diagnostic(report(message));
    }
}

/// Whether a part of a union or an intersection matches, at any depth.
fn any_part(ty: P<Type>, matches: &mut dyn FnMut(P<Type>) -> bool) -> bool {
    if ty.is_union() || ty.is_intersection() {
        return ty.types().iter().any(|part| any_part(*part, matches));
    }
    matches(ty)
}

fn is_string(ty: P<Type>) -> bool {
    any_part(ty, &mut |part| is_type_flag_set(part, TypeFlags::StringLike))
}

fn is_class_instance(checker: &mut Checker, ty: P<Type>) -> bool {
    // A type with a constructor is the class itself
    if !construct_signatures(checker, ty).is_empty() {
        return false;
    }
    let Some(symbol) = ty.symbol() else { return false };
    symbol.declarations().iter().any(|declaration| {
        checker
            .get_type_of_symbol_at_location(symbol, Some(*declaration))
            .is_some_and(|ty| !construct_signatures(checker, ty).is_empty())
    })
}

fn is_class(ty: P<Type>) -> bool {
    ty.object_flags().intersects(ObjectFlags::InstantiationExpressionType)
        && ty.flags().intersects(TypeFlags::Object)
        || ty.symbol().and_then(|symbol| symbol.value_declaration()).is_some_and(|declaration| {
            matches!(declaration.kind(), TsKind::ClassDeclaration | TsKind::ClassExpression)
        })
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoMisusedSpread>();
}
