use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{
        FormalParameters, PropertyKey, TSMethodSignature, TSMethodSignatureKind,
        TSPropertySignature, TSSignature, TSThisParameter, TSThisType, TSType, TSTypeAnnotation,
        TSTypeParameterDeclaration,
    },
};
use oxc_ast_visit::Visit;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::{Kind, Token};
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct MethodSignatureStyle(Style);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Style {
    /// `run: () => void`
    #[default]
    Property,
    /// `run(): void`
    Method,
}

/// Whether a type mentions `this`, which only a method signature can.
struct FindThis(bool);

impl Visit<'_> for FindThis {
    fn visit_ts_this_type(&mut self, _: &TSThisType) {
        self.0 = true;
    }
}

/// Key of a signature as written, with its brackets and `?`.
fn method_key<'a>(key: &PropertyKey<'a>, optional: bool, ctx: &LintContext<'a>) -> String {
    let span =
        key.as_expression().map_or_else(|| key.span(), |key| key.without_parentheses().span());
    let text = ctx.source_range(span);
    let question = if optional { "?" } else { "" };
    if key.is_computed() { format!("[{text}]{question}") } else { format!("{text}{question}") }
}

/// Type parameters and parameters as written, `()` if there are none.
fn method_params<'a>(
    type_parameters: Option<&TSTypeParameterDeclaration<'a>>,
    this_param: Option<&TSThisParameter<'a>>,
    params: &FormalParameters<'a>,
    ctx: &LintContext<'a>,
) -> String {
    let first = this_param.map(|this| this.span).or_else(|| {
        params
            .items
            .first()
            .map(|param| param.span)
            .or_else(|| params.rest.as_ref().map(|r| r.span))
    });
    let last = params
        .rest
        .as_ref()
        .map(|rest| rest.span)
        .or_else(|| params.items.last().map(|param| param.span))
        .or_else(|| this_param.map(|this| this.span));
    let mut text = String::new();
    if let Some(type_parameters) = type_parameters {
        text.push_str(ctx.source_range(type_parameters.span));
    }
    let source_code = ctx.source_code();
    let list = first.zip(last).and_then(|(first, last)| {
        let open = source_code.token_before_of(first.start, Kind::LParen)?;
        let close = source_code.token_after_of(last.end, Kind::RParen)?;
        Some(ctx.source_range(Span::new(open.start(), close.end())))
    });
    text.push_str(list.unwrap_or("()"));
    text
}

/// Return type as written, `any` if there is none.
fn return_type<'a>(annotation: Option<&TSTypeAnnotation<'a>>, ctx: &LintContext<'a>) -> &'a str {
    annotation.map_or("any", |annotation| {
        ctx.source_range(annotation.type_annotation.without_parenthesized().span())
    })
}

/// The `;` or `,` that ends a signature, if it has one.
fn delimiter(span: Span, ctx: &LintContext) -> &'static str {
    match ctx.source_code().last_token(span).map(Token::kind) {
        Some(Kind::Semicolon) => ";",
        Some(Kind::Comma) => ",",
        _ => "",
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires function members of interfaces and type literals to be written as methods or as
    /// properties.
    ///
    /// ### Why is this bad?
    ///
    /// TypeScript checks the parameters of a method less strictly than those of a property.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// interface T {
    ///   run(arg: string): number;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// interface T {
    ///   run: (arg: string) => number;
    /// }
    /// ```
    MethodSignatureStyle,
    typescript,
    style,
    tokens,
    fix_suggestion,
    config = Style,
    version = "1.100.0",
    short_description = "Enforce using a particular method signature syntax.",
);

impl Rule for MethodSignatureStyle {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Style>>(value)
            .map(|style| Self(style.into_inner()))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            AstKind::TSMethodSignature(method)
                if self.0 == Style::Property && method.kind == TSMethodSignatureKind::Method =>
            {
                check_method(node, method, ctx);
            }
            AstKind::TSPropertySignature(property) if self.0 == Style::Method => {
                check_property(property, ctx);
            }
            _ => {}
        }
    }
}

/// Reports a method, and writes it and its overloads as one property.
fn check_method<'a>(node: &AstNode<'a>, method: &TSMethodSignature<'a>, ctx: &LintContext<'a>) {
    let diagnostic = OxcDiagnostic::warn(
        "Shorthand method signature is forbidden. Use a function property instead.",
    )
    .with_label(method.span);
    // A namespace can be merged from several places, so overloads could be anywhere
    let is_in_module = ctx.nodes().ancestor_kinds(node.id()).any(|kind| {
        matches!(
            kind,
            AstKind::TSNamespaceDeclaration(_)
                | AstKind::TSExternalModuleDeclaration(_)
                | AstKind::TSGlobalDeclaration(_)
        )
    });
    let mut returns_this = FindThis(false);
    if let Some(annotation) = &method.return_type {
        returns_this.visit_ts_type(&annotation.type_annotation);
    }
    if is_in_module || returns_this.0 {
        ctx.diagnostic(diagnostic);
        return;
    }
    let members: &[TSSignature<'a>] = match ctx.nodes().parent_kind(node.id()) {
        AstKind::TSInterfaceBody(body) => &body.body,
        AstKind::TSTypeLiteral(literal) => &literal.members,
        _ => return,
    };
    let key = method_key(&method.key, method.optional, ctx);
    let overloads: Vec<&TSMethodSignature<'a>> = members
        .iter()
        .filter_map(|member| match member {
            TSSignature::TSMethodSignature(other)
                if method_key(&other.key, other.optional, ctx) == key =>
            {
                Some(other.as_ref())
            }
            _ => None,
        })
        .collect();
    ctx.diagnostic_with_fix(diagnostic, |fixer| {
        let signature = |method: &TSMethodSignature<'a>| {
            let params = method_params(
                method.type_parameters.as_deref(),
                method.this_param.as_deref(),
                &method.params,
                ctx,
            );
            format!("{params} => {}", return_type(method.return_type.as_deref(), ctx))
        };
        // The members are in source order, the same as the original sorts them
        let types = if overloads.len() > 1 {
            overloads
                .iter()
                .map(|overload| format!("({})", signature(overload)))
                .collect::<Vec<_>>()
                .join(" & ")
        } else {
            signature(method)
        };
        let text = format!("{key}: {types}{}", delimiter(method.span, ctx));
        let mut fix = fixer.new_fix_with_capacity(overloads.len() * 2);
        fix.push(fixer.replace(method.span, text));
        let source_code = ctx.source_code();
        for overload in &overloads {
            if overload.span == method.span {
                continue;
            }
            if let Some(next) = source_code.token_after(overload.span.end) {
                fix.push(fixer.delete_range(overload.span));
                if next.start() > overload.span.end {
                    fix.push(fixer.delete_range(Span::new(overload.span.end, next.start())));
                }
            }
        }
        fix.with_message("Use a function property")
    });
}

/// Reports a property with a function type, and writes it as a method.
fn check_property<'a>(property: &TSPropertySignature<'a>, ctx: &LintContext<'a>) {
    let Some(annotation) = &property.type_annotation else { return };
    let TSType::TSFunctionType(function) = annotation.type_annotation.without_parenthesized()
    else {
        return;
    };
    let diagnostic = OxcDiagnostic::warn(
        "Function property signature is forbidden. Use a method shorthand instead.",
    )
    .with_label(property.span);
    let text = || {
        let key = method_key(&property.key, property.optional, ctx);
        let params = method_params(
            function.type_parameters.as_deref(),
            function.this_param.as_deref(),
            &function.params,
            ctx,
        );
        let returns = return_type(Some(&function.return_type), ctx);
        format!("{key}{params}: {returns}{}", delimiter(property.span, ctx))
    };
    if property.readonly {
        // A method can be assigned again, so this changes what the type allows
        ctx.diagnostic_with_suggestion(diagnostic, |fixer| {
            fixer.replace(property.span, text()).with_message(
                "Convert to a method signature. This removes the `readonly` modifier, allowing \
                 the member to be reassigned.",
            )
        });
    } else {
        ctx.diagnostic_with_fix(diagnostic, |fixer| fixer.replace(property.span, text()));
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<MethodSignatureStyle>();
}
