use rustc_hash::{FxHashMap, FxHashSet};

use oxc_ast::{
    AstKind,
    ast::{
        ArrayExpressionElement, AssignmentOperator, BinaryOperator, Expression, JSXAttributeValue,
        JSXExpression, ObjectPropertyKind, PropertyKey, UnaryOperator,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};
use oxc_type_aware::{
    TypeServices,
    ast::{Kind as TsKind, Node},
    checker::{Checker, ElementFlags, Type, TypeFlags},
    compiler::Program,
    core::P,
};

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        estree_nodes::default_value,
        js_text::to_typescript,
        member_names::static_member_value,
        ts_api_utils::{
            get_properties, is_type_flag_set, is_type_reference, number_index_type,
            union_constituents,
        },
        type_utils::{TypeText, heritage_clauses, is_number_like, is_string_like},
        typescript::{
            argument_node, assignment_target_node, contextual_type_at, get_parent_function_node,
            is_parenthesized, simple_assignment_target_node, unparenthesized,
        },
        typescript_enums::{enum_types, enum_value_type},
        typescript_function_signature::FunctionSignature,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoUnsafeEnumAssignment;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows plain numbers and texts where code expects a member of an enum.
    ///
    /// ### Why is this bad?
    ///
    /// TypeScript lets some of them through, and the code says less than the name of the member.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// enum Fruit {
    ///   Apple,
    /// }
    ///
    /// const fruit: Fruit = 0;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// enum Fruit {
    ///   Apple,
    /// }
    ///
    /// const fruit: Fruit = Fruit.Apple;
    /// ```
    NoUnsafeEnumAssignment,
    typescript,
    suspicious,
    types,
    version = "1.100.0",
    short_description = "Disallow assigning non-enum values to enum typed locations.",
);

impl Rule for NoUnsafeEnumAssignment {
    fn run_once(&self, ctx: &LintContext) {
        let types = ctx.types();
        let mut check = Check {
            ctx,
            types,
            checked: FxHashSet::default(),
            comparison: Comparison {
                program: types.program,
                mismatches: FxHashMap::default(),
                generic: FxHashMap::default(),
            },
        };
        // An outer value comes before the literals in it, which then need no report of their own
        for node in ctx.nodes() {
            check.enter(node.id(), node.kind());
        }
    }
}

#[derive(Clone, Copy)]
enum Place {
    Access,
    Argument,
    Assertion,
    Assignment,
    Mutation,
    Return,
}

impl Place {
    fn message(self, enums: &str) -> String {
        let subject = match self {
            Self::Access => "The computed key used here",
            Self::Argument => "The argument passed here",
            Self::Assertion => "The value asserted here",
            Self::Assignment => "The value assigned here",
            Self::Return => "The value returned here",
            Self::Mutation => {
                return format!(
                    "This mutation can produce a value outside of the expected enum {enums}."
                );
            }
        };
        format!("{subject} does not have a shared enum type with the expected enum {enums}.")
    }
}

struct Check<'c, 'a> {
    ctx: &'c LintContext<'a>,
    types: &'c TypeServices,
    /// Literals inside of a value with a report.
    checked: FxHashSet<NodeId>,
    comparison: Comparison,
}

fn node_of<'a>(expression: &'a Expression<'a>) -> AstKind<'a> {
    AstKind::from_expression(unparenthesized(expression))
}

impl<'a> Check<'_, 'a> {
    fn enter(&mut self, id: NodeId, kind: AstKind<'a>) {
        match kind {
            AstKind::AccessorProperty(it) => {
                if let Some(value) = it.value.as_ref().filter(|_| !it.r#type.is_abstract()) {
                    self.check_class_member(kind, &it.key, value);
                }
            }
            AstKind::PropertyDefinition(it) => {
                if let Some(value) = it.value.as_ref().filter(|_| !it.r#type.is_abstract()) {
                    self.check_class_member(kind, &it.key, value);
                }
            }
            AstKind::ArrayExpression(it) if !self.checked.contains(&id) => {
                for element in &it.elements {
                    let element = match element {
                        ArrayExpressionElement::Elision(_) => continue,
                        ArrayExpressionElement::SpreadElement(it) => AstKind::SpreadElement(it),
                        element => node_of(element.to_expression()),
                    };
                    self.check_with_context(element, element, element.span());
                }
            }
            AstKind::ObjectExpression(it) if !self.checked.contains(&id) => {
                for property in &it.properties {
                    match property {
                        ObjectPropertyKind::ObjectProperty(it) => {
                            let value = node_of(&it.value);
                            self.check_with_context(value, value, it.span);
                        }
                        ObjectPropertyKind::SpreadProperty(it) => {
                            self.check_with_context(kind, node_of(&it.argument), it.span);
                        }
                        // A method has no expected type for TypeScript
                        ObjectPropertyKind::MethodProperty(_) => {}
                    }
                }
            }
            AstKind::ArrowFunctionExpression(it) => {
                if let Some(body) = it.body.as_expression() {
                    self.check_return(body, unparenthesized(body).span());
                }
            }
            AstKind::ReturnStatement(it) => {
                if let Some(argument) = &it.argument {
                    self.check_return(argument, it.span);
                }
            }
            AstKind::AssignmentExpression(it) => {
                let target = assignment_target_node(&it.left);
                if matches!(
                    it.operator,
                    AssignmentOperator::Assign
                        | AssignmentOperator::LogicalAnd
                        | AssignmentOperator::LogicalOr
                        | AssignmentOperator::LogicalNullish
                        | AssignmentOperator::BitwiseAnd
                        | AssignmentOperator::BitwiseOR
                        | AssignmentOperator::BitwiseXOR
                ) {
                    let receiver = self.types.type_at(target);
                    self.check_value(receiver, node_of(&it.right), it.span, Place::Assignment);
                } else {
                    self.check_mutation(target, it.span);
                }
            }
            AstKind::UpdateExpression(it) => {
                self.check_mutation(simple_assignment_target_node(&it.argument), it.span);
            }
            AstKind::CallExpression(it) => {
                let arguments: Vec<_> = it.arguments.iter().map(argument_node).collect();
                self.check_arguments(kind, &arguments);
            }
            AstKind::NewExpression(it) => {
                let arguments: Vec<_> = it.arguments.iter().map(argument_node).collect();
                self.check_arguments(kind, &arguments);
            }
            AstKind::TaggedTemplateExpression(it) => {
                let arguments: Vec<_> = it.quasi.expressions.iter().map(node_of).collect();
                self.check_arguments(kind, &arguments);
            }
            AstKind::JSXAttribute(it) => {
                if let Some(JSXAttributeValue::ExpressionContainer(it)) = &it.value
                    && !matches!(it.expression, JSXExpression::EmptyExpression(_))
                {
                    let value = node_of(it.expression.to_expression());
                    self.check_with_context(value, value, value.span());
                }
            }
            AstKind::ComputedMemberExpression(it) => {
                self.check_access(node_of(&it.object), node_of(&it.expression));
            }
            AstKind::TSAsExpression(it) => self.check_assertion(kind, node_of(&it.expression)),
            AstKind::TSTypeAssertion(it) => self.check_assertion(kind, node_of(&it.expression)),
            AstKind::VariableDeclarator(it) => {
                if let Some(init) = &it.init {
                    self.check_named(kind, node_of(init), it.span);
                }
            }
            kind => {
                let Some(value) = default_value(kind) else { return };
                let value = node_of(value);
                match kind {
                    AstKind::AssignmentTargetWithDefault(it) => {
                        let receiver = self.types.type_at(assignment_target_node(&it.binding));
                        self.check_value(receiver, value, it.span, Place::Assignment);
                    }
                    AstKind::AssignmentTargetPropertyIdentifier(it) => {
                        let target = AstKind::IdentifierReference(&it.binding);
                        let receiver = self.types.type_at(target);
                        self.check_value(receiver, value, it.span, Place::Assignment);
                    }
                    AstKind::FormalParameter(it) => {
                        // Decorators and words such as `private` are not part of it in ESTree
                        let span = Span::new(it.pattern.span().start, it.span.end);
                        self.check_named(kind, value, span);
                    }
                    kind => self.check_named(kind, value, kind.span()),
                }
            }
        }
    }

    fn report(&self, span: Span, place: Place, receivers: &[P<Type>]) {
        let enums = describe_enums(&mut self.types.checker(), self.types.program, receivers);
        self.ctx.diagnostic(OxcDiagnostic::warn(place.message(&enums)).with_label(span));
    }

    /// Leaves out the literals inside of a value that has a report.
    fn mark_checked(&mut self, node: AstKind<'a>) {
        self.checked.insert(node.node_id());
        match node {
            AstKind::ArrayExpression(it) => {
                for element in &it.elements {
                    match element {
                        ArrayExpressionElement::Elision(_) => {}
                        ArrayExpressionElement::SpreadElement(it) => {
                            self.mark_checked(node_of(&it.argument));
                        }
                        element => self.mark_checked(node_of(element.to_expression())),
                    }
                }
            }
            AstKind::ConditionalExpression(it) => {
                self.mark_checked(node_of(&it.consequent));
                self.mark_checked(node_of(&it.alternate));
            }
            AstKind::LogicalExpression(it) => {
                self.mark_checked(node_of(&it.left));
                self.mark_checked(node_of(&it.right));
            }
            AstKind::ObjectExpression(it) => {
                for property in &it.properties {
                    match property {
                        ObjectPropertyKind::ObjectProperty(it) => {
                            self.mark_checked(node_of(&it.value));
                        }
                        ObjectPropertyKind::SpreadProperty(it) => {
                            self.mark_checked(node_of(&it.argument));
                        }
                        ObjectPropertyKind::MethodProperty(_) => {}
                    }
                }
            }
            AstKind::SpreadElement(it) => self.mark_checked(node_of(&it.argument)),
            AstKind::TSAsExpression(it) => self.mark_checked(node_of(&it.expression)),
            AstKind::TSNonNullExpression(it) => self.mark_checked(node_of(&it.expression)),
            AstKind::TSSatisfiesExpression(it) => self.mark_checked(node_of(&it.expression)),
            AstKind::TSTypeAssertion(it) => self.mark_checked(node_of(&it.expression)),
            _ => {}
        }
    }

    /// Whether the value only combines members of the enum as flags, as in `Flags.Read | Flags.Write`.
    fn is_safe_flags(&self, node: AstKind<'a>, receiver: P<Type>) -> bool {
        let is_safe = |operand: &'a Expression<'a>| {
            let operand = node_of(operand);
            self.is_safe_flags(operand, receiver) || {
                let ty = self.types.type_at(operand);
                !is_mismatched(&mut self.types.checker(), ty, receiver)
            }
        };
        match node {
            AstKind::BinaryExpression(it) => {
                matches!(
                    it.operator,
                    BinaryOperator::BitwiseAnd
                        | BinaryOperator::BitwiseOR
                        | BinaryOperator::BitwiseXOR
                ) && is_safe(&it.left)
                    && is_safe(&it.right)
            }
            AstKind::UnaryExpression(it) => {
                it.operator == UnaryOperator::BitwiseNot && is_safe(&it.argument)
            }
            _ => false,
        }
    }

    fn is_unsafe(&mut self, value: AstKind<'a>, sender: P<Type>, receiver: P<Type>) -> bool {
        self.comparison.has_mismatch(&mut self.types.checker(), sender, receiver)
            && !self.is_safe_flags(value, receiver)
    }

    fn check_value(&mut self, receiver: P<Type>, value: AstKind<'a>, span: Span, place: Place) {
        let sender = self.types.type_at(value);
        self.check_value_of(receiver, value, sender, span, place);
    }

    fn check_value_of(
        &mut self,
        receiver: P<Type>,
        value: AstKind<'a>,
        sender: P<Type>,
        span: Span,
        place: Place,
    ) {
        // Each part of a literal has its own report
        if matches!(value, AstKind::ArrayExpression(_) | AstKind::ObjectExpression(_))
            || !self.is_unsafe(value, sender, receiver)
        {
            return;
        }
        self.report(span, place, &[receiver]);
        self.mark_checked(value);
    }

    /// Checks against the type that TypeScript expects for `receiver`.
    fn check_with_context(&mut self, receiver: AstKind<'a>, value: AstKind<'a>, span: Span) {
        if let Some(ty) = contextual_type_at(self.types, self.types.ts_node(receiver)) {
            self.check_value(ty, value, span, Place::Assignment);
        }
    }

    /// Checks against the type of the name or pattern in a declaration.
    fn check_named(&mut self, declaration: AstKind<'a>, value: AstKind<'a>, span: Span) {
        let Some(name) = self.types.ts_node(declaration).name() else { return };
        let receiver = self.types.checker().get_type_at_location(name);
        self.check_value(receiver, value, span, Place::Assignment);
    }

    fn check_assertion(&mut self, assertion: AstKind<'a>, value: AstKind<'a>) {
        let Some(ty) = self.types.ts_node(assertion).type_node() else { return };
        let receiver = self.types.checker().get_type_at_location(ty);
        self.check_value(receiver, value, assertion.span(), Place::Assertion);
    }

    fn check_arguments(&mut self, call: AstKind<'a>, arguments: &[AstKind<'a>]) {
        if arguments.is_empty() {
            return;
        }
        let node = self.types.ts_node(call);
        let mut signature = FunctionSignature::new(&mut self.types.checker(), node);
        if matches!(call, AstKind::TaggedTemplateExpression(_)) {
            // The first parameter takes the fixed parts of the text
            signature.next_parameter_type();
        }
        for argument in arguments {
            if let AstKind::SpreadElement(it) = argument {
                let ty = self.types.type_of(&it.argument);
                if ty.is_tuple_type() {
                    self.check_tuple(ty, *argument, &mut signature);
                    continue;
                }
            }
            if let Some(parameter) = signature.next_parameter_type() {
                self.check_value(parameter, *argument, argument.span(), Place::Argument);
            }
        }
    }

    fn check_tuple(
        &mut self,
        ty: P<Type>,
        argument: AstKind<'a>,
        signature: &mut FunctionSignature,
    ) {
        let mut mismatched = vec![];
        let elements = self.types.checker().get_type_arguments(ty);
        for element in elements {
            if let Some(parameter) = signature.next_parameter_type()
                && self.comparison.has_mismatch(&mut self.types.checker(), *element, parameter)
            {
                mismatched.push(parameter);
            }
        }
        if !mismatched.is_empty() {
            self.report(argument.span(), Place::Argument, &mismatched);
        }
        let is_open = ty.target().is_some_and(|target| {
            target.as_tuple_type().combined_flags().intersects(ElementFlags::Variable)
        });
        if is_open {
            signature.consume_remaining_arguments();
        }
    }

    fn check_class_member(
        &mut self,
        member: AstKind<'a>,
        key: &'a PropertyKey<'a>,
        value: &'a Expression<'a>,
    ) {
        let value = node_of(value);
        // TypeScript does not look at the types that the class extends or implements
        let inherited = self.inherited_types(member, key);
        let sender = self.types.type_at(value);
        if !inherited.is_empty() && inherited.iter().all(|ty| self.is_unsafe(value, sender, *ty)) {
            self.report(member.span(), Place::Assignment, &inherited);
            self.mark_checked(value);
            return;
        }
        let receiver = self.types.type_at(member);
        self.check_value(receiver, value, member.span(), Place::Assignment);
    }

    fn inherited_types(&self, member: AstKind<'a>, key: &'a PropertyKey<'a>) -> Vec<P<Type>> {
        let Some(name) = static_member_value(key, self.ctx) else { return vec![] };
        let Some(class) = self.types.ts_node(member).parent() else { return vec![] };
        let mut checker = self.types.checker();
        heritage_clauses(class)
            .iter()
            .flat_map(|clause| clause.as_heritage_clause().types.get().nodes())
            .filter_map(|base| {
                let ty = checker.get_type_at_location(*base);
                let member = checker.get_property_of_type(ty, &to_typescript(&name))?;
                Some(checker.get_type_of_symbol(member))
            })
            .collect()
    }

    fn check_mutation(&self, target: AstKind<'a>, span: Span) {
        let ty = self.types.type_at(target);
        let is_enum = {
            let mut checker = self.types.checker();
            let constraint = checker.get_base_constraint_of_type(ty).unwrap_or(ty);
            !enum_types(&mut checker, constraint).is_empty()
        };
        if is_enum {
            self.report(span, Place::Mutation, &[ty]);
        }
    }

    fn check_return(&mut self, value: &'a Expression<'a>, span: Span) {
        let value = node_of(value);
        let Some(function) = get_parent_function_node(value.node_id(), self.ctx) else { return };
        let mut sender = self.types.type_at(value);
        let receiver = {
            let node = self.types.ts_node(function.kind());
            let mut checker = self.types.checker();
            let signature = checker.get_signature_from_declaration_exported(node);
            let returned = checker.get_return_type_of_signature(signature);
            if function.is_async() {
                let (Some(receiver), Some(awaited)) =
                    (checker.get_awaited_type(returned), checker.get_awaited_type(sender))
                else {
                    return;
                };
                sender = awaited;
                receiver
            } else {
                returned
            }
        };
        self.check_value_of(receiver, value, sender, span, Place::Return);
    }

    /// Checks `object[key]`, where the keys of the object are members of an enum.
    fn check_access(&mut self, object: AstKind<'a>, key: AstKind<'a>) {
        // TypeScript finds no symbol for `(foo)`, so the original does not check `(foo)[0]`
        if is_parenthesized(object.node_id(), self.ctx) {
            return;
        }
        let Some(symbol) = self.types.symbol_at(object) else { return };
        let receivers: Vec<P<Type>> = {
            let mut checker = self.types.checker();
            let receivers = symbol.declarations().iter();
            receivers.flat_map(|declaration| key_types(&mut checker, *declaration)).collect()
        };
        let has_enum = receivers
            .iter()
            .any(|receiver| !enum_types(&mut self.types.checker(), *receiver).is_empty());
        if !has_enum {
            return;
        }
        let sender = self.types.type_at(key);
        let is_other_key = receivers.iter().all(|receiver| {
            let mut checker = self.types.checker();
            self.comparison.has_mismatch(&mut checker, sender, *receiver)
                || !checker.is_type_assignable_to_exported(sender, *receiver)
        });
        if is_other_key {
            self.report(key.span(), Place::Access, &receivers);
        }
    }
}

/// Types of the keys in `{ [key in Fruit]: … }` or `{ [Fruit.Apple]: … }`.
fn key_types(checker: &mut Checker, declaration: P<Node>) -> Vec<P<Type>> {
    if !matches!(
        declaration.kind(),
        TsKind::GetAccessor
            | TsKind::Parameter
            | TsKind::PropertyDeclaration
            | TsKind::PropertySignature
            | TsKind::VariableDeclaration
    ) {
        return vec![];
    }
    let Some(ty) = declaration.type_node() else { return vec![] };
    match ty.kind() {
        TsKind::MappedType => {
            let parameter = ty.as_mapped_type_node().type_parameter;
            let constraint = parameter.as_type_parameter_declaration().constraint;
            constraint.map(|it| checker.get_type_from_type_node(it)).into_iter().collect()
        }
        TsKind::TypeLiteral => ty
            .members()
            .iter()
            .filter_map(|member| {
                member.name().filter(|name| name.kind() == TsKind::ComputedPropertyName)
            })
            .filter_map(|name| name.expression())
            .map(|name| checker.get_type_at_location(name))
            .collect(),
        _ => vec![],
    }
}

/// Names of all enums in the types, as `'Fruit', 'Vegetable'`.
fn describe_enums(checker: &mut Checker, program: &Program, types: &[P<Type>]) -> String {
    let mut names: Vec<String> = vec![];
    let mut visited: FxHashSet<P<Type>> = FxHashSet::default();
    let mut pending: Vec<P<Type>> = types.to_vec();
    while let Some(ty) = pending.pop() {
        let ty = checker.get_base_constraint_of_type(ty).unwrap_or(ty);
        if !visited.insert(ty) {
            continue;
        }
        for found in enum_types(checker, ty) {
            names.push(format!("'{}'", checker.type_text(found)));
        }
        if is_type_reference(ty) {
            pending.extend(checker.get_type_arguments(ty));
        }
        pending.extend(number_index_type(checker, ty));
        for property in get_properties(checker, program, ty).iter() {
            pending.push(checker.get_type_of_symbol(*property));
        }
    }
    names.sort_unstable();
    names.dedup();
    names.join(", ")
}

/// Whether the sender has plain values where the receiver only has members of an enum.
fn is_mismatched(checker: &mut Checker, sender: P<Type>, receiver: P<Type>) -> bool {
    let receiver_enums = enum_types(checker, receiver);
    let parts = union_constituents(&receiver);
    let has = |flags: TypeFlags| parts.iter().any(|part| enum_value_type(*part) == Some(flags));
    let (has_numbers, has_texts) = (has(TypeFlags::Number), has(TypeFlags::String));
    if !has_numbers && !has_texts {
        return false;
    }
    let others: Vec<P<Type>> =
        parts.iter().copied().filter(|part| enum_types(checker, *part).is_empty()).collect();
    union_constituents(&sender).iter().any(|part| {
        (has_numbers && is_number_like(*part) || has_texts && is_string_like(*part))
            && !enum_types(checker, *part).iter().any(|it| receiver_enums.contains(it))
            && !others.iter().any(|other| checker.is_type_assignable_to_exported(*part, *other))
    })
}

/// Pairs of a sender and a receiver that a comparison already went into.
type Visited = FxHashSet<(P<Type>, P<Type>)>;

const MAX_DEPTH: usize = 5;

/// Compares types at any depth, and keeps the answers for the file.
struct Comparison {
    program: &'static Program,
    mismatches: FxHashMap<(P<Type>, P<Type>), bool>,
    generic: FxHashMap<P<Type>, bool>,
}

impl Comparison {
    fn has_mismatch(&mut self, checker: &mut Checker, sender: P<Type>, receiver: P<Type>) -> bool {
        if let Some(answer) = self.mismatches.get(&(sender, receiver)) {
            return *answer;
        }
        let answer =
            self.has_deep_mismatch(checker, (sender, receiver), &mut Visited::default(), 0, false);
        self.mismatches.insert((sender, receiver), answer);
        answer
    }

    /// Whether the type still has type parameters in it.
    fn is_generic(&mut self, checker: &mut Checker, ty: P<Type>) -> bool {
        if let Some(answer) = self.generic.get(&ty) {
            return *answer;
        }
        // A type can contain itself
        self.generic.insert(ty, false);
        let mut parts: Vec<P<Type>> = vec![];
        if ty.is_union() || ty.is_intersection() {
            parts.extend(ty.types());
        }
        if let Some(alias) = ty.alias() {
            parts.extend(alias.type_arguments());
        }
        if is_type_reference(ty) {
            parts.extend(checker.get_type_arguments(ty));
        }
        let answer = is_type_flag_set(ty, TypeFlags::Instantiable)
            || parts.into_iter().any(|part| self.is_generic(checker, part));
        self.generic.insert(ty, answer);
        answer
    }

    fn has_deep_mismatch(
        &mut self,
        checker: &mut Checker,
        (sender, receiver): (P<Type>, P<Type>),
        visited: &mut Visited,
        depth: usize,
        is_in_generic: bool,
    ) -> bool {
        if depth > MAX_DEPTH {
            return false;
        }
        let sender = checker.get_base_constraint_of_type(sender).unwrap_or(sender);
        let receiver = checker.get_base_constraint_of_type(receiver).unwrap_or(receiver);
        if sender == receiver || !visited.insert((sender, receiver)) {
            return false;
        }
        if is_mismatched(checker, sender, receiver) {
            return true;
        }

        let mut arguments_of = |ty: P<Type>| {
            if is_type_reference(ty) { checker.get_type_arguments(ty) } else { &[] }
        };
        let (senders, receivers) = (arguments_of(sender), arguments_of(receiver));
        if senders.len() == receivers.len()
            && senders.iter().zip(receivers).any(|(sender, receiver)| {
                let pair = (*sender, *receiver);
                self.has_deep_mismatch(checker, pair, visited, depth + 1, is_in_generic)
            })
        {
            return true;
        }

        // Members of a generic type can be larger and larger generic types
        let is_generic = self.is_generic(checker, sender) || self.is_generic(checker, receiver);
        if is_generic && is_in_generic {
            return false;
        }
        let is_in_generic = is_generic || is_in_generic;
        if let (Some(sender), Some(receiver)) =
            (number_index_type(checker, sender), number_index_type(checker, receiver))
            && self.has_deep_mismatch(
                checker,
                (sender, receiver),
                visited,
                depth + 1,
                is_in_generic,
            )
        {
            return true;
        }
        get_properties(checker, self.program, receiver).iter().any(|property| {
            let Some(sender) = checker.get_property_of_type(sender, property.name()) else {
                return false;
            };
            let pair = (checker.get_type_of_symbol(sender), checker.get_type_of_symbol(*property));
            self.has_deep_mismatch(checker, pair, visited, depth + 1, is_in_generic)
        })
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUnsafeEnumAssignment>();
}
