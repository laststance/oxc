use cow_utils::CowUtils;

use oxc_ast::{AstKind, ast::*};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};
use oxc_type_aware::{
    ast::{Kind as TsKind, Node},
    checker::{Checker, Type, TypeFlags},
    core::P,
};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        ts_api_utils::{
            is_numeric_property_name, is_type_flag_set, literal_text, union_constituents,
        },
        type_utils::{is_builtin_symbol_like_recurser, is_symbol_from_default_library},
        typescript::{
            constrained_type_of, get_static_property_name, type_constituent_tokens,
            unparenthesized, without_type_parentheses,
        },
    },
    fixer::RuleFixer,
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoUnusedDestructureTypeProperties;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows members in the type of a destructuring pattern that the pattern does not take out.
    ///
    /// ### Why is this bad?
    ///
    /// Callers have to pass a value that nothing reads.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// function greet({ name }: { name: string; age: number }) {
    ///   return `Hello ${name}`;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// function greet({ name }: { name: string }) {
    ///   return `Hello ${name}`;
    /// }
    /// ```
    NoUnusedDestructureTypeProperties,
    typescript,
    nursery,
    suggestion,
    tokens,
    types,
    version = "1.100.0",
    short_description = "Disallow members of inline object types that are never destructured.",
);

impl Rule for NoUnusedDestructureTypeProperties {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let (pattern, initializer) = match node.kind() {
            AstKind::VariableDeclarator(it) if it.type_annotation.is_some() => {
                (&it.id, it.init.as_ref())
            }
            AstKind::FormalParameter(it) if it.type_annotation.is_some() => {
                (&it.pattern, it.initializer.as_deref())
            }
            _ => return,
        };
        if !matches!(pattern, BindingPattern::ObjectPattern(_) | BindingPattern::ArrayPattern(_))
            || ctx.source_type().is_typescript_definition()
            || is_in_ambient_declaration(node, ctx)
        {
            return;
        }
        let Some(ty) = ctx.types().ts_node(node.kind()).type_node() else { return };
        let checker = PatternChecker { ctx };
        let mut unused = checker.check(pattern, without_type_parentheses(ty));
        limit_fixes(&mut unused, initializer);
        if unused.is_empty() {
            return;
        }

        // What a type parameter becomes depends on members that mention it, so they are in use
        let references = inference_references(node, ctx);
        for member in unused {
            let is_inferred_from = references.iter().any(|reference| {
                member.affected.iter().any(|span| span.contains_inclusive(*reference))
            });
            if is_inferred_from {
                continue;
            }
            let (kind, key) = (member.kind, &member.key);
            let diagnostic = OxcDiagnostic::warn(format!(
                "This type declares {kind} '{key}', but the destructuring pattern never uses it."
            ))
            .with_label(member.span);
            let Some(ranges) = member.fix else {
                ctx.diagnostic(diagnostic);
                continue;
            };
            let fixer = RuleFixer::new(crate::fixer::FixKind::Suggestion, ctx).for_multifix();
            let mut fix = fixer.new_fix_with_capacity(ranges.len());
            for range in ranges {
                fix.push(fixer.delete_range(range));
            }
            let message = format!("Remove {kind} '{key}' from the type.");
            ctx.diagnostic_with_suggestions(diagnostic, [fix.with_message(message)]);
        }
    }
}

/// Whether nothing destructures here, because the code only describes other code.
fn is_in_ambient_declaration(node: &AstNode<'_>, ctx: &LintContext<'_>) -> bool {
    let is_declared = ctx.nodes().ancestor_kinds(node.id()).any(|ancestor| match ancestor {
        AstKind::TSExternalModuleDeclaration(it) => it.declare,
        AstKind::TSNamespaceDeclaration(it) => it.declare,
        AstKind::TSGlobalDeclaration(it) => it.declare,
        AstKind::VariableDeclaration(it) => it.declare,
        _ => false,
    });
    is_declared
        || matches!(node.kind(), AstKind::FormalParameter(_))
            && function_of(node.id(), ctx).is_none()
}

/// The function with a body that a parameter belongs to.
fn function_of<'c, 'a>(parameter: NodeId, ctx: &'c LintContext<'a>) -> Option<&'c AstNode<'a>> {
    let function = ctx.nodes().parent_node(ctx.nodes().parent_node(parameter).id());
    match function.kind() {
        AstKind::Function(it) => it.body.is_some().then_some(function),
        AstKind::ArrowFunctionExpression(_) => Some(function),
        _ => None,
    }
}

/// Places that mention a type parameter of the function, or of the class for a constructor.
fn inference_references(node: &AstNode<'_>, ctx: &LintContext<'_>) -> Vec<Span> {
    let Some(function) = function_of(node.id(), ctx) else { return vec![] };
    let mut declarations = vec![match function.kind() {
        AstKind::Function(it) => it.type_parameters.as_deref(),
        AstKind::ArrowFunctionExpression(it) => it.type_parameters.as_deref(),
        _ => None,
    }];
    let parent = ctx.nodes().parent_node(function.id());
    if let AstKind::MethodDefinition(it) = parent.kind()
        && it.kind == MethodDefinitionKind::Constructor
        && let AstKind::Class(class) =
            ctx.nodes().parent_kind(ctx.nodes().parent_node(parent.id()).id())
    {
        declarations.push(class.type_parameters.as_deref());
    }
    let scopes = ctx.scope_manager();
    declarations
        .into_iter()
        .flatten()
        .flat_map(|declaration| &declaration.params)
        .flat_map(|parameter| scopes.declared_variables(parameter.node_id.get()))
        .flat_map(|variable| &scopes.variables[*variable].references)
        .map(|reference| scopes.references[*reference].identifier.span)
        .collect()
}

struct UnusedMember {
    span: Span,
    kind: &'static str,
    key: String,
    /// Places to remove, or `None` if that would change more than the type.
    fix: Option<Vec<Span>>,
    /// Places whose types change without the member.
    affected: Vec<Span>,
    /// Whether only optional members would be left.
    leaves_weak_type: bool,
}

/// Drops the fixes that could make the default value an error.
fn limit_fixes(unused: &mut [UnusedMember], initializer: Option<&Expression<'_>>) {
    let has_object = initializer.is_some_and(contains_object_literal);
    for member in unused {
        if has_object || initializer.is_some() && member.leaves_weak_type {
            member.fix = None;
        }
    }
}

fn contains_object_literal(expression: &Expression<'_>) -> bool {
    let contains = contains_object_literal;
    match unparenthesized(expression) {
        Expression::ArrayExpression(it) => it.elements.iter().any(|element| match element {
            ArrayExpressionElement::SpreadElement(it) => contains(&it.argument),
            element => element.as_expression().is_some_and(contains),
        }),
        Expression::ConditionalExpression(it) => {
            contains(&it.consequent) || contains(&it.alternate)
        }
        Expression::LogicalExpression(it) => contains(&it.left) || contains(&it.right),
        Expression::ObjectExpression(it) => !it.properties.is_empty(),
        Expression::SequenceExpression(it) => it.expressions.last().is_some_and(contains),
        Expression::AssignmentExpression(it) => contains(&it.right),
        Expression::AwaitExpression(it) => contains(&it.argument),
        Expression::TSAsExpression(it) => contains(&it.expression),
        Expression::TSNonNullExpression(it) => contains(&it.expression),
        Expression::TSSatisfiesExpression(it) => contains(&it.expression),
        Expression::TSTypeAssertion(it) => contains(&it.expression),
        _ => false,
    }
}

#[derive(Clone, PartialEq, Eq)]
enum Name {
    Text(String),
    /// A `unique symbol`.
    Symbol(P<Type>),
}

/// A property key: a name in the code, or the type of a computed key.
#[derive(Clone)]
struct Key {
    name: Option<Name>,
    ty: Option<P<Type>>,
    is_numeric: bool,
}

impl Key {
    fn of_type(ty: P<Type>) -> Self {
        let name = literal_text(ty).map(Name::Text).or_else(|| {
            is_type_flag_set(ty, TypeFlags::UniqueESSymbol).then_some(Name::Symbol(ty))
        });
        Self { name, ty: Some(ty), is_numeric: is_type_flag_set(ty, TypeFlags::NumberLiteral) }
    }

    fn of_text(text: impl Into<String>, is_numeric: bool) -> Self {
        Self { name: Some(Name::Text(text.into())), ty: None, is_numeric }
    }

    fn text(&self) -> Option<&str> {
        match &self.name {
            Some(Name::Text(text)) => Some(text),
            _ => None,
        }
    }

    fn matches(&self, checker: &mut Checker, target: P<Type>) -> bool {
        match (self.ty, self.text()) {
            (Some(ty), _) => checker.is_type_assignable_to_exported(ty, target),
            (None, Some(text)) => name_matches_type(text, self.is_numeric, target),
            _ => false,
        }
    }

    /// Whether a computed key of this type can name this member.
    fn might_be(&self, checker: &mut Checker, ty: P<Type>) -> bool {
        if self.matches(checker, ty) {
            return true;
        }
        let Some(text) = self.text() else { return false };
        if name_matches_type(text, false, ty) {
            return true;
        }
        let (string, number) = (checker.get_string_type(), checker.get_number_type());
        !is_type_flag_set(ty, TypeFlags::TemplateLiteral)
            && (checker.is_type_assignable_to_exported(ty, string)
                || checker.is_type_assignable_to_exported(ty, number))
    }
}

fn types_overlap(checker: &mut Checker, a: P<Type>, b: P<Type>) -> bool {
    let (string, number) = (checker.get_string_type(), checker.get_number_type());
    checker.is_type_assignable_to_exported(a, b)
        || checker.is_type_assignable_to_exported(b, a)
        || is_type_flag_set(b, TypeFlags::String)
            && checker.is_type_assignable_to_exported(a, number)
        || is_type_flag_set(b, TypeFlags::Number)
            && checker.is_type_assignable_to_exported(a, string)
}

/// Whether TypeScript lets a key with this name be of the type.
fn name_matches_type(name: &str, is_numeric: bool, ty: P<Type>) -> bool {
    if ty.is_intersection() {
        return ty.types().iter().all(|part| name_matches_type(name, is_numeric, *part));
    }
    // `string` also takes numbers
    if is_type_flag_set(ty, TypeFlags::Any | TypeFlags::String) {
        return true;
    }
    if is_type_flag_set(ty, TypeFlags::Number) {
        return is_numeric;
    }
    if is_type_flag_set(ty, TypeFlags::TemplateLiteral) {
        return !is_numeric && matches_template_literal(name, ty);
    }
    !is_numeric
        && is_type_flag_set(ty, TypeFlags::StringMapping)
        && matches_string_mapping(name, ty)
}

/// Whether text stays the same under a type such as `Uppercase<string>`.
fn matches_string_mapping(text: &str, ty: P<Type>) -> bool {
    fn change_first(text: &str, change: impl Fn(&str) -> String) -> String {
        let length = text.chars().next().map_or(0, char::len_utf8);
        change(&text[..length]) + &text[length..]
    }
    let mut mappings = vec![];
    let mut target = ty;
    while is_type_flag_set(target, TypeFlags::StringMapping) {
        mappings.push(target.symbol().map_or("", |symbol| symbol.name()));
        let Some(inner) = target.as_string_mapping_type().target() else { return false };
        target = inner;
    }
    let mapped = mappings.iter().rev().fold(text.to_string(), |text, mapping| match *mapping {
        "Capitalize" => change_first(&text, |it| it.cow_to_uppercase().into_owned()),
        "Uncapitalize" => change_first(&text, |it| it.cow_to_lowercase().into_owned()),
        "Lowercase" => text.cow_to_lowercase().into_owned(),
        _ => text.cow_to_uppercase().into_owned(),
    });
    mapped == text && name_matches_type(text, false, target)
}

/// Matches text the way TypeScript does. Each placeholder takes the text up to the next fixed part,
/// or one character if another placeholder follows.
fn matches_template_literal(text: &str, ty: P<Type>) -> bool {
    let texts = ty.as_template_literal_type().texts();
    let (Some(start), Some(end)) = (texts.first(), texts.last()) else { return false };
    let Some(mut rest) = text.strip_prefix(start).and_then(|text| text.strip_suffix(end)) else {
        return false;
    };
    let mut parts = vec![];
    for delimiter in &texts[1..texts.len() - 1] {
        let index = if delimiter.is_empty() {
            rest.chars().next().map(char::len_utf8)
        } else {
            rest.find(delimiter)
        };
        let Some(index) = index else { return false };
        parts.push(&rest[..index]);
        rest = &rest[index + delimiter.len()..];
    }
    parts.push(rest);
    parts.iter().zip(ty.types()).all(|(part, ty)| {
        if is_type_flag_set(*ty, TypeFlags::Number) {
            use oxc_ecmascript::StringToNumber;
            return !part.is_empty() && part.string_to_number().is_finite();
        }
        if is_type_flag_set(*ty, TypeFlags::BigInt) {
            return is_big_int_text(part);
        }
        name_matches_type(part, false, *ty)
    })
}

fn is_big_int_text(text: &str) -> bool {
    let digits = text.strip_prefix('-').unwrap_or(text);
    let has_only = |digits: &str, radix: u32| {
        !digits.is_empty() && digits.chars().all(|digit| digit.is_digit(radix))
    };
    match digits.get(..2) {
        Some("0b" | "0B") => has_only(&digits[2..], 2),
        Some("0o" | "0O") => has_only(&digits[2..], 8),
        Some("0x" | "0X") => has_only(&digits[2..], 16),
        _ => digits == "0" || !digits.starts_with('0') && has_only(digits, 10),
    }
}

/// Patterns by the type that they take apart, in the order of the code.
type NestedPatterns<'a> = Vec<(P<Node>, Vec<&'a BindingPattern<'a>>)>;

fn add_nested<'a>(nested: &mut NestedPatterns<'a>, ty: P<Node>, pattern: &'a BindingPattern<'a>) {
    match nested.iter_mut().find(|(node, _)| *node == ty) {
        Some((_, patterns)) => {
            if !patterns.iter().any(|it| it.span() == pattern.span()) {
                patterns.push(pattern);
            }
        }
        None => nested.push((ty, vec![pattern])),
    }
}

fn is_index_signature(member: P<Node>) -> bool {
    member.kind() == TsKind::IndexSignature
}

fn is_property(member: P<Node>) -> bool {
    matches!(
        member.kind(),
        TsKind::PropertySignature
            | TsKind::MethodSignature
            | TsKind::GetAccessor
            | TsKind::SetAccessor
    )
}

fn is_optional(member: P<Node>) -> bool {
    matches!(member.kind(), TsKind::PropertySignature | TsKind::MethodSignature)
        && member.question_token().is_some()
}

fn leaves_weak_type(members: &[P<Node>], removed: &[P<Node>]) -> bool {
    let mut left = members.iter().filter(|member| !removed.contains(member)).peekable();
    left.peek().is_some() && left.all(|member| is_property(*member) && is_optional(*member))
}

/// The name inside of `[…]`, without parentheses.
fn computed_name(name: P<Node>) -> Option<P<Node>> {
    if name.kind() != TsKind::ComputedPropertyName {
        return None;
    }
    let mut inner = name.expression()?;
    while inner.kind() == TsKind::ParenthesizedExpression {
        inner = inner.expression()?;
    }
    Some(inner)
}

/// The key of a member, or `None` if its name is only known when the code runs.
fn member_key(checker: &mut Checker, member: P<Node>) -> Option<Key> {
    let name = member.name()?;
    let key = if let Some(name) = computed_name(name) {
        Key::of_type(checker.get_type_at_location(name))
    } else {
        Key::of_text(name.text(), name.kind() == TsKind::NumericLiteral)
    };
    key.name.is_some().then_some(key)
}

struct PatternChecker<'c, 'a> {
    ctx: &'c LintContext<'a>,
}

impl<'a> PatternChecker<'_, 'a> {
    fn span(&self, node: P<Node>) -> Span {
        Span::new(self.ctx.types().start_of(node), node.end().expect_source("a parsed node"))
    }

    fn text(&self, node: P<Node>) -> &'a str {
        self.ctx.source_range(self.span(node))
    }

    fn check(&self, pattern: &'a BindingPattern<'a>, ty: P<Node>) -> Vec<UnusedMember> {
        if let BindingPattern::AssignmentPattern(it) = pattern {
            let mut unused = self.check(&it.left, ty);
            limit_fixes(&mut unused, Some(&it.right));
            return unused;
        }
        match (ty.kind(), pattern) {
            (TsKind::NamedTupleMember, _) => {
                self.check(pattern, without_type_parentheses(ty.as_named_tuple_member().type_))
            }
            (TsKind::OptionalType, _) => ty.type_node().map_or_else(Vec::new, |inner| {
                self.check(pattern, without_type_parentheses(inner))
            }),
            (TsKind::TypeOperator, _) => {
                let operator = ty.as_type_operator_node();
                if operator.operator == TsKind::ReadonlyKeyword {
                    self.check(pattern, without_type_parentheses(operator.type_))
                } else {
                    vec![]
                }
            }
            (TsKind::TupleType, BindingPattern::ArrayPattern(it)) => {
                self.check_array_on_tuple(it, ty)
            }
            (TsKind::TupleType, BindingPattern::ObjectPattern(it)) => {
                self.check_object_on_tuple(it, ty)
            }
            (TsKind::TypeLiteral, BindingPattern::ObjectPattern(it)) => {
                self.check_object_on_type_literal(it, ty)
            }
            (TsKind::TypeReference, BindingPattern::ObjectPattern(it)) => {
                self.check_object_on_record(it, ty)
            }
            _ => vec![],
        }
    }

    fn check_nested(&self, nested: NestedPatterns<'a>) -> Vec<UnusedMember> {
        nested
            .into_iter()
            .flat_map(|(ty, patterns)| match patterns.as_slice() {
                // With several patterns, one can take the whole member
                [pattern] => self.check(pattern, ty),
                _ => vec![],
            })
            .collect()
    }

    /// The keys of each property, or `None` if the pattern takes the rest too.
    fn destructured_keys(
        &self,
        pattern: &'a ObjectPattern<'a>,
    ) -> Option<Vec<(&'a BindingPattern<'a>, Vec<Key>)>> {
        if pattern.rest.is_some() {
            return None;
        }
        let keys_of = |key: &'a PropertyKey<'a>| {
            if let Some(expression) = key.as_expression() {
                let ty = constrained_type_of(self.ctx.types(), expression);
                return union_constituents(&ty).iter().map(|part| Key::of_type(*part)).collect();
            }
            let is_numeric = matches!(key, PropertyKey::StaticNumericLiteral(_));
            let name = get_static_property_name(key, self.ctx).unwrap_or_default();
            vec![Key::of_text(name, is_numeric)]
        };
        Some(
            pattern
                .properties
                .iter()
                .map(|property| (&property.value, keys_of(&property.key)))
                .collect(),
        )
    }

    fn check_object_on_type_literal(
        &self,
        pattern: &'a ObjectPattern<'a>,
        ty: P<Node>,
    ) -> Vec<UnusedMember> {
        let Some(keys) = self.destructured_keys(pattern) else { return vec![] };
        let members = ty.as_type_literal_node().members().nodes();
        let mut used: Vec<P<Node>> = vec![];
        let mut nested: NestedPatterns<'a> = vec![];
        let mut properties: Vec<(P<Node>, Key)> = vec![];
        let mut index_signatures: Vec<(P<Node>, P<Type>)> = vec![];
        {
            let mut checker = self.ctx.types().checker();
            let checker = &mut *checker;
            for member in members {
                if is_index_signature(*member) {
                    if let Some(key) = index_key_node(*member) {
                        index_signatures.push((*member, checker.get_type_at_location(key)));
                    }
                } else if is_property(*member)
                    && let Some(key) = member_key(checker, *member)
                {
                    properties.push((*member, key));
                }
            }
            let mut mark = |member: P<Node>, value: &'a BindingPattern<'a>| {
                used.push(member);
                if matches!(member.kind(), TsKind::PropertySignature | TsKind::IndexSignature)
                    && let Some(ty) = member.type_node()
                {
                    add_nested(&mut nested, without_type_parentheses(ty), value);
                }
            };
            for (value, keys) in &keys {
                for key in keys {
                    let mut mark_index_signatures =
                        |checker: &mut Checker, matches: &dyn Fn(&mut Checker, P<Type>) -> bool| {
                            let mut is_found = false;
                            for (member, ty) in &index_signatures {
                                if union_constituents(ty).iter().any(|part| matches(checker, *part))
                                {
                                    is_found = true;
                                    mark(*member, value);
                                }
                            }
                            is_found
                        };
                    let Some(name) = &key.name else {
                        let Some(ty) = key.ty else { continue };
                        mark_index_signatures(checker, &|checker, index| {
                            types_overlap(checker, ty, index)
                        });
                        for (member, key) in &properties {
                            if key.might_be(checker, ty) {
                                mark(*member, value);
                            }
                        }
                        continue;
                    };
                    if properties.iter().any(|(_, key)| key.name.as_ref() == Some(name)) {
                        for (member, key) in &properties {
                            if key.name.as_ref() == Some(name) {
                                mark(*member, value);
                            }
                        }
                        continue;
                    }
                    // TypeScript only asks `string` if no other index signature fits
                    let is_string = |ty| is_type_flag_set(ty, TypeFlags::String);
                    let is_found = mark_index_signatures(checker, &|checker, index| {
                        !is_string(index)
                            && (key.matches(checker, index)
                                || is_type_flag_set(index, TypeFlags::Number)
                                    && key.text().is_some_and(is_numeric_property_name))
                    });
                    if !is_found {
                        mark_index_signatures(checker, &|_, index| is_string(index));
                    }
                }
            }
        }

        // A getter with its setter, or overloads of a method, are one property
        let mut unused_properties: Vec<(&Name, Vec<P<Node>>)> = vec![];
        for (member, key) in &properties {
            let Some(name) = &key.name else { continue };
            if used.contains(member) {
                continue;
            }
            match unused_properties.iter_mut().find(|(other, _)| *other == name) {
                Some((_, members)) => members.push(*member),
                None => unused_properties.push((name, vec![*member])),
            }
        }
        let mut unused: Vec<UnusedMember> = vec![];
        for (_, removed) in unused_properties {
            unused.push(UnusedMember {
                span: self.span(removed[0]),
                kind: "property",
                key: self.member_text(removed[0]),
                fix: self.members_removal(&removed),
                leaves_weak_type: leaves_weak_type(members, &removed),
                affected: removed.iter().map(|member| self.span(*member)).collect(),
            });
        }
        for (member, _) in &index_signatures {
            let Some(key) = index_key_node(*member) else { continue };
            if !used.contains(member) {
                unused.push(UnusedMember {
                    span: self.span(*member),
                    kind: "index signature",
                    key: format!("[{}]", self.text(key)),
                    fix: self.members_removal(&[*member]),
                    leaves_weak_type: leaves_weak_type(members, &[*member]),
                    affected: vec![self.span(*member)],
                });
            }
        }
        unused.extend(self.check_nested(nested));
        unused
    }

    fn check_object_on_tuple(
        &self,
        pattern: &'a ObjectPattern<'a>,
        ty: P<Node>,
    ) -> Vec<UnusedMember> {
        let Some(keys) = self.destructured_keys(pattern) else { return vec![] };
        let mut nested: NestedPatterns<'a> = vec![];
        {
            let mut checker = self.ctx.types().checker();
            let elements = ty.as_tuple_type_node().elements().nodes();
            for (value, keys) in &keys {
                for key in keys {
                    for (index, element) in elements
                        .iter()
                        .map(|element| without_type_parentheses(*element))
                        .take_while(|element| !is_rest_element(*element))
                        .enumerate()
                    {
                        let index = Key::of_text(index.to_string(), true);
                        let is_read = match (&key.name, key.ty) {
                            (Some(name), _) => Some(name) == index.name.as_ref(),
                            (None, Some(ty)) => index.might_be(&mut checker, ty),
                            (None, None) => false,
                        };
                        if is_read {
                            add_nested(&mut nested, element, value);
                        }
                    }
                }
            }
        }
        self.check_nested(nested)
    }

    fn check_array_on_tuple(
        &self,
        pattern: &'a ArrayPattern<'a>,
        ty: P<Node>,
    ) -> Vec<UnusedMember> {
        let elements = ty.as_tuple_type_node().elements().nodes();
        let mut unused = vec![];
        for (pattern, element) in pattern.elements.iter().zip(elements) {
            let element = without_type_parentheses(*element);
            // Elements after `...` have no fixed place
            if is_rest_element(element) {
                break;
            }
            if let Some(pattern) = pattern.as_binding_pattern() {
                unused.extend(self.check(pattern, element));
            }
        }
        unused
    }

    /// Checks `Record<'a' | 'b', T>`.
    fn check_object_on_record(
        &self,
        pattern: &'a ObjectPattern<'a>,
        ty: P<Node>,
    ) -> Vec<UnusedMember> {
        let [keys_node, value_node, ..] = ty.type_arguments() else { return vec![] };
        let keys_node = without_type_parentheses(*keys_node);
        let types = self.ctx.types();
        let is_record = {
            let mut checker = types.checker();
            let ty = checker.get_type_at_location(ty);
            is_builtin_symbol_like_recurser(&mut checker, ty, &mut |_, part| {
                let alias = part.alias().filter(|alias| !alias.type_arguments().is_empty());
                let Some(symbol) = alias.and_then(|alias| alias.symbol()) else {
                    return Some(false);
                };
                (is_symbol_from_default_library(types.program, Some(symbol))
                    && symbol.name() == "Record")
                    .then_some(true)
            })
        };
        if !is_record {
            return vec![];
        }
        let Some(keys) = self.destructured_keys(pattern) else { return vec![] };
        let constituents: Vec<P<Node>> = if keys_node.kind() == TsKind::UnionType {
            let parts = keys_node.as_union_type_node().types().nodes();
            parts.iter().map(|part| without_type_parentheses(*part)).collect()
        } else {
            vec![keys_node]
        };
        let mut unused = vec![];
        {
            let mut checker = types.checker();
            for constituent in &constituents {
                if constituent.kind() != TsKind::LiteralType {
                    continue;
                }
                let key = Key::of_type(checker.get_type_at_location(*constituent));
                if key.text().is_none() {
                    continue;
                }
                let is_read = keys.iter().flat_map(|(_, keys)| keys).any(|read| {
                    match (&read.name, read.ty) {
                        (Some(name), _) => Some(name) == key.name.as_ref(),
                        (None, Some(ty)) => key.might_be(&mut checker, ty),
                        (None, None) => false,
                    }
                });
                if is_read {
                    continue;
                }
                let literal = constituent.as_literal_type_node().literal;
                unused.push(UnusedMember {
                    span: self.span(*constituent),
                    kind: "key",
                    key: self.key_text(literal).unwrap_or_else(|| self.text(literal).to_string()),
                    fix: (constituents.len() > 1)
                        .then(|| self.constituent_removal(*constituent, keys_node))
                        .flatten(),
                    affected: vec![self.span(ty)],
                    leaves_weak_type: false,
                });
            }
        }
        let mut nested: NestedPatterns<'a> = vec![];
        for (value, _) in &keys {
            add_nested(&mut nested, without_type_parentheses(*value_node), value);
        }
        unused.extend(self.check_nested(nested));
        unused
    }

    /// Text of a literal, where strings lose their quotes.
    fn key_text(&self, key: P<Node>) -> Option<String> {
        match key.kind() {
            TsKind::StringLiteral | TsKind::NoSubstitutionTemplateLiteral => {
                Some(key.text().to_string())
            }
            TsKind::NumericLiteral
            | TsKind::BigIntLiteral
            | TsKind::RegularExpressionLiteral
            | TsKind::TrueKeyword
            | TsKind::FalseKeyword
            | TsKind::NullKeyword => Some(self.text(key).to_string()),
            _ => None,
        }
    }

    fn member_text(&self, member: P<Node>) -> String {
        let Some(name) = member.name() else { return String::new() };
        let computed = computed_name(name);
        self.key_text(computed.unwrap_or(name)).unwrap_or_else(|| match computed {
            Some(name) => format!("[{}]", self.text(name)),
            None => self.text(name).to_string(),
        })
    }

    /// Removes a part of a union with the operator next to it and the parentheses around it.
    fn constituent_removal(&self, constituent: P<Node>, union: P<Node>) -> Option<Vec<Span>> {
        let source = self.ctx.source_code();
        let tokens = type_constituent_tokens(&source, self.span(constituent), self.span(union))?;
        // The space next to the operator goes too
        let range = match (tokens.operator_before, tokens.operator_after) {
            (Some(operator), _) => {
                let start = source.token_before(operator.start())?.end();
                Span::new(start, tokens.end)
            }
            (None, Some(operator)) => {
                Span::new(tokens.start, source.token_after(operator.end())?.start())
            }
            (None, None) => return None,
        };
        let has_comment = source.comments_exist_between(
            source.token_before(tokens.outer_start())?.end(),
            source.token_after(tokens.outer_end())?.start(),
        );
        (!has_comment).then(|| vec![range])
    }

    fn members_removal(&self, members: &[P<Node>]) -> Option<Vec<Span>> {
        let mut ranges: Vec<Span> = vec![];
        for member in members {
            let mut range = self.member_removal(*member)?;
            // Two ranges can both have the whitespace between the members
            if let Some(last) = ranges.last() {
                range.start = range.start.max(last.end);
            }
            ranges.push(range);
        }
        Some(ranges)
    }

    fn member_removal(&self, member: P<Node>) -> Option<Span> {
        let source = self.ctx.source_code();
        let span = self.span(member);
        let before = source.token_before(span.start)?;
        let after = source.token_after(span.end)?;
        // `(` would join the member before, if that has no `;`
        if matches!(source.value(after), "(" | "<")
            && !matches!(source.value(before), "{" | "," | ";")
        {
            return None;
        }
        let comments_after: Vec<_> = source
            .comments_in(Span::new(span.end, after.start()))
            .iter()
            .filter(|comment| source.is_same_line(comment.span.start, span.end))
            .collect();
        let blocks_removal =
            source.comments_in(Span::new(before.end(), span.start)).iter().any(|comment| {
                !source.is_same_line(comment.span.start, before.end())
                    || source.is_same_line(comment.span.end, span.start)
            });
        if blocks_removal
            || !source.comments_in(span).is_empty()
            || comments_after.iter().any(|comment| !comment.is_line())
        {
            return None;
        }
        let trailing = comments_after.first();
        let end = trailing.map_or(span.end, |comment| comment.span.end);
        if let Some(lines) = self.full_lines(Span::new(span.start, end)) {
            return Some(lines);
        }
        if trailing.is_some() {
            return None;
        }
        Some(if source.is_same_line(before.end(), span.start) {
            Span::new(before.end(), span.end)
        } else {
            Span::new(span.start, after.start())
        })
    }

    /// The whole lines around a place, if nothing else is on them.
    fn full_lines(&self, span: Span) -> Option<Span> {
        let source = self.ctx.source_code();
        let starts = source.line_starts();
        let start = starts[source.line_of(span.start)];
        let end = starts
            .get(source.line_of(span.end) + 1)
            .copied()
            .unwrap_or_else(|| u32::try_from(source.text().len()).unwrap_or(u32::MAX));
        let lines = Span::new(start, end);
        (source.text_of(span).trim() == source.text_of(lines).trim()).then_some(lines)
    }
}

/// The type of the key in `{ [key: string]: T }`.
fn index_key_node(member: P<Node>) -> Option<P<Node>> {
    member.parameters().first()?.type_node().map(without_type_parentheses)
}

fn is_rest_element(element: P<Node>) -> bool {
    element.kind() == TsKind::RestType
        || element.kind() == TsKind::NamedTupleMember
            && element.as_named_tuple_member().dot_dot_dot_token.is_some()
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUnusedDestructureTypeProperties>();
}
