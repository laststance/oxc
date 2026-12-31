use proc_macro2::TokenTree;
use syn::{Expr, ExprIf, File, Item, Stmt, visit::Visit};

/// Return top-level statements which can affect rule execution.
///
/// Local enum and struct declarations are type declarations, so they must not prevent the node
/// type detectors from recognizing an otherwise top-level narrowing check. Neither must a statement
/// in front of the check that cannot report anything, such as one that reads the config.
pub fn executable_stmts(block: &syn::Block) -> Vec<&Stmt> {
    block
        .stmts
        .iter()
        .filter(|stmt| !matches!(stmt, Stmt::Item(Item::Enum(_) | Item::Struct(_))))
        .skip_while(|stmt| match stmt {
            Stmt::Local(local) => local
                .init
                .as_ref()
                .is_some_and(|init| init.diverge.is_none() && is_without_effect(&init.expr)),
            Stmt::Expr(Expr::If(r#if), _) => is_bare_return(r#if) && is_without_effect(&r#if.cond),
            _ => false,
        })
        .collect()
}

/// Whether the `if` does nothing but leave the function.
pub fn is_bare_return(r#if: &ExprIf) -> bool {
    r#if.else_branch.is_none()
        && matches!(r#if.then_branch.stmts[..], [Stmt::Expr(Expr::Return(_), _)])
}

/// Whether an expression cannot report anything and does not leave the function.
///
/// A rule reports with `ctx`, but not with what only reads the file. A closure does nothing until something calls it, so its body does not
/// count.
fn is_without_effect(expr: &Expr) -> bool {
    struct Effects(bool);
    impl Visit<'_> for Effects {
        fn visit_ident(&mut self, ident: &proc_macro2::Ident) {
            self.0 |= ident == "ctx";
        }
        fn visit_expr_method_call(&mut self, call: &syn::ExprMethodCall) {
            // These only give something to read
            let is_getter = ["nodes", "scope_manager", "source_code", "source_text"]
                .iter()
                .any(|getter| call.method == getter);
            let is_of_context =
                matches!(&*call.receiver, Expr::Path(it) if it.path.is_ident("ctx"));
            if !(is_getter && is_of_context && call.args.is_empty()) {
                syn::visit::visit_expr_method_call(self, call);
            }
        }
        fn visit_expr_closure(&mut self, _: &syn::ExprClosure) {}
        fn visit_expr_return(&mut self, _: &syn::ExprReturn) {
            self.0 = true;
        }
        fn visit_expr_try(&mut self, _: &syn::ExprTry) {
            self.0 = true;
        }
        fn visit_macro(&mut self, call: &syn::Macro) {
            self.0 |= !call.path.is_ident("matches") || names_ctx(call.tokens.clone());
        }
    }
    let mut effects = Effects(false);
    effects.visit_expr(expr);
    !effects.0
}

fn names_ctx(tokens: proc_macro2::TokenStream) -> bool {
    tokens.into_iter().any(|token| match token {
        TokenTree::Ident(ident) => ident == "ctx",
        TokenTree::Group(group) => names_ctx(group.stream()),
        _ => false,
    })
}

pub fn is_node_kind_call(expr: &Expr) -> bool {
    if let Expr::MethodCall(mc) = expr
        && mc.method == "kind"
        && mc.args.is_empty()
        && let Expr::Path(p) = &*mc.receiver
    {
        return p.path.is_ident("node");
    }
    false
}

/// Extract AstKind variant from something like `AstKind::Variant`
pub fn astkind_variant_from_path(path: &syn::Path) -> Option<String> {
    // Expect `AstKind::Variant`
    if path.segments.len() != 2 {
        return None;
    }
    if path.segments[0].ident != "AstKind" {
        return None;
    }
    Some(path.segments[1].ident.to_string())
}

pub fn find_rule_impl_block<'a>(
    file: &'a File,
    rule_struct_name: &str,
) -> Option<&'a syn::ItemImpl> {
    for item in &file.items {
        let syn::Item::Impl(imp) = item else { continue };
        let ident = match imp.self_ty.as_ref() {
            syn::Type::Path(p) => p.path.get_ident(),
            _ => None,
        };
        if ident.is_some_and(|id| id == rule_struct_name)
            && imp.trait_.as_ref().is_some_and(|(path, _)| path.is_ident("Rule"))
        {
            return Some(imp);
        }
    }
    None
}

pub fn find_impl_function<'a>(
    imp: &'a syn::ItemImpl,
    func_name: &str,
) -> Option<&'a syn::ImplItemFn> {
    for impl_item in &imp.items {
        let syn::ImplItem::Fn(func) = impl_item else { continue };
        if func.sig.ident == func_name {
            return Some(func);
        }
    }
    None
}

/// Reads the second name of a rule from `alias = "..."` in its `declare_oxc_lint!`.
///
/// `generate_rules_enum_file` calls it, and lists the rule once more under that name.
pub fn find_rule_alias(file: &File) -> Option<String> {
    let declaration = file.items.iter().find_map(|item| match item {
        Item::Macro(item) if item.mac.path.is_ident("declare_oxc_lint") => Some(&item.mac.tokens),
        _ => None,
    })?;
    let mut tokens = declaration.clone().into_iter();
    // The macro checks the syntax, so finding the key is enough here
    tokens.find(|token| matches!(token, TokenTree::Ident(key) if key == "alias"))?;
    match tokens.nth(1)? {
        TokenTree::Literal(name) => syn::parse_str::<syn::LitStr>(&name.to_string()).ok(),
        _ => None,
    }
    .map(|name| name.value())
}
