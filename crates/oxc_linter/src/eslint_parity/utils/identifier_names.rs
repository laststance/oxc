//! The identifiers of ESTree and where they stand, for the `id-*` rules.

use smallvec::SmallVec;

use oxc_ast::{AstKind, ast::*};
use oxc_semantic::AstNode;
use oxc_span::{GetSpan, Span};

use super::estree_nodes::{
    estree_span, identifier_name, is_computed_key, is_expression, is_heritage_member, parent,
};
use crate::context::LintContext;

/// An `Identifier` or `PrivateIdentifier` of ESTree.
pub struct EstreeIdentifier<'a> {
    /// Name without the `#`.
    pub name: &'a str,
    pub span: Span,
    pub is_private: bool,
}

/// The identifiers that ESTree has for an Oxc node, for rules with an `Identifier` listener.
///
/// JSX names are `JSXIdentifier` there, so they are left out. So are `import.meta` and
/// `new.target`, which every rule that asks skips. A name that declares a variable or a parameter
/// reaches to the end of its type annotation.
pub fn identifiers_of<'a>(
    node: &AstNode<'a>,
    ctx: &LintContext<'a>,
) -> impl Iterator<Item = EstreeIdentifier<'a>> + use<'a> {
    let public = |name: &'a str, span| Some(EstreeIdentifier { name, span, is_private: false });
    let identifiers = match node.kind() {
        AstKind::IdentifierName(id) => [public(id.name.as_str(), id.span), None],
        AstKind::IdentifierReference(id) => {
            let is_jsx = matches!(
                ctx.nodes().parent_kind(node.id()),
                AstKind::JSXOpeningElement(_)
                    | AstKind::JSXClosingElement(_)
                    | AstKind::JSXMemberExpression(_)
            );
            [(!is_jsx).then(|| public(id.name.as_str(), id.span)).flatten(), None]
        }
        AstKind::BindingIdentifier(id) => [public(id.name.as_str(), estree_span(ctx, node)), None],
        AstKind::LabelIdentifier(id) => [public(id.name.as_str(), id.span), None],
        AstKind::TSIndexSignatureName(id) => [public(id.name.as_str(), id.span), None],
        AstKind::TSThisParameter(this) => [public("this", this.span), None],
        AstKind::TSGlobalDeclaration(global) => [public("global", global.global_span), None],
        AstKind::PrivateIdentifier(id) => [
            Some(EstreeIdentifier { name: id.name.as_str(), span: id.span, is_private: true }),
            None,
        ],
        _ => [None, None],
    };
    identifiers.into_iter().flatten()
}

/// Whether the node is a key of import attributes, `astUtils.isImportAttributeKey`.
///
/// Rules about names leave these alone, because the module loader picks them.
pub fn is_import_attribute_key(node: &AstNode, ctx: &LintContext) -> bool {
    let around = parent(node.id(), ctx);
    let key = match around.kind() {
        AstKind::ImportAttribute(attribute) => return attribute.key.span() == node.span(),
        AstKind::ObjectProperty(property)
            if key_span(&property.key) == node.span()
                || (property.shorthand && property.value.span() == node.span()) =>
        {
            &property.key
        }
        AstKind::ObjectMethodProperty(method) if key_span(&method.key) == node.span() => {
            &method.key
        }
        _ => return false,
    };
    is_key_of_options(around, key, ctx)
}

/// Whether the property sits in the options of `import()`, at any depth.
fn is_key_of_options(property: &AstNode, key: &PropertyKey, ctx: &LintContext) -> bool {
    let object = parent(property.id(), ctx);
    if is_computed_key(key) || !matches!(object.kind(), AstKind::ObjectExpression(_)) {
        return false;
    }
    let around = parent(object.id(), ctx);
    match around.kind() {
        AstKind::ImportExpression(import) => {
            import.options.as_ref().is_some_and(|options| is_expression(options, object.id()))
        }
        AstKind::ObjectProperty(outer) if is_expression(&outer.value, object.id()) => {
            is_key_of_options(around, &outer.key, ctx)
        }
        _ => false,
    }
}

/// How ESTree sees the parent of an identifier. `id-length` and `id-match` decide by it.
pub enum NameParent<'c, 'a> {
    /// The object or the property of a member expression.
    Member {
        member: &'c AstNode<'a>,
        is_computed: bool,
    },
    /// A property of an object pattern.
    PatternProperty(PatternProperty<'a>),
    /// A property of an object literal.
    LiteralProperty {
        is_key: bool,
        is_computed: bool,
        key_name: Option<&'a str>,
    },
    /// A default value, `left = right`.
    AssignmentPattern {
        is_left: bool,
    },
    VariableDeclarator {
        is_id: bool,
    },
    ImportSpecifier {
        is_local: bool,
        local: &'a str,
        imported: &'a str,
    },
    /// `a` in `import a from` and `import * as a from`.
    ImportBinding,
    RestElement,
    FunctionDeclaration,
    FunctionExpression,
    ArrowFunctionExpression,
    ClassDeclaration,
    MethodDefinition,
    PropertyDefinition,
    CatchClause,
    ArrayPattern,
    /// A callee or an argument of a call or of `new`.
    CallOrNew,
    Other,
}

/// The parts of a property in a pattern that the originals read.
pub struct PatternProperty<'a> {
    pub is_key: bool,
    pub is_shorthand: bool,
    /// Whether the value is `name = default`.
    pub has_default: bool,
    pub is_computed: bool,
    pub key_name: Option<&'a str>,
    /// `None` unless the value is a plain name.
    pub value_name: Option<&'a str>,
}

/// One ESTree identifier at an Oxc node.
pub struct NamePlace<'c, 'a> {
    pub parent: NameParent<'c, 'a>,
    /// Whether it can be a reference to a global.
    pub is_reference: bool,
}

/// Span of a key in ESTree, which has no parentheses around a computed one.
pub fn key_span(key: &PropertyKey) -> Span {
    key.as_expression().map_or_else(|| key.span(), |key| key.without_parentheses().span())
}

/// The name of a key that is an identifier, which the originals read as `key.name`.
fn key_identifier_name<'a>(key: &PropertyKey<'a>) -> Option<&'a str> {
    match key {
        PropertyKey::StaticIdentifier(id) => Some(id.name.as_str()),
        // `{ #a: 1 }` does not compile, but typescript-eslint reads it
        PropertyKey::PrivateIdentifier(id) => Some(id.name.as_str()),
        key => key.as_expression().and_then(identifier_name),
    }
}

/// Name of a property value that is a plain binding.
fn pattern_value_name<'a>(value: &BindingPattern<'a>) -> Option<&'a str> {
    match value {
        BindingPattern::BindingIdentifier(id) => Some(id.name.as_str()),
        _ => None,
    }
}

/// Name of an import or export, which can be written as a string.
fn module_export_name<'a>(name: &ModuleExportName<'a>) -> &'a str {
    match name {
        ModuleExportName::IdentifierName(id) => id.name.as_str(),
        ModuleExportName::IdentifierReference(id) => id.name.as_str(),
        ModuleExportName::StringLiteral(literal) => literal.value.as_str().unwrap_or_default(),
    }
}

/// The places that ESTree has for the identifier of a node.
///
/// A shorthand pattern like `({ a } = b)` is one node in Oxc and two identifiers in ESTree.
pub fn name_places<'c, 'a>(
    node: &'c AstNode<'a>,
    ctx: &'c LintContext<'a>,
) -> SmallVec<NamePlace<'c, 'a>, 2> {
    let is_reference = matches!(node.kind(), AstKind::IdentifierReference(_));
    let one = |parent| SmallVec::from_iter([NamePlace { parent, is_reference }]);
    let span = node.span();
    let around = parent(node.id(), ctx);
    match around.kind() {
        AstKind::StaticMemberExpression(_) | AstKind::PrivateFieldExpression(_) => {
            one(NameParent::Member { member: around, is_computed: false })
        }
        AstKind::TSQualifiedName(_) if is_heritage_member(around, ctx) => {
            one(NameParent::Member { member: around, is_computed: false })
        }
        AstKind::ComputedMemberExpression(_) => {
            one(NameParent::Member { member: around, is_computed: true })
        }
        AstKind::CallExpression(_) | AstKind::NewExpression(_) => one(NameParent::CallOrNew),
        AstKind::AssignmentPattern(pattern) => {
            one(NameParent::AssignmentPattern { is_left: pattern.left.span() == span })
        }
        AstKind::AssignmentTargetWithDefault(target) => {
            one(NameParent::AssignmentPattern { is_left: target.binding.span() == span })
        }
        AstKind::FormalParameter(parameter) => {
            if parameter.initializer.is_some() {
                let is_left = parameter.pattern.span().start == span.start;
                return one(NameParent::AssignmentPattern { is_left });
            }
            // A parameter property is a node of its own in ESTree
            if parameter.accessibility.is_some() || parameter.readonly || parameter.r#override {
                return one(NameParent::Other);
            }
            let parameters = parent(around.id(), ctx);
            one(function_place(parent(parameters.id(), ctx).kind()))
        }
        AstKind::VariableDeclarator(declarator) => {
            one(NameParent::VariableDeclarator { is_id: declarator.id.span().start == span.start })
        }
        AstKind::BindingProperty(property) => {
            // A shorthand has a key node and a value node at the same place
            let is_value_node = matches!(node.kind(), AstKind::BindingIdentifier(_));
            one(NameParent::PatternProperty(PatternProperty {
                is_key: !is_value_node && key_span(&property.key) == span,
                is_shorthand: property.shorthand,
                has_default: matches!(property.value, BindingPattern::AssignmentPattern(_)),
                is_computed: is_computed_key(&property.key),
                key_name: key_identifier_name(&property.key),
                value_name: pattern_value_name(&property.value),
            }))
        }
        AstKind::AssignmentTargetPropertyProperty(property) => {
            let value_name = match &property.binding {
                AssignmentTargetMaybeDefault::AssignmentTargetIdentifier(id) => {
                    Some(id.name.as_str())
                }
                _ => None,
            };
            one(NameParent::PatternProperty(PatternProperty {
                is_key: key_span(&property.name) == span,
                is_shorthand: false,
                has_default: matches!(
                    property.binding,
                    AssignmentTargetMaybeDefault::AssignmentTargetWithDefault(_)
                ),
                is_computed: is_computed_key(&property.name),
                key_name: key_identifier_name(&property.name),
                value_name,
            }))
        }
        AstKind::AssignmentTargetPropertyIdentifier(property) => {
            if property.binding.span != span {
                return one(NameParent::AssignmentPattern { is_left: false });
            }
            let name = property.binding.name.as_str();
            let has_default = property.init.is_some();
            let shorthand = |is_key| {
                NameParent::PatternProperty(PatternProperty {
                    is_key,
                    is_shorthand: true,
                    has_default,
                    is_computed: false,
                    key_name: Some(name),
                    value_name: (!has_default).then_some(name),
                })
            };
            let value = if has_default {
                NameParent::AssignmentPattern { is_left: true }
            } else {
                shorthand(false)
            };
            SmallVec::from_iter([
                NamePlace { parent: shorthand(true), is_reference: false },
                NamePlace { parent: value, is_reference: true },
            ])
        }
        AstKind::ObjectProperty(property) => one(NameParent::LiteralProperty {
            is_key: !is_reference && key_span(&property.key) == span,
            is_computed: is_computed_key(&property.key),
            key_name: key_identifier_name(&property.key),
        }),
        AstKind::ObjectMethodProperty(method) => one(NameParent::LiteralProperty {
            is_key: key_span(&method.key) == span,
            is_computed: is_computed_key(&method.key),
            key_name: key_identifier_name(&method.key),
        }),
        AstKind::ImportSpecifier(specifier) => one(NameParent::ImportSpecifier {
            is_local: matches!(node.kind(), AstKind::BindingIdentifier(_)),
            local: specifier.local.name.as_str(),
            imported: module_export_name(&specifier.imported),
        }),
        AstKind::ImportDefaultSpecifier(_) | AstKind::ImportNamespaceSpecifier(_) => {
            one(NameParent::ImportBinding)
        }
        AstKind::BindingRestElement(_) | AstKind::AssignmentTargetRest(_) => {
            one(NameParent::RestElement)
        }
        AstKind::Class(class) if class.is_declaration() => one(NameParent::ClassDeclaration),
        AstKind::MethodDefinition(method)
            if method.r#type == MethodDefinitionType::MethodDefinition =>
        {
            one(NameParent::MethodDefinition)
        }
        AstKind::PropertyDefinition(property)
            if property.r#type == PropertyDefinitionType::PropertyDefinition =>
        {
            one(NameParent::PropertyDefinition)
        }
        AstKind::CatchParameter(_) => one(NameParent::CatchClause),
        AstKind::ArrayPattern(_) | AstKind::ArrayAssignmentTarget(_) => {
            one(NameParent::ArrayPattern)
        }
        kind => one(function_place(kind)),
    }
}

/// The place of a name whose ESTree parent is a function, or nothing that the rules list.
fn function_place<'c>(kind: AstKind<'_>) -> NameParent<'c, '_> {
    match kind {
        AstKind::Function(function) if function.r#type == FunctionType::FunctionDeclaration => {
            NameParent::FunctionDeclaration
        }
        AstKind::Function(function) if function.r#type == FunctionType::FunctionExpression => {
            NameParent::FunctionExpression
        }
        AstKind::ArrowFunctionExpression(_) => NameParent::ArrowFunctionExpression,
        _ => NameParent::Other,
    }
}
