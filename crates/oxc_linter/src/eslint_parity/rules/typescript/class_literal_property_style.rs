use rustc_hash::FxHashSet;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind, MemberExpressionKind,
    ast::{
        Class, ClassElement, Expression, FunctionType, MethodDefinition, MethodDefinitionKind,
        MethodDefinitionType, PropertyDefinition, PropertyDefinitionType, PropertyKey, Statement,
        TSAccessibility,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Token;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        estree_nodes,
        member_names::static_member_value,
        static_value::{static_value, to_string},
        typescript::is_assignee,
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct ClassLiteralPropertyStyle(Style);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Style {
    /// Literals are `readonly` fields.
    #[default]
    Fields,
    /// Literals are returned by getters.
    Getters,
}

/// Whether the original can move a value between a field and a getter.
fn is_supported_literal(expression: &Expression) -> bool {
    match expression.without_parentheses() {
        Expression::TemplateLiteral(template) => template.quasis.len() == 1,
        Expression::TaggedTemplateExpression(tagged) => tagged.quasi.quasis.len() == 1,
        expression => expression.is_literal(),
    }
}

/// The key without the brackets and parentheses of a computed one, like ESTree's `key`.
fn key_span(key: &PropertyKey) -> Span {
    key.as_expression().map_or_else(|| key.span(), |key| key.without_parentheses().span())
}

/// `accessibility static <last> ` in front of the rewritten member.
fn modifiers(accessibility: Option<TSAccessibility>, is_static: bool, last: &str) -> String {
    let accessibility = match accessibility {
        Some(TSAccessibility::Private) => "private",
        Some(TSAccessibility::Protected) => "protected",
        Some(TSAccessibility::Public) => "public",
        None => "",
    };
    let is_static = if is_static { " static" } else { "" };
    format!("{accessibility}{is_static} {last} ").trim_start().to_string()
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires literals on classes to be exposed in one way, as fields or as getters.
    ///
    /// ### Why is this bad?
    ///
    /// Two ways to say the same thing make classes harder to read.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// class Foo {
    ///   get name() {
    ///     return "foo";
    ///   }
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// class Foo {
    ///   readonly name = "foo";
    /// }
    /// ```
    ClassLiteralPropertyStyle,
    typescript,
    style,
    tokens,
    suggestion,
    config = Style,
    version = "1.100.0",
    short_description = "Enforce that literals on classes are exposed in a consistent style.",
);

impl Rule for ClassLiteralPropertyStyle {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Style>>(value)
            .map(|style| Self(style.into_inner()))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            AstKind::Class(class) if self.0 == Style::Fields => {
                for element in &class.body.body {
                    if let ClassElement::MethodDefinition(method) = element {
                        check_getter(class, method, ctx);
                    }
                }
            }
            _ => {}
        }
    }

    fn run_once(&self, ctx: &LintContext) {
        if self.0 != Style::Getters {
            return;
        }
        let excluded = assigned_in_constructors(ctx);
        for node in ctx.nodes().iter() {
            let AstKind::Class(class) = node.kind() else { continue };
            for element in &class.body.body {
                if let ClassElement::PropertyDefinition(property) = element {
                    check_field(class, property, &excluded, ctx);
                }
            }
        }
    }
}

/// Reports a getter that only returns a literal.
fn check_getter<'a>(class: &'a Class<'a>, method: &'a MethodDefinition<'a>, ctx: &LintContext<'a>) {
    if method.r#type != MethodDefinitionType::MethodDefinition
        || method.kind != MethodDefinitionKind::Get
        || method.r#override
    {
        return;
    }
    let Some(body) = &method.value.body else { return };
    // ESTree keeps directives among the statements
    if !body.directives.is_empty() {
        return;
    }
    let Some(Statement::ReturnStatement(statement)) = body.statements.first() else { return };
    let Some(argument) = &statement.argument else { return };
    if !is_supported_literal(argument) {
        return;
    }
    let name = static_member_value(&method.key, ctx);
    let has_setter = name.as_ref().is_some_and(|name| {
        !name.is_empty()
            && class.body.body.iter().any(|element| {
                matches!(
                    element,
                    ClassElement::MethodDefinition(other)
                        if other.r#type == MethodDefinitionType::MethodDefinition
                            && other.kind == MethodDefinitionKind::Set
                            && static_member_value(&other.key, ctx).as_ref() == Some(name)
                )
            })
    });
    if has_setter {
        return;
    }
    let diagnostic = OxcDiagnostic::warn("Literals should be exposed using readonly fields.")
        .with_label(key_span(&method.key));
    if !method.decorators.is_empty() {
        return ctx.diagnostic(diagnostic);
    }
    ctx.diagnostic_with_suggestion(diagnostic, |fixer| {
        let key = ctx.source_range(key_span(&method.key));
        let key = if method.key.is_computed() { format!("[{key}]") } else { key.to_string() };
        let before = method.value.return_type.as_ref().map_or(body.span, |ty| ty.span);
        let source_code = ctx.source_code();
        let paren_end = source_code.token_before(before.start).map_or(before.start, Token::end);
        let between = &ctx.source_text()[paren_end as usize..body.span.start as usize];
        let value = ctx.source_range(argument.without_parentheses().span());
        let modifiers = modifiers(method.accessibility, method.r#static, "readonly");
        fixer
            .replace(method.span, format!("{modifiers}{key}{between}= {value};"))
            .with_message("Replace the literals with readonly fields.")
    });
}

/// Names that a constructor writes to on `this`, with the class body around the `this`.
///
/// A field of that name cannot become a getter.
fn assigned_in_constructors(ctx: &LintContext) -> FxHashSet<(NodeId, String)> {
    let mut excluded = FxHashSet::default();
    for node in ctx.nodes().iter() {
        if !matches!(node.kind(), AstKind::ThisExpression(_)) {
            continue;
        }
        let parent = estree_nodes::parent(node.id(), ctx);
        let Some(member) = parent.kind().as_member_expression_kind() else { continue };
        // The closest function around the access has to be the constructor itself
        let mut ancestors = ctx.nodes().ancestors(parent.id());
        let function = ancestors.find(|ancestor| {
            matches!(ancestor.kind(), AstKind::ArrowFunctionExpression(_) | AstKind::Function(_))
        });
        let Some(function) = function else { continue };
        let is_constructor = matches!(
            function.kind(),
            AstKind::Function(function) if function.r#type == FunctionType::FunctionExpression
        ) && matches!(
            ctx.nodes().parent_kind(function.id()),
            AstKind::MethodDefinition(method) if method.kind == MethodDefinitionKind::Constructor
        );
        if !is_constructor || !is_assignee(parent.id(), ctx) {
            continue;
        }
        let name = match member {
            MemberExpressionKind::Static(member) => Some(member.property.name.to_string()),
            MemberExpressionKind::PrivateField(member) => Some(member.field.name.to_string()),
            MemberExpressionKind::Computed(member) => {
                static_value(&member.expression, ctx).and_then(|value| to_string(&value))
            }
        };
        let Some(name) = name.filter(|name| !name.is_empty()) else { continue };
        let body = ctx
            .nodes()
            .ancestors(node.id())
            .find(|ancestor| matches!(ancestor.kind(), AstKind::ClassBody(_)));
        if let Some(body) = body {
            excluded.insert((body.id(), name));
        }
    }
    excluded
}

/// Reports a `readonly` field that holds a literal.
fn check_field<'a>(
    class: &'a Class<'a>,
    property: &'a PropertyDefinition<'a>,
    excluded: &FxHashSet<(NodeId, String)>,
    ctx: &LintContext<'a>,
) {
    if property.r#type != PropertyDefinitionType::PropertyDefinition
        || !property.readonly
        || property.declare
        || property.r#override
    {
        return;
    }
    let Some(value) = &property.value else { return };
    if !is_supported_literal(value) {
        return;
    }
    if let Some(name) = static_member_value(&property.key, ctx)
        && !name.is_empty()
        && excluded.contains(&(class.body.node_id.get(), name))
    {
        return;
    }
    let diagnostic = OxcDiagnostic::warn("Literals should be exposed using getters.")
        .with_label(key_span(&property.key));
    ctx.diagnostic_with_suggestion(diagnostic, |fixer| {
        let key = ctx.source_range(key_span(&property.key));
        let key = if property.key.is_computed() { format!("[{key}]") } else { key.to_string() };
        let value = ctx.source_range(value.without_parentheses().span());
        let modifiers = modifiers(property.accessibility, property.r#static, "get");
        fixer
            .replace(property.span, format!("{modifiers}{key}() {{ return {value}; }}"))
            .with_message("Replace the literals with getters.")
    });
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<ClassLiteralPropertyStyle>();
}
