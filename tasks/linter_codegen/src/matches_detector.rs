use syn::{
    Expr, ExprIf, Pat, Stmt, Token, UnOp,
    parse::{Parse, ParseStream},
};

use crate::{
    node_type_set::NodeTypeSet,
    utils::{astkind_variant_from_path, executable_stmts, is_bare_return, is_node_kind_call},
};

/// Detects `matches!(node.kind(), ...)` at the start of the `run` method.
///
/// It can stand in `if !matches!(...) { return; }`, or in an `if matches!(...) { ... }` that is all
/// the method does.
pub fn node_types_of_matches(run_func: &syn::ImplItemFn) -> Option<NodeTypeSet> {
    // An early return is no work, so `executable_stmts` leaves it out
    for stmt in &run_func.block.stmts {
        if let Stmt::Expr(Expr::If(r#if), _) = stmt
            && is_bare_return(r#if)
            && let Expr::Unary(unary) = &*r#if.cond
            && matches!(unary.op, UnOp::Not(_))
            && let Some(types) = types_of(&unary.expr)
        {
            return Some(types);
        }
        // Behind the first statement that does something, it is too late
        if executable_stmts(&run_func.block).first().is_some_and(|first| std::ptr::eq(*first, stmt))
        {
            break;
        }
    }
    let [Stmt::Expr(Expr::If(ExprIf { cond, else_branch: None, .. }), _)] =
        executable_stmts(&run_func.block)[..]
    else {
        return None;
    };
    // The first part of `a && b && c`
    let mut first = &**cond;
    while let Expr::Binary(binary) = first
        && matches!(binary.op, syn::BinOp::And(_))
    {
        first = &binary.left;
    }
    types_of(first)
}

/// The arguments of `matches!`. A guard only makes the pattern match less often.
struct Arguments {
    value: Expr,
    pattern: Pat,
}

impl Parse for Arguments {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let value = input.parse()?;
        input.parse::<Token![,]>()?;
        let pattern = Pat::parse_multi_with_leading_vert(input)?;
        // What is left has to be read, or `syn` reports an error
        input.parse::<proc_macro2::TokenStream>()?;
        Ok(Self { value, pattern })
    }
}

/// The node types that a `matches!(node.kind(), ...)` lets through.
fn types_of(expr: &Expr) -> Option<NodeTypeSet> {
    let Expr::Macro(call) = expr else { return None };
    if !call.mac.path.is_ident("matches") {
        return None;
    }
    let Arguments { value, pattern } = call.mac.parse_body().ok()?;
    if !is_node_kind_call(&value) {
        return None;
    }
    let cases = match pattern {
        Pat::Or(or) => or.cases.into_iter().collect(),
        pattern => vec![pattern],
    };
    let mut types = NodeTypeSet::new();
    for case in cases {
        let Pat::TupleStruct(case) = case else { return None };
        types.insert(astkind_variant_from_path(&case.path)?);
    }
    Some(types)
}
