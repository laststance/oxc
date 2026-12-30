use cow_utils::CowUtils;
use rustc_hash::{FxHashMap, FxHashSet};

use oxc_ast::{
    AstKind,
    ast::{
        ArrayExpressionElement, Class, ClassElement, Declaration, Expression, FormalParameter,
        FormalParameters, Function, FunctionType, IdentifierReference, MethodDefinition,
        ObjectPropertyKind, PropertyKey, Statement, TSAccessibility, TSCallSignatureDeclaration,
        TSClassImplements, TSConditionalType, TSConstructSignatureDeclaration, TSConstructorType,
        TSFunctionType, TSInterfaceHeritage, TSMethodSignature, TSModuleReference,
        TSNamespaceDeclaration, TSNamespaceDeclarationBody, TSThisParameter, TSType,
        TSTypeAnnotation, TSTypeLiteral, TSTypeName, TSTypeParameterDeclaration,
        TSTypeParameterInstantiation, TSTypeQuery, TSTypeQueryExprName, TSTypeReference,
    },
};
use oxc_ast_visit::{Visit, walk};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};

use crate::{
    context::{ContextHost, LintContext},
    eslint_parity::utils::{
        estree_nodes,
        member_names::static_member_value,
        scope_manager::{Definition, DefinitionKind, ReferenceIndex, ScopeManager},
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct RequireTypesExports;

const NAMED_TYPE: &str = "This inline object type is used in the signature of an export, so it \
                          should be an exported interface or type alias.";

/// Why a name is looked up, which picks the message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Use {
    Type,
    TypeQuery,
}

/// Where in a signature a type stands.
#[derive(Debug, Clone, Copy, Default)]
struct Position {
    in_signature: bool,
    in_extends_clause: bool,
}

/// Follows the types that the exports of a file write out, and reports local names among them.
struct Checker<'a, 'c> {
    ctx: &'c LintContext<'a>,
    scopes: &'c ScopeManager<'a>,
    references: FxHashMap<Span, ReferenceIndex>,
    /// Names of definitions that `export { x }`, `export default x` or `export = x` mention.
    separately_exported: FxHashSet<Span>,
    is_module: bool,
    is_definition_file: bool,
    visited: FxHashSet<NodeId>,
    checked_names: FxHashSet<Span>,
    implicit_exports: FxHashMap<NodeId, bool>,
    position: Position,
}

/// Whether a statement makes its file a module.
fn is_module_syntax(statement: &Statement) -> bool {
    match statement {
        Statement::ExportAllDeclaration(_)
        | Statement::ExportDefaultDeclaration(_)
        | Statement::ExportDeclaration(_)
        | Statement::ExportNamedDeclaration(_)
        | Statement::ExportFromDeclaration(_)
        | Statement::ImportDeclaration(_)
        | Statement::TSExportAssignment(_)
        | Statement::TSNamespaceExportDeclaration(_) => true,
        Statement::TSImportEqualsDeclaration(import) => {
            matches!(import.module_reference, TSModuleReference::ExternalModuleReference(_))
        }
        _ => false,
    }
}

/// Whether a statement of an ambient block stops the others from being exported without `export`.
fn prevents_implicit_exports(statement: &Statement) -> bool {
    use oxc_ast::ast::ExportDefaultDeclarationKind as Default;
    match statement {
        Statement::ExportAllDeclaration(_)
        | Statement::TSExportAssignment(_)
        | Statement::ExportNamedDeclaration(_)
        | Statement::ExportFromDeclaration(_) => true,
        Statement::ExportDefaultDeclaration(export) => match &export.declaration {
            Default::ClassDeclaration(_) | Default::TSInterfaceDeclaration(_) => false,
            Default::FunctionDeclaration(function) => {
                function.r#type != FunctionType::TSDeclareFunction
            }
            _ => true,
        },
        _ => false,
    }
}

/// The block that holds the statements of `namespace A.B.C {}`.
fn namespace_body<'a, 'b>(
    mut namespace: &'b TSNamespaceDeclaration<'a>,
) -> &'b oxc_ast::ast::TSModuleBlock<'a> {
    loop {
        match &namespace.body {
            TSNamespaceDeclarationBody::TSNamespaceDeclaration(inner) => namespace = inner,
            TSNamespaceDeclarationBody::TSModuleBlock(block) => return block,
        }
    }
}

/// First name of `A`, `A.b` or `A['b']`.
fn leftmost_of_expression<'a, 'b>(
    expression: &'b Expression<'a>,
) -> Option<&'b IdentifierReference<'a>> {
    match expression.without_parentheses() {
        Expression::Identifier(id) => Some(id),
        expression => leftmost_of_expression(expression.as_member_expression()?.object()),
    }
}

/// First name of `A` or `A.B`.
fn leftmost_of_type_name<'a, 'b>(name: &'b TSTypeName<'a>) -> Option<&'b IdentifierReference<'a>> {
    match name {
        TSTypeName::IdentifierReference(id) => Some(id),
        TSTypeName::QualifiedName(name) => leftmost_of_type_name(&name.left),
        TSTypeName::ThisExpression(_) => None,
    }
}

fn is_type_definition(kind: DefinitionKind) -> bool {
    use DefinitionKind::{ClassName, ImportBinding, TsEnumMember, TsEnumName, TsModuleName, Type};
    matches!(kind, ClassName | ImportBinding | TsEnumMember | TsEnumName | TsModuleName | Type)
}

impl<'a> Checker<'a, '_> {
    /// Definitions that a name in the code means.
    fn definitions(&self, name: &IdentifierReference<'a>) -> Vec<Definition> {
        let Some(&reference) = self.references.get(&name.span) else { return Vec::new() };
        let reference = &self.scopes.references[reference];
        let parent = estree_nodes::parent(reference.identifier.node, self.ctx);
        let definitions = if matches!(parent.kind(), AstKind::ExportSpecifier(_)) {
            // Scope analysis only resolves type-only exports to types, not values
            self.scopes
                .variable_by_name(reference.from, reference.identifier.name)
                .map(|variable| self.scopes.variables[variable].defs.clone())
        } else {
            reference.resolved.map(|variable| {
                self.scopes.variables[variable]
                    .defs
                    .iter()
                    .filter(|def| {
                        (reference.is_type_reference() && is_type_definition(def.kind))
                            || (reference.is_value_reference() && def.kind != DefinitionKind::Type)
                    })
                    .copied()
                    .collect()
            })
        };
        definitions.unwrap_or_else(|| {
            self.qualified_namespace_definitions(
                reference.identifier.node,
                reference.identifier.name,
            )
        })
    }

    /// Scope analysis doesn't declare the first name of `namespace A.B {}`.
    fn qualified_namespace_definitions(&self, from: NodeId, name: &str) -> Vec<Definition> {
        for kind in self.ctx.nodes().ancestor_kinds(from) {
            let body = match kind {
                AstKind::Program(program) => &program.body,
                AstKind::TSNamespaceDeclaration(namespace) => &namespace_body(namespace).body,
                AstKind::TSExternalModuleDeclaration(module) => match &module.body {
                    Some(body) => &body.body,
                    None => continue,
                },
                AstKind::TSGlobalDeclaration(module) => &module.body.body,
                _ => continue,
            };
            for statement in body {
                let namespace = match statement {
                    Statement::TSNamespaceDeclaration(namespace) => namespace,
                    Statement::ExportDeclaration(export) => match &export.declaration {
                        Declaration::TSNamespaceDeclaration(namespace) => namespace,
                        _ => continue,
                    },
                    _ => continue,
                };
                if matches!(namespace.body, TSNamespaceDeclarationBody::TSNamespaceDeclaration(_))
                    && namespace.id.name == name
                {
                    return vec![Definition {
                        kind: DefinitionKind::TsModuleName,
                        name: namespace.id.span,
                        node: namespace.node_id.get(),
                    }];
                }
            }
        }
        Vec::new()
    }

    /// Reports a name that an export uses, unless the file or namespace around it exports it.
    fn check_name(&mut self, name: Option<&IdentifierReference<'a>>, usage: Use) {
        let Some(name) = name else { return };
        let Some(definition) = self
            .definitions(name)
            .into_iter()
            .find(|def| usage == Use::TypeQuery || is_type_definition(def.kind))
        else {
            return;
        };
        if !self.checked_names.insert(definition.name) {
            return;
        }
        let Some(container) = self.container(definition) else { return };
        if self.is_exported(definition, container) {
            return;
        }
        // The span of a name with a type reaches to the end of the type, as in ESTree
        let id = match self.ctx.nodes().kind(definition.node) {
            AstKind::VariableDeclarator(declarator) => declarator.id.span(),
            _ => definition.name,
        };
        // A pattern names several variables, and none of them has a type of its own
        let id = if definition.name.contains_inclusive(id) { id } else { definition.name };
        let name = self.ctx.source_range(id);
        let message = match usage {
            Use::Type => format!("`{name}` is used in exports, so it should also be exported."),
            Use::TypeQuery => format!(
                "`typeof {name}` is used in exports, so either export `{name}` or use an exported \
                 type alias of `typeof {name}` instead."
            ),
        };
        self.ctx.diagnostic(OxcDiagnostic::warn(message).with_label(id));
    }

    /// File or namespace directly around a declaration that has no `export` yet.
    fn container(&self, definition: Definition) -> Option<NodeId> {
        let declaration = match definition.kind {
            DefinitionKind::ImportBinding | DefinitionKind::Parameter => return None,
            DefinitionKind::Variable => self.ctx.nodes().parent_id(definition.node),
            _ => definition.node,
        };
        let container = self.ctx.nodes().parent_node(declaration);
        matches!(container.kind(), AstKind::Program(_) | AstKind::TSModuleBlock(_))
            .then(|| container.id())
    }

    fn is_exported(&mut self, definition: Definition, container: NodeId) -> bool {
        self.is_global_script(container)
            || self.has_implicit_exports(container)
            || self.separately_exported.contains(&definition.name)
    }

    fn is_global_script(&self, container: NodeId) -> bool {
        !self.is_module && matches!(self.ctx.nodes().kind(container), AstKind::Program(_))
    }

    /// Whether every declaration of an ambient file or block counts as exported.
    fn has_implicit_exports(&mut self, container: NodeId) -> bool {
        if let Some(&known) = self.implicit_exports.get(&container) {
            return known;
        }
        let nodes = self.ctx.nodes();
        let is_ambient = self.is_definition_file
            || nodes.ancestor_kinds(container).any(|kind| match kind {
                AstKind::TSNamespaceDeclaration(module) => module.declare,
                AstKind::TSExternalModuleDeclaration(module) => module.declare,
                AstKind::TSGlobalDeclaration(module) => module.declare,
                _ => false,
            });
        let body = match nodes.kind(container) {
            AstKind::Program(program) => &program.body,
            AstKind::TSModuleBlock(block) => &block.body,
            _ => return false,
        };
        let result = is_ambient && !body.iter().any(prevents_implicit_exports);
        self.implicit_exports.insert(container, result);
        result
    }

    /// Checks the statements of a file or a namespace that it exports.
    fn visit_container(&mut self, container: NodeId) {
        let body = match self.ctx.nodes().kind(container) {
            AstKind::Program(program) => &program.body,
            AstKind::TSModuleBlock(block) => &block.body,
            _ => return,
        };
        let exports_implicitly =
            !self.is_global_script(container) && self.has_implicit_exports(container);
        for statement in body {
            match statement {
                Statement::ExportDefaultDeclaration(export) => {
                    self.visit_node(export.declaration.node_id());
                }
                Statement::ExportDeclaration(export) => {
                    self.visit_node(export.declaration.node_id());
                }
                Statement::ExportNamedDeclaration(export) => {
                    for specifier in &export.specifiers {
                        self.visit_node(specifier.local.node_id());
                    }
                }
                // Names of another file have no definitions here
                Statement::ExportFromDeclaration(_) => {}
                Statement::TSExportAssignment(export) => {
                    self.visit_node(export.expression.node_id());
                }
                statement => {
                    if exports_implicitly
                        || matches!(statement, Statement::TSExternalModuleDeclaration(_))
                    {
                        self.visit_node(statement.node_id());
                    }
                }
            }
        }
    }

    /// Checks the types written in an export, without inferring any others.
    fn visit_node(&mut self, node: NodeId) {
        if !self.visited.insert(node) {
            return;
        }
        match self.ctx.nodes().kind(node) {
            AstKind::ParenthesizedExpression(parentheses) => {
                self.visit_node(parentheses.expression.node_id());
            }
            AstKind::ArrayExpression(array) => {
                for element in &array.elements {
                    match element {
                        ArrayExpressionElement::SpreadElement(spread) => {
                            self.visit_node(spread.node_id.get());
                        }
                        ArrayExpressionElement::Elision(_) => {}
                        element => self.visit_node(element.to_expression().node_id()),
                    }
                }
            }
            AstKind::ArrowFunctionExpression(_) => self.visit_function(node),
            AstKind::Function(function) => match function.r#type {
                FunctionType::FunctionDeclaration | FunctionType::FunctionExpression => {
                    self.visit_function(node);
                }
                FunctionType::TSDeclareFunction | FunctionType::TSEmptyBodyFunctionExpression => {
                    self.visit_function_signature(function);
                }
            },
            AstKind::CallExpression(call) => {
                self.visit_type_arguments(call.type_arguments.as_deref());
                self.visit_called_call(&call.callee);
            }
            AstKind::NewExpression(call) => {
                self.visit_type_arguments(call.type_arguments.as_deref());
                self.visit_called_call(&call.callee);
            }
            AstKind::Class(class) => self.visit_class_declaration(class),
            AstKind::ConditionalExpression(conditional) => {
                self.visit_node(conditional.consequent.node_id());
                self.visit_node(conditional.alternate.node_id());
            }
            AstKind::IdentifierReference(id) => {
                for definition in self.definitions(id) {
                    self.visit_node(definition.node);
                }
            }
            AstKind::LogicalExpression(logical) => {
                self.visit_node(logical.left.node_id());
                self.visit_node(logical.right.node_id());
            }
            AstKind::ObjectExpression(object) => {
                for property in &object.properties {
                    match property {
                        ObjectPropertyKind::ObjectProperty(property) => {
                            self.visit_node(property.value.node_id());
                        }
                        ObjectPropertyKind::MethodProperty(method) => {
                            self.visit_node(method.value.node_id.get());
                        }
                        ObjectPropertyKind::SpreadProperty(spread) => {
                            self.visit_node(spread.node_id.get());
                        }
                    }
                }
            }
            AstKind::SpreadElement(spread) => self.visit_node(spread.argument.node_id()),
            AstKind::TaggedTemplateExpression(tagged) => {
                self.visit_type_arguments(tagged.type_arguments.as_deref());
                self.visit_called_call(&tagged.tag);
            }
            AstKind::TSAsExpression(assertion) => {
                self.visit_assertion(&assertion.type_annotation, &assertion.expression);
            }
            AstKind::TSTypeAssertion(assertion) => {
                self.visit_assertion(&assertion.type_annotation, &assertion.expression);
            }
            AstKind::TSInstantiationExpression(instantiation) => {
                self.visit_type_arguments(Some(&instantiation.type_arguments));
                self.visit_node(instantiation.expression.node_id());
            }
            AstKind::TSInterfaceDeclaration(interface) => {
                self.position = Position::default();
                self.visit_ts_interface_declaration(interface);
            }
            AstKind::TSTypeAliasDeclaration(alias) => {
                self.position = Position::default();
                self.visit_ts_type_alias_declaration(alias);
            }
            AstKind::TSNamespaceDeclaration(namespace) => {
                self.visit_container(namespace_body(namespace).node_id.get());
            }
            AstKind::TSExternalModuleDeclaration(module) => {
                if let Some(body) = &module.body {
                    self.visit_container(body.node_id.get());
                }
            }
            AstKind::TSNonNullExpression(expression) => {
                self.visit_node(expression.expression.node_id());
            }
            AstKind::TSSatisfiesExpression(expression) => {
                self.visit_node(expression.expression.node_id());
            }
            AstKind::VariableDeclaration(declaration) => {
                for declarator in &declaration.declarations {
                    self.visit_node(declarator.node_id.get());
                }
            }
            AstKind::VariableDeclarator(declarator) => {
                self.visit_type_or_value(
                    declarator.type_annotation.as_deref(),
                    declarator.init.as_ref(),
                    Position::default(),
                );
            }
            _ => {}
        }
    }

    /// The callee of a call, which only counts if it is a call itself.
    fn visit_called_call(&mut self, callee: &Expression<'a>) {
        let callee = callee.without_parentheses();
        if matches!(callee, Expression::CallExpression(_)) {
            self.visit_node(callee.node_id());
        }
    }

    fn visit_assertion(&mut self, annotation: &TSType<'a>, expression: &Expression<'a>) {
        let is_const = matches!(
            annotation.without_parenthesized(),
            TSType::TSTypeReference(reference)
                if matches!(&reference.type_name, TSTypeName::IdentifierReference(id) if id.name == "const")
        );
        if is_const {
            self.visit_node(expression.node_id());
        } else {
            self.position = Position::default();
            self.visit_ts_type(annotation);
        }
    }

    fn visit_type_arguments(&mut self, arguments: Option<&TSTypeParameterInstantiation<'a>>) {
        if let Some(arguments) = arguments {
            self.position = Position::default();
            self.visit_ts_type_parameter_instantiation(arguments);
        }
    }

    fn visit_type_or_value(
        &mut self,
        annotation: Option<&TSTypeAnnotation<'a>>,
        value: Option<&Expression<'a>>,
        position: Position,
    ) {
        if let Some(annotation) = annotation {
            self.position = position;
            self.visit_ts_type_annotation(annotation);
        } else if let Some(value) = value {
            self.visit_node(value.node_id());
        }
    }

    fn visit_function(&mut self, node: NodeId) {
        let (return_type, returns_function, visited): (_, bool, Vec<NodeId>) =
            match self.ctx.nodes().kind(node) {
                AstKind::Function(function) => {
                    if function.r#type == FunctionType::FunctionDeclaration
                        && self.is_overload_implementation(function)
                    {
                        return;
                    }
                    self.visit_function_signature(function);
                    let mut returns = Vec::new();
                    if let Some(body) = &function.body {
                        collect_returns(&body.statements, &mut returns);
                    }
                    let immediate = !returns.is_empty() && returns.iter().all(|a| is_function(*a));
                    (
                        function.return_type.is_some(),
                        immediate,
                        returns.iter().filter_map(|a| a.map(Expression::node_id)).collect(),
                    )
                }
                AstKind::ArrowFunctionExpression(arrow) => {
                    self.visit_signature(
                        arrow.type_parameters.as_deref(),
                        None,
                        &arrow.params,
                        arrow.return_type.as_deref(),
                        Position::default(),
                    );
                    let mut returns = Vec::new();
                    if let Some(body) = arrow.body.as_function_body() {
                        collect_returns(&body.statements, &mut returns);
                    }
                    let body = arrow.body.as_expression();
                    let immediate = is_function(body)
                        || (!returns.is_empty() && returns.iter().all(|a| is_function(*a)));
                    let visited = body
                        .map(Expression::node_id)
                        .into_iter()
                        .chain(returns.iter().filter_map(|a| a.map(Expression::node_id)))
                        .collect();
                    (arrow.return_type.is_some(), immediate, visited)
                }
                _ => return,
            };
        if !return_type && returns_function {
            for node in visited {
                self.visit_node(node);
            }
        }
    }

    /// Whether a function has overload signatures, which then describe it instead.
    fn is_overload_implementation(&self, function: &Function<'a>) -> bool {
        let node = function.node_id.get();
        if function.id.is_some() {
            return self.scopes.declared_variables(node).iter().any(|&variable| {
                self.scopes.variables[variable].defs.iter().any(|def| {
                    matches!(
                        self.ctx.nodes().kind(def.node),
                        AstKind::Function(other) if other.r#type == FunctionType::TSDeclareFunction
                    )
                })
            });
        }
        // `export default function () {}` declares no variable
        let parent = estree_nodes::parent(node, self.ctx);
        let AstKind::ExportDefaultDeclaration(_) = parent.kind() else { return false };
        let body = match self.ctx.nodes().parent_kind(parent.id()) {
            AstKind::Program(program) => &program.body,
            AstKind::TSModuleBlock(block) => &block.body,
            _ => return false,
        };
        body.iter().any(|statement| {
            matches!(
                statement,
                Statement::ExportDefaultDeclaration(export) if matches!(
                    &export.declaration,
                    oxc_ast::ast::ExportDefaultDeclarationKind::FunctionDeclaration(other)
                        if other.r#type == FunctionType::TSDeclareFunction
                )
            )
        })
    }

    fn visit_function_signature(&mut self, function: &Function<'a>) {
        self.visit_signature(
            function.type_parameters.as_deref(),
            function.this_param.as_deref(),
            &function.params,
            function.return_type.as_deref(),
            Position::default(),
        );
    }

    fn visit_signature(
        &mut self,
        type_parameters: Option<&TSTypeParameterDeclaration<'a>>,
        this_param: Option<&TSThisParameter<'a>>,
        params: &FormalParameters<'a>,
        return_type: Option<&TSTypeAnnotation<'a>>,
        position: Position,
    ) {
        let outer = self.position;
        if let Some(type_parameters) = type_parameters {
            self.position = Position { in_signature: false, ..position };
            self.visit_ts_type_parameter_declaration(type_parameters);
        }
        let position = Position { in_signature: true, ..position };
        if let Some(this_param) = this_param {
            self.visit_type_or_value(this_param.type_annotation.as_deref(), None, position);
        }
        for param in &params.items {
            self.visit_parameter(param, position);
        }
        if let Some(rest) = &params.rest {
            self.visit_type_or_value(rest.type_annotation.as_deref(), None, position);
        }
        if let Some(return_type) = return_type {
            self.position = position;
            self.visit_ts_type_annotation(return_type);
        }
        self.position = outer;
    }

    /// A parameter shows its annotation, or else the types in its default value.
    fn visit_parameter(&mut self, param: &FormalParameter<'a>, position: Position) {
        self.visit_type_or_value(
            param.type_annotation.as_deref(),
            param.initializer.as_deref(),
            position,
        );
    }

    fn visit_class_declaration(&mut self, class: &'a Class<'a>) {
        if let Some(type_parameters) = &class.type_parameters {
            self.position = Position::default();
            self.visit_ts_type_parameter_declaration(type_parameters);
        }
        if let Some(heritage) = &class.heritage {
            let super_class = &heritage.expression;
            let name = leftmost_of_expression(super_class);
            if let Some(name) = name
                && self.definitions(name).iter().any(|def| is_type_definition(def.kind))
            {
                self.check_name(Some(name), Use::Type);
            } else {
                self.visit_node(super_class.node_id());
            }
        }
        self.visit_type_arguments(
            class.heritage.as_ref().and_then(|heritage| heritage.type_arguments.as_deref()),
        );
        for heritage in &class.implements {
            self.position = Position::default();
            self.visit_ts_class_implements(heritage);
        }
        for element in &class.body.body {
            self.visit_class_element(class, element);
        }
    }

    fn visit_class_element(&mut self, class: &'a Class<'a>, element: &'a ClassElement<'a>) {
        let is_private = |accessibility: Option<TSAccessibility>, key: &PropertyKey| {
            accessibility == Some(TSAccessibility::Private)
                || matches!(key, PropertyKey::PrivateIdentifier(_))
        };
        match element {
            ClassElement::AccessorProperty(property)
                if !is_private(property.accessibility, &property.key) =>
            {
                self.visit_type_or_value(
                    property.type_annotation.as_deref(),
                    property.value.as_ref(),
                    Position::default(),
                );
            }
            ClassElement::PropertyDefinition(property)
                if !is_private(property.accessibility, &property.key) =>
            {
                self.visit_type_or_value(
                    property.type_annotation.as_deref(),
                    property.value.as_ref(),
                    Position::default(),
                );
            }
            ClassElement::MethodDefinition(method) => {
                // An overload implementation shows only its parameter properties
                let is_hidden = is_private(method.accessibility, &method.key)
                    || (method.r#type == oxc_ast::ast::MethodDefinitionType::MethodDefinition
                        && method.value.r#type == FunctionType::FunctionExpression
                        && self.has_overload_signatures(class, method));
                if is_hidden {
                    for param in &method.value.params.items {
                        let is_property =
                            param.accessibility.is_some() || param.readonly || param.r#override;
                        if is_property && param.accessibility != Some(TSAccessibility::Private) {
                            self.visit_parameter(param, Position::default());
                        }
                    }
                } else {
                    self.visit_node(method.value.node_id.get());
                }
            }
            ClassElement::TSIndexSignature(signature) => {
                self.position = Position::default();
                self.visit_ts_index_signature(signature);
            }
            _ => {}
        }
    }

    /// Whether the class has a method without a body under the same name, static or not.
    fn has_overload_signatures(
        &self,
        class: &'a Class<'a>,
        method: &'a MethodDefinition<'a>,
    ) -> bool {
        let wanted = static_member_value(&method.key, self.ctx);
        class.body.body.iter().any(|element| {
            matches!(
                element,
                ClassElement::MethodDefinition(other)
                    if other.r#type == oxc_ast::ast::MethodDefinitionType::MethodDefinition
                        && other.value.body.is_none()
                        && static_member_value(&other.key, self.ctx) == wanted
            )
        })
    }
}

/// Whether a returned value is a function.
fn is_function(argument: Option<&Expression>) -> bool {
    matches!(
        argument.map(Expression::without_parentheses),
        Some(Expression::FunctionExpression(_) | Expression::ArrowFunctionExpression(_))
    )
}

/// Arguments of all `return` statements of a body, which may hide in blocks and loops.
fn collect_returns<'a, 'b>(
    body: &'b [Statement<'a>],
    returns: &mut Vec<Option<&'b Expression<'a>>>,
) {
    for statement in body {
        collect_returns_of(statement, returns);
    }
}

fn collect_returns_of<'a, 'b>(
    statement: &'b Statement<'a>,
    returns: &mut Vec<Option<&'b Expression<'a>>>,
) {
    match statement {
        Statement::ReturnStatement(statement) => returns.push(statement.argument.as_ref()),
        Statement::BlockStatement(block) => collect_returns(&block.body, returns),
        Statement::SwitchStatement(switch) => {
            for case in &switch.cases {
                collect_returns(&case.consequent, returns);
            }
        }
        Statement::IfStatement(statement) => {
            collect_returns_of(&statement.consequent, returns);
            if let Some(alternate) = &statement.alternate {
                collect_returns_of(alternate, returns);
            }
        }
        Statement::WhileStatement(statement) => collect_returns_of(&statement.body, returns),
        Statement::DoWhileStatement(statement) => collect_returns_of(&statement.body, returns),
        Statement::ForStatement(statement) => collect_returns_of(&statement.body, returns),
        Statement::ForInStatement(statement) => collect_returns_of(&statement.body, returns),
        Statement::ForOfStatement(statement) => collect_returns_of(&statement.body, returns),
        Statement::WithStatement(statement) => collect_returns_of(&statement.body, returns),
        Statement::LabeledStatement(statement) => collect_returns_of(&statement.body, returns),
        Statement::TryStatement(statement) => {
            collect_returns(&statement.block.body, returns);
            if let Some(handler) = &statement.handler {
                collect_returns(&handler.body.body, returns);
            }
            if let Some(finalizer) = &statement.finalizer {
                collect_returns(&finalizer.body, returns);
            }
        }
        _ => {}
    }
}

impl<'a> Visit<'a> for Checker<'a, '_> {
    fn visit_ts_type_reference(&mut self, reference: &TSTypeReference<'a>) {
        self.check_name(leftmost_of_type_name(&reference.type_name), Use::Type);
        walk::walk_ts_type_reference(self, reference);
    }

    fn visit_ts_type_query(&mut self, query: &TSTypeQuery<'a>) {
        let is_in_declaration = self.ctx.nodes().ancestor_kinds(query.node_id.get()).any(|kind| {
            matches!(kind, AstKind::TSInterfaceDeclaration(_) | AstKind::TSTypeAliasDeclaration(_))
        });
        if !is_in_declaration {
            let name = match &query.expr_name {
                TSTypeQueryExprName::TSImportType(_) => None,
                name => leftmost_of_type_name(name.to_ts_type_name()),
            };
            self.check_name(name, Use::TypeQuery);
        }
        walk::walk_ts_type_query(self, query);
    }

    fn visit_ts_type_literal(&mut self, literal: &TSTypeLiteral<'a>) {
        let outer = self.position;
        if outer.in_signature && !outer.in_extends_clause && !literal.members.is_empty() {
            self.ctx.diagnostic(OxcDiagnostic::warn(NAMED_TYPE).with_label(literal.span));
        }
        self.position.in_signature = false;
        walk::walk_ts_type_literal(self, literal);
        self.position = outer;
    }

    fn visit_ts_conditional_type(&mut self, conditional: &TSConditionalType<'a>) {
        let outer = self.position;
        self.visit_ts_type(&conditional.check_type);
        self.position = Position { in_signature: false, in_extends_clause: true };
        self.visit_ts_type(&conditional.extends_type);
        self.position = outer;
        self.visit_ts_type(&conditional.true_type);
        self.visit_ts_type(&conditional.false_type);
    }

    fn visit_ts_function_type(&mut self, function: &TSFunctionType<'a>) {
        self.visit_signature(
            function.type_parameters.as_deref(),
            function.this_param.as_deref(),
            &function.params,
            Some(&function.return_type),
            self.position,
        );
    }

    fn visit_ts_constructor_type(&mut self, constructor: &TSConstructorType<'a>) {
        self.visit_signature(
            constructor.type_parameters.as_deref(),
            None,
            &constructor.params,
            Some(&constructor.return_type),
            self.position,
        );
    }

    fn visit_ts_call_signature_declaration(&mut self, signature: &TSCallSignatureDeclaration<'a>) {
        self.visit_signature(
            signature.type_parameters.as_deref(),
            signature.this_param.as_deref(),
            &signature.params,
            signature.return_type.as_deref(),
            self.position,
        );
    }

    fn visit_ts_construct_signature_declaration(
        &mut self,
        signature: &TSConstructSignatureDeclaration<'a>,
    ) {
        self.visit_signature(
            signature.type_parameters.as_deref(),
            None,
            &signature.params,
            signature.return_type.as_deref(),
            self.position,
        );
    }

    fn visit_ts_method_signature(&mut self, signature: &TSMethodSignature<'a>) {
        self.visit_signature(
            signature.type_parameters.as_deref(),
            signature.this_param.as_deref(),
            &signature.params,
            signature.return_type.as_deref(),
            self.position,
        );
    }

    fn visit_ts_interface_heritage(&mut self, heritage: &TSInterfaceHeritage<'a>) {
        self.check_name(leftmost_of_type_name(&heritage.type_name), Use::Type);
        walk::walk_ts_interface_heritage(self, heritage);
    }

    fn visit_ts_class_implements(&mut self, heritage: &TSClassImplements<'a>) {
        self.check_name(leftmost_of_type_name(&heritage.expression), Use::Type);
        walk::walk_ts_class_implements(self, heritage);
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires a file to export the types that its exports name.
    ///
    /// ### Why is this bad?
    ///
    /// Code that imports a function cannot name the types of its parameters unless they are
    /// exported too.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// interface Options {}
    /// export function run(options: Options) {}
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// export interface Options {}
    /// export function run(options: Options) {}
    /// ```
    RequireTypesExports,
    typescript,
    restriction,
    version = "1.100.0",
    short_description = "Require exporting types that are used in exports.",
);

impl Rule for RequireTypesExports {
    fn run_once(&self, ctx: &LintContext) {
        let program = ctx.nodes().program();
        let file_name = ctx
            .file_path()
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default()
            .cow_to_lowercase();
        // `.d.ts`, `.d.cts`, `.d.mts` and `.d.css.ts`
        let is_definition_file = file_name.rsplit_once('.').is_some_and(|(stem, extension)| {
            let is_after_d = stem.rsplit_once('.').is_some_and(|(_, last)| last == "d");
            is_after_d && matches!(extension, "cts" | "mts" | "ts")
                || extension == "ts" && stem.contains(".d.")
        });
        let scopes = ctx.scope_manager();
        let mut checker = Checker {
            ctx,
            scopes,
            references: FxHashMap::default(),
            separately_exported: FxHashSet::default(),
            is_module: program.body.iter().any(is_module_syntax),
            is_definition_file,
            visited: FxHashSet::default(),
            checked_names: FxHashSet::default(),
            implicit_exports: FxHashMap::default(),
            position: Position::default(),
        };
        // In the order of the scopes, so a later reference of one identifier wins
        for scope in &scopes.scopes {
            for &reference in &scope.references {
                checker.references.insert(scopes.references[reference].identifier.span, reference);
            }
        }
        let mut separately_exported = FxHashSet::default();
        for &reference in checker.references.values() {
            let identifier = scopes.references[reference].identifier;
            if matches!(
                estree_nodes::parent(identifier.node, ctx).kind(),
                AstKind::ExportSpecifier(_)
                    | AstKind::ExportDefaultDeclaration(_)
                    | AstKind::TSExportAssignment(_)
            ) && let AstKind::IdentifierReference(id) = ctx.nodes().kind(identifier.node)
            {
                separately_exported.extend(checker.definitions(id).iter().map(|def| def.name));
            }
        }
        checker.separately_exported = separately_exported;
        checker.visit_container(program.node_id.get());
    }

    fn should_run(&self, ctx: &ContextHost) -> bool {
        ctx.source_type().is_typescript()
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<RequireTypesExports>();
}
