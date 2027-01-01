use oxc_ast::{AstKind, ast::Expression};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        ecma_regex::{EcmaRegex, regex_text},
        js_text::js_text,
        static_value::{Value, static_node_value},
        ts_api_utils::union_constituents,
        type_utils::get_type_name,
        typescript::{
            Callee, argument_node, is_static_member_access_of_value, member_object,
            member_property, unparenthesized,
        },
        typescript_wrapping_fixer::{inner_code, wrap_node},
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct PreferRegexpExec;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires `regex.exec(text)` instead of `text.match(regex)`, if the regular expression has no
    /// `g` flag.
    ///
    /// ### Why is this bad?
    ///
    /// Both give the same result then, and `exec` is a bit faster.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// 'something'.match(/thing/);
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// /thing/.exec('something');
    ///
    /// 'some things are just things'.match(/thing/g);
    /// ```
    PreferRegexpExec,
    typescript,
    style,
    fix,
    tokens,
    types,
    version = "1.100.0",
    short_description = "Enforce `RegExp#exec` over `String#match` if no global flag is provided.",
);

impl Rule for PreferRegexpExec {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::CallExpression(call) = node.kind() else { return };
        let [argument] = call.arguments.as_slice() else { return };
        let callee = unparenthesized(&call.callee);
        let (Some(object), Some(property)) = (member_object(callee), member_property(callee))
        else {
            return;
        };
        if !is_static_member_access_of_value(callee, &["match"], ctx) {
            return;
        }
        let types = ctx.types();
        let object_type = types.type_of(object);
        if get_type_name(&mut types.checker(), object_type) != "string" {
            return;
        }
        let argument = argument_node(argument);
        // With the `g` flag, `match` gives all matches at once
        match static_node_value(argument, ctx) {
            None if !has_no_global_flag(argument, ctx) => return,
            Some(Value::RegExp(_, flags, _)) if flags.contains('g') => return,
            _ => {}
        }

        let object = AstKind::from_expression(unparenthesized(object));
        let code = if let AstKind::StringLiteral(it) = argument {
            let pattern = js_text(it.value).into_owned();
            if EcmaRegex::new(&pattern, "").is_err() {
                return;
            }
            let regex = regex_text(&pattern);
            wrap_node(node.kind(), object, ctx, |object| format!("{regex}.exec({object})"))
        } else {
            let ty = types.type_at(argument);
            let names: Vec<String> = union_constituents(&ty)
                .iter()
                .map(|part| get_type_name(&mut types.checker(), *part))
                .collect();
            let has = |name: &str| names.iter().any(|it| it == name);
            let argument = inner_code(node.kind(), argument, ctx);
            match (has("RegExp"), has("string")) {
                (true, false) => wrap_node(node.kind(), object, ctx, |object| {
                    format!("{argument}.exec({object})")
                }),
                (false, true) => wrap_node(node.kind(), object, ctx, |object| {
                    format!("RegExp({argument}).exec({object})")
                }),
                _ => return,
            }
        };
        ctx.diagnostic_with_fix(
            OxcDiagnostic::warn("Use the `RegExp#exec()` method instead.")
                .with_label(property.span()),
            |fixer| fixer.replace(call.span, code),
        );
    }
}

/// Whether the code makes a regular expression whose flags certainly have no `g`.
fn has_no_global_flag<'a>(argument: AstKind<'a>, ctx: &LintContext<'a>) -> bool {
    let Some(callee) = Callee::of(argument) else { return false };
    if !matches!(unparenthesized(callee.callee), Expression::Identifier(it) if it.name == "RegExp")
    {
        return false;
    }
    let Some(flags) = callee.arguments.get(1) else { return true };
    match static_node_value(argument_node(flags), ctx) {
        None => false,
        Some(Value::String(flags)) => !flags.contains('g'),
        Some(_) => true,
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<PreferRegexpExec>();
}
