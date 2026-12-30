use rustc_hash::FxHashMap;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use oxc_ast::{
    AstKind,
    ast::{
        Argument, AssignmentOperator, BinaryOperator, Class, Expression, JSXExpression,
        LogicalOperator, ObjectPropertyKind, TSType, TSTypeName,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::GetSpan;
use oxc_type_aware::{
    TypeServices,
    ast::{Kind as TsKind, Node, Symbol, SymbolFlags},
    checker::{ElementFlags, Type, TypeFlags},
    core::P,
};

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        estree_nodes,
        ts_api_utils::{
            call_signatures, construct_signatures, is_object_type, is_rest_parameter,
            is_symbol_flag_set, is_type_flag_set, is_type_parameter, number_index_type,
            union_constituents,
        },
        type_utils::{TypeText, get_type_name, is_symbol_from_default_library},
        typescript::{
            FunctionNode, argument_node, assignment_target_node, constrained_type_of,
            contextual_type_at, get_parent_function_node, is_same_expression,
            matches_type_or_base_type, unparenthesized,
        },
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct NoBaseToString(Box<Config>);

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Config {
    /// Whether to also check values of type `unknown`.
    check_unknown: bool,
    /// Names of types that the rule takes as fine.
    ignored_type_names: Vec<String>,
}

impl Default for Config {
    fn default() -> Self {
        let names = ["Error", "RegExp", "URL", "URLSearchParams"];
        Self {
            check_unknown: false,
            ignored_type_names: names.iter().map(ToString::to_string).collect(),
        }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows turning an object into text if it has no `toString` of its own.
    ///
    /// ### Why is this bad?
    ///
    /// The text is `[object Object]`, which nobody wants to read.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// const user = { name: 'Ada' };
    /// console.log(`Hello ${user}`);
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// const user = { name: 'Ada' };
    /// console.log(`Hello ${user.name}`);
    /// ```
    NoBaseToString,
    typescript,
    correctness,
    types,
    config = Config,
    version = "1.100.0",
    short_description = "Require `.toString()` and `.toLocaleString()` to only be called on objects which provide useful information when stringified.",
);

impl Rule for NoBaseToString {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::error::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn to_configuration(&self) -> Option<Result<serde_json::Value, serde_json::Error>> {
        Some(serde_json::to_value(&self.0))
    }

    fn run_once(&self, ctx: &LintContext) {
        let mut check = Check {
            ctx,
            types: ctx.types(),
            config: &self.0,
            needs_own: FxHashMap::default(),
            reported: vec![],
        };
        // Several nodes can check the same value. The first one that reports it wins, so the nodes
        // have to come in the order in which ESLint enters them.
        for node in ctx.nodes() {
            check.enter(node.id(), node.kind());
        }
    }
}

/// How often a value turns into `[object Object]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Usefulness {
    Always,
    Never,
    Sometimes,
}

impl Usefulness {
    /// The word in the messages.
    fn word(self) -> &'static str {
        match self {
            Self::Always => "always",
            Self::Never => "will",
            Self::Sometimes => "may",
        }
    }

    fn of_union(parts: &[Self]) -> Self {
        for certainty in [Self::Never, Self::Always] {
            if parts.iter().all(|part| *part == certainty) {
                return certainty;
            }
        }
        Self::Sometimes
    }

    fn worst(parts: &[Self]) -> Self {
        for certainty in [Self::Never, Self::Sometimes] {
            if parts.contains(&certainty) {
                return certainty;
            }
        }
        Self::Always
    }
}

/// Where the type that a value has to fit comes from. It is only looked up if it is needed.
#[derive(Clone, Copy)]
enum Target<'a> {
    /// The type that the code around the node expects.
    Contextual(AstKind<'a>),
    /// The constraint of the type parameter that a call uses for an argument.
    Constraint {
        call: AstKind<'a>,
        count: usize,
        offset: usize,
        index: usize,
    },
    Known(Option<P<Type>>),
}

const METHODS: [&str; 3] = ["toLocaleString", "toString", "valueOf"];

struct Check<'c, 'a> {
    ctx: &'c LintContext<'a>,
    types: &'c TypeServices,
    config: &'c Config,
    /// Answers of [`Self::may_require_own`].
    needs_own: FxHashMap<P<Type>, bool>,
    /// Values with a report about an assignment.
    reported: Vec<NodeId>,
}

impl<'a> Check<'_, 'a> {
    fn enter(&mut self, id: NodeId, kind: AstKind<'a>) {
        match kind {
            AstKind::PropertyDefinition(it) if it.type_annotation.is_some() => {
                if let Some(value) = it.value.as_ref().filter(|_| !it.r#type.is_abstract()) {
                    self.check_site(value);
                }
            }
            AstKind::AccessorProperty(it) if it.type_annotation.is_some() => {
                if let Some(value) = it.value.as_ref().filter(|_| !it.r#type.is_abstract()) {
                    self.check_site(value);
                }
            }
            AstKind::ArrayExpression(_) => self.check_array(kind),
            AstKind::ArrowFunctionExpression(it) => {
                if let Some(body) = it.body.as_expression() {
                    self.check_site(body);
                }
            }
            AstKind::AssignmentExpression(it) => match it.operator {
                AssignmentOperator::Addition => {
                    self.check_addition(
                        assignment_target_node(&it.left),
                        AstKind::from_expression(unparenthesized(&it.right)),
                    );
                }
                AssignmentOperator::Assign
                | AssignmentOperator::LogicalAnd
                | AssignmentOperator::LogicalOr
                | AssignmentOperator::LogicalNullish => self.check_site(&it.right),
                _ => {}
            },
            AstKind::BinaryExpression(it) if it.operator == BinaryOperator::Addition => {
                self.check_addition(
                    AstKind::from_expression(unparenthesized(&it.left)),
                    AstKind::from_expression(unparenthesized(&it.right)),
                );
            }
            AstKind::CallExpression(it) => {
                if let Some(argument) = it.arguments.first().and_then(Argument::as_expression)
                    && matches!(unparenthesized(&it.callee), Expression::Identifier(it) if it.name == "String")
                    && self.is_global_string(id)
                {
                    self.check_expression(argument, None);
                }
                let arguments: Vec<_> = it.arguments.iter().map(argument_node).collect();
                self.check_arguments(kind, &arguments, 0);
                self.check_method_call(unparenthesized(&it.callee));
            }
            AstKind::NewExpression(it) => {
                let arguments: Vec<_> = it.arguments.iter().map(argument_node).collect();
                self.check_arguments(kind, &arguments, 0);
            }
            AstKind::TaggedTemplateExpression(it) => {
                let arguments: Vec<_> = it
                    .quasi
                    .expressions
                    .iter()
                    .map(|it| AstKind::from_expression(unparenthesized(it)))
                    .collect();
                // The first parameter takes the fixed parts of the text
                self.check_arguments(kind, &arguments, 1);
            }
            AstKind::Class(it) => self.check_implements(id, it),
            AstKind::ConditionalExpression(it) => {
                self.check_site(&it.consequent);
                self.check_site(&it.alternate);
            }
            AstKind::JSXExpressionContainer(it) => {
                if let JSXExpression::EmptyExpression(_) = &it.expression {
                    return;
                }
                self.check_site(it.expression.to_expression());
            }
            AstKind::LogicalExpression(it) => {
                if self.contextual_type(kind).is_some() {
                    self.check_site(&it.left);
                    self.check_site(&it.right);
                }
            }
            AstKind::ObjectExpression(it) => {
                for property in &it.properties {
                    if let ObjectPropertyKind::ObjectProperty(it) = property {
                        self.check_site(&it.value);
                    }
                }
            }
            AstKind::ReturnStatement(it) => {
                if let Some(argument) = &it.argument {
                    self.check_site(argument);
                }
            }
            AstKind::SequenceExpression(it) => {
                if let Some(last) = it.expressions.last() {
                    self.check_site(last);
                }
            }
            AstKind::TemplateLiteral(it) => {
                if !matches!(self.ctx.nodes().parent_kind(id), AstKind::TaggedTemplateExpression(_))
                {
                    for expression in &it.expressions {
                        self.check_expression(expression, None);
                    }
                }
            }
            AstKind::TSSatisfiesExpression(it) => self.check_site(&it.expression),
            AstKind::VariableDeclarator(it) => {
                if let Some(init) = it.init.as_ref().filter(|_| it.type_annotation.is_some()) {
                    self.check_site(init);
                }
            }
            AstKind::YieldExpression(it) if !it.delegate => {
                if let Some(argument) = &it.argument {
                    self.check_site(argument);
                }
            }
            kind => {
                if let Some(value) = estree_nodes::default_value(kind) {
                    self.check_site(value);
                }
            }
        }
    }

    fn contextual_type(&self, node: AstKind<'a>) -> Option<P<Type>> {
        contextual_type_at(self.types, self.types.ts_node(node))
    }

    fn is_global_string(&self, node: NodeId) -> bool {
        let scopes = self.ctx.scope_manager();
        let scope = scopes.scope_of(node, self.ctx);
        scopes
            .variable_by_name(scope, "String")
            .is_none_or(|variable| scopes.variables[variable].defs.is_empty())
    }

    /// Checks `a.toString()` and `a.join()`.
    fn check_method_call(&mut self, callee: &'a Expression<'a>) {
        let (object, name) = match callee {
            Expression::StaticMemberExpression(it) => (&it.object, it.property.name.as_str()),
            // The original does not ask whether the name is in `[…]`
            Expression::ComputedMemberExpression(it) => match unparenthesized(&it.expression) {
                Expression::Identifier(name) => (&it.object, name.name.as_str()),
                _ => return,
            },
            _ => return,
        };
        match name {
            "toLocaleString" | "toString" => self.check_expression(object, None),
            "join" => {
                let certainty = self.join_certainty(constrained_type_of(self.types, object));
                if certainty != Usefulness::Always {
                    let span = unparenthesized(object).span();
                    let (name, certainty) = (self.ctx.source_range(span), certainty.word());
                    self.ctx.diagnostic(
                        OxcDiagnostic::warn(format!(
                            "Using `join()` for {name} {certainty} use Object's default stringification format ('[object Object]') when stringified."
                        ))
                        .with_label(span),
                    );
                }
            }
            _ => {}
        }
    }

    fn check_addition(&self, left: AstKind<'a>, right: AstKind<'a>) {
        let (left_type, right_type) = (self.types.type_at(left), self.types.type_at(right));
        let is_text = |ty| get_type_name(&mut self.types.checker(), ty) == "string";
        if is_text(left_type) {
            self.check_node(right, right_type);
        } else if is_text(right_type) {
            self.check_node(left, left_type);
        }
    }

    fn check_expression(&self, expression: &'a Expression<'a>, ty: Option<P<Type>>) {
        let node = AstKind::from_expression(unparenthesized(expression));
        let ty = ty.unwrap_or_else(|| self.types.type_at(node));
        self.check_node(node, ty);
    }

    /// Checks a value that turns into text here.
    fn check_node(&self, node: AstKind<'a>, ty: P<Type>) {
        if is_literal(node) {
            return;
        }
        let certainty = self.to_string_certainty(ty, &mut vec![]);
        if certainty != Usefulness::Always {
            let (name, certainty) = (self.ctx.source_range(node.span()), certainty.word());
            self.ctx.diagnostic(
                OxcDiagnostic::warn(format!(
                    "'{name}' {certainty} use Object's default stringification format ('[object Object]') when stringified."
                ))
                .with_label(node.span()),
            );
        }
    }

    /// Checks an array where the text of each element ends up in the result.
    fn join_certainty(&self, ty: P<Type>) -> Usefulness {
        if ty.is_union() {
            let parts: Vec<_> = ty.types().iter().map(|part| self.join_certainty(*part)).collect();
            return Usefulness::of_union(&parts);
        }
        if ty.is_intersection() {
            return of_intersection(ty, &mut |part| self.join_certainty(part));
        }
        match self.element_types(ty) {
            Some(elements) => self.elements_certainty(&elements, &mut vec![]),
            None => Usefulness::Always,
        }
    }

    fn elements_certainty(&self, elements: &[P<Type>], visited: &mut Vec<P<Type>>) -> Usefulness {
        let parts: Vec<_> =
            elements.iter().map(|part| self.to_string_certainty(*part, visited)).collect();
        Usefulness::worst(&parts)
    }

    fn to_string_certainty(&self, ty: P<Type>, visited: &mut Vec<P<Type>>) -> Usefulness {
        // An array can contain itself
        if visited.contains(&ty) {
            return Usefulness::Always;
        }
        if is_type_parameter(ty) {
            let constraint = self.types.checker().get_base_constraint_of_type(ty);
            return match constraint {
                Some(constraint) => self.to_string_certainty(constraint, visited),
                None if self.config.check_unknown => Usefulness::Sometimes,
                None => Usefulness::Always,
            };
        }
        // The library has no `toString` for booleans
        if is_type_flag_set(ty, TypeFlags::Boolean | TypeFlags::BooleanLiteral)
            || self.is_ignored(ty)
        {
            return Usefulness::Always;
        }
        if ty.is_intersection() {
            return of_intersection(ty, &mut |part| self.to_string_certainty(part, visited));
        }
        if ty.is_union() {
            let parts: Vec<_> =
                ty.types().iter().map(|part| self.to_string_certainty(*part, visited)).collect();
            return Usefulness::of_union(&parts);
        }
        if let Some(elements) = self.element_types(ty) {
            visited.push(ty);
            let certainty = self.elements_certainty(&elements, visited);
            visited.pop();
            return certainty;
        }
        match self.has_only_object_methods(ty) {
            Some(true) => Usefulness::Never,
            None if self.config.check_unknown && ty.flags() == TypeFlags::Unknown => {
                Usefulness::Sometimes
            }
            _ => Usefulness::Always,
        }
    }

    fn is_ignored(&self, ty: P<Type>) -> bool {
        let names = &self.config.ignored_type_names;
        let is_ignored = |name: &str| names.iter().any(|it| it == name);
        let symbol = ty.alias().and_then(|alias| alias.symbol()).or_else(|| ty.symbol());
        let has_type_parameters = symbol
            .and_then(|symbol| symbol.declarations().first().copied())
            .is_some_and(|declaration| {
                matches!(
                    declaration.kind(),
                    TsKind::TypeAliasDeclaration
                        | TsKind::InterfaceDeclaration
                        | TsKind::ClassDeclaration
                ) && declaration.type_parameter_list().is_some()
            });
        if has_type_parameters && symbol.is_some_and(|symbol| is_ignored(symbol.name())) {
            return true;
        }
        matches_type_or_base_type(self.types, ty, &mut |ty| {
            is_ignored(&get_type_name(&mut self.types.checker(), ty))
        })
    }

    /// Whether the text comes from the methods of `Object`, or `None` if there are no methods.
    fn has_only_object_methods(&self, ty: P<Type>) -> Option<bool> {
        let properties = self.types.checker().get_properties_of_type(ty);
        if properties.iter().any(|property| {
            property.value_declaration().is_some_and(|it| self.is_symbol_to_primitive(it))
        }) {
            return Some(false);
        }
        let mut is_on_object = None;
        for name in METHODS {
            let method = self.types.checker().get_property_of_type(ty, name);
            let Some(method) = method.filter(|method| !method.declarations().is_empty()) else {
                continue;
            };
            if is_declared_outside(method, &["Object"]) {
                return Some(false);
            }
            is_on_object = Some(true);
        }
        is_on_object
    }

    /// Whether the member is `[Symbol.toPrimitive]`.
    fn is_symbol_to_primitive(&self, member: P<Node>) -> bool {
        if !matches!(
            member.kind(),
            TsKind::MethodSignature
                | TsKind::MethodDeclaration
                | TsKind::PropertySignature
                | TsKind::PropertyDeclaration
        ) {
            return false;
        }
        let access = member
            .name()
            .filter(|name| name.kind() == TsKind::ComputedPropertyName)
            .and_then(|name| name.expression())
            .filter(|access| access.kind() == TsKind::PropertyAccessExpression);
        let Some((object, name)) = access.and_then(|it| Some((it.expression()?, it.name()?)))
        else {
            return false;
        };
        if object.kind() != TsKind::Identifier
            || object.text() != "Symbol"
            || name.kind() != TsKind::Identifier
            || name.text() != "toPrimitive"
        {
            return false;
        }
        let symbol = self.types.checker().get_symbol_at_location_exported(object);
        is_symbol_from_default_library(self.types.program, symbol)
    }

    /// Whether an object has to bring its own method to fit the type.
    ///
    /// TypeScript takes the one of `Object` for it.
    fn requires_own(&self, ty: P<Type>) -> bool {
        let checker = &mut *self.types.checker();
        if !is_object_type(ty)
            || !call_signatures(checker, ty).is_empty()
            || !construct_signatures(checker, ty).is_empty()
        {
            return false;
        }
        METHODS.iter().any(|name| {
            checker.get_property_of_type(ty, name).is_some_and(|method| {
                !is_symbol_flag_set(method, SymbolFlags::Optional)
                    && (method.declarations().is_empty()
                        || is_declared_outside(method, &["Array", "Object", "ReadonlyArray"]))
            })
        })
    }

    fn resolve_constraint(&self, ty: P<Type>) -> Option<P<Type>> {
        if is_type_flag_set(ty, TypeFlags::Instantiable) {
            self.types.checker().get_base_constraint_of_type(ty)
        } else {
            Some(ty)
        }
    }

    fn element_types(&self, ty: P<Type>) -> Option<Vec<P<Type>>> {
        let mut checker = self.types.checker();
        if ty.is_tuple_type() {
            return Some(checker.get_type_arguments(ty).to_vec());
        }
        if checker.is_array_type(ty) {
            return Some(number_index_type(&mut checker, ty).into_iter().collect());
        }
        None
    }

    /// Whether [`Self::requires_own`] holds for some part of the type.
    fn may_require_own(&mut self, ty: P<Type>) -> bool {
        fn worker(check: &Check<'_, '_>, ty: P<Type>, visited: &mut Vec<P<Type>>) -> bool {
            let Some(ty) = check.resolve_constraint(ty).filter(|ty| !visited.contains(ty)) else {
                return false;
            };
            visited.push(ty);
            if ty.is_union() || ty.is_intersection() {
                return ty.types().iter().any(|part| worker(check, *part, visited));
            }
            match check.element_types(ty) {
                Some(elements) => elements.iter().any(|part| worker(check, *part, visited)),
                None => check.requires_own(ty),
            }
        }
        if let Some(answer) = self.needs_own.get(&ty) {
            return *answer;
        }
        let answer = worker(self, ty, &mut vec![]);
        self.needs_own.insert(ty, answer);
        answer
    }

    /// How a value of the type `source` turns into text where code expects a `target`.
    fn assignment_certainty(
        &self,
        source: P<Type>,
        target: P<Type>,
        visited: &mut Vec<P<Type>>,
    ) -> Usefulness {
        let (Some(source), Some(target)) =
            (self.resolve_constraint(source), self.resolve_constraint(target))
        else {
            return Usefulness::Always;
        };
        if visited.contains(&target) {
            return Usefulness::Always;
        }
        if source.is_union() {
            let parts: Vec<_> = source
                .types()
                .iter()
                .map(|part| self.assignment_certainty(*part, target, visited))
                .collect();
            return Usefulness::of_union(&parts);
        }
        if target.is_union() {
            let mut parts: Vec<P<Type>> = target
                .types()
                .iter()
                .copied()
                .filter(|part| self.types.checker().is_type_assignable_to_exported(source, *part))
                .collect();
            if parts.is_empty() {
                parts = target.types().to_vec();
            }
            let parts: Vec<_> = parts
                .into_iter()
                .map(|part| self.assignment_certainty(source, part, visited))
                .collect();
            if parts.contains(&Usefulness::Always) {
                return Usefulness::Always;
            }
            return Usefulness::of_union(&parts);
        }
        if target.is_intersection() {
            let parts: Vec<_> = target
                .types()
                .iter()
                .map(|part| self.assignment_certainty(source, *part, visited))
                .collect();
            return Usefulness::worst(&parts);
        }
        let Some(target_elements) = self.element_types(target) else {
            return if self.requires_own(target) {
                self.to_string_certainty(source, &mut vec![])
            } else {
                Usefulness::Always
            };
        };
        let Some(source_elements) = self.element_types(source) else { return Usefulness::Always };
        let is_tuple = target.is_tuple_type();
        if is_tuple
            && tuple_flags(target)
                .into_iter()
                .fold(ElementFlags::empty(), |all, it| all | it)
                .intersects(ElementFlags::Variable)
        {
            return Usefulness::Always;
        }
        visited.push(target);
        let parts: Vec<_> = source_elements
            .iter()
            .enumerate()
            .map(|(index, element)| {
                let target = target_elements.get(if is_tuple { index } else { 0 });
                target.map_or(Usefulness::Always, |target| {
                    self.assignment_certainty(*element, *target, visited)
                })
            })
            .collect();
        visited.pop();
        Usefulness::worst(&parts)
    }

    fn may_use_object_method(&self, ty: P<Type>, visited: &mut Vec<P<Type>>) -> bool {
        let Some(ty) = self.resolve_constraint(ty).filter(|ty| !visited.contains(ty)) else {
            return false;
        };
        if ty.is_union() {
            return ty.types().iter().any(|part| self.may_use_object_method(*part, visited));
        }
        if ty.is_intersection() {
            return ty.types().iter().all(|part| self.may_use_object_method(*part, visited));
        }
        if let Some(elements) = self.element_types(ty) {
            visited.push(ty);
            let uses = elements.iter().any(|part| self.may_use_object_method(*part, visited));
            visited.pop();
            return uses;
        }
        self.has_only_object_methods(ty) == Some(true)
    }

    fn target_type(&self, target: Target<'a>) -> Option<P<Type>> {
        match target {
            Target::Contextual(node) => self.contextual_type(node),
            Target::Known(ty) => ty,
            Target::Constraint { call, count, offset, index } => {
                if index >= count {
                    return None;
                }
                self.parameter_constraint(call, index + offset)
            }
        }
    }

    /// Constraint of the type parameter that the parameter of a generic function has as its type.
    ///
    /// TypeScript only expects the inferred type there.
    fn parameter_constraint(&self, call: AstKind<'a>, index: usize) -> Option<P<Type>> {
        let node = self.types.ts_node(call);
        let mut checker = self.types.checker();
        let declaration = checker.get_resolved_signature_exported(node).declaration()?;
        let signature = checker.get_signature_from_declaration_exported(declaration);
        if signature.type_parameters().is_empty() {
            return None;
        }
        let parameters = signature.parameters();
        drop(checker);
        let ty = self.parameter_type_at(parameters, index, node)?;
        union_constituents(&ty)
            .iter()
            .any(|part| is_type_flag_set(*part, TypeFlags::TypeParameter))
            .then(|| self.types.checker().get_base_constraint_of_type(ty))
            .flatten()
    }

    fn parameter_type_at(
        &self,
        parameters: &[P<Symbol>],
        index: usize,
        node: P<Node>,
    ) -> Option<P<Type>> {
        let rest = rest_parameter_index(parameters);
        let mut checker = self.types.checker();
        if index < rest {
            return checker.get_type_of_symbol_at_location(parameters[index], Some(node));
        }
        let ty = checker.get_type_of_symbol_at_location(*parameters.get(rest)?, Some(node))?;
        checker.is_array_type(ty).then(|| number_index_type(&mut checker, ty)).flatten()
    }

    /// Checks whether the value fits one of the types without a `toString` of its own.
    fn check_value(
        &mut self,
        node: AstKind<'a>,
        targets: &[Target<'a>],
        mut source: Option<P<Type>>,
    ) {
        for target in targets {
            let Some(target) = self.target_type(*target) else { continue };
            if !self.may_require_own(target) {
                continue;
            }
            let source = *source.get_or_insert_with(|| {
                let ty = self.types.type_at(node);
                if is_yielded_from_async_generator(node.node_id(), self.ctx) {
                    self.types.checker().get_awaited_type(ty).unwrap_or(ty)
                } else {
                    ty
                }
            });
            if !self.may_use_object_method(source, &mut vec![]) {
                return;
            }
            let certainty = self.assignment_certainty(source, target, &mut vec![]);
            if certainty == Usefulness::Always {
                continue;
            }
            let id = node.node_id();
            if self.reported.contains(&id) || is_part_of_type_assertion(id, self.ctx) {
                return;
            }
            self.reported.push(id);
            let mut checker = self.types.checker();
            // An async function also takes a promise, which only confuses in the message
            let is_awaited = union_constituents(&target)
                .iter()
                .any(|part| part.symbol().is_some_and(|symbol| symbol.name() == "PromiseLike"));
            let shown = if is_awaited {
                checker.get_awaited_type(target).unwrap_or(target)
            } else {
                target
            };
            let ty = checker.type_text(shown);
            let (name, certainty) = (self.ctx.source_range(node.span()), certainty.word());
            self.ctx.diagnostic(
                OxcDiagnostic::warn(format!(
                    "'{name}' {certainty} use Object's default stringification format ('[object Object]'), but it is assigned to '{ty}', which expects a custom stringification method."
                ))
                .with_label(node.span()),
            );
            return;
        }
    }

    /// Checks a value at a place where code can expect a type.
    fn check_site(&mut self, expression: &'a Expression<'a>) {
        self.check_site_with(AstKind::from_expression(expression), &[], true);
    }

    /// @param `extra` - Types that the value has to fit, apart from the one TypeScript expects.
    fn check_site_with(&mut self, node: AstKind<'a>, extra: &[Target<'a>], has_context: bool) {
        let mut check_parts = |parts: &[&'a Expression<'a>]| {
            // Each part is a site on its own, so only the other types are new
            if !extra.is_empty() {
                for part in parts {
                    self.check_site_with(AstKind::from_expression(part), extra, false);
                }
            }
        };
        match node {
            AstKind::ParenthesizedExpression(it) => {
                let inner = AstKind::from_expression(unparenthesized(&it.expression));
                return self.check_site_with(inner, extra, has_context);
            }
            AstKind::TSNonNullExpression(it) => {
                let inner = AstKind::from_expression(unparenthesized(&it.expression));
                return self.check_site_with(inner, extra, has_context);
            }
            AstKind::TSAsExpression(it) if is_const(&it.type_annotation) => {
                let inner = AstKind::from_expression(unparenthesized(&it.expression));
                return self.check_site_with(inner, extra, has_context);
            }
            AstKind::TSTypeAssertion(it) if is_const(&it.type_annotation) => {
                let inner = AstKind::from_expression(unparenthesized(&it.expression));
                return self.check_site_with(inner, extra, has_context);
            }
            AstKind::AssignmentExpression(it) if it.operator == AssignmentOperator::Assign => {
                let mut targets = vec![];
                if has_context {
                    targets.push(Target::Contextual(node));
                }
                targets.extend(extra);
                let right = AstKind::from_expression(unparenthesized(&it.right));
                return self.check_site_with(right, &targets, false);
            }
            AstKind::ConditionalExpression(it) => {
                return check_parts(&[&it.consequent, &it.alternate]);
            }
            AstKind::LogicalExpression(it) => {
                return if it.operator == LogicalOperator::And {
                    check_parts(&[&it.right]);
                } else {
                    check_parts(&[&it.left, &it.right]);
                };
            }
            AstKind::SequenceExpression(it) => {
                if let Some(last) = it.expressions.last() {
                    check_parts(&[last]);
                }
                return;
            }
            // Their type is always useful, or their own parts are sites
            AstKind::ArrayExpression(_)
            | AstKind::ArrowFunctionExpression(_)
            | AstKind::BinaryExpression(_)
            | AstKind::PrivateInExpression(_)
            | AstKind::Class(_)
            | AstKind::Function(_)
            | AstKind::TemplateLiteral(_)
            | AstKind::UnaryExpression(_)
            | AstKind::UpdateExpression(_) => return,
            node if is_literal(node) => return,
            _ => {}
        }
        let mut targets = vec![];
        if has_context {
            targets.push(Target::Contextual(node));
        }
        targets.extend(extra);
        self.check_value(node, &targets, None);
    }

    fn check_arguments(&mut self, call: AstKind<'a>, arguments: &[AstKind<'a>], offset: usize) {
        let first_spread =
            arguments.iter().position(|argument| matches!(argument, AstKind::SpreadElement(_)));
        let count = first_spread.unwrap_or(arguments.len());
        for (index, argument) in arguments.iter().enumerate() {
            if let AstKind::SpreadElement(spread) = argument {
                let value = AstKind::from_expression(unparenthesized(&spread.argument));
                self.check_spread(call, value, count + offset, index == count);
            } else {
                let constraint = Target::Constraint { call, count, offset, index };
                self.check_site_with(*argument, &[constraint], true);
            }
        }
    }

    /// @param `index` - Index of the parameter that takes the first value of the first spread.
    fn check_spread(
        &mut self,
        call: AstKind<'a>,
        value: AstKind<'a>,
        index: usize,
        is_first: bool,
    ) {
        let node = self.types.ts_node(call);
        let signature = self.types.checker().get_resolved_signature_exported(node);
        let parameters = signature.parameters();
        let rest = rest_parameter_index(parameters);
        if index >= rest {
            let Some(parameter) = parameters.get(rest) else { return };
            let ty = self.types.checker().get_type_of_symbol_at_location(*parameter, Some(node));
            if index == rest || !ty.is_some_and(|ty| ty.is_tuple_type()) {
                self.check_value(value, &[Target::Known(ty)], None);
            }
            return;
        }
        if !is_first {
            return;
        }
        let ty = self.resolve_constraint(self.types.type_at(value));
        let Some(ty) = ty.filter(|ty| ty.is_tuple_type()) else { return };
        let elements = self.types.checker().get_type_arguments(ty);
        let flags = tuple_flags(ty);
        for (at, element) in elements.iter().enumerate() {
            if flags.get(at).is_some_and(|flags| flags.intersects(ElementFlags::Variable)) {
                return;
            }
            let target = self.parameter_type_at(parameters, index + at, node);
            self.check_value(value, &[Target::Known(target)], Some(*element));
        }
    }

    fn check_array(&mut self, node: AstKind<'a>) {
        let AstKind::ArrayExpression(array) = node else { return };
        let Some(expected) = self.contextual_type(node) else { return };
        let is_array_like = union_constituents(&expected).iter().all(|part| {
            is_type_flag_set(*part, TypeFlags::Null | TypeFlags::Undefined)
                || part.is_tuple_type()
                || self.types.checker().is_array_type(*part)
        });
        if !is_array_like {
            return self.check_value(node, &[Target::Known(Some(expected))], None);
        }
        let has_tuple = union_constituents(&expected).iter().any(|part| part.is_tuple_type());
        for element in &array.elements {
            if let oxc_ast::ast::ArrayExpressionElement::SpreadElement(it) = element {
                // TypeScript expects no type there
                if !has_tuple {
                    let value = AstKind::from_expression(unparenthesized(&it.argument));
                    self.check_value(value, &[Target::Known(Some(expected))], None);
                }
            } else if let Some(element) = element.as_expression() {
                self.check_site(element);
            }
        }
    }

    fn check_implements(&self, id: NodeId, class: &'a Class<'a>) {
        if class.implements.is_empty()
            || class.r#abstract
            || class.declare
            || self.ctx.source_type().is_typescript_definition()
            || self.ctx.nodes().ancestor_kinds(id).any(is_ambient_namespace)
        {
            return;
        }
        let ty = self.types.type_at(AstKind::Class(class));
        let instance = if class.is_expression() {
            let mut checker = self.types.checker();
            let signature = construct_signatures(&mut checker, ty).first().copied();
            signature.map(|signature| checker.get_return_type_of_signature(signature))
        } else {
            Some(ty)
        };
        let Some(instance) = instance else { return };
        let certainty = self.to_string_certainty(instance, &mut vec![]);
        if certainty == Usefulness::Always {
            return;
        }
        for implemented in &class.implements {
            let ty = self.types.type_at(AstKind::TSClassImplements(implemented));
            if self.assignment_certainty(instance, ty, &mut vec![]) == Usefulness::Always {
                continue;
            }
            let ty = self.types.checker().type_text(ty);
            let certainty = certainty.word();
            self.ctx.diagnostic(
                OxcDiagnostic::warn(format!(
                    "This class {certainty} use Object's default stringification format ('[object Object]'), but it implements '{ty}', which expects a custom stringification method."
                ))
                .with_label(implemented.span),
            );
        }
    }
}

fn of_intersection(ty: P<Type>, certainty: &mut dyn FnMut(P<Type>) -> Usefulness) -> Usefulness {
    if ty.types().iter().any(|part| certainty(*part) == Usefulness::Always) {
        Usefulness::Always
    } else {
        Usefulness::Never
    }
}

/// Whether some declaration of the method is not in one of these interfaces.
fn is_declared_outside(method: P<Symbol>, interfaces: &[&str]) -> bool {
    method.declarations().iter().any(|declaration| {
        !declaration.parent().is_some_and(|parent| {
            parent.kind() == TsKind::InterfaceDeclaration
                && parent.name().is_some_and(|name| interfaces.contains(&name.text()))
        })
    })
}

/// What each element of a tuple is, for example optional.
fn tuple_flags(ty: P<Type>) -> Vec<ElementFlags> {
    ty.target().map_or_else(Vec::new, |target| target.as_tuple_type().element_flags())
}

/// Index of the `...rest` parameter, or the number of parameters if there is none.
fn rest_parameter_index(parameters: &[P<Symbol>]) -> usize {
    match parameters.last() {
        Some(last) if is_rest_parameter(*last) => parameters.len() - 1,
        _ => parameters.len(),
    }
}

fn is_ambient_namespace(node: AstKind<'_>) -> bool {
    match node {
        AstKind::TSNamespaceDeclaration(it) => it.declare,
        AstKind::TSExternalModuleDeclaration(it) => it.declare,
        AstKind::TSGlobalDeclaration(it) => it.declare,
        _ => false,
    }
}

/// `Literal` in ESTree.
fn is_literal(node: AstKind<'_>) -> bool {
    matches!(
        node,
        AstKind::StringLiteral(_)
            | AstKind::NumericLiteral(_)
            | AstKind::BigIntLiteral(_)
            | AstKind::BooleanLiteral(_)
            | AstKind::NullLiteral(_)
            | AstKind::RegExpLiteral(_)
    )
}

fn is_const(ty: &TSType<'_>) -> bool {
    matches!(ty.without_parenthesized(), TSType::TSTypeReference(it)
        if matches!(&it.type_name, TSTypeName::IdentifierReference(name) if name.name == "const"))
}

/// Whether a cast around the value decides about its type.
fn is_part_of_type_assertion(node: NodeId, ctx: &LintContext<'_>) -> bool {
    let parent = estree_nodes::parent(node, ctx);
    let is_inside = match parent.kind() {
        AstKind::TSAsExpression(it) if !is_const(&it.type_annotation) => return true,
        AstKind::TSTypeAssertion(it) if !is_const(&it.type_annotation) => return true,
        AstKind::TSAsExpression(_)
        | AstKind::TSTypeAssertion(_)
        | AstKind::ArrayExpression(_)
        | AstKind::LogicalExpression(_)
        | AstKind::ObjectExpression(_)
        | AstKind::SequenceExpression(_)
        | AstKind::SpreadElement(_)
        | AstKind::TSNonNullExpression(_) => true,
        AstKind::ConditionalExpression(it) => !is_same_expression(&it.test, node),
        AstKind::ObjectProperty(it) => is_same_expression(&it.value, node),
        _ => false,
    };
    is_inside && is_part_of_type_assertion(parent.id(), ctx)
}

/// Whether the value goes to a `yield` that waits for it first.
fn is_yielded_from_async_generator(node: NodeId, ctx: &LintContext<'_>) -> bool {
    let parent = estree_nodes::parent(node, ctx);
    let is_passed_on = match parent.kind() {
        AstKind::YieldExpression(_) => {
            return get_parent_function_node(parent.id(), ctx).is_some_and(FunctionNode::is_async);
        }
        AstKind::AssignmentExpression(it) => is_same_expression(&it.right, node),
        AstKind::ConditionalExpression(it) => !is_same_expression(&it.test, node),
        AstKind::LogicalExpression(_)
        | AstKind::TSAsExpression(_)
        | AstKind::TSNonNullExpression(_)
        | AstKind::TSTypeAssertion(_) => true,
        AstKind::SequenceExpression(it) => {
            it.expressions.last().is_some_and(|last| is_same_expression(last, node))
        }
        _ => false,
    };
    is_passed_on && is_yielded_from_async_generator(parent.id(), ctx)
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoBaseToString>();
}
