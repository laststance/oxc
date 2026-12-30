//! Helpers that the ESLint core rules of `rules/eslint/` share.
//!
//! They mirror `eslint/lib/rules/utils/ast-utils.js` and `SourceCode`, for Oxc trees.

use schemars::JsonSchema;
use serde::Deserialize;
use smallvec::SmallVec;

use oxc_ast::{AstKind, ast::*};
use oxc_parser::{Kind, Token};
use oxc_semantic::{AstNode, NodeId};
use oxc_span::{GetSpan, Span};
use oxc_syntax::operator::{BinaryOperator, LogicalOperator};

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        ast_utils::{get_function_name_with_kind, get_static_property_name, static_string_value},
        estree::nodes_at,
        estree_nodes::{identifier_name, is_argument, is_expression, parent},
        scope_manager::ScopeManager,
    },
};

/// An option that is either a number or an object, as the `max-*` rules and `complexity` take.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum NumberOr<T> {
    Number(u64),
    Object(T),
}

impl<T: Default> Default for NumberOr<T> {
    fn default() -> Self {
        Self::Object(T::default())
    }
}

/// The limit that `max` or the older `maximum` of an options object mean.
///
/// The originals read `option.maximum || option.max`, so `{ "maximum": 0 }` alone gives no limit
/// and nothing is reported.
pub fn limit_of(maximum: Option<u64>, max: Option<u64>, default: u64) -> Option<u64> {
    if maximum.is_none() && max.is_none() {
        return Some(default);
    }
    maximum.filter(|maximum| *maximum > 0).or(max)
}

/// `upperCaseFirst` of ESLint's string utilities.
pub fn upper_case_first(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().into_iter().flat_map(char::to_uppercase).chain(chars).collect()
}

/// Name of a function at the start of a message, for example `Async method 'foo'`.
pub fn upper_case_function_name<'a>(node: &AstNode<'a>, ctx: &LintContext<'a>) -> String {
    upper_case_first(&get_function_name_with_kind(node, ctx))
}

/// Where a rule points at a function, `astUtils.getFunctionHeadLoc`.
///
/// It is the `=>` of an arrow function, and else the text from the start of the function or of its
/// property up to the `(` of the parameters.
///
/// @param `node` - A function, an arrow function, a `TSFunctionType` or a `TSMethodSignature`.
pub fn function_head_span<'a>(node: &AstNode<'a>, ctx: &LintContext<'a>) -> Span {
    let source_code = ctx.source_code();
    let span = node.span();
    let around = parent(node.id(), ctx);
    let property_start = matches!(
        around.kind(),
        AstKind::MethodDefinition(_)
            | AstKind::PropertyDefinition(_)
            | AstKind::AccessorProperty(_)
            | AstKind::ObjectProperty(_)
            | AstKind::ObjectMethodProperty(_)
            | AstKind::BindingProperty(_)
            | AstKind::AssignmentTargetPropertyProperty(_)
    )
    .then(|| around.span().start);

    let arrow_before =
        |offset: u32| source_code.token_before_of(offset, Kind::Arrow).map_or(span, Token::span);
    let paren_after = |offset: u32| {
        source_code.token_after_of(offset, Kind::LParen).map_or(span.end, Token::start)
    };
    let paren = match node.kind() {
        AstKind::ArrowFunctionExpression(arrow) if arrow.params.parameters_count() == 1 => {
            // The only parameter needs no parentheses
            let first = arrow.params.items.first().map(GetSpan::span);
            let first = first.or_else(|| arrow.params.rest.as_ref().map(|rest| rest.span));
            let start = first.map_or(arrow.params.span.start, |first| first.start);
            source_code
                .token_before(start)
                .filter(|token| token.kind() == Kind::LParen)
                .map_or(start, Token::start)
        }
        AstKind::ArrowFunctionExpression(arrow) => {
            paren_after(arrow.type_parameters.as_ref().map_or(span.start, |types| types.span.end))
        }
        AstKind::Function(function) => paren_after(
            function
                .type_parameters
                .as_ref()
                .map(|types| types.span.end)
                .or_else(|| function.id.as_ref().map(|id| id.span.end))
                .unwrap_or(span.start),
        ),
        // The first `(`, which a computed key can hold
        AstKind::TSMethodSignature(signature) => paren_after(
            signature.type_parameters.as_ref().map_or(span.start, |types| types.span.end),
        ),
        _ => span.start,
    };
    match (property_start, node.kind()) {
        (Some(start), _) => Span::new(start.min(paren), paren),
        (None, AstKind::ArrowFunctionExpression(arrow)) => arrow_before(arrow.body.span().start),
        (None, AstKind::TSFunctionType(function)) => {
            arrow_before(function.return_type.type_annotation.span().start)
        }
        (None, _) => Span::new(span.start, paren),
    }
}

/// Whether an identifier reads a global that the code does not declare.
///
/// Rules call it where the original calls `sourceCode.isGlobalReference(node)`.
///
/// @param `node` - The `IdentifierReference`.
pub fn is_global_reference(scopes: &ScopeManager, name: &str, node: NodeId) -> bool {
    scopes.variable_in(ScopeManager::GLOBAL, name).is_some_and(|variable| {
        let variable = &scopes.variables[variable];
        variable.defs.is_empty()
            && variable
                .references
                .iter()
                .any(|reference| scopes.references[*reference].identifier.node == node)
    })
}

/// The member expression that a node is, also inside of parentheses or an optional chain.
///
/// Rules call it where the original calls `astUtils.skipChainExpression` before it looks for a
/// `MemberExpression`.
pub fn skip_chain_to_member<'e, 'a>(
    expression: &'e Expression<'a>,
) -> Option<&'e MemberExpression<'a>> {
    match expression.without_parentheses() {
        Expression::ChainExpression(chain) => chain.expression.as_member_expression(),
        expression => expression.as_member_expression(),
    }
}

/// Name of the property that a member expression reads, `astUtils.getStaticPropertyName`.
///
/// `None` if only running the code can tell, and for `a.#b`.
pub fn static_member_name(member: &MemberExpression) -> Option<String> {
    match member {
        MemberExpression::ComputedMemberExpression(member) => {
            static_string_value(&member.expression)
        }
        MemberExpression::StaticMemberExpression(member) => Some(member.property.name.to_string()),
        MemberExpression::PrivateFieldExpression(_) => None,
    }
}

/// Whether a statement starts where the node starts, `astUtils.isStartOfExpressionStatement`.
///
/// Fixes call it before they put a parenthesis in front of a node.
pub fn is_start_of_expression_statement(node: &AstNode, ctx: &LintContext) -> bool {
    let start = node.span().start;
    ctx.nodes()
        .ancestors(node.id())
        .take_while(|ancestor| ancestor.span().start == start)
        .any(|ancestor| matches!(ancestor.kind(), AstKind::ExpressionStatement(_)))
}

/// Whether a `;` has to come before a `(` or `[` that a fix puts in front of the node,
/// `astUtils.needsPrecedingSemicolon`.
///
/// Without it the line before would go on.
pub fn needs_preceding_semicolon(span: Span, ctx: &LintContext) -> bool {
    let source_code = ctx.source_code();
    let Some(token) = source_code.token_before(span.start) else { return false };
    let text = source_code.value(token);
    if matches!(text, ":" | ";" | "{" | "=>" | "++" | "--") {
        return false;
    }
    let Some(previous) = nodes_at(ctx, &[token.start()])[0] else { return true };
    let around = parent(previous.id(), ctx);
    let key = match around.kind() {
        AstKind::PropertyDefinition(property) => Some(property.key.span()),
        AstKind::AccessorProperty(property) => Some(property.key.span()),
        _ => None,
    };
    // Class fields without a value end by themselves
    if key == Some(previous.span())
        || (text == "]"
            && matches!(
                previous.kind(),
                AstKind::PropertyDefinition(_) | AstKind::AccessorProperty(_)
            ))
    {
        return false;
    }
    if matches!(previous.kind(), AstKind::Function(function) if function.body.is_none())
        || matches!(around.kind(), AstKind::TSImportEqualsDeclaration(_))
        || matches!(parent(around.id(), ctx).kind(), AstKind::TSImportEqualsDeclaration(_))
        || is_in_type(previous, ctx)
    {
        return false;
    }
    match text {
        ")" => !matches!(
            previous.kind(),
            AstKind::DoWhileStatement(_)
                | AstKind::ForInStatement(_)
                | AstKind::ForOfStatement(_)
                | AstKind::ForStatement(_)
                | AstKind::IfStatement(_)
                | AstKind::WhileStatement(_)
                | AstKind::WithStatement(_)
        ),
        "}" => match previous.kind() {
            // Only the body of a `function` expression that is not a method of a class
            AstKind::FunctionBody(_) => {
                matches!(around.kind(), AstKind::Function(function) if function.is_expression())
                    && !matches!(parent(around.id(), ctx).kind(), AstKind::MethodDefinition(_))
            }
            AstKind::ClassBody(_) => {
                matches!(around.kind(), AstKind::Class(class) if class.is_expression())
            }
            AstKind::ObjectExpression(_) => true,
            _ => false,
        },
        _ if is_identifier_or_keyword(token, text) => {
            if matches!(around.kind(), AstKind::VariableDeclarator(declarator) if declarator.init.is_none())
                || matches!(
                    around.kind(),
                    AstKind::BreakStatement(_) | AstKind::ContinueStatement(_)
                )
            {
                return false;
            }
            // A keyword that ends its own statement, such as `return`
            !matches!(
                (text, previous.kind()),
                ("break", AstKind::BreakStatement(_))
                    | ("continue", AstKind::ContinueStatement(_))
                    | ("debugger", AstKind::DebuggerStatement(_))
                    | ("do", AstKind::DoWhileStatement(_))
                    | ("else", AstKind::IfStatement(_))
                    | ("return", AstKind::ReturnStatement(_))
                    | ("yield", AstKind::YieldExpression(_))
            )
        }
        _ if token.kind() == Kind::Str => !matches!(
            around.kind(),
            AstKind::ExportAllDeclaration(_)
                | AstKind::ExportDeclaration(_)
                | AstKind::ExportNamedDeclaration(_)
                | AstKind::ExportFromDeclaration(_)
                | AstKind::ImportDeclaration(_)
        ),
        _ => true,
    }
}

/// Whether espree would call the token an `Identifier` or a `Keyword`.
fn is_identifier_or_keyword(token: &Token, text: &str) -> bool {
    !matches!(text, "true" | "false" | "null")
        && token.kind() != Kind::PrivateIdentifier
        && text
            .starts_with(|first: char| first.is_alphabetic() || matches!(first, '_' | '$' | '\\'))
}

/// Whether the node is a TypeScript type, or part of one.
fn is_in_type(node: &AstNode, ctx: &LintContext) -> bool {
    if matches!(
        node.kind(),
        AstKind::TSAsExpression(_)
            | AstKind::TSSatisfiesExpression(_)
            | AstKind::TSTypeAliasDeclaration(_)
            | AstKind::TSTypeAnnotation(_)
    ) {
        return true;
    }
    let mut child = node.span();
    ctx.nodes().ancestors(node.id()).any(|around| {
        // Only the type of these nodes, not their value
        let annotation = match around.kind() {
            AstKind::TSAsExpression(it) => Some(it.type_annotation.span()),
            AstKind::TSSatisfiesExpression(it) => Some(it.type_annotation.span()),
            AstKind::TSTypeAliasDeclaration(it) => Some(it.type_annotation.span()),
            AstKind::TSTypeAnnotation(it) => Some(it.type_annotation.span()),
            _ => None,
        };
        let is_type = annotation == Some(child);
        child = around.span();
        is_type
    })
}

/// What two accessors have to share to be a pair: a static name, or else the tokens of the key.
#[derive(PartialEq, Eq)]
pub enum AccessorKey<'a> {
    Name(String),
    Tokens(Vec<(Kind, &'a str)>),
}

/// The key of a getter or setter, as `accessor-pairs` and `grouped-accessor-pairs` compare it.
pub fn accessor_key<'a>(key: &PropertyKey<'a>, ctx: &LintContext<'a>) -> AccessorKey<'a> {
    if let Some(name) = get_static_property_name(key) {
        return AccessorKey::Name(name);
    }
    let span =
        key.as_expression().map_or_else(|| key.span(), |key| key.without_parentheses().span());
    AccessorKey::Tokens(
        ctx.source_code()
            .tokens_in(span)
            .iter()
            .map(|token| (token.kind(), ctx.source_range(token.span())))
            .collect(),
    )
}

/// `getFunctionNameWithKind` of a function, or of a method signature in a type.
pub fn accessor_name<'a>(node: &AstNode<'a>, ctx: &LintContext<'a>) -> String {
    let AstKind::TSMethodSignature(signature) = node.kind() else {
        return get_function_name_with_kind(node, ctx);
    };
    let kind = match signature.kind {
        TSMethodSignatureKind::Get => "getter",
        TSMethodSignatureKind::Set => "setter",
        TSMethodSignatureKind::Method => "method",
    };
    // The original prints `null` for a key that it cannot name
    let name = get_static_property_name(&signature.key).unwrap_or_else(|| "null".to_string());
    format!("{kind} '{name}'")
}

/// Whether the call passes `node` as argument `index` of a method of a built-in object.
fn is_argument_of<'a>(
    node: NodeId,
    call: &CallExpression<'a>,
    object: &str,
    method: &str,
    index: usize,
    ctx: &LintContext<'a>,
) -> bool {
    if !call.arguments.get(index).is_some_and(|argument| is_argument(argument, node)) {
        return false;
    }
    let Some(member) = skip_chain_to_member(&call.callee) else { return false };
    let Expression::Identifier(id) = member.object().without_parentheses() else { return false };
    id.name == object
        && static_member_name(member).is_some_and(|name| name == method)
        && is_global_reference(ctx.scope_manager(), object, id.node_id())
}

/// Whether the object describes a property, `astUtils.isPropertyDescriptor`.
///
/// `accessor-pairs` and `getter-return` call it for objects with `get` or `set` keys.
pub fn is_property_descriptor<'a>(node: &AstNode<'a>, ctx: &LintContext<'a>) -> bool {
    let around = parent(node.id(), ctx);
    match around.kind() {
        AstKind::CallExpression(call) => {
            is_argument_of(node.id(), call, "Object", "defineProperty", 2, ctx)
                || is_argument_of(node.id(), call, "Reflect", "defineProperty", 2, ctx)
        }
        // One descriptor of `Object.create` or `Object.defineProperties`
        AstKind::ObjectProperty(property) if is_expression(&property.value, node.id()) => {
            let object = parent(around.id(), ctx);
            let AstKind::CallExpression(call) = parent(object.id(), ctx).kind() else {
                return false;
            };
            is_argument_of(object.id(), call, "Object", "create", 1, ctx)
                || is_argument_of(object.id(), call, "Object", "defineProperties", 1, ctx)
        }
        _ => false,
    }
}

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
        AstKind::BindingIdentifier(id) => {
            let end = match ctx.nodes().parent_kind(node.id()) {
                AstKind::VariableDeclarator(declarator) => {
                    declarator.type_annotation.as_ref().map(|annotation| annotation.span.end)
                }
                AstKind::CatchParameter(parameter) => {
                    parameter.type_annotation.as_ref().map(|annotation| annotation.span.end)
                }
                AstKind::FormalParameter(parameter) => parameter
                    .type_annotation
                    .as_ref()
                    .map(|annotation| annotation.span.end)
                    .or_else(|| parameter.optional.then_some(parameter.span.end)),
                _ => None,
            };
            let span = Span::new(id.span.start, end.unwrap_or(id.span.end));
            [public(id.name.as_str(), span), None]
        }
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
    let is_computed = !matches!(
        key,
        PropertyKey::StaticIdentifier(_)
            | PropertyKey::StaticStringLiteral(_)
            | PropertyKey::StaticNumericLiteral(_)
            | PropertyKey::StaticBigIntLiteral(_)
    );
    let object = parent(property.id(), ctx);
    if is_computed || !matches!(object.kind(), AstKind::ObjectExpression(_)) {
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

/// Whether the key is in brackets, which ESTree marks with `computed`.
fn is_computed_key(key: &PropertyKey) -> bool {
    !matches!(
        key,
        PropertyKey::StaticIdentifier(_)
            | PropertyKey::StaticStringLiteral(_)
            | PropertyKey::StaticNumericLiteral(_)
            | PropertyKey::StaticBigIntLiteral(_)
            | PropertyKey::PrivateIdentifier(_)
    )
}

/// The name of a key that is an identifier, which the originals read as `key.name`.
fn key_identifier_name<'a>(key: &PropertyKey<'a>) -> Option<&'a str> {
    match key {
        PropertyKey::StaticIdentifier(id) => Some(id.name.as_str()),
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
                is_key: key_span(&property.name) == span && !is_reference,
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

/// How tightly an ESTree node binds, `astUtils.getPrecedence`. `-1` for TypeScript nodes.
///
/// Fixes compare it to decide whether they need parentheses.
pub fn precedence_of(kind: AstKind) -> i8 {
    match kind {
        AstKind::SequenceExpression(_) => 0,
        AstKind::AssignmentExpression(_)
        | AstKind::ArrowFunctionExpression(_)
        | AstKind::YieldExpression(_) => 1,
        AstKind::ConditionalExpression(_) => 3,
        AstKind::LogicalExpression(logical) => match logical.operator {
            LogicalOperator::And => 5,
            LogicalOperator::Or | LogicalOperator::Coalesce => 4,
        },
        AstKind::BinaryExpression(binary) => match binary.operator {
            BinaryOperator::BitwiseOR => 6,
            BinaryOperator::BitwiseXOR => 7,
            BinaryOperator::BitwiseAnd => 8,
            BinaryOperator::Equality
            | BinaryOperator::Inequality
            | BinaryOperator::StrictEquality
            | BinaryOperator::StrictInequality => 9,
            BinaryOperator::LessThan
            | BinaryOperator::LessEqualThan
            | BinaryOperator::GreaterThan
            | BinaryOperator::GreaterEqualThan
            | BinaryOperator::In
            | BinaryOperator::Instanceof => 10,
            BinaryOperator::ShiftLeft
            | BinaryOperator::ShiftRight
            | BinaryOperator::ShiftRightZeroFill => 11,
            BinaryOperator::Addition | BinaryOperator::Subtraction => 12,
            BinaryOperator::Multiplication
            | BinaryOperator::Division
            | BinaryOperator::Remainder => 13,
            BinaryOperator::Exponential => 15,
        },
        // `#a in b` is a `BinaryExpression` in ESTree
        AstKind::PrivateInExpression(_) => 10,
        AstKind::UnaryExpression(_) | AstKind::AwaitExpression(_) => 16,
        AstKind::UpdateExpression(_) => 17,
        AstKind::CallExpression(_) | AstKind::ChainExpression(_) | AstKind::ImportExpression(_) => {
            18
        }
        AstKind::NewExpression(_) => 19,
        AstKind::TSAsExpression(_)
        | AstKind::TSSatisfiesExpression(_)
        | AstKind::TSNonNullExpression(_)
        | AstKind::TSTypeAssertion(_)
        | AstKind::TSInstantiationExpression(_)
        | AstKind::TSEnumMember(_)
        | AstKind::TSExportAssignment(_)
        | AstKind::Decorator(_) => -1,
        _ => 20,
    }
}
