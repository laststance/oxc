use rustc_hash::FxHashSet;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{
        BindingPattern, ClassElement, ClassType, Declaration, ExportDefaultDeclarationKind,
        Expression, Function, MethodDefinitionKind, PropertyKey, Statement, TSMethodSignatureKind,
        TSSignature, TSThisParameter, TSType, TSTypeAnnotation, TSTypeName, TSTypeParameter,
        TSTypeParameterDeclaration,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::source_code::{is_line_break, is_whitespace},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct UnifiedSignatures(Config);

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
struct Config {
    /// Whether overloads whose parameters have different names stay apart.
    ignore_differently_named_parameters: bool,
    /// Whether overloads with different block comments stay apart.
    #[serde(rename = "ignoreOverloadsWithDifferentJSDoc")]
    ignore_overloads_with_different_js_doc: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows two overloads that one signature can say, with a union, an optional or a rest
    /// parameter.
    ///
    /// ### Why is this bad?
    ///
    /// One signature is shorter and easier to call.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// function x(x: number): void;
    /// function x(x: string): void;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// function x(x: number | string): void;
    /// ```
    UnifiedSignatures,
    typescript,
    style,
    tokens,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow two overloads that could be unified into one.",
);

impl Rule for UnifiedSignatures {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(config.into_inner()))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        // Each of these holds its own set of overloads
        let (signatures, type_parameters) = match node.kind() {
            AstKind::Program(program) => (functions(&program.body), None),
            AstKind::TSModuleBlock(block) => (functions(&block.body), None),
            AstKind::Class(class) if class.r#type == ClassType::ClassDeclaration => {
                (methods(&class.body.body, ctx), class.type_parameters.as_deref())
            }
            AstKind::TSInterfaceDeclaration(interface) => {
                (members(&interface.body.body, ctx), interface.type_parameters.as_deref())
            }
            AstKind::TSTypeLiteral(literal) => (members(&literal.members, ctx), None),
            _ => return,
        };
        if signatures.len() < 2 {
            return;
        }
        let generics: FxHashSet<&str> = type_parameters
            .iter()
            .flat_map(|list| &list.params)
            .map(|param| param.name.name.as_str())
            .collect();
        // Overloads of one name, in the order the names appear
        let mut groups: Vec<(&str, Vec<&Signature>)> = vec![];
        for signature in &signatures {
            match groups.iter_mut().find(|(key, _)| *key == signature.key) {
                Some((_, group)) => group.push(signature),
                None => groups.push((&signature.key, vec![signature])),
            }
        }
        for (_, group) in &groups {
            let only_two = group.len() == 2;
            for (index, first) in group.iter().enumerate() {
                for second in &group[index + 1..] {
                    self.check_pair(ctx, first, second, &generics, only_two);
                }
            }
        }
    }
}

/// One overload, as ESTree shows it.
struct Signature<'b, 'a> {
    key: String,
    /// The signature, or the function of a method.
    span: Span,
    /// The node whose block comment describes the signature.
    documented: Span,
    params: Vec<Param<'b, 'a>>,
    type_parameters: Option<&'b TSTypeParameterDeclaration<'a>>,
    return_type: Option<&'b TSType<'a>>,
}

/// Node type that ESTree gives a parameter.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ParamKind {
    Identifier,
    Rest,
    AssignmentPattern,
    ObjectPattern,
    ArrayPattern,
    ParameterProperty,
}

struct Param<'b, 'a> {
    kind: ParamKind,
    span: Span,
    /// Name of an identifier, also behind `...`.
    name: Option<&'a str>,
    annotation: Option<&'b TSType<'a>>,
    optional: bool,
}

impl Param<'_, '_> {
    fn is_this(&self) -> bool {
        self.kind == ParamKind::Identifier && self.name == Some("this")
    }

    fn is_this_void(&self) -> bool {
        self.is_this() && matches!(self.annotation, Some(TSType::TSVoidKeyword(_)))
    }

    fn is_rest(&self) -> bool {
        self.kind == ParamKind::Rest
    }
}

fn bare<'b, 'a>(annotation: &'b TSTypeAnnotation<'a>) -> &'b TSType<'a> {
    annotation.type_annotation.without_parenthesized()
}

fn parameters<'b, 'a>(
    this: Option<&'b TSThisParameter<'a>>,
    params: &'b oxc_ast::ast::FormalParameters<'a>,
) -> Vec<Param<'b, 'a>> {
    let mut list = vec![];
    if let Some(this) = this {
        list.push(Param {
            kind: ParamKind::Identifier,
            span: this.span,
            name: Some("this"),
            annotation: this.type_annotation.as_deref().map(bare),
            optional: false,
        });
    }
    for param in &params.items {
        let name = match &param.pattern {
            BindingPattern::BindingIdentifier(id) => Some(id.name.as_str()),
            _ => None,
        };
        let kind = if param.has_modifier() {
            ParamKind::ParameterProperty
        } else if param.initializer.is_some() {
            ParamKind::AssignmentPattern
        } else {
            match &param.pattern {
                BindingPattern::ObjectPattern(_) => ParamKind::ObjectPattern,
                BindingPattern::ArrayPattern(_) => ParamKind::ArrayPattern,
                _ => ParamKind::Identifier,
            }
        };
        let has_default = param.initializer.is_some();
        list.push(Param {
            kind,
            span: param.span,
            name: if matches!(kind, ParamKind::Identifier) { name } else { None },
            // The annotation of a default value sits on its left side, where nothing reads it
            annotation: if has_default { None } else { param.type_annotation.as_deref().map(bare) },
            optional: param.optional,
        });
    }
    if let Some(rest) = &params.rest {
        list.push(Param {
            kind: ParamKind::Rest,
            span: rest.span,
            name: match &rest.rest.argument {
                BindingPattern::BindingIdentifier(id) => Some(id.name.as_str()),
                _ => None,
            },
            annotation: rest.type_annotation.as_deref().map(bare),
            optional: false,
        });
    }
    list
}

fn function_signature<'b, 'a>(
    function: &'b Function<'a>,
    key: String,
    documented: Span,
) -> Signature<'b, 'a> {
    Signature {
        key,
        span: function.span,
        documented,
        params: parameters(function.this_param.as_deref(), &function.params),
        type_parameters: function.type_parameters.as_deref(),
        return_type: function.return_type.as_deref().map(bare),
    }
}

/// Function declarations without a body, also exported ones.
fn functions<'b, 'a>(statements: &'b [Statement<'a>]) -> Vec<Signature<'b, 'a>> {
    statements
        .iter()
        .filter_map(|statement| {
            let (function, export) = match statement {
                Statement::FunctionDeclaration(function) => (function, None),
                Statement::ExportDeclaration(export) => match &export.declaration {
                    Declaration::FunctionDeclaration(function) => {
                        (function, Some(("ExportNamedDeclaration", export.span)))
                    }
                    _ => return None,
                },
                Statement::ExportDefaultDeclaration(export) => match &export.declaration {
                    ExportDefaultDeclarationKind::FunctionDeclaration(function) => {
                        (function, Some(("ExportDefaultDeclaration", export.span)))
                    }
                    _ => return None,
                },
                _ => return None,
            };
            if function.body.is_some() {
                return None;
            }
            // A function without a name goes by the kind of its export
            let key = function
                .id
                .as_ref()
                .map(|id| id.name.to_string())
                .or_else(|| export.map(|(kind, _)| kind.to_string()))?;
            let documented = export.map_or(function.span, |(_, span)| span);
            Some(function_signature(function, key, documented))
        })
        .collect()
}

/// Name of a member for grouping, with whether it is computed or static.
fn member_key(key: &PropertyKey, is_static: bool, ctx: &LintContext) -> String {
    let name = match key {
        PropertyKey::PrivateIdentifier(id) => format!("private_identifier_{}", id.name),
        PropertyKey::StaticIdentifier(id) => format!("identifier_{}", id.name),
        PropertyKey::Identifier(id) => format!("identifier_{}", id.name),
        // ESTree keeps no parentheses around a computed key
        PropertyKey::ParenthesizedExpression(parenthesized) => {
            match parenthesized.expression.without_parentheses() {
                Expression::Identifier(id) => format!("identifier_{}", id.name),
                literal if literal.is_literal() => ctx.source_range(literal.span()).to_string(),
                _ => "undefined".to_string(),
            }
        }
        PropertyKey::StringLiteral(_)
        | PropertyKey::StaticStringLiteral(_)
        | PropertyKey::NumericLiteral(_)
        | PropertyKey::StaticNumericLiteral(_)
        | PropertyKey::BigIntLiteral(_)
        | PropertyKey::StaticBigIntLiteral(_)
        | PropertyKey::BooleanLiteral(_)
        | PropertyKey::NullLiteral(_)
        | PropertyKey::RegExpLiteral(_) => ctx.source_range(key.span()).to_string(),
        // Only literals have the `raw` text that the original reads
        _ => "undefined".to_string(),
    };
    format!("{}{}{name}", u8::from(!key.is_computed()), u8::from(!is_static))
}

/// Methods without a body in a class.
fn methods<'b, 'a>(
    elements: &'b [ClassElement<'a>],
    ctx: &LintContext<'a>,
) -> Vec<Signature<'b, 'a>> {
    elements
        .iter()
        .filter_map(|element| match element {
            ClassElement::MethodDefinition(method)
                if method.value.body.is_none()
                    && !matches!(
                        method.kind,
                        MethodDefinitionKind::Get | MethodDefinitionKind::Set
                    ) =>
            {
                let key = member_key(&method.key, method.r#static, ctx);
                Some(function_signature(&method.value, key, method.span))
            }
            _ => None,
        })
        .collect()
}

/// Call, construct and method signatures of an interface or a type literal.
fn members<'b, 'a>(
    members: &'b [TSSignature<'a>],
    ctx: &LintContext<'a>,
) -> Vec<Signature<'b, 'a>> {
    members
        .iter()
        .filter_map(|member| {
            Some(match member {
                TSSignature::TSCallSignatureDeclaration(it) => Signature {
                    key: "11()".to_string(),
                    span: it.span,
                    documented: it.span,
                    params: parameters(it.this_param.as_deref(), &it.params),
                    type_parameters: it.type_parameters.as_deref(),
                    return_type: it.return_type.as_deref().map(bare),
                },
                TSSignature::TSConstructSignatureDeclaration(it) => Signature {
                    key: "11constructor".to_string(),
                    span: it.span,
                    documented: it.span,
                    params: parameters(None, &it.params),
                    type_parameters: it.type_parameters.as_deref(),
                    return_type: it.return_type.as_deref().map(bare),
                },
                TSSignature::TSMethodSignature(it) if it.kind == TSMethodSignatureKind::Method => {
                    Signature {
                        key: member_key(&it.key, false, ctx),
                        span: it.span,
                        documented: it.span,
                        params: parameters(it.this_param.as_deref(), &it.params),
                        type_parameters: it.type_parameters.as_deref(),
                        return_type: it.return_type.as_deref().map(bare),
                    }
                }
                _ => return None,
            })
        })
        .collect()
}

/// How two overloads can become one.
enum Unify<'s, 'b, 'a> {
    SameParameters,
    ExtraParameter { extra: &'s Param<'b, 'a>, other: &'s Signature<'b, 'a> },
    OneDifference { first: &'s Param<'b, 'a>, second: &'s Param<'b, 'a> },
}

impl UnifiedSignatures {
    fn check_pair<'a>(
        &self,
        ctx: &LintContext<'a>,
        first: &Signature<'_, 'a>,
        second: &Signature<'_, 'a>,
        generics: &FxHashSet<&str>,
        only_two: bool,
    ) {
        if !self.can_unify(ctx, first, second, generics) {
            return;
        }
        let unify = if first.params.len() == second.params.len() {
            same_length(ctx, first, second)
        } else {
            other_length(ctx, first, second)
        };
        let Some(unify) = unify else { return };
        // With two overloads the line of the other one is not worth naming
        let start = |other: u32| {
            if only_two {
                "These overloads can be combined into one signature".to_string()
            } else {
                let line = ctx.source_code().line_of(other) + 1;
                format!(
                    "This overload and the one on line {line} can be combined into one signature"
                )
            }
        };
        let (message, span) = match unify {
            Unify::SameParameters => {
                (format!("{} with identical parameters.", start(first.span.start)), second.span)
            }
            Unify::ExtraParameter { extra, other } => {
                let what = if extra.is_rest() { "a rest" } else { "an optional" };
                (format!("{} with {what} parameter.", start(other.span.start)), extra.span)
            }
            Unify::OneDifference { first, second } => {
                // The original fails if neither parameter has a type
                let Some(types) = union_text(ctx, first.annotation, second.annotation) else {
                    return;
                };
                (format!("{} taking `{types}`.", start(first.span.start)), second.span)
            }
        };
        ctx.diagnostic(OxcDiagnostic::warn(message).with_label(span));
    }

    /// Whether everything but the parameter list allows one signature.
    fn can_unify<'a>(
        &self,
        ctx: &LintContext<'a>,
        first: &Signature<'_, 'a>,
        second: &Signature<'_, 'a>,
        generics: &FxHashSet<&str>,
    ) -> bool {
        if self.0.ignore_differently_named_parameters
            && first
                .params
                .iter()
                .zip(&second.params)
                .any(|(a, b)| a.kind == b.kind && a.name != b.name)
        {
            return false;
        }
        if self.0.ignore_overloads_with_different_js_doc
            && block_comment_before(ctx, first.documented.start)
                != block_comment_before(ctx, second.documented.start)
        {
            return false;
        }
        let same_type_parameters = match (first.type_parameters, second.type_parameters) {
            (None, None) => true,
            (Some(a), Some(b)) => {
                a.params.len() == b.params.len()
                    && a.params.iter().zip(&b.params).all(|(a, b)| same_type_parameter(ctx, a, b))
            }
            _ => false,
        };
        let uses_generic = |signature: &Signature| {
            signature.params.iter().any(|param| {
                param.annotation.is_some_and(|annotation| contains_generic(annotation, generics))
            })
        };
        same_type(ctx, first.return_type, second.return_type)
            && same_type_parameters
            && uses_generic(first) == uses_generic(second)
    }
}

fn same_type(ctx: &LintContext, a: Option<&TSType>, b: Option<&TSType>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => ctx.source_range(a.span()) == ctx.source_range(b.span()),
        _ => false,
    }
}

fn same_type_parameter(ctx: &LintContext, a: &TSTypeParameter, b: &TSTypeParameter) -> bool {
    let constraint = |param: &TSTypeParameter| {
        param
            .constraint
            .as_ref()
            .map(|it| ctx.source_range(it.without_parenthesized().span()).to_string())
    };
    a.name.name == b.name.name && constraint(a) == constraint(b)
}

/// Whether the type names a type parameter of the class or interface, through arrays and the like.
fn contains_generic(annotation: &TSType, generics: &FxHashSet<&str>) -> bool {
    let inner = match annotation.without_parenthesized() {
        TSType::TSTypeReference(reference) => {
            return matches!(&reference.type_name, TSTypeName::IdentifierReference(name)
                if generics.contains(name.name.as_str()));
        }
        TSType::TSTypeOperatorType(operator) => Some(&operator.type_annotation),
        TSType::TSArrayType(array) => Some(&array.element_type),
        TSType::TSMappedType(mapped) => mapped.type_annotation.as_ref(),
        TSType::TSNamedTupleMember(member) => member.element_type.as_ts_type(),
        _ => None,
    };
    inner.is_some_and(|inner| contains_generic(inner, generics))
}

fn equal_sigils(a: &Param, b: &Param) -> bool {
    a.is_rest() == b.is_rest() && a.optional == b.optional
}

fn equal_params(ctx: &LintContext, a: &Param, b: &Param) -> bool {
    equal_sigils(a, b) && same_type(ctx, a.annotation, b.annotation)
}

fn same_length<'s, 'b, 'a>(
    ctx: &LintContext<'a>,
    first: &'s Signature<'b, 'a>,
    second: &'s Signature<'b, 'a>,
) -> Option<Unify<'s, 'b, 'a>> {
    let is_this_void =
        |signature: &Signature| signature.params.first().is_some_and(Param::is_this_void);
    if is_this_void(first) || is_this_void(second) {
        return None;
    }
    let Some(index) =
        first.params.iter().zip(&second.params).position(|(a, b)| !equal_params(ctx, a, b))
    else {
        return Some(Unify::SameParameters);
    };
    if !first.params[index + 1..]
        .iter()
        .zip(&second.params[index + 1..])
        .all(|(a, b)| equal_params(ctx, a, b))
    {
        return None;
    }
    let (a, b) = (&first.params[index], &second.params[index]);
    (equal_sigils(a, b) && !a.is_rest()).then_some(Unify::OneDifference { first: a, second: b })
}

fn other_length<'s, 'b, 'a>(
    ctx: &LintContext<'a>,
    first: &'s Signature<'b, 'a>,
    second: &'s Signature<'b, 'a>,
) -> Option<Unify<'s, 'b, 'a>> {
    let (shorter, longer) =
        if first.params.len() < second.params.len() { (first, second) } else { (second, first) };
    let shared = shorter.params.len();
    let takes_this = |signature: &Signature| signature.params.first().is_some_and(Param::is_this);
    let is_this_void =
        |signature: &Signature| signature.params.first().is_some_and(Param::is_this_void);
    if takes_this(first) != takes_this(second) || is_this_void(first) || is_this_void(second) {
        return None;
    }
    // Only the first extra parameter may be required
    if longer.params[shared + 1..].iter().any(|param| !param.is_rest() && !param.optional) {
        return None;
    }
    if !first
        .params
        .iter()
        .zip(&second.params)
        .all(|(a, b)| same_type(ctx, a.annotation, b.annotation))
    {
        return None;
    }
    if shorter.params.last().is_some_and(Param::is_rest) {
        return None;
    }
    Some(Unify::ExtraParameter { extra: longer.params.last()?, other: shorter })
}

/// `A | B` for the types of two parameters, without a member twice.
fn union_text(ctx: &LintContext, a: Option<&TSType>, b: Option<&TSType>) -> Option<String> {
    let text = |member: &TSType| {
        let text = ctx.source_range(member.span());
        if matches!(
            member,
            TSType::TSConditionalType(_) | TSType::TSConstructorType(_) | TSType::TSFunctionType(_)
        ) {
            format!("({text})")
        } else {
            text.to_string()
        }
    };
    // One type alone stays as it is, also a union with a member twice
    let (Some(a), Some(b)) = (a, b) else { return a.or(b).map(text) };
    let mut members = vec![];
    union_members(a, &mut members);
    union_members(b, &mut members);
    let mut seen = FxHashSet::default();
    members.retain(|member| seen.insert(ctx.source_range(member.span())));
    Some(members.into_iter().map(text).collect::<Vec<_>>().join(" | "))
}

fn union_members<'b, 'a>(annotation: &'b TSType<'a>, members: &mut Vec<&'b TSType<'a>>) {
    match annotation.without_parenthesized() {
        TSType::TSUnionType(union) => {
            for member in &union.types {
                union_members(member, members);
            }
        }
        annotation => members.push(annotation),
    }
}

/// Text of the closest block comment in front of a node.
fn block_comment_before<'a>(ctx: &LintContext<'a>, start: u32) -> Option<&'a str> {
    let comments = ctx.comments();
    let before = comments.partition_point(|comment| comment.span.end <= start);
    let mut at = start;
    for comment in comments[..before].iter().rev() {
        let gap = ctx.source_range(Span::new(comment.span.end, at));
        if !gap.chars().all(|char| is_whitespace(char) || is_line_break(char)) {
            break;
        }
        if comment.is_block() {
            return Some(ctx.source_range(comment.content_span()));
        }
        at = comment.span.start;
    }
    None
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<UnifiedSignatures>();
}
