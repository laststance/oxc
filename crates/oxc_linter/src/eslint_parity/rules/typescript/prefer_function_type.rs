use oxc_ast::{
    AstKind,
    ast::{TSInterfaceDeclaration, TSSignature, TSThisType, TSTypeLiteral, TSTypeName},
};
use oxc_ast_visit::Visit;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode, context::LintContext, eslint_parity::utils::typescript_b::estree_parent, rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct PreferFunctionType;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires a function type instead of an interface or a type literal that only has a call
    /// signature.
    ///
    /// ### Why is this bad?
    ///
    /// The function type says the same in less text.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// interface Example {
    ///   (): string;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// type Example = () => string;
    /// ```
    PreferFunctionType,
    typescript,
    style,
    tokens,
    fix = fix,
    version = "1.100.0",
    short_description = "Enforce using function types instead of interfaces with call signatures.",
);

impl Rule for PreferFunctionType {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            AstKind::TSInterfaceDeclaration(interface) => {
                // `extends Function` adds nothing, any other parent type does
                let has_parent_type = !interface.extends.is_empty()
                    && (interface.extends.len() != 1
                        || !matches!(
                            &interface.extends[0].type_name,
                            TSTypeName::IdentifierReference(name) if name.name == "Function"
                        ));
                if !has_parent_type && interface.body.body.len() == 1 {
                    check_member(ctx, &interface.body.body[0], Owner::Interface(interface), node);
                }
            }
            AstKind::TSTypeLiteral(literal) if literal.members.len() == 1 => {
                check_member(ctx, &literal.members[0], Owner::Literal, node);
            }
            _ => {}
        }
    }
}

#[derive(Clone, Copy)]
enum Owner<'b, 'a> {
    Interface(&'b TSInterfaceDeclaration<'a>),
    Literal,
}

/// First `this` type of an interface, leaving out those in type literals.
#[derive(Default)]
struct FirstThis {
    found: Option<Span>,
}

impl<'a> Visit<'a> for FirstThis {
    fn visit_ts_this_type(&mut self, this: &TSThisType) {
        self.found.get_or_insert(this.span);
    }

    fn visit_ts_type_literal(&mut self, _literal: &TSTypeLiteral<'a>) {}
}

fn check_member<'a>(
    ctx: &LintContext<'a>,
    member: &TSSignature<'a>,
    owner: Owner<'_, 'a>,
    node: &AstNode<'a>,
) {
    let return_type = match member {
        TSSignature::TSCallSignatureDeclaration(signature) => &signature.return_type,
        TSSignature::TSConstructSignatureDeclaration(signature) => &signature.return_type,
        _ => return,
    };
    let Some(return_type) = return_type else { return };
    let member = member.span();
    if let Owner::Interface(interface) = owner {
        let mut this = FirstThis::default();
        this.visit_ts_interface_declaration(interface);
        if let Some(span) = this.found {
            ctx.diagnostic(
                OxcDiagnostic::warn(format!(
                    "`this` refers to the function type '{}', did you intend to use a generic `this` parameter like `<Self>(this: Self, ...) => Self` instead?",
                    interface.id.name
                ))
                .with_label(span),
            );
            return;
        }
    }
    let kind = match owner {
        Owner::Interface(_) => "Interface",
        Owner::Literal => "Type literal",
    };
    let diagnostic = OxcDiagnostic::warn(format!(
        "{kind} only has a call signature, you should use a function type instead."
    ))
    .with_label(member);
    let parent = estree_parent(node.id(), ctx).kind();
    if matches!(parent, AstKind::ExportDefaultDeclaration(_)) {
        ctx.diagnostic(diagnostic);
        return;
    }

    let source_code = ctx.source_code();
    let colon = return_type.span.start;
    let mut text = format!(
        "{} =>{}",
        source_code.text_of(Span::new(member.start, colon)),
        source_code.text_of(Span::new(colon + 1, member.end))
    );
    let semicolon = if text.ends_with(';') { ";" } else { "" };
    text.truncate(text.len() - semicolon.len());
    if matches!(
        parent,
        AstKind::TSUnionType(_) | AstKind::TSIntersectionType(_) | AstKind::TSArrayType(_)
    ) {
        text = format!("({text})");
    }
    if let Owner::Interface(interface) = owner {
        let name_end =
            interface.type_parameters.as_ref().map_or(interface.id.span.end, |it| it.span.end);
        let name = source_code.text_of(Span::new(interface.id.span.start, name_end));
        text = format!("type {name} = {text}{semicolon}");
    }

    let comments = source_code
        .comments_before(member.start)
        .iter()
        .chain(source_code.comments_after(member.end));
    // Comments go in front of `export`, which has to stay next to `type`
    let export = match (owner, parent) {
        (Owner::Interface(_), AstKind::ExportDeclaration(export)) => Some(export.span),
        _ => None,
    };
    let mut before_export = String::new();
    for comment in comments {
        let comment_text = source_code.text_of(comment.span);
        if export.is_some() {
            before_export.push_str(comment_text);
            before_export.push('\n');
        } else {
            let gap =
                if source_code.is_same_line(comment.span.start, member.start) { ' ' } else { '\n' };
            text = format!("{comment_text}{gap}{text}");
        }
    }

    let replaced = node.span();
    ctx.diagnostic_with_fix(diagnostic, |fixer| match export {
        Some(export) if !before_export.is_empty() => {
            let mut fix = fixer.new_fix_with_capacity(2);
            fix.push(fixer.insert_text_before(&export, before_export));
            fix.push(fixer.replace(replaced, text));
            fix.with_message("Use a function type")
        }
        _ => fixer.replace(replaced, text),
    });
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<PreferFunctionType>();
}
