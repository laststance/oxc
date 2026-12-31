use std::{cmp::Reverse, fmt::Write};

use rustc_hash::{FxHashMap, FxHashSet};

use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};
use oxc_type_aware::{
    TypeServices,
    ast::{CheckFlags, Kind as TsKind, ModifierFlags, Node, Symbol, SymbolFlags},
    checker::{Checker, LiteralValue, ObjectFlags, Type, TypeFlags},
    compiler::Program,
    core::{P, jsnum::parse_pseudo_big_int},
};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        js_text::{from_typescript, half_of},
        ts_api_utils::{
            call_signatures, construct_signatures, get_property_of_type, intersection_constituents,
            is_false_literal_type, is_intrinsic_error_type, is_object_flag_set, is_object_type,
            is_symbol_flag_set, is_true_literal_type, is_type_flag_set, literal_text,
            union_constituents,
        },
        type_utils::{TypeText, escaped_name, is_property_readonly_in_type},
        typescript::{is_strict_null_checks, without_type_parentheses},
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoRedundantTypeConstituents;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows a part of a union or intersection type that does not change the type.
    ///
    /// ### Why is this bad?
    ///
    /// A reader takes `string | 'red'` for a type that treats `'red'` in a special way. For
    /// TypeScript it is only `string`.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// type Color = string | 'red';
    ///
    /// type Value = unknown | number;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// type Color = 'red' | 'blue';
    ///
    /// type Value = string | number;
    /// ```
    NoRedundantTypeConstituents,
    typescript,
    correctness,
    types,
    version = "1.100.0",
    short_description = "Disallow members of unions and intersections that do nothing or override type information.",
);

impl Rule for NoRedundantTypeConstituents {
    fn run_once(&self, ctx: &LintContext) {
        let is_checked = |node: &&AstNode| {
            matches!(node.kind(), AstKind::TSUnionType(_) | AstKind::TSIntersectionType(_))
        };
        let mut nodes: Vec<&AstNode> = ctx.nodes().iter().filter(is_checked).collect();
        // The original checks a type after the types in it. The order shows where both start at the
        // same place, and TypeScript answers in another way for a type that refers to itself.
        nodes.sort_by_key(|node| (node.span().end, Reverse(node.id())));
        for node in nodes {
            check_type(node, ctx);
        }
    }
}

fn check_type<'a>(node: &AstNode<'a>, ctx: &LintContext<'a>) {
    let container = match node.kind() {
        AstKind::TSUnionType(_) => Container::Union,
        AstKind::TSIntersectionType(_) => Container::Intersection,
        _ => return,
    };
    let types = ctx.types();
    let check = Check { ctx, types, container, node: types.ts_node(node.kind()) };
    // A tuple in a constraint makes TypeScript infer tuples
    if container == Container::Intersection || !is_in_constraint(node.id(), ctx) {
        check.check_objects();
        check.check_arrays_and_tuples();
    }
    match container {
        Container::Union => check.check_union(is_return_type(node.id(), ctx)),
        Container::Intersection => check.check_intersection(),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Container {
    Union,
    Intersection,
}

impl Container {
    fn name(self) -> &'static str {
        match self {
            Self::Union => "union",
            Self::Intersection => "intersection",
        }
    }

    fn kind(self) -> TsKind {
        match self {
            Self::Union => TsKind::UnionType,
            Self::Intersection => TsKind::IntersectionType,
        }
    }
}

/// `string` for `'a'`, by the flags that both have.
const PRIMITIVES: [(TypeFlags, TypeFlags, &str); 5] = [
    (TypeFlags::BigIntLiteral, TypeFlags::BigInt, "bigint"),
    (TypeFlags::BooleanLiteral, TypeFlags::Boolean, "boolean"),
    (TypeFlags::NumberLiteral, TypeFlags::Number, "number"),
    (TypeFlags::StringLiteral, TypeFlags::String, "string"),
    (TypeFlags::TemplateLiteral, TypeFlags::String, "string"),
];

fn primitive_of(literal: TypeFlags) -> Option<TypeFlags> {
    PRIMITIVES.iter().find(|(flags, ..)| *flags == literal).map(|(_, primitive, _)| *primitive)
}

fn primitive_name(primitive: TypeFlags) -> &'static str {
    PRIMITIVES.iter().find(|(_, flags, _)| *flags == primitive).map_or("", |(.., name)| name)
}

/// One type that a part of the code stands for.
struct TypePart {
    flags: TypeFlags,
    name: String,
}

/// Values by key, in the order in which the keys came.
type Groups<K, V> = Vec<(K, Vec<V>)>;

fn add<K: PartialEq, V>(groups: &mut Groups<K, V>, key: K, value: V) {
    match groups.iter_mut().find(|(other, _)| *other == key) {
        Some((_, values)) => values.push(value),
        None => groups.push((key, vec![value])),
    }
}

fn get<'g, K: PartialEq, V>(groups: &'g Groups<K, V>, key: &K) -> Option<&'g Vec<V>> {
    groups.iter().find(|(other, _)| other == key).map(|(_, values)| values)
}

/// The types between `|` or `&`.
fn parts_of(node: P<Node>) -> Vec<P<Node>> {
    let parts = if node.kind() == TsKind::UnionType {
        node.as_union_type_node().types()
    } else {
        node.as_intersection_type_node().types()
    };
    parts.nodes().iter().map(|part| without_type_parentheses(*part)).collect()
}

/// [`parts_of`], with the parts of a type of the same kind inside instead of that type.
fn flat_parts_of(node: P<Node>) -> Vec<P<Node>> {
    parts_of(node)
        .into_iter()
        .flat_map(|part| if part.kind() == node.kind() { flat_parts_of(part) } else { vec![part] })
        .collect()
}

fn is_anonymous(node: P<Node>) -> bool {
    matches!(node.kind(), TsKind::IntersectionType | TsKind::TypeLiteral)
}

struct Check<'c, 'a> {
    ctx: &'c LintContext<'a>,
    types: &'c TypeServices,
    container: Container,
    node: P<Node>,
}

impl Check<'_, '_> {
    fn report(&self, node: P<Node>, message: String) {
        let end = node.end().expect_source("a parsed node");
        let span = Span::new(self.types.start_of(node), end);
        self.ctx.diagnostic(OxcDiagnostic::warn(message).with_label(span));
    }

    fn report_overridden(&self, node: P<Node>, name: &str) {
        let container = self.container.name();
        self.report(
            node,
            format!("'{name}' is overridden by other types in this {container} type."),
        );
    }

    /// Reports `any`, or a type that TypeScript does not find and takes as `any`.
    fn report_overrides(&self, node: P<Node>, part: &TypePart) {
        let (name, container) = (&part.name, self.container.name());
        self.report(node, if part.flags == TypeFlags::Any && name != "any" {
            format!("'{name}' is an 'error' type that acts as 'any' and overrides all other types in this {container} type.")
        } else {
            format!("'{name}' overrides all other types in this {container} type.")
        });
    }

    fn type_at(&self, node: P<Node>) -> P<Type> {
        self.types.checker().get_type_at_location(node)
    }

    fn type_parts(&self, node: P<Node>) -> Vec<TypePart> {
        let part = |flags, name: String| vec![TypePart { flags, name }];
        match node.kind() {
            // The original forgot to describe this one
            TsKind::BigIntKeyword => return part(TypeFlags::BigInt, "literal type".to_string()),
            TsKind::BooleanKeyword => return part(TypeFlags::Boolean, "boolean".to_string()),
            TsKind::NeverKeyword => return part(TypeFlags::Never, "never".to_string()),
            TsKind::NumberKeyword => return part(TypeFlags::Number, "number".to_string()),
            TsKind::StringKeyword => return part(TypeFlags::String, "string".to_string()),
            TsKind::UnknownKeyword => return part(TypeFlags::Unknown, "unknown".to_string()),
            TsKind::UnionType => {
                return parts_of(node).into_iter().flat_map(|it| self.type_parts(it)).collect();
            }
            // The text comes from the code, because every type in a `with` statement is `any`
            TsKind::LiteralType => {
                let literal = node.as_literal_type_node().literal;
                match literal.kind() {
                    TsKind::StringLiteral => {
                        return part(TypeFlags::StringLiteral, json_string(literal.text()));
                    }
                    TsKind::NumericLiteral => {
                        return part(TypeFlags::NumberLiteral, literal.text().to_string());
                    }
                    TsKind::BigIntLiteral => {
                        let digits = parse_pseudo_big_int(literal.text());
                        return part(TypeFlags::BigIntLiteral, format!("{digits}n"));
                    }
                    TsKind::TrueKeyword => {
                        return part(TypeFlags::BooleanLiteral, "true".to_string());
                    }
                    TsKind::FalseKeyword => {
                        return part(TypeFlags::BooleanLiteral, "false".to_string());
                    }
                    _ => {}
                }
            }
            _ => {}
        }
        let ty = self.type_at(node);
        let checker = self.types.checker();
        // TypeScript keeps `boolean` as `false | true`
        let is_boolean = matches!(union_constituents(&ty), [a, b]
            if is_false_literal_type(&checker, *a) && is_true_literal_type(&checker, *b));
        let parts = if is_boolean { std::slice::from_ref(&ty) } else { union_constituents(&ty) };
        parts
            .iter()
            .map(|part| TypePart { flags: part.flags(), name: describe(&checker, *part) })
            .collect()
    }

    fn check_intersection(&self) {
        let mut literals: Groups<TypeFlags, String> = vec![];
        let mut primitives: Groups<TypeFlags, P<Node>> = vec![];
        let mut unions: Vec<(P<Node>, Vec<TypePart>)> = vec![];
        for node in parts_of(self.node) {
            let parts = self.type_parts(node);
            for part in &parts {
                if part.flags == TypeFlags::Any || part.flags == TypeFlags::Never {
                    self.report_overrides(node, part);
                } else if part.flags == TypeFlags::Unknown {
                    self.report_overridden(node, &part.name);
                } else if let Some(primitive) = primitive_of(part.flags) {
                    add(&mut literals, primitive, part.name.clone());
                } else {
                    add(&mut primitives, part.flags, node);
                }
            }
            if parts.len() >= 2 {
                unions.push((node, parts));
            }
        }
        let report = |node: P<Node>, literals: &[String], primitive: TypeFlags| {
            let (literals, primitive) = (literals.join(" | "), primitive_name(primitive));
            self.report(
                node,
                format!("{primitive} is overridden by the {literals} in this intersection type."),
            );
        };
        // Each part of a union has to fit some primitive
        for (node, parts) in &unions {
            let found: Option<Vec<TypeFlags>> = parts
                .iter()
                .map(|part| {
                    primitive_of(part.flags).filter(|flags| get(&primitives, flags).is_some())
                })
                .collect();
            if let Some(primitive) = found.and_then(|found| found.last().copied()) {
                let names: Vec<String> = parts.iter().map(|part| part.name.clone()).collect();
                report(*node, &names, primitive);
            }
        }
        if !unions.is_empty() {
            return;
        }
        for (primitive, nodes) in &primitives {
            if let Some(literals) = get(&literals, primitive) {
                for node in nodes {
                    report(*node, literals, *primitive);
                }
            }
        }
    }

    fn check_union(&self, is_return_type: bool) {
        struct Member {
            node: P<Node>,
            /// The part of the outer union that the member belongs to.
            owner: P<Node>,
            parts: Vec<TypePart>,
        }
        let members: Vec<Member> = parts_of(self.node)
            .into_iter()
            .flat_map(|owner| {
                let nodes = if owner.kind() == TsKind::UnionType {
                    flat_parts_of(owner)
                } else {
                    vec![owner]
                };
                nodes.into_iter().map(move |node| (node, owner))
            })
            .map(|(node, owner)| Member { node, owner, parts: self.type_parts(node) })
            .collect();
        // Literals by their primitive, as the text and the index of the member
        let mut literals: Groups<TypeFlags, (&str, usize)> = vec![];
        let mut primitives: Vec<TypeFlags> = vec![];
        for (index, member) in members.iter().enumerate() {
            for part in &member.parts {
                if part.flags == TypeFlags::Any || part.flags == TypeFlags::Unknown {
                    self.report_overrides(member.owner, part);
                    continue;
                }
                // `never` in a return type says that the function can throw
                if part.flags == TypeFlags::Never && !is_return_type {
                    self.report_overridden(member.owner, "never");
                    continue;
                }
                if let Some(primitive) = primitive_of(part.flags) {
                    add(&mut literals, primitive, (part.name.as_str(), index));
                }
                primitives.extend(
                    PRIMITIVES
                        .iter()
                        .map(|(_, primitive, _)| *primitive)
                        .filter(|primitive| part.flags.intersects(*primitive)),
                );
            }
        }

        // A member goes if other members that stay have all of its types
        let mut removed: FxHashSet<usize> = FxHashSet::default();
        for (index, member) in members.iter().enumerate() {
            let has_literal = member.parts.iter().any(|part| {
                primitive_of(part.flags).is_some_and(|primitive| primitives.contains(&primitive))
            });
            if !has_literal {
                continue;
            }
            let ty = self.type_at(member.node);
            let is_covered = union_constituents(&ty).iter().all(|part| {
                members.iter().enumerate().any(|(other, member)| {
                    if other == index || removed.contains(&other) {
                        return false;
                    }
                    let ty = self.type_at(member.node);
                    union_constituents(&ty)
                        .iter()
                        .any(|other| other == part || is_literal_of_primitive(*part, *other))
                })
            });
            if is_covered {
                removed.insert(index);
            }
        }

        let mut overridden: Groups<P<Node>, (TypeFlags, &str)> = vec![];
        for (primitive, literals) in &literals {
            if primitives.contains(primitive) {
                for (name, index) in literals {
                    if removed.contains(index) {
                        add(&mut overridden, members[*index].owner, (*primitive, *name));
                    }
                }
            }
        }
        for (node, literals) in overridden {
            let mut groups: Groups<TypeFlags, &str> = vec![];
            for (primitive, name) in literals {
                add(&mut groups, primitive, name);
            }
            for (primitive, names) in groups {
                let (names, primitive) = (names.join(" | "), primitive_name(primitive));
                self.report(
                    node,
                    format!("{names} is overridden by {primitive} in this union type."),
                );
            }
        }
    }

    /// Checks `string[] | [string]`, where the array has every tuple.
    fn check_arrays_and_tuples(&self) {
        let is_union = self.container == Container::Union;
        let mut arrays: Vec<(P<Node>, P<Type>)> = vec![];
        let mut tuples: Vec<(P<Node>, P<Type>)> = vec![];
        for node in parts_of(self.node) {
            let ty = self.type_at(node);
            let parts =
                if is_union { union_constituents(&ty) } else { intersection_constituents(&ty) };
            for part in parts {
                if self.types.checker().is_array_type(*part) {
                    arrays.push((node, *part));
                } else if part.is_tuple_type() {
                    tuples.push((node, *part));
                }
            }
        }
        let mut overridden: Groups<P<Node>, String> = vec![];
        let mut checker = self.types.checker();
        for (tuple_node, tuple) in &tuples {
            for (array_node, array) in &arrays {
                let element = checker.get_type_arguments(*array).first().copied();
                if tuple_node == array_node
                    || !checker.is_type_assignable_to_exported(*tuple, *array)
                    || !checker.get_type_arguments(*tuple).iter().all(|it| Some(*it) == element)
                {
                    continue;
                }
                let (node, ty) = if is_union { (tuple_node, tuple) } else { (array_node, array) };
                let name = checker.type_text(*ty);
                if !get(&overridden, node).is_some_and(|names| names.contains(&name)) {
                    add(&mut overridden, *node, name);
                }
            }
        }
        drop(checker);
        for (node, names) in overridden {
            self.report_overridden(node, &names.join(if is_union { " | " } else { " & " }));
        }
    }

    /// Checks `{ a: string } | { a: 'b' }`, where one object type has every value of the other.
    fn check_objects(&self) {
        let is_nested = {
            let mut parent = self.node.parent();
            while let Some(outer) = parent.filter(|it| it.kind() == TsKind::ParenthesizedType) {
                parent = outer.parent();
            }
            parent.is_some_and(|parent| parent.kind() == self.container.kind())
        };
        if is_nested || !is_strict_null_checks(self.types) {
            return;
        }
        let nodes = flat_parts_of(self.node);
        // With `|`, an `&` inside is also a type without a name
        if !nodes.iter().any(|node| is_anonymous(*node)) {
            return;
        }
        let part_types: Vec<P<Type>> = nodes.iter().map(|node| self.type_at(*node)).collect();
        let mut checker = self.types.checker();
        let checker = &mut *checker;
        let objects: Vec<Vec<P<Type>>> = part_types
            .iter()
            .map(|ty| {
                union_constituents(ty).iter().copied().filter(|it| is_object_like(*it)).collect()
            })
            .collect();
        let is_union = self.container == Container::Union;
        let is_too_large = if is_union {
            objects.iter().map(Vec::len).sum::<usize>() > MAX_OBJECTS
        } else {
            should_skip_intersection(checker, &part_types)
        };
        if is_too_large {
            return;
        }
        let mut overridden: Vec<(P<Node>, String)> = vec![];
        for (index, (node, ty)) in nodes.iter().zip(&part_types).enumerate() {
            if !is_anonymous(*node) || !is_object_like(*ty) {
                continue;
            }
            // Whether `narrow` only has values that `wide` has too
            let mut is_narrower = |narrow: P<Type>, wide: P<Type>| {
                checker.is_type_assignable_to_exported(narrow, wide)
                    && !checker.is_type_assignable_to_exported(wide, narrow)
                    && Shapes::new(checker, self.types.program, self.container)
                        .compare_objects(narrow, wide, 0)
            };
            let is_overridden = if is_union {
                objects.iter().enumerate().any(|(other, parts)| {
                    other != index && parts.iter().any(|part| is_narrower(*ty, *part))
                })
            } else {
                part_types.iter().enumerate().any(|(other, other_type)| {
                    other != index
                        && union_constituents(other_type).iter().all(|branch| {
                            intersection_constituents(branch)
                                .iter()
                                .any(|part| is_object_like(*part) && is_narrower(*part, *ty))
                        })
                })
            };
            if is_overridden {
                overridden.push((*node, checker.type_text(*ty)));
            }
        }
        for (node, name) in overridden {
            self.report_overridden(node, &name);
        }
    }
}

/// `JSON.stringify` of a text that TypeScript holds. It writes half an emoji as `\ud83d`.
fn json_string(text: &str) -> String {
    let json = serde_json::Value::from(from_typescript(text).as_ref()).to_string();
    let mut escaped = String::with_capacity(json.len());
    for char in json.chars() {
        match half_of(char) {
            Some(half) => write!(escaped, "\\u{half:x}").unwrap(),
            None => escaped.push(char),
        }
    }
    escaped
}

/// The text of a type in the messages.
fn describe(checker: &Checker, ty: P<Type>) -> String {
    let literal = TypeFlags::StringLiteral | TypeFlags::NumberLiteral | TypeFlags::BigIntLiteral;
    if is_type_flag_set(ty, literal) {
        match ty.as_literal_type().value() {
            Some(LiteralValue::String(text)) => return json_string(text),
            Some(LiteralValue::BigInt(number)) => {
                let digits = if number.base10_value.is_empty() { "0" } else { number.base10_value };
                return format!("{}{digits}n", if number.negative { "-" } else { "" });
            }
            _ => return literal_text(ty).unwrap_or_default(),
        }
    }
    if is_intrinsic_error_type(ty)
        && let Some(symbol) = ty.alias().and_then(|alias| alias.symbol())
    {
        return escaped_name(symbol);
    }
    let name = if is_type_flag_set(ty, TypeFlags::Any) {
        "any"
    } else if is_type_flag_set(ty, TypeFlags::Never) {
        "never"
    } else if is_type_flag_set(ty, TypeFlags::Unknown) {
        "unknown"
    } else if is_type_flag_set(ty, TypeFlags::TemplateLiteral) {
        "template literal type"
    } else if is_true_literal_type(checker, ty) {
        "true"
    } else if is_false_literal_type(checker, ty) {
        "false"
    } else {
        "literal type"
    };
    name.to_string()
}

fn is_literal_of_primitive(literal: P<Type>, primitive: P<Type>) -> bool {
    let is = |primitives, literals| {
        is_type_flag_set(primitive, primitives) && is_type_flag_set(literal, literals)
    };
    is(TypeFlags::BigInt, TypeFlags::BigIntLiteral)
        || is(TypeFlags::Number, TypeFlags::NumberLiteral)
        || is(
            TypeFlags::String,
            TypeFlags::StringLiteral | TypeFlags::TemplateLiteral | TypeFlags::StringMapping,
        )
}

/// Whether the type stands in `T extends …`.
fn is_in_constraint(node: NodeId, ctx: &LintContext<'_>) -> bool {
    let span = ctx.nodes().kind(node).span();
    let parameter = ctx.nodes().ancestor_kinds(node).find_map(|ancestor| match ancestor {
        AstKind::TSTypeParameter(it) => Some(it),
        _ => None,
    });
    parameter
        .and_then(|parameter| parameter.constraint.as_ref())
        .is_some_and(|constraint| constraint.span().contains_inclusive(span))
}

/// Whether the union is the whole return type of a function.
fn is_return_type(node: NodeId, ctx: &LintContext<'_>) -> bool {
    let mut ancestors = ctx
        .nodes()
        .ancestor_kinds(node)
        .skip_while(|ancestor| matches!(ancestor, AstKind::TSParenthesizedType(_)));
    matches!(ancestors.next(), Some(AstKind::TSTypeAnnotation(_)))
        && matches!(
            ancestors.next(),
            Some(
                AstKind::Function(_)
                    | AstKind::ArrowFunctionExpression(_)
                    | AstKind::TSCallSignatureDeclaration(_)
                    | AstKind::TSConstructorType(_)
                    | AstKind::TSConstructSignatureDeclaration(_)
                    | AstKind::TSFunctionType(_)
                    | AstKind::TSMethodSignature(_)
            )
        )
}

/// An object type, or an intersection of object types.
fn is_object_like(ty: P<Type>) -> bool {
    is_object_type(ty) || ty.is_intersection() && ty.types().iter().all(|it| is_object_type(*it))
}

const MAX_DEPTH: usize = 10;
const MAX_PAIRS: usize = 200;
const MAX_OBJECTS: usize = 45;

/// Whether the intersection repeats so much that comparing its parts takes too long.
fn should_skip_intersection(checker: &mut Checker, types: &[P<Type>]) -> bool {
    let mut property_counts: FxHashMap<&str, usize> = FxHashMap::default();
    let (mut index_signatures, mut objects) = (0, 0);
    for ty in types {
        let mut most: FxHashMap<&str, usize> = FxHashMap::default();
        let mut most_index_signatures = 0;
        for branch in union_constituents(ty) {
            let mut counts: FxHashMap<&str, usize> = FxHashMap::default();
            let mut branch_index_signatures = 0;
            for part in intersection_constituents(branch) {
                if !is_object_type(*part) {
                    continue;
                }
                objects += 1;
                if objects > MAX_OBJECTS {
                    return true;
                }
                if !checker.get_index_infos_of_type_exported(*part).is_empty() {
                    branch_index_signatures += 1;
                }
                for property in checker.get_properties_of_type(*part) {
                    *counts.entry(property.name()).or_default() += 1;
                }
            }
            most_index_signatures = most_index_signatures.max(branch_index_signatures);
            for (name, count) in counts {
                let most = most.entry(name).or_default();
                *most = count.max(*most);
            }
        }
        index_signatures += most_index_signatures;
        if index_signatures >= 3 {
            return true;
        }
        for (name, count) in most {
            let total = property_counts.entry(name).or_default();
            *total += count;
            if *total >= 3 {
                return true;
            }
        }
    }
    false
}

/// Compares two object types property by property.
struct Shapes<'c> {
    checker: &'c mut Checker,
    program: &'static Program,
    container: Container,
    /// Pairs that are equal as far as the comparison went.
    seen: Vec<(P<Type>, P<Type>)>,
    pairs: usize,
}

impl<'c> Shapes<'c> {
    fn new(checker: &'c mut Checker, program: &'static Program, container: Container) -> Self {
        Self { checker, program, container, seen: vec![], pairs: 0 }
    }

    fn compare_types(&mut self, narrow: P<Type>, wide: P<Type>, depth: usize) -> bool {
        if narrow == wide {
            return true;
        }
        let split = |ty: &P<Type>| -> (Vec<P<Type>>, Vec<P<Type>>) {
            union_constituents(ty).iter().copied().partition(|part| is_object_like(*part))
        };
        let (narrow_objects, narrow_others) = split(&narrow);
        let (mut wide_objects, wide_others) = split(&wide);
        if narrow_objects.len() != wide_objects.len() {
            return false;
        }
        let has_value = |parts: &[P<Type>]| {
            let nullish = TypeFlags::Null | TypeFlags::Undefined;
            parts.iter().any(|part| !is_type_flag_set(*part, nullish))
        };
        if self.container == Container::Intersection
            && !narrow_objects.is_empty()
            && (narrow_objects.len() > 1 || has_value(&narrow_others) || has_value(&wide_others))
        {
            return false;
        }

        // Other types can be wider only as a whole, like `string` for `'a'`
        let cannot_be_wider = TypeFlags::StringLiteral
            | TypeFlags::NumberLiteral
            | TypeFlags::BigIntLiteral
            | TypeFlags::BooleanLiteral
            | TypeFlags::UniqueESSymbol
            | TypeFlags::Null
            | TypeFlags::Undefined
            | TypeFlags::Void
            | CANNOT_DIFFER;
        let has_wider = narrow_others.iter().all(|part| {
            wide_others.contains(part)
                || wide_others.iter().any(|wide| {
                    !is_type_flag_set(*wide, cannot_be_wider)
                        && !wide.is_intersection()
                        && is_compatible(self.checker, *part, *wide)
                })
        });
        if !has_wider {
            return false;
        }

        let mut unmatched = vec![];
        for object in narrow_objects {
            match wide_objects.iter().position(|wide| *wide == object) {
                Some(index) => {
                    wide_objects.remove(index);
                }
                None => unmatched.push(object),
            }
        }
        if unmatched.is_empty() {
            return true;
        }
        if unmatched.len() > MAX_OBJECTS {
            return false;
        }
        let mut matched: FxHashSet<usize> = FxHashSet::default();
        for object in unmatched {
            let mut is_matched = false;
            for (index, wide) in wide_objects.iter().enumerate() {
                if self.checker.is_type_assignable_to_exported(object, *wide)
                    && self.compare_objects(object, *wide, depth)
                {
                    is_matched = true;
                    matched.insert(index);
                }
            }
            if !is_matched {
                return false;
            }
        }
        matched.len() == wide_objects.len()
    }

    fn compare_objects(&mut self, narrow: P<Type>, wide: P<Type>, depth: usize) -> bool {
        if narrow == wide || self.seen.contains(&(narrow, wide)) {
            return true;
        }
        if depth > MAX_DEPTH || self.pairs >= MAX_PAIRS {
            return false;
        }
        self.pairs += 1;
        if is_unsupported(self.checker, narrow)
            || is_unsupported(self.checker, wide)
            || self.container == Container::Intersection
                && (narrow.is_intersection() || wide.is_intersection())
                && should_skip_intersection(self.checker, &[narrow, wide])
        {
            return false;
        }
        let narrow_properties = self.checker.get_properties_of_type(narrow);
        let wide_properties = self.checker.get_properties_of_type(wide);
        let narrow_indexes = self.checker.get_index_infos_of_type_exported(narrow);
        let wide_indexes = self.checker.get_index_infos_of_type_exported(wide);
        if narrow_properties.is_empty() && narrow_indexes.is_empty()
            || narrow_properties.len() != wide_properties.len()
            || narrow_indexes.len() != wide_indexes.len()
        {
            return false;
        }
        let mut pairs = vec![];
        for property in narrow_properties {
            let Some(other) = get_property_of_type(self.checker, wide, property.name()) else {
                return false;
            };
            let is_optional = |symbol| is_symbol_flag_set(symbol, SymbolFlags::Optional);
            if is_write_only_or_hidden(*property)
                || is_write_only_or_hidden(other)
                || is_optional(*property) != is_optional(other)
                || is_readonly(self.checker, self.program, narrow, *property)
                    != is_readonly(self.checker, self.program, wide, other)
            {
                return false;
            }
            pairs.push((*property, other));
        }

        // A type can contain itself, so the pair counts as equal while its parts are compared
        let mark = self.seen.len();
        self.seen.push((narrow, wide));
        let is_equal = narrow_indexes.iter().all(|info| {
            wide_indexes.iter().any(|other| {
                info.key_type() == other.key_type()
                    && info.is_readonly() == other.is_readonly()
                    && self.compare_types(info.value_type(), other.value_type(), depth + 1)
            })
        }) && pairs.into_iter().all(|(property, other)| {
            let narrow = self.checker.get_type_of_symbol(property);
            let wide = self.checker.get_type_of_symbol(other);
            self.compare_types(narrow, wide, depth + 1)
        });
        if !is_equal {
            self.seen.truncate(mark);
        }
        is_equal
    }
}

/// Types that have to be the same on both sides.
const CANNOT_DIFFER: TypeFlags = TypeFlags::Any
    .union(TypeFlags::Unknown)
    .union(TypeFlags::Never)
    .union(TypeFlags::NonPrimitive)
    .union(TypeFlags::Instantiable);

fn is_compatible(checker: &mut Checker, narrow: P<Type>, wide: P<Type>) -> bool {
    if is_type_flag_set(narrow, CANNOT_DIFFER) || narrow.is_intersection() {
        return false;
    }
    let is_enum = |ty| is_type_flag_set(ty, TypeFlags::EnumLike);
    // The members of an enum also fit `number` or `string`
    (is_enum(narrow) || !is_enum(wide)) && checker.is_type_assignable_to_exported(narrow, wide)
}

/// Whether the comparison does not know enough about such a type.
fn is_unsupported(checker: &mut Checker, ty: P<Type>) -> bool {
    let is_unsupported_part = |part: P<Type>| {
        is_object_flag_set(part, ObjectFlags::Mapped)
            || part.symbol().is_some_and(|symbol| {
                is_symbol_flag_set(symbol, SymbolFlags::Class | SymbolFlags::Variable)
            })
    };
    let has_unsupported_part = if is_object_type(ty) {
        is_unsupported_part(ty)
    } else {
        ty.types().iter().any(|part| is_unsupported_part(*part))
    };
    checker.is_array_type(ty)
        || ty.is_tuple_type()
        || has_unsupported_part
        || !call_signatures(checker, ty).is_empty()
        || !construct_signatures(checker, ty).is_empty()
}

fn is_write_only_or_hidden(property: P<Symbol>) -> bool {
    is_symbol_flag_set(property, SymbolFlags::SetAccessor)
        || property.declarations().iter().any(|declaration| {
            declaration.kind() == TsKind::SetAccessor
                || declaration
                    .modifier_flags()
                    .intersects(ModifierFlags::NonPublicAccessibilityModifier)
        })
}

fn is_readonly(checker: &mut Checker, program: &Program, ty: P<Type>, property: P<Symbol>) -> bool {
    let flags = property.check_flags();
    let is_marked = flags.intersects(CheckFlags::Readonly);
    if flags.intersects(CheckFlags::Mapped) {
        return is_marked;
    }
    if flags.intersects(CheckFlags::Synthetic) {
        return is_marked
            || property.value_declaration().is_some_and(|declaration| {
                declaration.modifier_flags().intersects(ModifierFlags::Readonly)
            });
    }
    is_property_readonly_in_type(checker, program, ty, property)
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoRedundantTypeConstituents>();
}
