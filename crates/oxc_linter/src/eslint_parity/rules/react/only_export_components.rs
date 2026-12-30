use oxc_ast::{
    AstKind,
    ast::{
        Argument, CallExpression, Class, ClassElement, Declaration, ExportDefaultDeclaration,
        ExportDefaultDeclarationKind, ExportSpecifier, Expression, Function, FunctionType,
        ModuleExportName, ObjectExpression, ObjectMethodKind, ObjectPropertyKind, PropertyKey,
        Statement, VariableDeclaration, VariableDeclarator,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};
use schemars::JsonSchema;
use serde::Deserialize;

use crate::{
    context::LintContext,
    eslint_parity::utils::scope_manager::DefinitionKind,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct OnlyExportComponents(Box<Config>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Config {
    /// Names of higher-order components besides `memo`, `forwardRef` and `lazy`.
    #[serde(rename = "extraHOCs")]
    extra_hocs: Vec<String>,
    /// Export names that may sit next to components, such as `loader`.
    allow_export_names: Option<Vec<String>>,
    /// Allows exporting a string, number, boolean or template next to components.
    allow_constant_export: bool,
    /// Allows exporting an object of components.
    allow_compound_components: bool,
    /// Also checks `.js` files that import `react`.
    #[serde(rename = "checkJS")]
    check_js: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports exports that keep React Fast Refresh from updating a file in place.
    ///
    /// ### Why is this bad?
    ///
    /// Fast Refresh only keeps the state of a file whose exports are all components. Other files
    /// reload the page.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// export const count = 1;
    /// export const Counter = () => <div />;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// export const Counter = () => <div />;
    /// ```
    OnlyExportComponents,
    react,
    restriction,
    config = Config,
    version = "1.100.0",
    short_description = "Enforce that files with components export nothing else.",
);

const NAMED_EXPORT: &str = "Fast refresh only works when a file only exports components. Use a new file to share constants or functions between components.";
const ANONYMOUS_EXPORT: &str =
    "Fast refresh can't handle anonymous components. Add a name to your export.";
const LOCAL_COMPONENTS: &str = "Fast refresh only works when a file only exports components. Move your component(s) to a separate file. If all exports are HOCs, add them to the `extraHOCs` option.";
const NO_EXPORT: &str =
    "Fast refresh only works when a file has exports. Move your component(s) to a separate file.";
const REACT_CONTEXT: &str = "Fast refresh only works when a file only exports components. Move your React context(s) to a separate file.";
const EXPORT_ALL: &str = "This rule can't verify that `export *` only exports components.";

impl Rule for OnlyExportComponents {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run_once(&self, ctx: &LintContext<'_>) {
        let filename = ctx.file_path().to_string_lossy();
        if [".test.", ".spec.", ".cy.", ".stories."].iter().any(|part| filename.contains(part))
            || !(filename.ends_with(".jsx")
                || filename.ends_with(".tsx")
                || (self.0.check_js && filename.ends_with(".js")))
        {
            return;
        }
        File {
            config: &self.0,
            ctx,
            has_exports: false,
            has_react_export: false,
            react_is_in_scope: false,
            local_components: vec![],
            other_exports: vec![],
            context_exports: vec![],
        }
        .check();
    }
}

/// What a value is for Fast Refresh. The original calls these `false`, `true` and `"needName"`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Component {
    No,
    Yes,
    NeedName,
}

impl Component {
    fn named(name: &str) -> Self {
        if is_component_name(name) { Self::Yes } else { Self::No }
    }
}

/// `/^[A-Z][a-zA-Z0-9_]*$/u`.
fn is_component_name(name: &str) -> bool {
    name.starts_with(|first: char| first.is_ascii_uppercase())
        && name.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

/// `skipTSWrapper`, which removes one type assertion. Parentheses are no nodes in ESTree.
fn skip_wrapper<'a, 'b>(expression: &'b Expression<'a>) -> &'b Expression<'a> {
    let expression = expression.without_parentheses();
    match expression {
        Expression::TSAsExpression(wrapper) => &wrapper.expression,
        Expression::TSSatisfiesExpression(wrapper) => &wrapper.expression,
        Expression::TSNonNullExpression(wrapper) => &wrapper.expression,
        Expression::TSTypeAssertion(wrapper) => &wrapper.expression,
        Expression::TSInstantiationExpression(wrapper) => &wrapper.expression,
        _ => expression,
    }
    .without_parentheses()
}

/// What `allowConstantExport` lets through.
fn is_constant(expression: &Expression<'_>) -> bool {
    matches!(
        expression,
        Expression::StringLiteral(_)
            | Expression::NumericLiteral(_)
            | Expression::BooleanLiteral(_)
            | Expression::NullLiteral(_)
            | Expression::BigIntLiteral(_)
            | Expression::RegExpLiteral(_)
            | Expression::UnaryExpression(_)
            | Expression::TemplateLiteral(_)
            | Expression::BinaryExpression(_)
            | Expression::PrivateInExpression(_)
    )
}

/// `node.property.name` of a member whose property is an `Identifier`, computed or not.
fn property_identifier<'a>(expression: &Expression<'a>) -> Option<&'a str> {
    match expression {
        Expression::StaticMemberExpression(member) => Some(member.property.name.as_str()),
        Expression::ComputedMemberExpression(member) => {
            match member.expression.without_parentheses() {
                Expression::Identifier(identifier) => Some(identifier.name.as_str()),
                _ => None,
            }
        }
        _ => None,
    }
}

/// `createContext()` and `a.createContext()`.
fn creates_context(expression: &Expression<'_>) -> bool {
    let Expression::CallExpression(call) = expression else { return false };
    let callee = call.callee.without_parentheses();
    match callee {
        Expression::Identifier(identifier) => identifier.name == "createContext",
        _ => property_identifier(callee) == Some("createContext"),
    }
}

/// What `isExpressionReactComponent` says about a function, where `this` counts as a parameter.
fn function_component(function: &Function<'_>) -> Component {
    let count = usize::from(function.this_param.is_some())
        + function.params.items.len()
        + usize::from(function.params.rest.is_some());
    if count > 2 {
        Component::No
    } else {
        function.id.as_ref().map_or(Component::NeedName, |id| Component::named(&id.name))
    }
}

/// `node.id` with its type annotation, which the TypeScript parser counts into the name.
fn id_span(declarator: &VariableDeclarator<'_>) -> Span {
    let span = declarator.id.span();
    declarator
        .type_annotation
        .as_ref()
        .map_or(span, |annotation| Span::new(span.start, annotation.span.end))
}

/// One file while it is checked.
struct File<'a, 'c> {
    config: &'c Config,
    ctx: &'c LintContext<'a>,
    has_exports: bool,
    has_react_export: bool,
    react_is_in_scope: bool,
    local_components: Vec<Span>,
    other_exports: Vec<Span>,
    context_exports: Vec<Span>,
}

impl<'a> File<'a, '_> {
    fn check(mut self) {
        let ctx = self.ctx;
        for statement in &ctx.nodes().program().body {
            match statement {
                Statement::ExportAllDeclaration(export) => {
                    if !export.export_kind.is_type() {
                        self.has_exports = true;
                        self.report(EXPORT_ALL, export.span);
                    }
                }
                Statement::ExportDefaultDeclaration(export) => {
                    self.has_exports = true;
                    // The original leaves its `Program` listener here, so nothing else is reported
                    if !self.default_export(export) {
                        return;
                    }
                }
                Statement::ExportDeclaration(export) => self.declaration(&export.declaration),
                Statement::ExportNamedDeclaration(export) => {
                    if !export.export_kind.is_type() {
                        self.has_exports = true;
                        self.specifiers(&export.specifiers, export.node_id());
                    }
                }
                Statement::ExportFromDeclaration(export) => {
                    if !export.export_kind.is_type() {
                        self.has_exports = true;
                        self.specifiers(&export.specifiers, export.node_id());
                    }
                }
                Statement::VariableDeclaration(declaration) => self.local_variables(declaration),
                Statement::FunctionDeclaration(function) => {
                    if function.r#type == FunctionType::FunctionDeclaration
                        && let Some(id) = &function.id
                        && is_component_name(&id.name)
                    {
                        self.local_components.push(id.span);
                    }
                }
                Statement::ImportDeclaration(import) => {
                    self.react_is_in_scope |= import.source.value == "react";
                }
                _ => {}
            }
        }
        if self.config.check_js && !self.react_is_in_scope {
            return;
        }
        if self.has_exports && self.has_react_export {
            for &span in &self.other_exports {
                self.report(NAMED_EXPORT, span);
            }
            for &span in &self.context_exports {
                self.report(REACT_CONTEXT, span);
            }
        } else {
            let message = if self.has_exports { LOCAL_COMPONENTS } else { NO_EXPORT };
            for &span in &self.local_components {
                self.report(message, span);
            }
        }
    }

    fn report(&self, message: &'static str, span: Span) {
        self.ctx.diagnostic(OxcDiagnostic::warn(message).with_label(span));
    }

    /// Returns `false` for the one export that stops the whole rule.
    fn default_export(&mut self, export: &ExportDefaultDeclaration<'a>) -> bool {
        let expression = match &export.declaration {
            ExportDefaultDeclarationKind::FunctionDeclaration(function) => {
                if function.r#type == FunctionType::FunctionDeclaration {
                    self.function(function);
                } else {
                    self.other_exports.push(function.span);
                }
                return true;
            }
            ExportDefaultDeclarationKind::ClassDeclaration(class) => {
                self.class(class);
                return true;
            }
            declaration => {
                let Some(expression) = declaration.as_expression() else {
                    self.other_exports.push(declaration.span());
                    return true;
                };
                skip_wrapper(expression)
            }
        };
        match expression {
            Expression::CallExpression(call) => self.call(call),
            Expression::ObjectExpression(object) if self.config.allow_compound_components => {
                self.object(object);
            }
            Expression::Identifier(identifier) => {
                self.identifier(&identifier.name, identifier.span, None);
            }
            Expression::ArrowFunctionExpression(_) => self.report(ANONYMOUS_EXPORT, export.span),
            _ => {
                if self.config.allow_constant_export && is_constant(expression) {
                    return false;
                }
                self.other_exports.push(expression.span());
            }
        }
        true
    }

    /// `export const a = 1` and every other export with a declaration.
    fn declaration(&mut self, declaration: &Declaration<'a>) {
        let is_type_only = match declaration {
            Declaration::TSInterfaceDeclaration(_) | Declaration::TSTypeAliasDeclaration(_) => true,
            Declaration::VariableDeclaration(declaration) => declaration.declare,
            Declaration::ClassDeclaration(class) => class.declare,
            // A function without a body does not count as an export
            Declaration::FunctionDeclaration(function) => {
                function.declare || function.r#type != FunctionType::FunctionDeclaration
            }
            Declaration::TSEnumDeclaration(declaration) => declaration.declare,
            Declaration::TSNamespaceDeclaration(declaration) => declaration.declare,
            Declaration::TSExternalModuleDeclaration(declaration) => declaration.declare,
            Declaration::TSGlobalDeclaration(declaration) => declaration.declare,
            Declaration::TSImportEqualsDeclaration(_) => false,
        };
        if is_type_only {
            return;
        }
        self.has_exports = true;
        match declaration {
            Declaration::VariableDeclaration(declaration) => self.variables(declaration),
            Declaration::FunctionDeclaration(function) => self.function(function),
            Declaration::ClassDeclaration(class) => self.class(class),
            declaration => self.other_exports.push(declaration.span()),
        }
    }

    fn variables(&mut self, declaration: &VariableDeclaration<'a>) {
        for declarator in &declaration.declarations {
            let span = id_span(declarator);
            match (&declarator.init, declarator.id.get_binding_identifier()) {
                (Some(init), Some(id)) if declarator.id.is_binding_identifier() => {
                    self.identifier(&id.name, span, Some(init));
                }
                _ => self.other_exports.push(span),
            }
        }
    }

    fn function(&mut self, function: &Function<'a>) {
        match &function.id {
            Some(id) => self.identifier(&id.name, id.span, None),
            None => self.report(ANONYMOUS_EXPORT, function.span),
        }
    }

    fn class(&mut self, class: &Class<'a>) {
        let Some(id) = &class.id else { return self.report(ANONYMOUS_EXPORT, class.span) };
        let renders = class.body.body.iter().any(|element| {
            let ClassElement::MethodDefinition(method) = element else { return false };
            // The key is an `Identifier` named `render`, computed or not
            !method.r#type.is_abstract()
                && match &method.key {
                    PropertyKey::StaticIdentifier(key) => key.name == "render",
                    key => matches!(key.as_expression().map(Expression::without_parentheses),
                        Some(Expression::Identifier(key)) if key.name == "render"),
                }
        });
        if is_component_name(&id.name) && class.heritage.is_some() && renders {
            self.has_react_export = true;
        } else {
            self.other_exports.push(id.span);
        }
    }

    fn call(&mut self, call: &CallExpression<'a>) {
        match self.call_component(call) {
            Component::No => self.other_exports.push(call.span),
            Component::NeedName => self.report(ANONYMOUS_EXPORT, call.span),
            Component::Yes => self.has_react_export = true,
        }
    }

    fn object(&mut self, object: &ObjectExpression<'a>) {
        if self.object_component(object) == Component::No {
            self.other_exports.push(object.span);
        } else {
            self.has_react_export = true;
        }
    }

    /// `handleExportIdentifier` for a name, with the value that it was declared with.
    fn identifier(&mut self, name: &str, span: Span, init: Option<&Expression<'a>>) {
        if self
            .config
            .allow_export_names
            .as_ref()
            .is_some_and(|names| names.iter().any(|n| n == name))
        {
            return;
        }
        let Some(init) = init else {
            if is_component_name(name) {
                self.has_react_export = true;
            } else {
                self.other_exports.push(span);
            }
            return;
        };
        let init = skip_wrapper(init);
        if self.config.allow_constant_export && is_constant(init) {
            return;
        }
        if creates_context(init) {
            self.context_exports.push(span);
        } else if is_component_name(name) && self.component(init) != Component::No {
            self.has_react_export = true;
        } else {
            self.other_exports.push(span);
        }
    }

    /// `export { a, b as c }`, where `a` can stand for a class or a variable of this file.
    fn specifiers(&mut self, specifiers: &[ExportSpecifier<'a>], export: oxc_semantic::NodeId) {
        for specifier in specifiers {
            let identifier = match &specifier.exported {
                ModuleExportName::StringLiteral(_) => &specifier.exported,
                exported if exported.identifier_name().is_some_and(|name| name == "default") => {
                    &specifier.local
                }
                exported => exported,
            };
            // `export { a as "b" }` exports a `Literal`
            let name = identifier.identifier_name();
            let export_it = |file: &mut Self, init| match name {
                Some(name) => file.identifier(name.as_str(), identifier.span(), init),
                None => file.other_exports.push(identifier.span()),
            };
            if let Some(local) = specifier.local.identifier_name() {
                let ctx = self.ctx;
                let scopes = ctx.scope_manager();
                let definition = scopes
                    .variable_in(scopes.scope_of(export, ctx), &local)
                    .and_then(|variable| scopes.variables[variable].defs.first().copied());
                match definition
                    .map(|definition| (definition.kind, ctx.nodes().kind(definition.node)))
                {
                    Some((DefinitionKind::ClassName, AstKind::Class(class))) => {
                        self.class(class);
                        continue;
                    }
                    Some((DefinitionKind::Variable, AstKind::VariableDeclarator(declarator)))
                        if declarator.init.is_some() =>
                    {
                        export_it(self, declarator.init.as_ref());
                        continue;
                    }
                    _ => {}
                }
            }
            export_it(self, None);
        }
    }

    /// A component at the top level that no `export` names directly.
    fn local_variables(&mut self, declaration: &VariableDeclaration<'a>) {
        for declarator in &declaration.declarations {
            if declarator.id.is_binding_identifier()
                && let Some(id) = declarator.id.get_binding_identifier()
                && is_component_name(&id.name)
                && let Some(init) = &declarator.init
                && self.component(init) != Component::No
            {
                self.local_components.push(id_span(declarator));
            }
        }
    }

    /// `isExpressionReactComponent`.
    fn component(&self, expression: &Expression<'a>) -> Component {
        match skip_wrapper(expression) {
            Expression::Identifier(identifier) => Component::named(&identifier.name),
            Expression::ArrowFunctionExpression(arrow) => {
                let count = arrow.params.items.len() + usize::from(arrow.params.rest.is_some());
                if count > 2 { Component::No } else { Component::NeedName }
            }
            Expression::FunctionExpression(function) => function_component(function),
            Expression::ConditionalExpression(conditional) => {
                match (
                    self.component(&conditional.consequent),
                    self.component(&conditional.alternate),
                ) {
                    (Component::No, _) | (_, Component::No) => Component::No,
                    (Component::Yes, Component::Yes) => Component::Yes,
                    _ => Component::NeedName,
                }
            }
            Expression::CallExpression(call) => self.call_component(call),
            Expression::TaggedTemplateExpression(tagged) => {
                if self.hoc_name(&tagged.tag).is_some_and(|name| self.is_hoc(name)) {
                    Component::NeedName
                } else {
                    Component::No
                }
            }
            Expression::StaticMemberExpression(member) => Component::named(&member.property.name),
            Expression::PrivateFieldExpression(member) => Component::named(&member.field.name),
            Expression::ObjectExpression(object) if self.config.allow_compound_components => {
                self.object_component(object)
            }
            _ => Component::No,
        }
    }

    /// Whether every property of the object is a component.
    fn object_component(&self, object: &ObjectExpression<'a>) -> Component {
        let is_component = |property: &ObjectPropertyKind<'a>| {
            let (component, key) = match property {
                ObjectPropertyKind::ObjectProperty(property) => {
                    let value = skip_wrapper(&property.value);
                    if matches!(value, Expression::ObjectExpression(_)) {
                        return false;
                    }
                    (self.component(value), &property.key)
                }
                // `A() {}` is a function without a name, getters and setters are no components
                ObjectPropertyKind::MethodProperty(method) => {
                    if method.kind != ObjectMethodKind::Method {
                        return false;
                    }
                    (function_component(&method.value), &method.key)
                }
                ObjectPropertyKind::SpreadProperty(_) => return false,
            };
            match component {
                Component::No => false,
                Component::Yes => true,
                // The key names it
                Component::NeedName => match key {
                    PropertyKey::StaticIdentifier(key) => is_component_name(&key.name),
                    PropertyKey::StaticStringLiteral(key) => {
                        key.value.as_str().is_some_and(is_component_name)
                    }
                    _ => false,
                },
            }
        };
        if !object.properties.is_empty() && object.properties.iter().all(is_component) {
            Component::Yes
        } else {
            Component::No
        }
    }

    fn is_hoc(&self, name: &str) -> bool {
        matches!(name, "memo" | "forwardRef" | "lazy")
            || self.config.extra_hocs.iter().any(|hoc| hoc == name)
    }

    /// `getHocName`, for a callee or a template tag.
    fn hoc_name(&self, callee: &Expression<'a>) -> Option<&'a str> {
        match callee.without_parentheses() {
            Expression::CallExpression(call) => self.hoc_name(&call.callee),
            Expression::Identifier(identifier) => Some(identifier.name.as_str()),
            member => {
                if let Some(name) = property_identifier(member).filter(|name| self.is_hoc(name)) {
                    return Some(name);
                }
                let object = member.as_member_expression()?.object().without_parentheses();
                match object {
                    Expression::Identifier(identifier) => {
                        Some(identifier.name.as_str()).filter(|name| self.is_hoc(name))
                    }
                    Expression::CallExpression(call) => self.hoc_name(&call.callee),
                    _ => None,
                }
            }
        }
    }

    /// `isCallExpressionReactComponent`.
    fn call_component(&self, call: &CallExpression<'a>) -> Component {
        let Some(name) = self.hoc_name(&call.callee).filter(|name| self.is_hoc(name)) else {
            return Component::No;
        };
        // Only these two say what they wrap
        if name != "memo" && name != "forwardRef" {
            return Component::Yes;
        }
        let Some(argument) = call.arguments.first().and_then(Argument::as_expression) else {
            return Component::No;
        };
        match skip_wrapper(argument) {
            Expression::Identifier(identifier) => Component::named(&identifier.name),
            Expression::ArrowFunctionExpression(_) => Component::NeedName,
            Expression::FunctionExpression(function) => {
                function.id.as_ref().map_or(Component::NeedName, |id| Component::named(&id.name))
            }
            Expression::CallExpression(call) => self.call_component(call),
            _ => Component::No,
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<OnlyExportComponents>();
}
