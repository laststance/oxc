use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use oxc_ast::{
    AstKind,
    ast::{Expression, ModuleExportName, ObjectPropertyKind, PropertyKey},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::{AstNode, NodeId};
use oxc_span::{GetSpan, Span};
use oxc_syntax::number::ToJsString;
use oxc_type_aware::{
    TypeServices,
    ast::{Kind, Symbol, SymbolFlags},
    checker::Type,
    core::P,
};

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        estree_nodes,
        ts_api_utils::{
            intersection_constituents, is_object_type, is_symbol_flag_set, literal_text,
            union_constituents,
        },
        type_utils::{
            TypeOrValueSpecifier, is_type_literal_type, type_matches_some_specifier,
            value_matches_some_specifier,
        },
        typescript::{contextual_type_at, is_same_expression, property_key_node, unparenthesized},
    },
    rule::{DefaultRuleConfig, Rule},
};

use js_doc_tags::TagReader;

mod js_doc_tags;

#[derive(Debug, Default, Clone, Deserialize)]
pub struct NoDeprecated(Box<Config>);

#[derive(Debug, Default, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Config {
    /// Types and values that code may use although they are deprecated.
    allow: Vec<TypeOrValueSpecifier>,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows code that its author marked with `@deprecated`.
    ///
    /// ### Why is this bad?
    ///
    /// The next version of a library can remove such code, and there is mostly a better way already.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// /** @deprecated Use `load` instead. */
    /// declare function fetchAll(): void;
    ///
    /// fetchAll();
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// declare function load(): void;
    ///
    /// load();
    /// ```
    NoDeprecated,
    typescript,
    pedantic,
    types,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow using code marked as `@deprecated`.",
);

impl Rule for NoDeprecated {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::error::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn to_configuration(&self) -> Option<Result<serde_json::Value, serde_json::Error>> {
        Some(serde_json::to_value(&self.0))
    }

    fn run_once(&self, ctx: &LintContext) {
        let types = ctx.types();
        let mut check = Check { ctx, types, allow: &self.0.allow, tags: TagReader::new(types) };
        for node in ctx.nodes() {
            check.enter(node);
        }
    }
}

struct Check<'c, 'a> {
    ctx: &'c LintContext<'a>,
    types: &'c TypeServices,
    allow: &'c [TypeOrValueSpecifier],
    tags: TagReader<'c>,
}

impl<'a> Check<'_, 'a> {
    fn enter(&mut self, node: &AstNode<'a>) {
        let kind = node.kind();
        match kind {
            AstKind::ObjectExpression(it) => {
                for property in &it.properties {
                    match property {
                        ObjectPropertyKind::ObjectProperty(it) => self.check_key(kind, &it.key),
                        ObjectPropertyKind::MethodProperty(it) => self.check_key(kind, &it.key),
                        ObjectPropertyKind::SpreadProperty(_) => {}
                    }
                }
                return;
            }
            AstKind::ComputedMemberExpression(it) => {
                self.check_computed_member(&it.object, &it.expression);
                return;
            }
            _ => {}
        }
        let Some(name) = name_of(kind) else { return };
        let parent = estree_nodes::parent(node.id(), self.ctx);
        match parent.kind() {
            // `export * as name from`, and the end of an element
            AstKind::ExportAllDeclaration(_) | AstKind::JSXClosingElement(_) => return,
            AstKind::ExportSpecifier(it) => {
                if !is_export_name(&it.exported, node.id()) {
                    return;
                }
                // The tag is on this very name
                let symbol = self.types.symbol_at(kind);
                if self.symbol_reason(symbol).is_some() {
                    return;
                }
            }
            AstKind::ComputedMemberExpression(it)
                if matches!(kind, AstKind::IdentifierReference(_))
                    && is_same_expression(&it.expression, node.id()) =>
            {
                return;
            }
            _ => {}
        }
        if is_declaration(kind, parent, self.ctx) || is_inside_import(parent, self.ctx) {
            return;
        }
        let Some(reason) = self.reason(kind, name, parent) else { return };
        let ty = self.types.type_at(kind);
        let static_name = (!matches!(kind, AstKind::Super(_))).then_some(name);
        if type_matches_some_specifier(self.types, ty, self.allow)
            || value_matches_some_specifier(self.types, static_name, self.allow, ty)
        {
            return;
        }
        if matches!(kind, AstKind::PrivateIdentifier(_)) {
            self.report(kind.span(), &format!("#{name}"), &reason);
        } else {
            self.report(kind.span(), name, &reason);
        }
    }

    fn report(&self, span: Span, name: &str, reason: &str) {
        let message = if reason.is_empty() {
            format!("`{name}` is deprecated.")
        } else {
            format!("`{name}` is deprecated. {reason}")
        };
        self.ctx.diagnostic(OxcDiagnostic::warn(message).with_label(span));
    }

    /// Checks a key of an object against the type that code expects there.
    fn check_key(&mut self, object: AstKind<'a>, key: &'a PropertyKey<'a>) {
        let key_node = property_key_node(key);
        let name = match key {
            PropertyKey::StaticIdentifier(it) => it.name.to_string(),
            PropertyKey::StaticStringLiteral(it) => it.value.display().to_string(),
            PropertyKey::StaticNumericLiteral(it) => it.value.to_js_string(),
            PropertyKey::StaticBigIntLiteral(it) => it.value.to_string(),
            _ => {
                let Some(name) = literal_text(self.types.type_at(key_node)) else { return };
                name
            }
        };
        let Some(ty) = contextual_type_at(self.types, self.types.ts_node(object)) else { return };
        if let Some((ty, reason)) = self.object_property_reason(ty, &name)
            && !type_matches_some_specifier(self.types, ty, self.allow)
        {
            self.report(key_node.span(), &name, &reason);
        }
    }

    /// Checks `object['name']`.
    fn check_computed_member(&mut self, object: &'a Expression<'a>, key: &'a Expression<'a>) {
        let key_type = self.types.type_of(key);
        if !is_type_literal_type(key_type) {
            return;
        }
        // The original turns a bigint into this text
        let name = literal_text(key_type).unwrap_or_else(|| "[object Object]".to_string());
        let object = self.types.type_of(object);
        if let Some((ty, reason)) = self.property_reason(union_constituents(&object), &name)
            && !type_matches_some_specifier(self.types, ty, self.allow)
        {
            self.report(unparenthesized(key).span(), &name, &reason);
        }
    }

    /// Why the property of one of the types is deprecated.
    fn property_reason(&mut self, types: &[P<Type>], name: &str) -> Option<(P<Type>, String)> {
        types.iter().find_map(|ty| {
            let property = self.types.checker().get_property_of_type(*ty, name);
            Some((*ty, self.symbol_reason(property)?))
        })
    }

    /// [`Self::property_reason`] for every object type in a union or intersection.
    fn object_property_reason(&mut self, ty: P<Type>, name: &str) -> Option<(P<Type>, String)> {
        let ty = self.types.checker().get_base_constraint_of_type(ty).unwrap_or(ty);
        let objects: Vec<P<Type>> = union_constituents(&ty)
            .iter()
            .flat_map(intersection_constituents)
            .copied()
            .filter(|part| is_object_type(*part))
            .collect();
        self.property_reason(&objects, name)
    }

    /// `getJsDocDeprecation`, the text behind the tag of a symbol.
    fn symbol_reason(&mut self, symbol: Option<P<Symbol>>) -> Option<String> {
        let symbol = symbol?;
        // Without a call nobody knows the overload, so all of them must have the tag
        if is_symbol_flag_set(symbol, SymbolFlags::Function | SymbolFlags::Method)
            && !symbol.declarations().iter().all(|declaration| {
                !oxc_type_aware::ast::is_function_like(Some(*declaration))
                    || self.tags.text_of_declaration(*declaration).is_some()
            })
        {
            return None;
        }
        self.tags.text_of_symbol(symbol)
    }

    /// `searchForDeprecationInAliasesChain`. Every `import` and `export` on the way to the
    /// declaration can have a tag.
    fn alias_reason(&mut self, symbol: Option<P<Symbol>>, checks_target: bool) -> Option<String> {
        let mut symbol = symbol?;
        if !is_symbol_flag_set(symbol, SymbolFlags::Alias) {
            return if checks_target { self.symbol_reason(Some(symbol)) } else { None };
        }
        let target = self.types.checker().get_aliased_symbol(symbol);
        // An export can lead back to itself
        let mut visited = vec![];
        while is_symbol_flag_set(symbol, SymbolFlags::Alias) && !visited.contains(&symbol) {
            visited.push(symbol);
            if let Some(reason) = self.symbol_reason(Some(symbol)) {
                return Some(reason);
            }
            if symbol.declarations().is_empty() {
                break;
            }
            symbol = self.types.checker().get_immediate_aliased_symbol(symbol)?;
            if checks_target && symbol == target {
                return self.symbol_reason(Some(symbol));
            }
        }
        None
    }

    /// `getDeprecationReason`.
    fn reason(&mut self, node: AstKind<'a>, name: &str, parent: &AstNode<'a>) -> Option<String> {
        if let Some((callee, call)) = called(node, self.ctx) {
            return self.call_reason(callee, call);
        }
        let is_name = !matches!(node, AstKind::Super(_));
        match parent.kind() {
            AstKind::JSXAttribute(_) if is_name => {
                let element = self.ctx.nodes().parent_kind(parent.id());
                let element = self.types.ts_node(element);
                let tag = match element.kind() {
                    Kind::JsxSelfClosingElement => element.as_jsx_self_closing_element().tag_name,
                    Kind::JsxOpeningElement => element.as_jsx_opening_element().tag_name,
                    _ => return None,
                };
                let ty = contextual_type_at(self.types, tag)?;
                self.object_property_reason(ty, name).map(|(_, reason)| reason)
            }
            AstKind::ObjectProperty(_)
            | AstKind::BindingProperty(_)
            | AstKind::AssignmentTargetPropertyProperty(_)
                if is_name =>
            {
                self.pattern_reason(node, name, parent)
            }
            // The other name in `{ a = b } = c` is a value of its own
            AstKind::AssignmentTargetPropertyIdentifier(it)
                if it.binding.node_id.get() == node.node_id() =>
            {
                self.pattern_reason(node, name, parent)
            }
            _ => {
                let symbol = self.types.symbol_at(node);
                self.alias_reason(symbol, true)
            }
        }
    }

    /// Reason for a name in `{ … }`, which can stand for a property and for a value.
    fn pattern_reason(
        &mut self,
        node: AstKind<'a>,
        name: &str,
        property: &AstNode<'a>,
    ) -> Option<String> {
        let object = self.types.type_at(self.ctx.nodes().parent_kind(property.id()));
        let symbol = self.types.symbol_at(node);
        if let Some(reason) = self.alias_reason(symbol, true) {
            return Some(reason);
        }
        let member = self.types.checker().get_property_of_type(object, name);
        if let Some(reason) = self.symbol_reason(member).or_else(|| self.symbol_reason(symbol)) {
            return Some(reason);
        }
        let value = {
            let declaration = symbol.and_then(|symbol| symbol.value_declaration());
            self.types.checker().get_shorthand_assignment_value_symbol(declaration)
        };
        self.alias_reason(value, true)
    }

    /// Reason for the function in a call, where the arguments decide about the overload.
    fn call_reason(&mut self, callee: AstKind<'a>, call: AstKind<'a>) -> Option<String> {
        let signature = {
            let call = self.types.ts_node(call);
            self.types.checker().get_resolved_signature_exported(call)
        };
        let symbol = self.types.symbol_at(callee);
        let target = symbol.map(|symbol| {
            if is_symbol_flag_set(symbol, SymbolFlags::Alias) {
                self.types.checker().get_aliased_symbol(symbol)
            } else {
                symbol
            }
        });
        let declaration = target.and_then(|target| target.declarations().first());
        let is_function = declaration.is_some_and(|declaration| {
            matches!(
                declaration.kind(),
                Kind::MethodDeclaration | Kind::FunctionDeclaration | Kind::MethodSignature
            )
        });
        // A symbol has the tags of all overloads, so only the signature counts for a function
        if let Some(reason) = self.alias_reason(symbol, !is_function) {
            return Some(reason);
        }
        let declaration = signature.declaration();
        let reason = declaration.and_then(|it| self.tags.text_of_declaration(it));
        if is_function { reason } else { reason.or_else(|| self.symbol_reason(target)) }
    }
}

/// Text of a node that is a name in ESTree.
fn name_of(node: AstKind<'_>) -> Option<&str> {
    Some(match node {
        AstKind::IdentifierReference(it) => it.name.as_str(),
        AstKind::BindingIdentifier(it) => it.name.as_str(),
        AstKind::IdentifierName(it) => it.name.as_str(),
        AstKind::JSXIdentifier(it) => it.name.as_str(),
        AstKind::PrivateIdentifier(it) => it.name.as_str(),
        AstKind::Super(_) => "super",
        _ => return None,
    })
}

fn is_export_name(name: &ModuleExportName<'_>, node: NodeId) -> bool {
    match name {
        ModuleExportName::IdentifierName(it) => it.node_id.get() == node,
        ModuleExportName::IdentifierReference(it) => it.node_id.get() == node,
        ModuleExportName::StringLiteral(_) => false,
    }
}

/// The callee that the name is the last part of, and its call.
fn called<'a>(node: AstKind<'a>, ctx: &LintContext<'a>) -> Option<(AstKind<'a>, AstKind<'a>)> {
    let mut callee = node;
    loop {
        let id = callee.node_id();
        let parent = estree_nodes::parent(id, ctx).kind();
        let is_property = match parent {
            AstKind::StaticMemberExpression(it) => it.property.node_id.get() == id,
            AstKind::PrivateFieldExpression(it) => it.field.node_id.get() == id,
            AstKind::ComputedMemberExpression(it) => is_same_expression(&it.expression, id),
            _ => false,
        };
        if is_property {
            callee = parent;
            continue;
        }
        let is_callee = match parent {
            AstKind::CallExpression(it) => is_same_expression(&it.callee, id),
            AstKind::NewExpression(it) => is_same_expression(&it.callee, id),
            AstKind::TaggedTemplateExpression(it) => is_same_expression(&it.tag, id),
            AstKind::JSXOpeningElement(_) => true,
            _ => false,
        };
        return is_callee.then_some((callee, parent));
    }
}

/// `isDeclaration`, whether the name declares something instead of using it.
fn is_declaration<'a>(node: AstKind<'a>, parent: &AstNode<'a>, ctx: &LintContext<'a>) -> bool {
    let id = node.node_id();
    let is_binding = matches!(node, AstKind::BindingIdentifier(_));
    let is_key = |key: &'a PropertyKey<'a>| property_key_node(key).node_id() == id;
    match parent.kind() {
        // The original also counts the value of `() => name`
        AstKind::ArrowFunctionExpression(_)
        | AstKind::ArrayPattern(_)
        | AstKind::ArrayAssignmentTarget(_)
        | AstKind::Function(_)
        | AstKind::ImportAttribute(_)
        | AstKind::ObjectMethodProperty(_)
        | AstKind::TSMethodSignature(_)
        | AstKind::TSPropertySignature(_) => true,
        AstKind::AssignmentPattern(_)
        | AstKind::BindingProperty(_)
        | AstKind::Class(_)
        | AstKind::TSEnumDeclaration(_)
        | AstKind::TSImportEqualsDeclaration(_)
        | AstKind::TSInterfaceDeclaration(_)
        | AstKind::TSTypeAliasDeclaration(_)
        | AstKind::TSTypeParameter(_)
        | AstKind::VariableDeclarator(_) => is_binding,
        AstKind::TSEnumMember(_) => matches!(node, AstKind::IdentifierName(_)),
        AstKind::AccessorProperty(it) => !it.r#type.is_abstract() && is_key(&it.key),
        AstKind::MethodDefinition(it) => !it.r#type.is_abstract() && is_key(&it.key),
        AstKind::PropertyDefinition(it) => !it.r#type.is_abstract() && is_key(&it.key),
        AstKind::ObjectProperty(it) => is_key(&it.key),
        AstKind::AssignmentTargetPropertyProperty(it) => !is_key(&it.name),
        AstKind::AssignmentTargetWithDefault(it) => !is_same_expression(&it.init, id),
        AstKind::FormalParameter(it) => {
            let has_wrapper = it.initializer.is_some()
                || it.accessibility.is_some()
                || it.readonly
                || it.r#override;
            is_binding && {
                let function = ctx.nodes().parent_node(ctx.nodes().parent_node(parent.id()).id());
                has_wrapper
                    || matches!(
                        function.kind(),
                        AstKind::ArrowFunctionExpression(_)
                            | AstKind::Function(_)
                            | AstKind::TSMethodSignature(_)
                    )
            }
        }
        // ESTree has one name with a dot for `namespace A.B {}`
        AstKind::TSNamespaceDeclaration(it) => {
            let is_nested = |node: AstKind<'_>| matches!(node, AstKind::TSNamespaceDeclaration(_));
            !is_nested(ctx.nodes().parent_kind(parent.id()))
                && !matches!(
                    it.body,
                    oxc_ast::ast::TSNamespaceDeclarationBody::TSNamespaceDeclaration(_)
                )
        }
        _ => false,
    }
}

fn is_inside_import(parent: &AstNode<'_>, ctx: &LintContext<'_>) -> bool {
    matches!(parent.kind(), AstKind::ImportDeclaration(_))
        || matches!(ctx.nodes().parent_kind(parent.id()), AstKind::ImportDeclaration(_))
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoDeprecated>();
}
