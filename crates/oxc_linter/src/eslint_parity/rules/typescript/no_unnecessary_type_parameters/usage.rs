//! Counts how often a signature uses its type parameters, also in types that nobody wrote down.

use rustc_hash::FxHashMap;

use oxc_type_aware::{
    TypeServices,
    ast::{Kind, ModifierFlags, Node, Symbol, SymbolFlags},
    checker::{MappedType, ObjectFlags, Signature, Type, TypeFlags},
    core::P,
};

use crate::eslint_parity::utils::{
    ts_api_utils::{
        call_signatures, construct_signatures, is_object_flag_set, is_object_type,
        is_property_readonly_in_type, is_symbol_flag_set, is_type_flag_set, is_type_parameter,
        is_type_reference,
    },
    type_utils::heritage_clauses,
};

/// Uses of each type parameter, by the name in its declaration. Two stands for many.
pub type Counts = FxHashMap<P<Node>, u32>;

/// Where a value of a type goes. An outside change to an output counts as another use.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Polarity {
    Input,
    OutputContravariant,
    OutputCovariant,
    Root,
}

impl Polarity {
    fn of_parameter(self) -> Self {
        match self {
            Self::OutputCovariant => Self::OutputContravariant,
            Self::OutputContravariant => Self::OutputCovariant,
            Self::Input | Self::Root => Self::Input,
        }
    }

    fn of_return(self) -> Self {
        if self == Self::Root { Self::OutputCovariant } else { self }
    }

    fn is_output(self) -> bool {
        matches!(self, Self::OutputCovariant | Self::OutputContravariant)
    }
}

/// `countTypeParameterUsage`, for a function, a function type or a class.
pub fn count_type_parameter_usage(types: &TypeServices, node: P<Node>) -> Counts {
    let mut counts = Counts::default();
    if matches!(node.kind(), Kind::ClassDeclaration | Kind::ClassExpression) {
        count_in_class(types, node, &mut counts);
    } else {
        count_in(types, node, &mut counts, Polarity::Root, false);
    }
    counts
}

fn has_modifier(node: P<Node>, modifier: ModifierFlags) -> bool {
    node.modifier_flags().intersects(modifier)
}

fn is_private(member: P<Node>) -> bool {
    has_modifier(member, ModifierFlags::Private)
        || member.name().is_some_and(|name| name.kind() == Kind::PrivateIdentifier)
}

fn count_in_class(types: &TypeServices, class: P<Node>, counts: &mut Counts) {
    let symbol =
        class.name().and_then(|name| types.checker().get_symbol_at_location_exported(name));
    // Another declaration adds members that are not here
    if symbol.is_some_and(|symbol| is_symbol_flag_set(symbol, SymbolFlags::Interface)) {
        return;
    }
    let mut visit = |node: P<Node>, polarity: Polarity, is_mutable: bool| {
        count_in(types, node, counts, polarity, is_mutable);
    };
    let is_mutable = |member: P<Node>| !has_modifier(member, ModifierFlags::Readonly);

    for parameter in class.type_parameters() {
        visit(*parameter, Polarity::Input, false);
    }
    let bases = heritage_clauses(class)
        .iter()
        .flat_map(|clause| clause.as_heritage_clause().types.get().nodes());
    for base in bases {
        if !base.type_arguments().is_empty() {
            visit(*base, Polarity::OutputCovariant, true);
        }
    }
    let members = class.members();
    let is_signature =
        |member: P<Node>, kind: Kind| member.kind() == kind && member.body().is_none();
    let has_constructor_overloads =
        members.iter().any(|member| is_signature(*member, Kind::Constructor));
    for member in members {
        let member = *member;
        match member.kind() {
            Kind::Constructor => {
                for parameter in member.parameters() {
                    // Nobody outside sees the signature with the body then
                    if !has_constructor_overloads || member.body().is_none() {
                        visit(*parameter, Polarity::Input, false);
                    }
                    let is_property =
                        has_modifier(*parameter, ModifierFlags::ParameterPropertyModifier);
                    if is_property && !is_private(*parameter) {
                        visit(*parameter, Polarity::OutputCovariant, is_mutable(*parameter));
                    }
                }
            }
            Kind::IndexSignature => {
                for parameter in member.parameters() {
                    visit(*parameter, Polarity::OutputContravariant, false);
                }
                if let Some(ty) = member.type_node() {
                    visit(ty, Polarity::OutputCovariant, is_mutable(member));
                }
            }
            _ if has_modifier(member, ModifierFlags::Static) => {}
            Kind::SetAccessor => {
                let polarity = if is_private(member) {
                    Polarity::Input
                } else {
                    Polarity::OutputContravariant
                };
                for parameter in member.parameters() {
                    visit(*parameter, polarity, false);
                }
            }
            Kind::PropertyDeclaration | Kind::MethodDeclaration | Kind::GetAccessor => {
                let is_method = member.kind() == Kind::MethodDeclaration;
                if is_method && member.body().is_some() {
                    let symbol_of = |member: P<Node>| {
                        let name = member.name()?;
                        types.checker().get_symbol_at_location_exported(name)
                    };
                    let has_overloads = members.iter().any(|other| {
                        is_signature(*other, Kind::MethodDeclaration)
                            && symbol_of(*other) == symbol_of(member)
                    });
                    if has_overloads {
                        continue;
                    }
                }
                if is_private(member) {
                    visit(member, Polarity::Input, false);
                } else {
                    let is_mutable =
                        member.kind() == Kind::PropertyDeclaration && is_mutable(member);
                    visit(member, Polarity::OutputCovariant, is_mutable);
                }
            }
            _ => {}
        }
    }
}

/// `collectTypeParameterUsageCounts`.
///
/// @param `is_mutable` - Whether code outside can also write a value.
fn count_in(
    types: &TypeServices,
    node: P<Node>,
    counts: &mut Counts,
    polarity: Polarity,
    is_mutable: bool,
) {
    let mut collector = Collector {
        types,
        counts,
        type_usages: FxHashMap::default(),
        visited_members: vec![],
        visited_nodes: vec![],
    };
    if node.kind() == Kind::CallSignature
        || polarity != Polarity::Root && node.kind() == Kind::MethodDeclaration
    {
        let signature = types.checker().get_signature_from_declaration_exported(node);
        collector.visit_signature(signature, polarity);
        return;
    }
    let ty = types.checker().get_type_at_location(node);
    collector.visit(ty, false, polarity, node.kind() == Kind::TypeParameter);
    if is_mutable {
        collector.visit(ty, false, polarity.of_parameter(), false);
    }
}

struct Collector<'c> {
    types: &'c TypeServices,
    counts: &'c mut Counts,
    type_usages: FxHashMap<(Polarity, P<Type>), u32>,
    /// Lists of members, by their place in memory.
    visited_members: Vec<(Polarity, *const P<Symbol>)>,
    /// Constraints and defaults of type parameters.
    visited_nodes: Vec<(Polarity, P<Node>)>,
}

impl Collector<'_> {
    /// @param `has_many_uses` - Whether the type around can use this one more than once.
    /// @param `is_declaration` - Whether this is a type parameter at its declaration.
    fn visit(
        &mut self,
        ty: P<Type>,
        has_many_uses: bool,
        polarity: Polarity,
        is_declaration: bool,
    ) {
        // A type that comes this often contains itself
        let usages = self.type_usages.entry((polarity, ty)).or_default();
        *usages += 1;
        if *usages > 9 {
            return;
        }
        if is_type_parameter(ty) {
            self.visit_type_parameter(ty, has_many_uses, polarity, is_declaration);
            return;
        }
        let alias_arguments = alias_arguments(ty);
        if !alias_arguments.is_empty() && !self.is_unwrappable_readonly_alias(ty) {
            // The alias itself is not looked at, so expect more than one use there
            self.visit_all(alias_arguments, true, polarity);
        } else if ty.is_union() || ty.is_intersection() {
            self.visit_all(ty.types(), has_many_uses, polarity);
        } else if is_type_flag_set(ty, TypeFlags::IndexedAccess) {
            let access = ty.as_indexed_access_type();
            for part in [access.object_type(), access.index_type()].into_iter().flatten() {
                self.visit(part, has_many_uses, polarity, false);
            }
        } else if is_type_reference(ty) {
            self.visit_type_reference(ty, has_many_uses, polarity);
        } else if is_type_flag_set(ty, TypeFlags::TemplateLiteral) {
            self.visit_all(ty.types(), has_many_uses, polarity);
        } else if is_type_flag_set(ty, TypeFlags::Conditional) {
            let conditional = ty.as_conditional_type();
            let parts = [conditional.check_type(), conditional.extends_type()];
            for part in parts.into_iter().flatten() {
                self.visit(part, has_many_uses, polarity, false);
            }
        } else if is_object_type(ty) {
            self.visit_object(ty, polarity);
        } else {
            // `keyof T` and `Uppercase<T>`
            let operand = if is_type_flag_set(ty, TypeFlags::Index) {
                ty.as_index_type().target()
            } else if is_type_flag_set(ty, TypeFlags::StringMapping) {
                ty.as_string_mapping_type().target()
            } else {
                None
            };
            if let Some(operand) = operand {
                self.visit(operand, has_many_uses, polarity, false);
            }
        }
    }

    fn visit_all(&mut self, types: &[P<Type>], has_many_uses: bool, polarity: Polarity) {
        for ty in types {
            self.visit(*ty, has_many_uses, polarity, false);
        }
    }

    fn visit_type_parameter(
        &mut self,
        ty: P<Type>,
        has_many_uses: bool,
        polarity: Polarity,
        is_declaration: bool,
    ) {
        let declaration = ty
            .symbol()
            .and_then(|symbol| symbol.declarations().first().copied())
            .filter(|declaration| declaration.kind() == Kind::TypeParameter);
        let Some(declaration) = declaration else { return };
        if let Some(name) = declaration.name() {
            let is_many = has_many_uses || polarity == Polarity::OutputContravariant;
            *self.counts.entry(name).or_default() += if is_many { 2 } else { 1 };
        }
        let declaration = declaration.as_type_parameter_declaration();
        for node in [declaration.constraint, declaration.default_type].into_iter().flatten() {
            let key = (polarity, node);
            // One look per kind of place is enough, and at a use any earlier look
            let is_visited = if is_declaration {
                self.visited_nodes.contains(&key)
            } else {
                self.visited_nodes.iter().any(|(_, visited)| *visited == node)
            };
            if is_visited {
                continue;
            }
            self.visited_nodes.push(key);
            let ty = self.types.checker().get_type_at_location(node);
            self.visit(ty, false, polarity, false);
        }
    }

    fn visit_type_reference(&mut self, ty: P<Type>, has_many_uses: bool, polarity: Polarity) {
        let Some(target) = ty.target() else { return };
        let is_output = polarity.is_output();
        // Only code that gets an array can both read and write its elements
        let has_many_uses = has_many_uses
            || if target.is_tuple_type() {
                is_output && !target.as_tuple_type().is_readonly()
            } else if self.types.checker().is_array_type(target) {
                is_output && ty.symbol().is_some_and(|symbol| symbol.name() == "Array")
            } else {
                true
            };
        let arguments = self.types.checker().get_type_arguments(ty);
        self.visit_all(arguments, has_many_uses, polarity);
    }

    /// Visits an object type without a name of its own, such as `{ key: T }`.
    fn visit_object(&mut self, ty: P<Type>, polarity: Polarity) {
        let properties = self.types.checker().get_properties_of_type(ty);
        self.visit_properties(ty, properties, polarity);
        if is_mapped_type(ty) {
            self.visit_mapped_type(ty, !properties.is_empty(), polarity, false);
        }
        let indexes = {
            let mut checker = self.types.checker();
            let keys = [checker.get_number_type(), checker.get_string_type()];
            keys.map(|key| checker.get_index_type_of_type(ty, key))
        };
        for index in indexes.into_iter().flatten() {
            self.visit(index, true, polarity, false);
        }
        let signatures = {
            let mut checker = self.types.checker();
            [call_signatures(&mut checker, ty), construct_signatures(&mut checker, ty)].concat()
        };
        for signature in signatures {
            self.visit_signature(signature, polarity);
        }
    }

    fn visit_signature(&mut self, signature: P<Signature>, polarity: Polarity) {
        let of_parameter = polarity.of_parameter();
        for parameter in signature.type_parameters() {
            self.visit(*parameter, false, of_parameter, true);
        }
        let parameters =
            signature.this_parameter().into_iter().chain(signature.parameters().iter().copied());
        for parameter in parameters {
            let ty = self.types.checker().get_type_of_symbol(parameter);
            self.visit(ty, false, of_parameter, false);
        }
        let returned = {
            let mut checker = self.types.checker();
            // The type comes first. The other way around, a function that calls itself gives `any`
            let returned = checker.get_return_type_of_signature(signature);
            let predicate = checker.get_type_predicate_of_signature_exported(signature);
            predicate.and_then(|predicate| predicate.type_()).unwrap_or(returned)
        };
        self.visit(returned, false, polarity.of_return(), false);
    }

    fn visit_properties(
        &mut self,
        object: P<Type>,
        properties: &'static [P<Symbol>],
        polarity: Polarity,
    ) {
        let key = (polarity, properties.as_ptr());
        if properties.is_empty() || self.visited_members.contains(&key) {
            return;
        }
        self.visited_members.push(key);
        for property in properties {
            let property = *property;
            let has_getter = is_symbol_flag_set(property, SymbolFlags::GetAccessor);
            let ty = self.types.checker().get_type_of_symbol(property);
            if is_symbol_flag_set(property, SymbolFlags::SetAccessor) {
                if !has_getter {
                    self.visit(ty, false, polarity.of_parameter(), false);
                    continue;
                }
                self.visit_setters(property, ty, polarity);
            }
            self.visit(ty, false, polarity, false);
            if polarity.is_output()
                && !has_getter
                && !is_symbol_flag_set(property, SymbolFlags::Method)
                && !is_property_readonly_in_type(
                    &mut self.types.checker(),
                    self.types.program,
                    object,
                    property.name(),
                )
            {
                self.visit(ty, false, polarity.of_parameter(), false);
            }
        }
    }

    /// Visits what the setters take. Their type can differ from the one of the getter.
    fn visit_setters(&mut self, property: P<Symbol>, ty: P<Type>, polarity: Polarity) {
        let of_kind = |kind: Kind| {
            property.declarations().iter().copied().filter(move |it| it.kind() == kind)
        };
        let getter = of_kind(Kind::GetAccessor).next_back().map(|getter| {
            let mut checker = self.types.checker();
            let signature = checker.get_signature_from_declaration_exported(getter);
            checker.get_return_type_of_signature(signature)
        });
        for parameter in of_kind(Kind::SetAccessor).flat_map(|setter| setter.parameters()) {
            let declared = self.types.checker().get_type_at_location(*parameter);
            let taken = if Some(declared) == getter { ty } else { declared };
            self.visit(taken, false, polarity.of_parameter(), false);
        }
    }

    fn visit_mapped_type(
        &mut self,
        ty: P<Type>,
        has_properties: bool,
        polarity: Polarity,
        is_readonly: bool,
    ) {
        MappedType::resolve_components(&mut self.types.checker(), ty);
        let mapped = ty.as_mapped_type();
        if let Some(parameter) = mapped.type_parameter() {
            self.visit(parameter, false, polarity, true);
        }
        let is_readonly = is_readonly || is_readonly_mapped_type(ty);
        // Properties have their own visit
        if !has_properties {
            if is_readonly_utility_alias(ty)
                && let [inner] = alias_arguments(ty)
                && is_mapped_type(*inner)
            {
                let has_properties =
                    !self.types.checker().get_properties_of_type(*inner).is_empty();
                self.visit_mapped_type(*inner, has_properties, polarity, true);
                return;
            }
            // For a type with type arguments, TypeScript 6 only knows the template if a key is generic
            let has_template =
                ty.target().is_none() || self.types.checker().is_generic_mapped_type(ty);
            if has_template && let Some(template) = mapped.template_type() {
                self.visit(template, false, polarity, false);
                if polarity.is_output() && !is_readonly {
                    self.visit(template, false, polarity.of_parameter(), false);
                }
                // The declaration of the key only has the constraint without type arguments
                let declared = mapped
                    .type_parameter()
                    .and_then(|parameter| parameter.symbol())
                    .and_then(|symbol| {
                        symbol.declarations().iter().find(|it| it.kind() == Kind::TypeParameter)
                    })
                    .and_then(|it| it.as_type_parameter_declaration().constraint)
                    .map(|constraint| self.types.checker().get_type_at_location(constraint));
                if let Some(constraint) = mapped.constraint_type()
                    && Some(constraint) != declared
                {
                    self.visit(constraint, false, polarity, false);
                }
            }
        }
        if let Some(name) = mapped.name_type() {
            self.visit(name, false, polarity, false);
        }
    }

    /// Whether `Readonly<…>` stands around an object type that is written there.
    fn is_unwrappable_readonly_alias(&self, ty: P<Type>) -> bool {
        let mut current = ty;
        while is_readonly_utility_alias(current)
            && let [inner] = alias_arguments(current)
        {
            current = *inner;
        }
        current != ty
            && alias_arguments(current).is_empty()
            && is_object_type(current)
            && !is_type_reference(current)
            && (is_mapped_type(current)
                || !self.types.checker().get_properties_of_type(current).is_empty())
    }
}

fn alias_arguments(ty: P<Type>) -> &'static [P<Type>] {
    ty.alias().map_or(&[], |alias| alias.type_arguments())
}

fn is_mapped_type(ty: P<Type>) -> bool {
    is_object_type(ty) && is_object_flag_set(ty, ObjectFlags::Mapped)
}

fn is_readonly_mapped_type(ty: P<Type>) -> bool {
    let declarations = ty.symbol().map_or(&[][..], |symbol| symbol.declarations());
    declarations
        .iter()
        .find(|declaration| declaration.kind() == Kind::MappedType)
        .and_then(|declaration| declaration.as_mapped_type_node().readonly_token)
        .is_some_and(|token| token.kind() != Kind::MinusToken)
}

/// Whether the type comes from an alias like `type Readonly<T> = { readonly [P in keyof T]: T[P] }`.
fn is_readonly_utility_alias(ty: P<Type>) -> bool {
    if !is_mapped_type(ty) || alias_arguments(ty).len() != 1 || !is_readonly_mapped_type(ty) {
        return false;
    }
    let declaration = ty.alias().and_then(|alias| alias.symbol()).and_then(|symbol| {
        symbol.declarations().iter().find(|it| it.kind() == Kind::TypeAliasDeclaration)
    });
    let Some(declaration) = declaration else { return false };
    let [parameter] = declaration.type_parameters() else { return false };
    let Some(mapped) = declaration.type_node().filter(|it| it.kind() == Kind::MappedType) else {
        return false;
    };
    let mapped = mapped.as_mapped_type_node();
    if mapped.name_type.is_some() {
        return false;
    }
    let refers_to = |node: P<Node>, declaration: P<Node>| {
        node.kind() == Kind::TypeReference && {
            let name = node.as_type_reference_node().type_name;
            name.kind() == Kind::Identifier
                && declaration.name().is_some_and(|declared| declared.text() == name.text())
        }
    };
    let key = mapped.type_parameter;
    let is_key_of_parameter = key
        .as_type_parameter_declaration()
        .constraint
        .filter(|constraint| constraint.kind() == Kind::TypeOperator)
        .map(|constraint| constraint.as_type_operator_node())
        .is_some_and(|operator| {
            operator.operator == Kind::KeyOfKeyword && refers_to(operator.type_, *parameter)
        });
    is_key_of_parameter
        && mapped
            .type_
            .filter(|value| value.kind() == Kind::IndexedAccessType)
            .map(|value| value.as_indexed_access_type_node())
            .is_some_and(|value| {
                refers_to(value.object_type, *parameter) && refers_to(value.index_type, key)
            })
}
