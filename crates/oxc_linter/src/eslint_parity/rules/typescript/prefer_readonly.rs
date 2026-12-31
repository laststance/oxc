use rustc_hash::FxHashSet;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use oxc_ast::{
    AstKind,
    ast::{
        ChainElement, Class, ClassElement, Decorator, Expression, FormalParameter,
        MethodDefinitionKind, PropertyDefinition, PropertyKey, TSAccessibility,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Token;
use oxc_span::{GetSpan, Span};
use oxc_syntax::number::ToJsString;
use oxc_type_aware::{
    ast::{Kind as TsKind, Node, is_assignment_operator},
    checker::{Checker, ObjectFlags, Type, TypeFlags},
    core::P,
};

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        scope_manager::DefinitionKind,
        ts_api_utils::{is_object_flag_set, is_object_type, is_type_flag_set},
        type_utils::TypeText,
        typescript::{get_static_string, unparenthesized},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct PreferReadonly(Config);

#[derive(Debug, Default, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Config {
    /// Whether to only check members that get an arrow function where they are declared.
    only_inline_lambdas: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires `readonly` on private members that no code changes after the constructor.
    ///
    /// ### Why is this bad?
    ///
    /// With `readonly`, a reader knows that the value stays, and TypeScript reports a change by
    /// mistake.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// class Counter {
    ///   private step = 1;
    ///
    ///   next(value: number) {
    ///     return value + this.step;
    ///   }
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// class Counter {
    ///   private readonly step = 1;
    ///
    ///   next(value: number) {
    ///     return value + this.step;
    ///   }
    /// }
    /// ```
    PreferReadonly,
    typescript,
    style,
    fix,
    tokens,
    types,
    config = Config,
    version = "1.100.0",
    short_description = "Require private members to be marked as `readonly` if they're never modified outside of the constructor.",
);

impl Rule for PreferReadonly {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::error::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn to_configuration(&self) -> Option<Result<serde_json::Value, serde_json::Error>> {
        Some(serde_json::to_value(&self.0))
    }

    fn run_once(&self, ctx: &LintContext) {
        // Classes around the current node, the innermost one last
        let mut classes: Vec<ClassScope> = vec![];
        for node in ctx.nodes() {
            let start = node.kind().span().start;
            while classes.last().is_some_and(|class| class.class.span.end <= start) {
                classes.pop().unwrap().report(ctx);
            }
            match node.kind() {
                AstKind::Class(class) => classes.push(self.class_scope(class, ctx)),
                AstKind::StaticMemberExpression(_) | AstKind::PrivateFieldExpression(_) => {
                    if let Some(class) = classes.last_mut() {
                        let node = ctx.types().ts_node(node.kind());
                        if is_modified(node) {
                            class.add_modification(node, None, ctx);
                        }
                    }
                }
                AstKind::ComputedMemberExpression(member) => {
                    let Some(class) = classes.last_mut() else { continue };
                    let node = ctx.types().ts_node(node.kind());
                    if is_left_of_assignment(node)
                        && let Some(name) = get_static_string(&member.expression, ctx)
                    {
                        class.add_modification(node, Some(name), ctx);
                    }
                }
                _ => {}
            }
        }
        while let Some(class) = classes.pop() {
            class.report(ctx);
        }
    }
}

fn is_left_of_assignment(node: P<Node>) -> bool {
    node.parent().is_some_and(|parent| {
        parent.kind() == TsKind::BinaryExpression && {
            let parent = parent.as_binary_expression();
            parent.left == node && is_assignment_operator(parent.operator_token.kind())
        }
    })
}

/// Whether the code writes to `a.b` or deletes it.
fn is_modified(node: P<Node>) -> bool {
    let Some(parent) = node.parent() else { return false };
    match parent.kind() {
        TsKind::BinaryExpression => is_left_of_assignment(node),
        TsKind::DeleteExpression | TsKind::PostfixUnaryExpression => true,
        TsKind::PrefixUnaryExpression => matches!(
            parent.as_prefix_unary_expression().operator,
            TsKind::PlusPlusToken | TsKind::MinusMinusToken
        ),
        _ => is_in_destructuring_assignment(node),
    }
}

/// Whether `a.b` is a target in `[a.b] = c` or `{ d: a.b } = c`. The original misses deeper ones.
fn is_in_destructuring_assignment(node: P<Node>) -> bool {
    let Some(mut current) = node.parent() else { return false };
    while let Some(parent) = current.parent() {
        let is_pattern = match parent.kind() {
            TsKind::ObjectLiteralExpression
            | TsKind::ArrayLiteralExpression
            | TsKind::SpreadAssignment => true,
            TsKind::SpreadElement => {
                parent.parent().is_some_and(|outer| outer.kind() == TsKind::ArrayLiteralExpression)
            }
            _ => false,
        };
        if !is_pattern {
            return parent.kind() == TsKind::BinaryExpression
                && current.kind() != TsKind::PropertyAccessExpression
                && parent.as_binary_expression().left == current
                && parent.as_binary_expression().operator_token.kind() == TsKind::EqualsToken;
        }
        current = parent;
    }
    false
}

/// A private member that could be `readonly`.
#[derive(Clone, Copy)]
enum Member<'a> {
    Property(&'a PropertyDefinition<'a>),
    Parameter(&'a FormalParameter<'a>),
}

/// What an expression stands for, seen from the class.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Relation {
    ClassAndInstance,
    Class,
    Instance,
    None,
}

/// Members by name, in the order of the code.
type Members<'a> = Vec<(String, Member<'a>)>;

struct ClassScope<'a> {
    class: &'a Class<'a>,
    ty: P<Type>,
    members: Members<'a>,
    statics: Members<'a>,
    /// Names of members that some code changes after the constructor.
    modified_members: FxHashSet<String>,
    modified_statics: FxHashSet<String>,
    modified_in_constructor: FxHashSet<String>,
}

fn set<'a>(members: &mut Members<'a>, name: String, member: Member<'a>) {
    match members.iter_mut().find(|(other, _)| *other == name) {
        Some((_, old)) => *old = member,
        None => members.push((name, member)),
    }
}

impl PreferReadonly {
    fn class_scope<'a>(&self, class: &'a Class<'a>, ctx: &LintContext<'a>) -> ClassScope<'a> {
        let ty = ctx.types().type_at(AstKind::Class(class));
        let ty = if ty.is_intersection() { ty.types()[0] } else { ty };
        let (mut members, mut statics) = (vec![], vec![]);
        let is_checked = |value: Option<&Expression<'a>>| {
            !self.0.only_inline_lambdas
                || value.is_none_or(|it| matches!(it, Expression::ArrowFunctionExpression(_)))
        };
        for element in &class.body.body {
            match element {
                ClassElement::PropertyDefinition(it) => {
                    let is_private = it.accessibility == Some(TSAccessibility::Private)
                        || it.key.is_private_identifier();
                    if is_private
                        && !it.readonly
                        && is_checked(it.value.as_ref())
                        && let Some(name) = member_name(&it.key, ctx)
                    {
                        let group = if it.r#static { &mut statics } else { &mut members };
                        set(group, name, Member::Property(it));
                    }
                }
                ClassElement::MethodDefinition(it)
                    if it.kind == MethodDefinitionKind::Constructor =>
                {
                    for parameter in &it.value.params.items {
                        if parameter.accessibility == Some(TSAccessibility::Private)
                            && !parameter.readonly
                            && is_checked(parameter.initializer.as_deref())
                            && let Some(name) = parameter.pattern.get_identifier_name()
                        {
                            set(&mut members, name.to_string(), Member::Parameter(parameter));
                        }
                    }
                }
                _ => {}
            }
        }
        ClassScope {
            class,
            ty,
            members,
            statics,
            modified_members: FxHashSet::default(),
            modified_statics: FxHashSet::default(),
            modified_in_constructor: FxHashSet::default(),
        }
    }
}

fn is_symbol(object: &Expression<'_>) -> bool {
    matches!(object, Expression::Identifier(it) if it.name == "Symbol")
}

/// Name of a member as TypeScript keeps it, or `None` if only the running code knows it.
fn member_name(key: &PropertyKey<'_>, ctx: &LintContext<'_>) -> Option<String> {
    Some(match key {
        PropertyKey::StaticIdentifier(it) => it.name.to_string(),
        PropertyKey::PrivateIdentifier(it) => format!("#{}", it.name),
        PropertyKey::StaticStringLiteral(it) => it.value.display().to_string(),
        PropertyKey::StaticNumericLiteral(it) => it.value.to_js_string(),
        key => match key.as_expression()? {
            Expression::NumericLiteral(it) => it.value.to_js_string(),
            Expression::StaticMemberExpression(it) if is_symbol(&it.object) => {
                ctx.source_range(it.span).to_string()
            }
            // `Symbol?.iterator` names the same member for TypeScript
            Expression::ChainExpression(it) => match &it.expression {
                ChainElement::StaticMemberExpression(member) if is_symbol(&member.object) => {
                    ctx.source_range(it.span).to_string()
                }
                _ => return None,
            },
            _ => return None,
        },
    })
}

/// Whether the closest function around the node is the constructor of the class.
fn is_directly_in_constructor(node: P<Node>) -> bool {
    let mut parent = node.parent();
    while let Some(ancestor) = parent {
        match ancestor.kind() {
            TsKind::Constructor => return true,
            TsKind::ArrowFunction
            | TsKind::FunctionDeclaration
            | TsKind::FunctionExpression
            | TsKind::MethodDeclaration
            | TsKind::GetAccessor
            | TsKind::SetAccessor
            | TsKind::ClassDeclaration
            | TsKind::ClassExpression => return false,
            _ => parent = ancestor.parent(),
        }
    }
    false
}

impl<'a> ClassScope<'a> {
    /// @param `access` - `a.b` or `a['b']`.
    /// @param `name` - The name in brackets, or `None` for `a.b`.
    fn add_modification(&mut self, access: P<Node>, name: Option<String>, ctx: &LintContext<'a>) {
        let name = name.or_else(|| access.name().map(|name| name.text().to_string()));
        let (Some(object), Some(name)) = (access.expression(), name) else { return };
        let mut checker = ctx.types().checker();
        let ty = checker.get_type_at_location(object);
        let relation = self.relation(&mut checker, ty);
        if relation == Relation::Instance && is_directly_in_constructor(access) {
            self.modified_in_constructor.insert(name);
            return;
        }
        if matches!(relation, Relation::Instance | Relation::ClassAndInstance) {
            self.modified_members.insert(name.clone());
        }
        if matches!(relation, Relation::Class | Relation::ClassAndInstance) {
            self.modified_statics.insert(name);
        }
    }

    fn relation(&self, checker: &mut Checker, ty: P<Type>) -> Relation {
        if ty.is_intersection() {
            let mut result = Relation::None;
            for part in ty.types() {
                result = match (result, self.relation(checker, *part)) {
                    (Relation::Instance, Relation::Class)
                    | (Relation::Class, Relation::Instance) => return Relation::ClassAndInstance,
                    (_, relation @ (Relation::Class | Relation::Instance)) => relation,
                    (result, _) => result,
                };
            }
            return result;
        }
        // Private members are only in reach if all parts are the class or an instance of it
        if ty.is_union() {
            return self.relation(checker, ty.types()[0]);
        }
        if ty.symbol().is_none() || !is_or_extends(checker, ty, self.ty) {
            return Relation::None;
        }
        if is_object_type(ty) && is_object_flag_set(ty, ObjectFlags::Anonymous) {
            return Relation::Class;
        }
        Relation::Instance
    }

    fn report(self, ctx: &LintContext<'a>) {
        let members = self.members.iter().filter(|(name, _)| !self.modified_members.contains(name));
        let statics = self.statics.iter().filter(|(name, _)| !self.modified_statics.contains(name));
        for (_, member) in members.chain(statics) {
            match member {
                Member::Property(it) => self.report_property(it, ctx),
                Member::Parameter(it) => report_parameter(it, ctx),
            }
        }
    }

    fn report_property(&self, property: &'a PropertyDefinition<'a>, ctx: &LintContext<'a>) {
        let source = ctx.source_code();
        // Only a key in brackets is an expression
        let is_computed = property.key.as_expression().is_some();
        let key = match property.key.as_expression() {
            Some(expression) => unparenthesized(expression).span(),
            None => property.key.span(),
        };
        let start = start_without_decorators(property.span.start, &property.decorators, ctx);
        let end = if is_computed {
            source.find_token_after(key.end, |token| source.value(token) == "]")
        } else {
            None
        };
        let end = end.map_or(key.end, Token::end);
        // `readonly` goes in front of the `[`
        let target = if is_computed { source.token_before(key.start) } else { None };
        let target = target.map_or(key.start, Token::start);
        let annotation = self.new_annotation(property, ctx);
        let diagnostic = never_reassigned(ctx.source_range(key), Span::new(start, end));
        ctx.diagnostic_with_fix(diagnostic, |fixer| {
            let fixer = fixer.for_multifix();
            let mut fix = fixer.new_fix_with_capacity(2);
            fix.push(fixer.insert_text_before_range(Span::empty(target), "readonly "));
            if let Some(ty) = annotation {
                fix.push(fixer.insert_text_after_range(key, format!(": {ty}")));
            }
            fix.with_message("Add `readonly`.")
        });
    }

    /// The type that the member would lose. With `readonly`, `a = 1` has the type `1`.
    ///
    /// It only matters if the constructor gives the member another value.
    fn new_annotation(
        &self,
        property: &'a PropertyDefinition<'a>,
        ctx: &LintContext<'a>,
    ) -> Option<String> {
        let PropertyKey::StaticIdentifier(name) = &property.key else { return None };
        let value = property.value.as_ref().filter(|_| property.type_annotation.is_none())?;
        if !self.modified_in_constructor.contains(name.name.as_str()) {
            return None;
        }
        let types = ctx.types();
        let ty = types.type_at(AstKind::PropertyDefinition(property));
        let value_type = types.type_of(value);
        if ty == value_type || !is_type_flag_set(value_type, TypeFlags::Literal) {
            return None;
        }
        let text = types.checker().type_text(ty);
        // The name of an enum has to mean the same at this place
        if is_type_flag_set(value_type, TypeFlags::EnumLiteral) {
            let scopes = ctx.scope_manager();
            let scope = scopes.scope_of(property.node_id.get(), ctx);
            let variable = scopes.variable_by_name(scope, &text)?;
            let definition = scopes.variables[variable].defs.iter().find(|definition| {
                !matches!(
                    definition.kind,
                    DefinitionKind::Variable
                        | DefinitionKind::FunctionName
                        | DefinitionKind::Parameter
                        | DefinitionKind::CatchClause
                )
            })?;
            if types.type_at(ctx.nodes().kind(definition.node)) != ty {
                return None;
            }
        }
        Some(text)
    }
}

fn never_reassigned(name: &str, span: Span) -> OxcDiagnostic {
    OxcDiagnostic::warn(format!("Member '{name}' is never reassigned; mark it as `readonly`."))
        .with_label(span)
}

fn start_without_decorators(
    start: u32,
    decorators: &[Decorator<'_>],
    ctx: &LintContext<'_>,
) -> u32 {
    decorators
        .last()
        .and_then(|decorator| ctx.source_code().token_after(decorator.span.end))
        .map_or(start, Token::start)
}

fn report_parameter<'a>(parameter: &'a FormalParameter<'a>, ctx: &LintContext<'a>) {
    let pattern = parameter.pattern.span();
    // In ESTree, the name goes up to the end of the type
    let end = match &parameter.type_annotation {
        Some(annotation) => annotation.span.end,
        None if parameter.optional => parameter.span.end,
        None => pattern.end,
    };
    let name = ctx.source_range(Span::new(pattern.start, end));
    let start = start_without_decorators(parameter.span.start, &parameter.decorators, ctx);
    let diagnostic = never_reassigned(name, Span::new(start, pattern.end));
    ctx.diagnostic_with_fix(diagnostic, |fixer| {
        fixer.insert_text_before_range(pattern, "readonly ")
    });
}

/// `typeIsOrHasBaseType(type, class)`, which compares names.
fn is_or_extends(checker: &mut Checker, ty: P<Type>, class: P<Type>) -> bool {
    let Some(class) = class.symbol() else { return false };
    let has_name = |ty: P<Type>| ty.symbol().is_some_and(|symbol| symbol.name() == class.name());
    has_name(ty)
        || ty.object_flags().intersects(ObjectFlags::ClassOrInterface)
            && checker.get_base_types(ty).iter().any(|base| has_name(*base))
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<PreferReadonly>();
}
