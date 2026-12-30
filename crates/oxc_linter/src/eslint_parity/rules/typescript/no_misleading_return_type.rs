use rustc_hash::FxHashMap;

use oxc_ast::{AstKind, ast::*};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::Span;
use oxc_type_aware::{
    ast::{Kind as TsKind, ModifierFlags, Node, NodeFlags},
    checker::{Checker, ContextFlags, ObjectFlags, Type, TypeFlags},
    core::P,
};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        scope_manager::{ScopeIndex, VariableIndex},
        ts_api_utils::{
            get_property_of_type, is_numeric_property_name, is_object_type, is_type_flag_set,
            is_type_reference, number_index_type, union_constituents,
        },
        type_utils::{
            heritage_clauses, is_nullable_type, is_promise_like, is_symbol_from_default_library,
            is_type_any_type, is_type_never_type, is_type_unknown_type,
        },
        typescript::{
            FunctionNode, constrained_type_of, estree_parent_node, get_static_string,
            has_overload_signatures, is_no_unchecked_indexed_access, returned_expressions,
            unparenthesized, without_type_parentheses,
        },
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoMisleadingReturnType;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows parts of a return type that no returned value needs.
    ///
    /// ### Why is this bad?
    ///
    /// Every caller has to handle such a part, for example a `null` that never comes.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// function getName(): string | null {
    ///   return 'Ada';
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// function getName(): string {
    ///   return 'Ada';
    /// }
    ///
    /// function findName(id: number): string | null {
    ///   return id === 1 ? 'Ada' : null;
    /// }
    /// ```
    NoMisleadingReturnType,
    typescript,
    nursery,
    types,
    version = "1.100.0",
    short_description =
        "Disallow return type annotations containing types not required by returned expressions.",
);

impl Rule for NoMisleadingReturnType {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let Some(function) = FunctionNode::of(node.kind()) else { return };
        if function.return_type().is_none() {
            return;
        }
        let types = ctx.types();
        let Some(return_type) = types.ts_node(node.kind()).type_node() else { return };
        let mut ty = without_type_parentheses(return_type);
        let mut check = Check { ctx, is_index_checked: is_no_unchecked_indexed_access(types) };
        if function.is_async() {
            let Some(promised) = check.promised_type_node(ty) else { return };
            ty = promised;
        }
        // Only a part of a union can be reported
        if !check.contains_union(ty) || check.should_skip(node, function) {
            return;
        }
        if let Some(returned) = check.returned_types(node, function, ty) {
            check.check_type(ty, &returned, function.is_async());
        }
    }
}

/// Reads one place of a type, such as the elements of an array. The return type has the same place.
enum Read {
    ArrayElement,
    TupleElement { index: usize, count: usize },
    Property(String),
    TypeArgument { declared: P<Type>, index: usize, structure: Option<Structure> },
}

/// Library types that a value can fit without being an instance of them.
#[derive(Clone, Copy)]
enum Structure {
    Array,
    Promise,
}

fn union_members(node: P<Node>) -> Vec<P<Node>> {
    let node = without_type_parentheses(node);
    if node.kind() != TsKind::UnionType {
        return vec![node];
    }
    node.as_union_type_node().types().nodes().iter().flat_map(|part| union_members(*part)).collect()
}

fn is_any_or_unknown(ty: P<Type>) -> bool {
    is_type_any_type(ty) || is_type_unknown_type(ty)
}

/// All parts of the types, or `None` if they tell nothing about the values. A value that is always
/// `null` or `undefined` is often only the first one of a variable.
fn constituents(types: &[P<Type>]) -> Option<Vec<P<Type>>> {
    let parts: Vec<P<Type>> = types
        .iter()
        .flat_map(union_constituents)
        .copied()
        .filter(|ty| !is_type_never_type(*ty))
        .collect();
    let is_vague = parts.iter().any(|ty| is_any_or_unknown(*ty))
        || parts.iter().all(|ty| is_nullable_type(*ty));
    (!is_vague).then_some(parts)
}

/// An async function waits for a promise before it returns the value.
fn resolved_type(checker: &mut Checker, ty: P<Type>, is_async: bool) -> P<Type> {
    if is_async { checker.get_awaited_type(ty).unwrap_or(ty) } else { ty }
}

fn array_element_type(checker: &mut Checker, ty: P<Type>) -> Option<P<Type>> {
    (checker.is_array_type(ty) || ty.is_tuple_type())
        .then(|| number_index_type(checker, ty))
        .flatten()
}

struct Check<'c, 'a> {
    ctx: &'c LintContext<'a>,
    /// Whether the type of `a[i]` includes `undefined`.
    is_index_checked: bool,
}

impl<'a> Check<'_, 'a> {
    fn type_at(&self, node: P<Node>) -> P<Type> {
        self.ctx.types().checker().get_type_at_location(node)
    }

    /// `T` in `Promise<T>`.
    fn promised_type_node(&self, node: P<Node>) -> Option<P<Node>> {
        if node.kind() != TsKind::TypeReference {
            return None;
        }
        let types = self.ctx.types();
        let name = node.as_type_reference_node().type_name;
        let symbol = types.checker().get_symbol_at_location_exported(name)?;
        let is_promise = symbol.name() == "Promise"
            && is_symbol_from_default_library(types.program, Some(symbol));
        is_promise
            .then(|| node.type_arguments().first().map(|node| without_type_parentheses(*node)))
            .flatten()
    }

    /// Places of a type that can hold a union themselves.
    fn components(&self, node: P<Node>) -> Vec<(Read, P<Node>)> {
        match node.kind() {
            TsKind::ArrayType => {
                let element = without_type_parentheses(node.as_array_type_node().element_type);
                vec![(Read::ArrayElement, element)]
            }
            TsKind::TupleType => {
                let elements = node.as_tuple_type_node().elements().nodes();
                let count = elements.len();
                let mut components = vec![];
                for (index, element) in elements.iter().enumerate() {
                    let mut element = without_type_parentheses(*element);
                    if element.kind() == TsKind::NamedTupleMember {
                        let member = element.as_named_tuple_member();
                        // `undefined` always fits an optional element
                        if member.question_token.is_some() {
                            continue;
                        }
                        // ESTree has the rest type around the name, and nothing looks into it
                        if member.dot_dot_dot_token.is_none() {
                            element = without_type_parentheses(member.type_);
                        }
                    }
                    components.push((Read::TupleElement { index, count }, element));
                }
                components
            }
            TsKind::TypeLiteral => node
                .as_type_literal_node()
                .members()
                .nodes()
                .iter()
                .filter_map(|member| {
                    // Callers can write to a property that is not `readonly`
                    let name = member.name()?;
                    let is_fixed = member.kind() == TsKind::PropertySignature
                        && name.kind() != TsKind::ComputedPropertyName
                        && member.question_token().is_none()
                        && member.modifier_flags().intersects(ModifierFlags::Readonly);
                    let ty = member.type_node()?;
                    is_fixed.then(|| {
                        (Read::Property(name.text().to_string()), without_type_parentheses(ty))
                    })
                })
                .collect(),
            TsKind::TypeOperator => {
                let operator = node.as_type_operator_node();
                if operator.operator == TsKind::ReadonlyKeyword {
                    self.components(without_type_parentheses(operator.type_))
                } else {
                    vec![]
                }
            }
            TsKind::TypeReference => self.type_argument_components(node),
            _ => vec![],
        }
    }

    fn type_argument_components(&self, node: P<Node>) -> Vec<(Read, P<Node>)> {
        let arguments = node.type_arguments();
        if arguments.is_empty() {
            return vec![];
        }
        let types = self.ctx.types();
        let mut checker = types.checker();
        let name = node.as_type_reference_node().type_name;
        let symbol = checker.get_symbol_at_location_exported(name);
        let declared = checker.get_type_at_location(node);
        // An alias can use its type arguments anywhere, so only classes and interfaces are read
        let Some(symbol) = symbol else { return vec![] };
        if !is_type_reference(declared)
            || Some(checker.get_declared_type_of_symbol(symbol)) != declared.target()
        {
            return vec![];
        }
        // A class in a generic function also has the type parameters of the function
        let first = declared
            .target()
            .map_or(0, |target| target.as_interface_type().outer_type_parameters().len());
        let structure = if is_symbol_from_default_library(types.program, Some(symbol)) {
            match symbol.name() {
                "Array" | "ArrayLike" | "ReadonlyArray" => Some(Structure::Array),
                "PromiseLike" => Some(Structure::Promise),
                _ => None,
            }
        } else {
            None
        };
        arguments
            .iter()
            .enumerate()
            .map(|(index, argument)| {
                let read = Read::TypeArgument { declared, index: first + index, structure };
                (read, without_type_parentheses(*argument))
            })
            .collect()
    }

    fn read(&self, checker: &mut Checker, ty: P<Type>, read: &Read) -> Option<P<Type>> {
        match read {
            Read::ArrayElement => array_element_type(checker, ty),
            Read::TupleElement { index, count } => {
                if !ty.is_tuple_type() {
                    return None;
                }
                let elements = checker.get_type_arguments(ty);
                (elements.len() == *count).then(|| elements[*index])
            }
            Read::Property(name) => checker.get_type_of_property_of_type_exported(ty, name),
            Read::TypeArgument { declared, index, structure } => {
                // Both types fit each other, so a smaller argument would not make a smaller type
                if checker.is_type_assignable_to_exported(*declared, ty) {
                    return None;
                }
                let argument = (is_type_reference(ty) && ty.target() == declared.target())
                    .then(|| checker.get_type_arguments(ty).get(*index).copied())
                    .flatten();
                argument.or_else(|| match structure {
                    Some(Structure::Array) => array_element_type(checker, ty),
                    Some(Structure::Promise) => {
                        is_promise_like(self.ctx.types().program, checker, ty)
                            .then(|| checker.get_awaited_type(ty))
                            .flatten()
                    }
                    None => None,
                })
            }
        }
    }

    /// [`Self::read`], also in the types that a type is made of or extends.
    fn read_component(&self, checker: &mut Checker, ty: P<Type>, read: &Read) -> Option<P<Type>> {
        if let Some(found) = self.read(checker, ty, read) {
            return Some(found);
        }
        let sources = if ty.is_intersection() {
            ty.types()
        } else if ty.object_flags().intersects(ObjectFlags::ClassOrInterface) {
            checker.get_base_types(ty)
        } else {
            return None;
        };
        sources.iter().find_map(|source| self.read_component(checker, *source, read))
    }

    /// One place of all returned types, or `None` if one of them does not show it.
    fn component_types(&self, returned: &[P<Type>], read: &Read) -> Option<Vec<P<Type>>> {
        let mut checker = self.ctx.types().checker();
        let mut found = vec![];
        for ty in returned {
            let constraint = checker.get_base_constraint_of_type(*ty).unwrap_or(*ty);
            for part in union_constituents(&constraint) {
                found.push(self.read_component(&mut checker, *part, read)?);
            }
        }
        constituents(&found)
    }

    fn contains_union(&self, node: P<Node>) -> bool {
        node.kind() == TsKind::UnionType
            || self.components(node).iter().any(|(_, node)| self.contains_union(*node))
    }

    fn check_type(&mut self, node: P<Node>, returned: &[P<Type>], is_awaited: bool) {
        if node.kind() == TsKind::UnionType {
            return self.check_union(node, returned, is_awaited);
        }
        for (read, component) in self.components(node) {
            if let Some(types) = self.component_types(returned, &read) {
                self.check_type(component, &types, false);
            }
        }
    }

    fn check_union(&mut self, union: P<Node>, returned: &[P<Type>], is_awaited: bool) {
        let types = self.ctx.types();
        let mut reported: Vec<P<Node>> = vec![];
        let mut nested: Vec<(P<Node>, Vec<P<Type>>)> = vec![];
        {
            let mut checker = types.checker();
            let checker = &mut *checker;
            let type_of = |checker: &mut Checker, node: P<Node>| {
                let ty = checker.get_type_at_location(node);
                resolved_type(checker, ty, is_awaited)
            };
            let members: Vec<(P<Type>, P<Node>)> = union_members(union)
                .into_iter()
                .map(|node| (type_of(checker, node), node))
                .collect();
            let is_assignable = |checker: &mut Checker, from: P<Type>, to: P<Type>| {
                checker.is_type_assignable_to_exported(from, to)
            };
            // An object can need several members, one for each of its properties
            let shared: Vec<P<Type>> = returned
                .iter()
                .copied()
                .filter(|ty| {
                    !members.iter().any(|(member, _)| is_assignable(checker, *ty, *member))
                })
                .collect();
            let union = type_of(checker, union);
            if members.iter().any(|(member, _)| is_any_or_unknown(*member))
                || !shared
                    .iter()
                    .all(|ty| is_object_type(*ty) && is_assignable(checker, *ty, union))
            {
                return;
            }
            for (index, (member, node)) in members.iter().enumerate() {
                let wider: Vec<P<Type>> = members
                    .iter()
                    .enumerate()
                    .filter(|(other, _)| *other != index)
                    .map(|(_, (other, _))| *other)
                    .filter(|other| is_assignable(checker, *member, *other))
                    .collect();
                // `string` keeps the union as it is without `'a'`
                if wider.iter().any(|other| !is_assignable(checker, *other, *member)) {
                    continue;
                }
                let accepted: Vec<P<Type>> = returned
                    .iter()
                    .copied()
                    .filter(|ty| {
                        // TypeScript refuses an object with more properties, but it is still a value
                        // of the type
                        is_assignable(checker, *ty, *member)
                            || {
                                let widened = checker.get_widened_type_exported(*ty);
                                is_assignable(checker, widened, *member)
                            }
                            || shared.contains(ty) && declares_property_of(checker, *member, *ty)
                    })
                    .collect();
                if accepted.is_empty() {
                    reported.push(*node);
                } else if wider.is_empty() {
                    nested.push((*node, accepted));
                }
            }
        }
        for node in reported {
            let start = types.start_of(node);
            let end = node.end().expect_source("a parsed node");
            self.ctx.diagnostic(
                OxcDiagnostic::warn("No returned expression requires this type.")
                    .with_label(Span::new(start, end)),
            );
        }
        for (node, accepted) in nested {
            self.check_type(node, &accepted, false);
        }
    }

    /// Whether `a[b]` goes through an index signature, whose type leaves out that it can be missing.
    fn is_unchecked_access(&self, member: AstKind<'a>, object: &'a Expression<'a>) -> bool {
        let name = match member {
            AstKind::StaticMemberExpression(it) => Some(it.property.name.to_string()),
            AstKind::PrivateFieldExpression(it) => Some(it.field.name.to_string()),
            AstKind::ComputedMemberExpression(it) => get_static_string(&it.expression, self.ctx),
            _ => return false,
        };
        let ty = constrained_type_of(self.ctx.types(), object);
        let mut checker = self.ctx.types().checker();
        union_constituents(&ty).iter().any(|part| {
            !checker.get_index_infos_of_type_exported(*part).is_empty()
                && name
                    .as_ref()
                    .is_none_or(|name| checker.get_property_of_type(*part, name).is_none())
        })
    }

    /// `a[0]?.b.c` ends at the `?.` if `a[0]` is missing.
    fn can_short_circuit(&self, node: AstKind<'a>) -> bool {
        let (previous, is_optional) = match node {
            AstKind::CallExpression(it) => (&it.callee, it.optional),
            AstKind::StaticMemberExpression(it) => (&it.object, it.optional),
            AstKind::ComputedMemberExpression(it) => (&it.object, it.optional),
            AstKind::PrivateFieldExpression(it) => (&it.object, it.optional),
            _ => return false,
        };
        let previous = AstKind::from_expression(unparenthesized(previous));
        if is_optional {
            return self.unchecked_types(previous).iter().any(|ty| is_nullable_type(*ty));
        }
        self.can_short_circuit(previous)
    }

    /// Types of values that an expression can give although its type leaves them out.
    fn unchecked_types(&self, node: AstKind<'a>) -> Vec<P<Type>> {
        let of = |it: &'a Expression<'a>| {
            self.unchecked_types(AstKind::from_expression(unparenthesized(it)))
        };
        let is_missing = match node {
            AstKind::AwaitExpression(it) => return of(&it.argument),
            AstKind::ChainExpression(it) => {
                return self.unchecked_types(match &it.expression {
                    ChainElement::CallExpression(it) => AstKind::CallExpression(it),
                    ChainElement::TSNonNullExpression(it) => AstKind::TSNonNullExpression(it),
                    ChainElement::ComputedMemberExpression(it) => {
                        AstKind::ComputedMemberExpression(it)
                    }
                    ChainElement::StaticMemberExpression(it) => AstKind::StaticMemberExpression(it),
                    ChainElement::PrivateFieldExpression(it) => AstKind::PrivateFieldExpression(it),
                });
            }
            AstKind::ConditionalExpression(it) => {
                return [of(&it.consequent), of(&it.alternate)].concat();
            }
            AstKind::LogicalExpression(it) => {
                let mut left = of(&it.left);
                if it.operator != LogicalOperator::And {
                    let can_be_missing = !left.is_empty();
                    left.retain(|ty| !is_nullable_type(*ty));
                    if can_be_missing {
                        let right = self.ctx.types().type_of(&it.right);
                        left.extend(union_constituents(&right));
                    }
                }
                left.extend(of(&it.right));
                return left;
            }
            AstKind::CallExpression(_) => self.can_short_circuit(node),
            AstKind::StaticMemberExpression(it) => {
                self.is_unchecked_access(node, &it.object) || self.can_short_circuit(node)
            }
            AstKind::ComputedMemberExpression(it) => {
                self.is_unchecked_access(node, &it.object) || self.can_short_circuit(node)
            }
            AstKind::PrivateFieldExpression(it) => {
                self.is_unchecked_access(node, &it.object) || self.can_short_circuit(node)
            }
            _ => false,
        };
        if is_missing { vec![self.ctx.types().checker().get_undefined_type()] } else { vec![] }
    }

    /// Whether other code than the current call of the function can write to the variable.
    ///
    /// TypeScript keeps the type of such a variable narrowed, although a call can change it.
    fn can_be_assigned_elsewhere(&self, variable: VariableIndex, function: ScopeIndex) -> bool {
        let scopes = self.ctx.scope_manager();
        let variable = &scopes.variables[variable];
        let is_shared = scopes.scopes[variable.scope].variable_scope != function;
        variable.references.iter().map(|it| &scopes.references[*it]).any(|reference| {
            reference.is_write
                && !reference.is_init
                && (is_shared || scopes.scopes[reference.from].variable_scope != function)
        })
    }

    /// Declared types of returned variables whose narrowed type can be wrong.
    ///
    /// `None` means that the function reads such a type in another place too, so every type in it can
    /// be wrong.
    fn declared_variable_types(
        &self,
        node: &AstNode<'a>,
        expressions: &[&'a Expression<'a>],
    ) -> Option<FxHashMap<NodeId, P<Type>>> {
        let types = self.ctx.types();
        let scopes = self.ctx.scope_manager();
        let returned: Vec<NodeId> =
            expressions.iter().map(|it| AstKind::from_expression(it).node_id()).collect();
        let mut found = FxHashMap::default();
        let mut pending = vec![scopes.scope_of(node.id(), self.ctx)];
        while let Some(scope) = pending.pop() {
            let scope = &scopes.scopes[scope];
            pending.extend(&scope.child_scopes);
            for reference in &scope.references {
                let reference = &scopes.references[*reference];
                let function = scopes.scopes[reference.from].variable_scope;
                let Some(variable) = reference.resolved else { continue };
                let Some(declaration) = scopes.variables[variable].identifiers.first() else {
                    continue;
                };
                if !self.can_be_assigned_elsewhere(variable, function) {
                    continue;
                }
                let type_of = |node: NodeId| types.type_at(self.ctx.nodes().kind(node));
                let declared = type_of(declaration.node);
                if type_of(reference.identifier.node) == declared {
                    continue;
                }
                if !returned.contains(&reference.identifier.node) {
                    return None;
                }
                found.insert(reference.identifier.node, declared);
            }
        }
        Some(found)
    }

    fn returned_types(
        &self,
        node: &AstNode<'a>,
        function: FunctionNode<'a>,
        declared: P<Node>,
    ) -> Option<Vec<P<Type>>> {
        let types = self.ctx.types();
        let body = match function {
            FunctionNode::Function(it) => it.body.as_deref(),
            FunctionNode::Arrow(it) => it.body.as_function_body(),
        };
        let (expressions, ends_without_value) = match (body, function) {
            (Some(_), _) => {
                let (expressions, has_empty) = returned_expressions(node, self.ctx);
                // TypeScript sets the flag if the code can reach the end of the function
                let flags = types.ts_node(node.kind()).flags();
                (expressions, has_empty || flags.intersects(NodeFlags::HasImplicitReturn))
            }
            (None, FunctionNode::Arrow(it)) => {
                (vec![unparenthesized(it.body.as_expression()?)], false)
            }
            (None, FunctionNode::Function(_)) => return None,
        };
        if expressions.is_empty() {
            return None;
        }
        let variables = self.declared_variable_types(node, &expressions)?;
        let mut returned: Vec<P<Type>> = expressions
            .iter()
            .map(|expression| {
                let node = AstKind::from_expression(expression);
                variables.get(&node.node_id()).copied().unwrap_or_else(|| types.type_at(node))
            })
            .collect();
        if ends_without_value {
            returned.push(types.checker().get_undefined_type());
        }
        let is_async = function.is_async();
        if !self.is_index_checked {
            // The code compiles without these values, so they only count where the type takes them
            let declared = {
                let ty = self.type_at(declared);
                resolved_type(&mut types.checker(), ty, is_async)
            };
            for expression in &expressions {
                for ty in self.unchecked_types(AstKind::from_expression(expression)) {
                    let mut checker = types.checker();
                    let resolved = resolved_type(&mut checker, ty, is_async);
                    if checker.is_type_assignable_to_exported(resolved, declared) {
                        returned.push(ty);
                    }
                }
            }
        }
        let mut checker = types.checker();
        let returned: Vec<P<Type>> =
            returned.into_iter().map(|ty| resolved_type(&mut checker, ty, is_async)).collect();
        constituents(&returned)
    }

    /// Whether something else than the returned values decides about the return type.
    fn should_skip(&self, node: &AstNode<'a>, function: FunctionNode<'a>) -> bool {
        if function.is_generator() {
            return true;
        }
        if let AstKind::Function(it) = node.kind()
            && it.is_function_declaration()
        {
            return has_overload_signatures(node.kind(), self.ctx);
        }
        let parent = estree_parent_node(node.id(), self.ctx);
        // `private`, `static`, `override`, decorators and the name of a class member
        let member = match parent.kind() {
            AstKind::MethodDefinition(it) if !it.r#type.is_abstract() => {
                Some((it.accessibility, it.r#static, it.r#override, &it.decorators, &it.key))
            }
            AstKind::PropertyDefinition(it) if !it.r#type.is_abstract() => {
                Some((it.accessibility, it.r#static, it.r#override, &it.decorators, &it.key))
            }
            AstKind::AccessorProperty(it) if !it.r#type.is_abstract() => {
                Some((it.accessibility, it.r#static, it.r#override, &it.decorators, &it.key))
            }
            _ => None,
        };
        if let Some((accessibility, is_static, is_override, decorators, key)) = member {
            let body = self.ctx.nodes().parent_node(parent.id());
            let AstKind::Class(class) = self.ctx.nodes().parent_kind(body.id()) else {
                return true;
            };
            let is_private_name = key.is_private_identifier();
            let is_private = accessibility == Some(TSAccessibility::Private) || is_private_name;
            if !decorators.is_empty()
                || !class.decorators.is_empty()
                || is_override
                || !is_private && self.can_be_overridden(class)
                || matches!(parent.kind(), AstKind::MethodDefinition(_))
                    && has_overload_signatures(parent.kind(), self.ctx)
                || !is_private_name && self.has_base_class_member(parent.kind(), is_static)
            {
                return true;
            }
        }
        let is_getter = match parent.kind() {
            AstKind::MethodDefinition(it) => it.kind == MethodDefinitionKind::Get,
            AstKind::ObjectMethodProperty(it) => it.kind == ObjectMethodKind::Get,
            _ => false,
        };
        if is_getter && self.has_setter_typed_by_getter(parent.kind()) {
            return true;
        }
        let has_context = |node: P<Node>| {
            let mut checker = self.ctx.types().checker();
            checker.get_contextual_type_exported(node, ContextFlags::None).is_some()
        };
        let types = self.ctx.types();
        if matches!(parent.kind(), AstKind::ObjectProperty(_) | AstKind::ObjectMethodProperty(_)) {
            let object = self.ctx.nodes().parent_kind(parent.id());
            if matches!(object, AstKind::ObjectExpression(_)) && has_context(types.ts_node(object))
            {
                return true;
            }
        }
        let node = types.ts_node(node.kind());
        // A method is no expression for TypeScript
        matches!(node.kind(), TsKind::FunctionExpression | TsKind::ArrowFunction)
            && has_context(node)
    }

    /// Whether another class can have a member in place of this one, which has to fit its type.
    fn can_be_overridden(&self, class: &'a Class<'a>) -> bool {
        let scopes = self.ctx.scope_manager();
        class.r#abstract
            || scopes.declared_variables(class.node_id.get()).iter().any(|variable| {
                scopes.variables[*variable].references.iter().any(|reference| {
                    let node = scopes.references[*reference].identifier.node;
                    matches!(
                        estree_parent_node(node, self.ctx).kind(),
                        AstKind::Class(_)
                            | AstKind::TSClassImplements(_)
                            | AstKind::TSInterfaceHeritage(_)
                    )
                })
            })
    }

    /// Whether a type that the class extends or implements has the member, too.
    fn has_base_class_member(&self, member: AstKind<'a>, is_static: bool) -> bool {
        let node = self.ctx.types().ts_node(member);
        let (Some(name), Some(class)) = (node.name(), node.parent()) else { return false };
        let clauses = heritage_clauses(class);
        if clauses.is_empty() {
            return false;
        }
        let mut checker = self.ctx.types().checker();
        let checker = &mut *checker;
        let Some(symbol) = checker.get_symbol_at_location_exported(name) else { return false };
        let is_numeric = is_numeric_property_name(symbol.name());
        for clause in clauses.iter().map(|clause| clause.as_heritage_clause()) {
            if is_static && clause.token == TsKind::ImplementsKeyword {
                continue;
            }
            for base in clause.types.get().nodes() {
                let base = if is_static { base.expression().unwrap_or(*base) } else { *base };
                let ty = checker.get_type_at_location(base);
                if get_property_of_type(checker, ty, symbol.name()).is_some() {
                    return true;
                }
                if is_static {
                    continue;
                }
                for info in checker.get_index_infos_of_type_exported(ty) {
                    let key = info.key_type();
                    let applies = if is_numeric
                        && is_type_flag_set(key, TypeFlags::String | TypeFlags::Number)
                    {
                        true
                    } else if name.kind() == TsKind::ComputedPropertyName {
                        let name = name.expression().unwrap_or(name);
                        let ty = checker.get_type_at_location(name);
                        checker.is_type_assignable_to_exported(ty, key)
                    } else {
                        !is_type_flag_set(key, TypeFlags::Number | TypeFlags::ESSymbol)
                    };
                    if applies {
                        return true;
                    }
                }
            }
        }
        false
    }

    /// A setter without a type takes the one of the getter, so it also says what can be written.
    fn has_setter_typed_by_getter(&self, getter: AstKind<'a>) -> bool {
        let types = self.ctx.types();
        let Some(name) = types.ts_node(getter).name() else { return false };
        let symbol = types.checker().get_symbol_at_location_exported(name);
        symbol.is_some_and(|symbol| {
            symbol.declarations().iter().any(|declaration| {
                declaration.kind() == TsKind::SetAccessor
                    && declaration.parameters().iter().all(|it| it.type_node().is_none())
            })
        })
    }
}

/// Whether the type has a property of the object, or takes any through an index signature.
fn declares_property_of(checker: &mut Checker, ty: P<Type>, object: P<Type>) -> bool {
    let properties = checker.get_properties_of_type(object);
    union_constituents(&ty).iter().any(|part| {
        !checker.get_index_infos_of_type_exported(*part).is_empty()
            || properties.iter().any(|it| get_property_of_type(checker, *part, it.name()).is_some())
    })
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoMisleadingReturnType>();
}
