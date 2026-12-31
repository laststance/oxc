use rustc_hash::{FxHashMap, FxHashSet};
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{
        ArrayExpressionElement, BindingPattern, ClassElement, FormalParameter, FormalParameterRest,
        FunctionType, MethodDefinitionKind, ObjectPropertyKind, PropertyKey, TSAccessibility,
        TSThisParameter, TSType, TSTypeAnnotation,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        estree_nodes,
        member_names::static_member_value,
        scope_manager::{DefinitionKind, ScopeManager},
        typescript::{function_head_loc, has_overload_signatures},
        typescript_return_types::{
            ancestor_has_return_type, immediately_returns_function, is_function_expression,
            is_typed_function_expression, is_valid_function_return_type, returns_const_assertion,
        },
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct ExplicitModuleBoundaryTypes(Box<Config>);

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
#[expect(clippy::struct_excessive_bools, reason = "the options of the original")]
pub struct Config {
    allow_arguments_explicitly_typed_as_any: bool,
    allow_direct_const_assertion_in_arrow_functions: bool,
    allowed_names: FxHashSet<String>,
    allow_higher_order_functions: bool,
    allow_overload_functions: bool,
    allow_typed_function_expressions: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            allow_arguments_explicitly_typed_as_any: false,
            allow_direct_const_assertion_in_arrow_functions: true,
            allowed_names: FxHashSet::default(),
            allow_higher_order_functions: true,
            allow_overload_functions: false,
            allow_typed_function_expressions: true,
        }
    }
}

/// Follows what a module exports, and checks the functions it finds there.
struct Checker<'a, 'c> {
    config: &'c Config,
    ctx: &'c LintContext<'a>,
    scopes: &'c ScopeManager<'a>,
    /// Start of each `return` by its function, in source order.
    returns: FxHashMap<NodeId, Vec<u32>>,
    /// End of the export statement in hand. A function behind it has no returns yet.
    export_end: u32,
    checked: FxHashSet<NodeId>,
    visited: FxHashSet<NodeId>,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires explicit return and argument types on exported functions and class methods.
    ///
    /// ### Why is this bad?
    ///
    /// Written types at the boundary of a module document it, and keep its public type from
    /// changing by accident.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// export function add(a, b) {
    ///   return a + b;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// export function add(a: number, b: number): number {
    ///   return a + b;
    /// }
    /// ```
    ExplicitModuleBoundaryTypes,
    typescript,
    restriction,
    tokens,
    config = Config,
    version = "1.100.0",
    short_description =
        "Require explicit types on the exported functions and public class methods of a module.",
);

impl Rule for ExplicitModuleBoundaryTypes {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run_once(&self, ctx: &LintContext) {
        let mut checker = Checker {
            config: &self.0,
            ctx,
            scopes: ctx.scope_manager(),
            returns: FxHashMap::default(),
            export_end: 0,
            checked: FxHashSet::default(),
            visited: FxHashSet::default(),
        };
        let mut functions = Vec::new();
        let mut exports = Vec::new();
        for node in ctx.nodes().iter() {
            match node.kind() {
                AstKind::ArrowFunctionExpression(_) => functions.push(node.id()),
                AstKind::Function(function)
                    if matches!(
                        function.r#type,
                        FunctionType::FunctionDeclaration | FunctionType::FunctionExpression
                    ) =>
                {
                    functions.push(node.id());
                }
                AstKind::ReturnStatement(statement) => {
                    let function = ctx.nodes().ancestors(node.id()).find(|around| {
                        matches!(
                            around.kind(),
                            AstKind::ArrowFunctionExpression(_) | AstKind::Function(_)
                        )
                    });
                    if let Some(function) = function {
                        checker
                            .returns
                            .entry(function.id())
                            .or_default()
                            .push(statement.span.start);
                    }
                }
                AstKind::ExportDefaultDeclaration(_)
                | AstKind::ExportDeclaration(_)
                | AstKind::ExportNamedDeclaration(_)
                | AstKind::TSExportAssignment(_) => exports.push(node.id()),
                _ => {}
            }
        }
        // The original checks an export when it leaves it, so an inner one comes first
        exports.sort_by_key(|&export| {
            let span = ctx.nodes().get_node(export).span();
            (span.end, std::cmp::Reverse(span.start))
        });
        for export in exports {
            checker.check_export(export);
        }
        checker.export_end = u32::MAX;
        for function in functions {
            if checker.is_exported_higher_order(function) {
                checker.check_node(function);
            }
        }
    }
}

impl<'a> Checker<'a, '_> {
    /// Checks what an `export` statement gives out.
    fn check_export(&mut self, export: NodeId) {
        let node = self.ctx.nodes().get_node(export);
        self.export_end = node.span().end;
        match node.kind() {
            AstKind::ExportDefaultDeclaration(export) => {
                self.check_node(export.declaration.node_id());
            }
            AstKind::ExportDeclaration(export) => self.check_node(export.declaration.node_id()),
            AstKind::ExportNamedDeclaration(export) => {
                for specifier in &export.specifiers {
                    self.follow_reference(specifier.local.node_id());
                }
            }
            AstKind::TSExportAssignment(export) => self.check_node(export.expression.node_id()),
            _ => {}
        }
    }

    /// Checks everything that a name in the scope around it stands for.
    fn follow_reference(&mut self, node: NodeId) {
        let name = match self.ctx.nodes().kind(node) {
            AstKind::IdentifierReference(id) => id.name.as_str(),
            _ => return,
        };
        let scope = self.scopes.scope_of(node, self.ctx);
        let Some(variable) = self.scopes.variable_in(scope, name) else { return };
        let variable = &self.scopes.variables[variable];
        for definition in &variable.defs {
            if !matches!(
                definition.kind,
                DefinitionKind::CatchClause
                    | DefinitionKind::ImportBinding
                    | DefinitionKind::Parameter
            ) {
                self.check_node(definition.node);
            }
        }
        // Later writes to the variable count too
        for &reference in &variable.references {
            let reference = &self.scopes.references[reference];
            if !reference.is_init
                && let Some(value) = reference.write_expr
            {
                self.check_node(value);
            }
        }
    }

    /// Follows an exported value down to its functions. Each node is checked once.
    fn check_node(&mut self, node: NodeId) {
        if !self.visited.insert(node) {
            return;
        }
        match self.ctx.nodes().kind(node) {
            AstKind::ParenthesizedExpression(parentheses) => {
                self.check_node(parentheses.expression.node_id());
            }
            AstKind::ArrowFunctionExpression(_) => self.check_function_expression(node),
            AstKind::Function(function) => match function.r#type {
                FunctionType::FunctionExpression => self.check_function_expression(node),
                FunctionType::FunctionDeclaration => self.check_declaration(node),
                FunctionType::TSEmptyBodyFunctionExpression => self.check_empty_body(node),
                FunctionType::TSDeclareFunction => {}
            },
            AstKind::ArrayExpression(array) => {
                for element in &array.elements {
                    if !matches!(
                        element,
                        ArrayExpressionElement::SpreadElement(_)
                            | ArrayExpressionElement::Elision(_)
                    ) {
                        self.check_node(element.to_expression().node_id());
                    }
                }
            }
            AstKind::PropertyDefinition(property) => {
                if !is_private(property.accessibility, &property.key)
                    && let Some(value) = &property.value
                {
                    self.check_node(value.node_id());
                }
            }
            AstKind::AccessorProperty(property) => {
                if !is_private(property.accessibility, &property.key)
                    && let Some(value) = &property.value
                {
                    self.check_node(value.node_id());
                }
            }
            AstKind::MethodDefinition(method) => {
                if !is_private(method.accessibility, &method.key) {
                    self.check_node(method.value.node_id.get());
                }
            }
            AstKind::Class(class) => {
                for element in &class.body.body {
                    // ESTree names abstract fields apart, and the original does not list them
                    let listed = match element {
                        ClassElement::PropertyDefinition(property) => property.value.is_some(),
                        ClassElement::AccessorProperty(property) => property.value.is_some(),
                        ClassElement::MethodDefinition(_) => true,
                        _ => false,
                    };
                    if listed {
                        self.check_node(element.node_id());
                    }
                }
            }
            AstKind::IdentifierReference(_) => self.follow_reference(node),
            AstKind::ObjectExpression(object) => {
                for property in &object.properties {
                    match property {
                        ObjectPropertyKind::ObjectProperty(property) => {
                            self.check_node(property.value.node_id());
                        }
                        ObjectPropertyKind::MethodProperty(method) => {
                            self.check_node(method.value.node_id.get());
                        }
                        ObjectPropertyKind::SpreadProperty(_) => {}
                    }
                }
            }
            AstKind::VariableDeclaration(declaration) => {
                for declarator in &declaration.declarations {
                    self.check_node(declarator.node_id.get());
                }
            }
            AstKind::VariableDeclarator(declarator) => {
                if let Some(init) = &declarator.init {
                    self.check_node(init.node_id());
                }
            }
            _ => {}
        }
    }

    /// Checks the types of an exported function or arrow function expression.
    fn check_function_expression(&mut self, node: NodeId) {
        if !self.checked.insert(node) {
            return;
        }
        let function = self.ctx.nodes().get_node(node);
        let parent = estree_nodes::parent(node, self.ctx);
        if self.is_allowed_name(parent.id())
            || self.config.allow_typed_function_expressions
                && is_typed_function_expression(function, self.ctx)
            || ancestor_has_return_type(function, self.ctx)
        {
            return;
        }
        if self.config.allow_overload_functions
            && matches!(parent.kind(), AstKind::MethodDefinition(_))
            && has_overload_signatures(parent, self.ctx)
        {
            return;
        }
        let is_const = self.config.allow_direct_const_assertion_in_arrow_functions
            && returns_const_assertion(function);
        if !is_const {
            self.check_return_type(node);
        }
        self.check_parameters(node);
    }

    /// Checks the types of an exported function declaration.
    fn check_declaration(&mut self, node: NodeId) {
        if !self.checked.insert(node) {
            return;
        }
        let function = self.ctx.nodes().get_node(node);
        if self.is_allowed_name(node) || ancestor_has_return_type(function, self.ctx) {
            return;
        }
        if self.config.allow_overload_functions && has_overload_signatures(function, self.ctx) {
            return;
        }
        self.check_return_type(node);
        self.check_parameters(node);
    }

    /// Reports a method or function without a return type.
    fn check_return_type(&self, node: NodeId) {
        let function = self.ctx.nodes().get_node(node);
        // The original has no `return` statements of a later function yet. An arrow function whose
        // body is a function needs none
        let is_seen = function.span().start < self.export_end
            || matches!(function.kind(), AstKind::ArrowFunctionExpression(arrow)
                if arrow.body.as_expression().is_some_and(is_function_expression));
        let higher_order = self.config.allow_higher_order_functions && is_seen;
        if is_valid_function_return_type(function, higher_order, self.ctx) {
            return;
        }
        self.ctx.diagnostic(
            OxcDiagnostic::warn("Missing return type on function.")
                .with_label(function_head_loc(function, self.ctx)),
        );
    }

    /// Checks a method that only has a signature.
    fn check_empty_body(&self, node: NodeId) {
        let AstKind::Function(function) = self.ctx.nodes().kind(node) else { return };
        let is_accessor = matches!(
            self.ctx.nodes().parent_kind(node),
            AstKind::MethodDefinition(method) if matches!(
                method.kind,
                MethodDefinitionKind::Constructor | MethodDefinitionKind::Set
            )
        );
        if !is_accessor && function.return_type.is_none() {
            self.ctx.diagnostic(
                OxcDiagnostic::warn("Missing return type on function.").with_label(function.span),
            );
        }
        self.check_parameters(node);
    }

    /// Whether `allowedNames` lets the function at this node pass.
    fn is_allowed_name(&self, node: NodeId) -> bool {
        let names = &self.config.allowed_names;
        if names.is_empty() {
            return false;
        }
        let key: &PropertyKey<'a> = match self.ctx.nodes().kind(node) {
            AstKind::VariableDeclarator(declarator) => {
                return matches!(
                    &declarator.id,
                    BindingPattern::BindingIdentifier(id) if names.contains(id.name.as_str())
                );
            }
            AstKind::Function(function) => {
                return function.id.as_ref().is_some_and(|id| names.contains(id.name.as_str()));
            }
            AstKind::MethodDefinition(method) => &method.key,
            AstKind::PropertyDefinition(property) => &property.key,
            AstKind::AccessorProperty(property) => &property.key,
            AstKind::ObjectMethodProperty(method)
                if method.kind == oxc_ast::ast::ObjectMethodKind::Method =>
            {
                &method.key
            }
            _ => return false,
        };
        static_member_value(key, self.ctx).is_some_and(|name| names.contains(&name))
    }

    /// Whether a function is returned by a checked function, through nothing but returns.
    fn is_exported_higher_order(&self, node: NodeId) -> bool {
        let mut current = estree_nodes::parent(node, self.ctx);
        loop {
            if matches!(current.kind(), AstKind::ReturnStatement(_)) {
                // Past the block, which the body of a function is in ESTree
                current = self.ctx.nodes().parent_node(current.id());
                current = self.ctx.nodes().parent_node(current.id());
                continue;
            }
            let is_function = match current.kind() {
                AstKind::ArrowFunctionExpression(_) => true,
                AstKind::Function(function) => function.body.is_some(),
                _ => false,
            };
            if !is_function || !immediately_returns_function(current) {
                return false;
            }
            if self.checked.contains(&current.id()) {
                return true;
            }
            current = estree_nodes::parent(current.id(), self.ctx);
        }
    }

    /// Checks every parameter of an exported function.
    fn check_parameters(&self, node: NodeId) {
        match self.ctx.nodes().kind(node) {
            AstKind::ArrowFunctionExpression(arrow) => {
                for parameter in &arrow.params.items {
                    self.check_parameter(parameter);
                }
                if let Some(rest) = &arrow.params.rest {
                    self.check_rest(rest);
                }
            }
            AstKind::Function(function) => {
                if let Some(this) = &function.this_param {
                    self.check_this(this);
                }
                for parameter in &function.params.items {
                    self.check_parameter(parameter);
                }
                if let Some(rest) = &function.params.rest {
                    self.check_rest(rest);
                }
            }
            _ => {}
        }
    }

    /// Checks one parameter that is no rest parameter.
    fn check_parameter(&self, parameter: &FormalParameter<'a>) {
        // A default value types its parameter
        if parameter.initializer.is_some() {
            return;
        }
        let annotation = parameter.type_annotation.as_deref();
        // Decorators and the modifiers of a parameter property are no part of the reported name
        let span = Span::new(parameter.pattern.span().start, parameter.span.end);
        match &parameter.pattern {
            BindingPattern::BindingIdentifier(id) => {
                self.check_type(annotation, span, Some(&id.name), "");
            }
            BindingPattern::ArrayPattern(_) => {
                self.check_type(annotation, span, None, "Array pattern");
            }
            BindingPattern::ObjectPattern(_) => {
                self.check_type(annotation, span, None, "Object pattern");
            }
            BindingPattern::AssignmentPattern(_) => {}
        }
    }

    /// Checks `...rest`.
    fn check_rest(&self, rest: &FormalParameterRest<'a>) {
        let name = match &rest.rest.argument {
            BindingPattern::BindingIdentifier(id) => Some(id.name.as_str()),
            _ => None,
        };
        self.check_type(rest.type_annotation.as_deref(), rest.span, name, "Rest");
    }

    /// Checks `this: T`, which is a parameter in ESTree.
    fn check_this(&self, this: &TSThisParameter<'a>) {
        self.check_type(this.type_annotation.as_deref(), this.span, Some("this"), "");
    }

    /// Reports a parameter without a type, or with `any`.
    ///
    /// @param `name` - Its name, or `None` for a pattern, which `kind` then names.
    fn check_type(
        &self,
        annotation: Option<&TSTypeAnnotation<'a>>,
        span: Span,
        name: Option<&str>,
        kind: &str,
    ) {
        let problem = match annotation {
            None => "should be typed.",
            Some(annotation)
                if !self.config.allow_arguments_explicitly_typed_as_any
                    && matches!(
                        annotation.type_annotation.without_parenthesized(),
                        TSType::TSAnyKeyword(_)
                    ) =>
            {
                "should be typed with a non-any type."
            }
            Some(_) => return,
        };
        let subject = match name {
            Some(name) => format!("Argument '{name}'"),
            None => format!("{kind} argument"),
        };
        self.ctx.diagnostic(OxcDiagnostic::warn(format!("{subject} {problem}")).with_label(span));
    }
}

/// Whether a member is not part of the module's interface.
fn is_private(accessibility: Option<TSAccessibility>, key: &PropertyKey) -> bool {
    accessibility == Some(TSAccessibility::Private)
        || matches!(key, PropertyKey::PrivateIdentifier(_))
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<ExplicitModuleBoundaryTypes>();
}
