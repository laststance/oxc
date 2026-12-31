use rustc_hash::FxHashMap;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use oxc_ast::{AstKind, ast::*};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        ts_api_utils::is_intrinsic_error_type,
        type_utils::is_type_any_type,
        typescript::{any_this_type, unparenthesized},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct NoUnsafeMemberAccess(Config);

#[derive(Debug, Default, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Config {
    /// Whether `?.` on a value of type `any` is fine.
    pub allow_optional_chaining: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows reading a property of a value that has the type `any`. It also reports a computed
    /// property whose name has the type `any`.
    ///
    /// ### Why is this bad?
    ///
    /// TypeScript cannot tell whether the property exists. The result is `any` again, so the missing
    /// check spreads through the code.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// declare const anyVar: any;
    /// anyVar.a.b;
    /// anyVar['a'];
    ///
    /// declare const list: string[];
    /// list[anyVar];
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// declare const value: { a: { b: string } };
    /// value.a.b;
    ///
    /// declare const list: string[];
    /// list[1];
    /// ```
    NoUnsafeMemberAccess,
    typescript,
    pedantic,
    types,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow member access on a value with type `any`.",
);

const FIX_THIS: &str = "\nYou can try to fix this by turning on the `noImplicitThis` compiler option, or adding a `this` parameter to the function.";

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Unsafe,
    Safe,
    Chained,
}

impl Rule for NoUnsafeMemberAccess {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::error::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn to_configuration(&self) -> Option<Result<serde_json::Value, serde_json::Error>> {
        Some(serde_json::to_value(&self.0))
    }

    fn run_once(&self, ctx: &LintContext<'_>) {
        let mut check = Check {
            allows_chaining: self.0.allow_optional_chaining,
            states: FxHashMap::default(),
            ctx,
        };
        for node in ctx.nodes() {
            match node.kind() {
                AstKind::ComputedMemberExpression(it) => {
                    check.check_member(Member::Computed(it));
                    check.check_computed_name(it);
                }
                AstKind::StaticMemberExpression(it) => {
                    check.check_member(Member::Static(it));
                }
                AstKind::PrivateFieldExpression(it) => {
                    check.check_member(Member::Private(it));
                }
                _ => {}
            }
        }
    }
}

#[derive(Clone, Copy)]
enum Member<'a> {
    Computed(&'a ComputedMemberExpression<'a>),
    Static(&'a StaticMemberExpression<'a>),
    Private(&'a PrivateFieldExpression<'a>),
}

impl<'a> Member<'a> {
    fn of(expression: &'a Expression<'a>) -> Option<Self> {
        Some(match unparenthesized(expression) {
            Expression::ComputedMemberExpression(it) => Self::Computed(it),
            Expression::StaticMemberExpression(it) => Self::Static(it),
            Expression::PrivateFieldExpression(it) => Self::Private(it),
            _ => return None,
        })
    }

    fn id(self) -> NodeId {
        match self {
            Self::Computed(it) => it.node_id.get(),
            Self::Static(it) => it.node_id.get(),
            Self::Private(it) => it.node_id.get(),
        }
    }

    /// The object, the span of the property, and whether the access is written with `?.`.
    fn parts(self) -> (&'a Expression<'a>, Span, bool) {
        match self {
            Self::Computed(it) => (&it.object, unparenthesized(&it.expression).span(), it.optional),
            Self::Static(it) => (&it.object, it.property.span, it.optional),
            Self::Private(it) => (&it.object, it.field.span, it.optional),
        }
    }
}

struct Check<'c, 'a> {
    allows_chaining: bool,
    /// Each member of a chain is looked at once, starting from the innermost one.
    states: FxHashMap<NodeId, State>,
    ctx: &'c LintContext<'a>,
}

impl<'a> Check<'_, 'a> {
    fn check_member(&mut self, member: Member<'a>) -> State {
        let (object, property, is_optional) = member.parts();
        if self.allows_chaining && is_optional {
            self.states.insert(member.id(), State::Chained);
            return State::Chained;
        }
        if let Some(state) = self.states.get(&member.id()) {
            return *state;
        }
        // An unsafe object got its report already
        if let Some(object) = Member::of(object)
            && self.check_member(object) == State::Unsafe
        {
            self.states.insert(member.id(), State::Unsafe);
            return State::Unsafe;
        }
        let ty = self.ctx.types().type_of(object);
        let state = if is_type_any_type(ty) { State::Unsafe } else { State::Safe };
        self.states.insert(member.id(), state);
        if state == State::Safe {
            return state;
        }
        let name = self.ctx.source_range(property);
        let name = match member {
            Member::Computed(_) => format!("[{name}]"),
            _ => format!(".{name}"),
        };
        let message = match any_this_type(object, self.ctx) {
            Some(this) if is_intrinsic_error_type(this) => format!(
                "Unsafe member access {name}. The type of `this` cannot be resolved.{FIX_THIS}"
            ),
            Some(_) => format!(
                "Unsafe member access {name} on an `any` value. `this` is typed as `any`.{FIX_THIS}"
            ),
            None if is_intrinsic_error_type(ty) => {
                format!("Unsafe member access {name} on a type that cannot be resolved.")
            }
            None => format!("Unsafe member access {name} on an `any` value."),
        };
        self.ctx.diagnostic(OxcDiagnostic::warn(message).with_label(property));
        state
    }

    /// Checks `name` in `object[name]`.
    fn check_computed_name(&self, member: &'a ComputedMemberExpression<'a>) {
        if self.allows_chaining && member.optional {
            return;
        }
        let name = unparenthesized(&member.expression);
        // These are never `any`
        if name.is_literal() || matches!(name, Expression::UpdateExpression(_)) {
            return;
        }
        let ty = self.ctx.types().type_of(name);
        if !is_type_any_type(ty) {
            return;
        }
        let text = self.ctx.source_range(name.span());
        let message = if is_intrinsic_error_type(ty) {
            format!("The type of computed name [{text}] cannot be resolved.")
        } else {
            format!("Computed name [{text}] resolves to an `any` value.")
        };
        self.ctx.diagnostic(OxcDiagnostic::warn(message).with_label(name.span()));
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUnsafeMemberAccess>();
}
