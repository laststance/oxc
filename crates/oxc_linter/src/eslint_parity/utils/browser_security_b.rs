//! Helpers that one half of the `browser_security` parity rules share.
//!
//! The originals walk an ESTree tree and ask `eslint-scope` about names. Oxc differs in places,
//! and these helpers close that gap: parentheses are nodes, a member access is three node types,
//! and a computed object key is told apart from a written one by its variant.

use cow_utils::CowUtils;
use std::{borrow::Cow, path::Path, path::PathBuf, sync::LazyLock};

use lazy_regex::{Regex, RegexBuilder};

use oxc_ast::{AstKind, ast::*};
use oxc_semantic::{NodeId, ScopeId, Semantic, SymbolId};
use oxc_str::JSStr;
use oxc_syntax::{number::ToJsString, operator::BinaryOperator, xml_entities::decode_entity};

/// The text of a JavaScript string. A lone surrogate, which UTF-8 cannot hold, is replaced.
///
/// Every helper here that reads a string literal or a template goes through it.
pub fn js_text(value: JSStr<'_>) -> Cow<'_, str> {
    value.as_str().map_or_else(|| Cow::Owned(value.display().to_string()), Cow::Borrowed)
}

/// `staticString` of `@interlace/eslint-devkit`: a string literal, or a template without `${}`.
///
/// Rules call it wherever the original only trusts text that is written out.
pub fn static_string<'a>(expression: &'a Expression<'a>) -> Option<Cow<'a, str>> {
    match expression.without_parentheses() {
        Expression::StringLiteral(literal) => Some(js_text(literal.value)),
        Expression::TemplateLiteral(template) => static_template(template),
        _ => None,
    }
}

/// The text of a template that has no `${}`.
pub fn static_template<'a>(template: &'a TemplateLiteral<'a>) -> Option<Cow<'a, str>> {
    if !template.expressions.is_empty() {
        return None;
    }
    let value = &template.quasis.first()?.value;
    Some(value.cooked.map_or(Cow::Borrowed(value.raw.as_str()), js_text))
}

/// `objectKeyName` of `@interlace/eslint-devkit`: the name of a key, when it is written out.
///
/// Rules call it for object literals. `[name]` has no written name, `["a"]` and `1` do.
pub fn key_name<'a>(key: &'a PropertyKey<'a>) -> Option<Cow<'a, str>> {
    match key {
        PropertyKey::StaticIdentifier(identifier) => Some(Cow::Borrowed(identifier.name.as_str())),
        PropertyKey::StaticStringLiteral(literal) => Some(js_text(literal.value)),
        PropertyKey::StaticNumericLiteral(literal) => Some(number_text(literal.value)),
        PropertyKey::StaticBigIntLiteral(_) | PropertyKey::PrivateIdentifier(_) => None,
        _ => {
            let expression = key.to_expression().without_parentheses();
            match expression {
                Expression::NumericLiteral(literal) => Some(number_text(literal.value)),
                _ => static_string(expression),
            }
        }
    }
}

/// `String(number)` in JavaScript.
fn number_text<'a>(value: f64) -> Cow<'a, str> {
    if value == 0.0 { Cow::Borrowed("0") } else { Cow::Owned(value.to_js_string()) }
}

/// What stands after the object of a member access.
#[derive(Clone, Copy)]
pub enum MemberKey<'a> {
    /// `object.name`
    Identifier(&'a str),
    /// `object.#name`
    Private(&'a str),
    /// `object[expression]`, without parentheses.
    Computed(&'a Expression<'a>),
}

/// An ESTree `MemberExpression`, whichever Oxc node holds it.
///
/// Rules build one wherever the original checks `node.type === "MemberExpression"`.
#[derive(Clone, Copy)]
pub struct Member<'a> {
    /// The object, without parentheses.
    pub object: &'a Expression<'a>,
    pub key: MemberKey<'a>,
}

impl<'a> Member<'a> {
    fn of_static(member: &'a StaticMemberExpression<'a>) -> Self {
        Self {
            object: member.object.without_parentheses(),
            key: MemberKey::Identifier(member.property.name.as_str()),
        }
    }

    fn of_computed(member: &'a ComputedMemberExpression<'a>) -> Self {
        Self {
            object: member.object.without_parentheses(),
            key: MemberKey::Computed(member.expression.without_parentheses()),
        }
    }

    fn of_private(member: &'a PrivateFieldExpression<'a>) -> Self {
        Self {
            object: member.object.without_parentheses(),
            key: MemberKey::Private(member.field.name.as_str()),
        }
    }

    /// Reads a member access out of an expression. A `ChainExpression` around it is not one.
    pub fn of(expression: &'a Expression<'a>) -> Option<Self> {
        match expression.without_parentheses() {
            Expression::StaticMemberExpression(member) => Some(Self::of_static(member)),
            Expression::ComputedMemberExpression(member) => Some(Self::of_computed(member)),
            Expression::PrivateFieldExpression(member) => Some(Self::of_private(member)),
            _ => None,
        }
    }

    /// Reads a member access on the left of an assignment.
    pub fn of_target(target: &'a AssignmentTarget<'a>) -> Option<Self> {
        match target {
            AssignmentTarget::StaticMemberExpression(member) => Some(Self::of_static(member)),
            AssignmentTarget::ComputedMemberExpression(member) => Some(Self::of_computed(member)),
            AssignmentTarget::PrivateFieldExpression(member) => Some(Self::of_private(member)),
            _ => None,
        }
    }

    /// Reads a member access that an optional chain holds.
    pub fn of_chain(element: &'a ChainElement<'a>) -> Option<Self> {
        match element {
            ChainElement::StaticMemberExpression(member) => Some(Self::of_static(member)),
            ChainElement::ComputedMemberExpression(member) => Some(Self::of_computed(member)),
            ChainElement::PrivateFieldExpression(member) => Some(Self::of_private(member)),
            ChainElement::CallExpression(_) | ChainElement::TSNonNullExpression(_) => None,
        }
    }

    /// `propertyName` of `@interlace/eslint-devkit`: the name, or a key that is a written string.
    pub fn property_name(&self) -> Option<Cow<'a, str>> {
        match self.key {
            MemberKey::Identifier(name) => Some(Cow::Borrowed(name)),
            MemberKey::Private(_) => None,
            MemberKey::Computed(key) => static_string(key),
        }
    }

    /// Whether [`Self::property_name`] is one of `names`.
    pub fn is_named_one_of(&self, names: &[&str]) -> bool {
        self.property_name().is_some_and(|name| names.contains(&name.as_ref()))
    }

    /// `memberName` of the plugin. Unlike [`Self::property_name`] it refuses templates, and
    /// follows `object[name]` to a string when `semantic` is given.
    pub fn member_name(&self, semantic: Option<&Semantic<'a>>) -> Option<Cow<'a, str>> {
        match self.key {
            MemberKey::Identifier(name) => Some(Cow::Borrowed(name)),
            MemberKey::Computed(Expression::StringLiteral(literal)) => Some(js_text(literal.value)),
            MemberKey::Computed(Expression::Identifier(identifier)) => {
                match resolve_initializer(identifier, semantic?)? {
                    Expression::StringLiteral(literal) => Some(js_text(literal.value)),
                    _ => None,
                }
            }
            MemberKey::Private(_) | MemberKey::Computed(_) => None,
        }
    }
}

/// The name of the expression, if it is an identifier.
pub fn identifier_name<'a>(expression: &'a Expression<'a>) -> Option<&'a str> {
    match expression.without_parentheses() {
        Expression::Identifier(identifier) => Some(identifier.name.as_str()),
        _ => None,
    }
}

/// `resolveGlobalObject` of the plugin: `name`, or `window.name` and its other spellings.
///
/// It does not look for a local variable of that name.
pub fn global_object<'a>(expression: &'a Expression<'a>, names: &[&str]) -> Option<Cow<'a, str>> {
    if let Some(name) = identifier_name(expression) {
        return names.contains(&name).then_some(Cow::Borrowed(name));
    }
    let member = Member::of(expression)?;
    let name = member.property_name()?;
    let is_alias = matches!(identifier_name(member.object), Some("window" | "self" | "globalThis"));
    (is_alias && names.contains(&name.as_ref())).then_some(name)
}

/// The variable that `eslint-scope` finds by the identifier's name, from where it stands.
pub fn find_variable(
    identifier: &IdentifierReference<'_>,
    semantic: &Semantic<'_>,
) -> Option<SymbolId> {
    let scope_id = semantic.nodes().get_node(identifier.node_id.get()).scope_id();
    semantic.scoping().find_binding(scope_id, identifier.name)
}

/// How many defaults stand between a pattern and the binding it declares for `symbol_id`.
fn count_defaults(pattern: &BindingPattern<'_>, symbol_id: SymbolId) -> Option<usize> {
    match pattern {
        BindingPattern::BindingIdentifier(identifier) => {
            (identifier.symbol_id.get() == Some(symbol_id)).then_some(0)
        }
        BindingPattern::AssignmentPattern(assignment) => {
            count_defaults(&assignment.left, symbol_id).map(|count| count + 1)
        }
        BindingPattern::ObjectPattern(object) => object
            .properties
            .iter()
            .map(|property| &property.value)
            .chain(object.rest.iter().map(|rest| &rest.argument))
            .find_map(|inner| count_defaults(inner, symbol_id)),
        BindingPattern::ArrayPattern(array) => array
            .elements
            .iter()
            .filter_map(ArrayPatternElement::as_binding_pattern)
            .chain(array.rest.iter().map(|rest| &rest.argument))
            .find_map(|inner| count_defaults(inner, symbol_id)),
    }
}

/// `resolveInitializer` of the plugin: the initializer of a variable that is written only once.
///
/// Rules call it to follow one `const name = …` step. A destructured name gets the initializer
/// of the whole declarator, as in the original.
pub fn resolve_initializer<'a>(
    identifier: &IdentifierReference<'a>,
    semantic: &Semantic<'a>,
) -> Option<&'a Expression<'a>> {
    resolve_declarator(identifier, semantic).map(|(_, init)| init)
}

/// [`resolve_initializer`] with the declarator, for callers that look at its pattern.
pub fn resolve_declarator<'a>(
    identifier: &IdentifierReference<'a>,
    semantic: &Semantic<'a>,
) -> Option<(&'a VariableDeclarator<'a>, &'a Expression<'a>)> {
    declarator_of(find_variable(identifier, semantic)?, semantic)
}

/// The declarator and initializer of a variable that is written only once.
///
/// Also serves a rule that looks up a property name as if it were a variable.
pub fn declarator_of<'a>(
    symbol_id: SymbolId,
    semantic: &Semantic<'a>,
) -> Option<(&'a VariableDeclarator<'a>, &'a Expression<'a>)> {
    let scoping = semantic.scoping();
    if !scoping.symbol_redeclarations(symbol_id).is_empty() {
        return None;
    }
    let declaration = semantic.nodes().kind(scoping.symbol_declaration(symbol_id));
    let AstKind::VariableDeclarator(declarator) = declaration else { return None };
    let init = declarator.init.as_ref()?;
    // The initializer is one write. A default or an assignment is one more.
    if count_defaults(&declarator.id, symbol_id).unwrap_or(0) > 0
        || scoping.get_resolved_references(symbol_id).any(oxc_semantic::Reference::is_write)
    {
        return None;
    }
    Some((declarator, init.without_parentheses()))
}

/// The scope that `eslint-scope` puts a declaration in.
fn scope_of_definition(declaration: NodeId, semantic: &Semantic<'_>) -> ScopeId {
    let node = semantic.nodes().get_node(declaration);
    match node.kind() {
        // The name of a function expression is seen from inside it
        AstKind::Function(function) if function.is_expression() => function.scope_id(),
        AstKind::VariableDeclarator(_)
            if matches!(semantic.nodes().parent_kind(declaration),
                AstKind::VariableDeclaration(declared) if declared.kind.is_var()) =>
        {
            semantic
                .scoping()
                .scope_ancestors(node.scope_id())
                .find(|scope| semantic.scoping().scope_flags(*scope).is_var())
                .unwrap_or_else(|| node.scope_id())
        }
        _ => node.scope_id(),
    }
}

/// The function declared by this name, when `eslint-scope` sees no other definition of it.
///
/// The navigation and function lookups call it where the originals test for `FunctionName`. It
/// does not ask Oxc for the binding: a `var` that repeats a function's name is a `SyntaxError`
/// that both parsers let through, and Oxc then binds the names unlike `eslint-scope`.
pub fn single_function<'a>(
    identifier: &IdentifierReference<'a>,
    semantic: &Semantic<'a>,
) -> Option<&'a Function<'a>> {
    let scoping = semantic.scoping();
    let definitions: Vec<(ScopeId, NodeId)> = scoping
        .symbol_ids()
        .filter(|symbol_id| scoping.symbol_name(*symbol_id) == identifier.name.as_str())
        .flat_map(|symbol_id| {
            let again = scoping.symbol_redeclarations(symbol_id);
            let first = again.is_empty().then(|| scoping.symbol_declaration(symbol_id));
            first.into_iter().chain(again.iter().map(|again| again.declaration))
        })
        .map(|declaration| (scope_of_definition(declaration, semantic), declaration))
        .collect();
    let from = semantic.nodes().get_node(identifier.node_id.get()).scope_id();
    let declaration = scoping.scope_ancestors(from).find_map(|scope| {
        let mut here = definitions.iter().filter(|(defined_in, _)| *defined_in == scope);
        let first = here.next()?.1;
        // Ends the walk at the nearest scope that has the name, with one definition or more
        Some(here.next().is_none().then_some(first))
    })??;
    match semantic.nodes().kind(declaration) {
        AstKind::Function(function) => Some(function),
        _ => None,
    }
}

/// A function that can be called, as `FunctionExpression` or an arrow.
#[derive(Clone, Copy)]
pub enum FunctionNode<'a> {
    Function(&'a Function<'a>),
    Arrow(&'a ArrowFunctionExpression<'a>),
}

/// The function a name stands for: a function declaration, or a variable holding a function.
pub fn resolve_function_node<'a>(
    identifier: &IdentifierReference<'a>,
    semantic: &Semantic<'a>,
) -> Option<FunctionNode<'a>> {
    if let Some(function) = single_function(identifier, semantic) {
        return (function.r#type == FunctionType::FunctionDeclaration)
            .then_some(FunctionNode::Function(function));
    }
    match resolve_initializer(identifier, semantic)? {
        Expression::FunctionExpression(function) => Some(FunctionNode::Function(function)),
        Expression::ArrowFunctionExpression(arrow) => Some(FunctionNode::Arrow(arrow)),
        _ => None,
    }
}

/// Whether the expression is the global `name`, not a local of the same name.
pub fn is_unshadowed_global(
    expression: &Expression<'_>,
    name: &str,
    semantic: &Semantic<'_>,
) -> bool {
    matches!(expression.without_parentheses(), Expression::Identifier(identifier)
        if identifier.name == name && find_variable(identifier, semantic).is_none())
}

/// Where a value comes from: a module, and the names taken from it on the way.
pub struct ModuleBinding<'a> {
    pub module: Cow<'a, str>,
    pub path: Vec<Cow<'a, str>>,
}

/// `resolveModuleBinding` of `@interlace/eslint-devkit`.
///
/// Follows imports, `require`, member accesses and variables that are written once.
pub fn module_binding<'a>(
    expression: &'a Expression<'a>,
    semantic: &Semantic<'a>,
) -> Option<ModuleBinding<'a>> {
    let scope_id = scope_of(expression, semantic)?;
    resolve_module(expression, scope_id, semantic, &mut Vec::new())
}

/// The scope of the identifier that a chain of member accesses or a call starts from.
fn scope_of(expression: &Expression<'_>, semantic: &Semantic<'_>) -> Option<ScopeId> {
    match expression.without_parentheses() {
        Expression::Identifier(identifier) => {
            Some(semantic.nodes().get_node(identifier.node_id.get()).scope_id())
        }
        Expression::CallExpression(call) => scope_of(&call.callee, semantic),
        other => Member::of(other).and_then(|member| scope_of(member.object, semantic)),
    }
}

fn module_name(specifier: Cow<'_, str>) -> Cow<'_, str> {
    match specifier.strip_prefix("node:") {
        Some(bare) => Cow::Owned(bare.to_string()),
        None => specifier,
    }
}

/// The names that a pattern takes on the way to `symbol_id`, outermost first.
fn destructured_path<'a>(
    pattern: &'a BindingPattern<'a>,
    symbol_id: SymbolId,
) -> Option<Vec<Cow<'a, str>>> {
    match pattern {
        BindingPattern::BindingIdentifier(identifier) => {
            (identifier.symbol_id.get() == Some(symbol_id)).then(Vec::new)
        }
        BindingPattern::AssignmentPattern(assignment) => {
            destructured_path(&assignment.left, symbol_id)
        }
        BindingPattern::ObjectPattern(object) => {
            for property in &object.properties {
                if let Some(mut path) = destructured_path(&property.value, symbol_id) {
                    path.insert(0, key_name(&property.key)?);
                    return Some(path);
                }
            }
            object.rest.as_ref().and_then(|rest| destructured_path(&rest.argument, symbol_id))
        }
        BindingPattern::ArrayPattern(_) => None,
    }
}

/// The walk behind [`module_binding`], which keeps one scope for every name it looks up.
///
/// `seen` ends a cycle of variables.
fn resolve_module<'a>(
    expression: &'a Expression<'a>,
    scope_id: ScopeId,
    semantic: &Semantic<'a>,
    seen: &mut Vec<SymbolId>,
) -> Option<ModuleBinding<'a>> {
    let expression = expression.without_parentheses();
    let scoping = semantic.scoping();
    if let Expression::CallExpression(call) = expression
        && identifier_name(&call.callee) == Some("require")
        && let Some(Expression::StringLiteral(specifier)) = call
            .arguments
            .first()
            .and_then(Argument::as_expression)
            .map(Expression::without_parentheses)
    {
        // A local `require` is not Node's
        return scoping.find_binding(scope_id, "require".into()).is_none().then(|| ModuleBinding {
            module: module_name(js_text(specifier.value)),
            path: vec![],
        });
    }
    if let Some(member) = Member::of(expression) {
        let property = member.property_name()?;
        let mut base = resolve_module(member.object, scope_id, semantic, seen)?;
        base.path.push(property);
        return Some(base);
    }
    let Expression::Identifier(identifier) = expression else { return None };
    let symbol_id = scoping.find_binding(scope_id, identifier.name)?;
    if seen.contains(&symbol_id) {
        return None;
    }
    seen.push(symbol_id);
    let declaration_id = scoping.symbol_declaration(symbol_id);
    let declaration = semantic.nodes().kind(declaration_id);
    let import_of = |path| {
        let AstKind::ImportDeclaration(import) = semantic.nodes().parent_kind(declaration_id)
        else {
            return None;
        };
        Some(ModuleBinding { module: module_name(js_text(import.source.value)), path })
    };
    match declaration {
        AstKind::ImportSpecifier(specifier) => {
            let imported = match &specifier.imported {
                ModuleExportName::IdentifierName(name) => Cow::Borrowed(name.name.as_str()),
                ModuleExportName::IdentifierReference(name) => Cow::Borrowed(name.name.as_str()),
                ModuleExportName::StringLiteral(name) => js_text(name.value),
            };
            import_of(vec![imported])
        }
        AstKind::ImportDefaultSpecifier(_) | AstKind::ImportNamespaceSpecifier(_) => {
            import_of(vec![])
        }
        AstKind::TSImportEqualsDeclaration(import) => match &import.module_reference {
            TSModuleReference::ExternalModuleReference(reference) => Some(ModuleBinding {
                module: module_name(js_text(reference.expression.value)),
                path: vec![],
            }),
            _ => None,
        },
        AstKind::VariableDeclarator(declarator) => {
            let init = declarator.init.as_ref()?;
            if !scoping.symbol_redeclarations(symbol_id).is_empty()
                || scoping.get_resolved_references(symbol_id).any(oxc_semantic::Reference::is_write)
            {
                return None;
            }
            // The original looks names in `init` up from where the value is used
            let mut base = resolve_module(init, scope_id, semantic, seen)?;
            base.path.extend(destructured_path(&declarator.id, symbol_id)?);
            Some(base)
        }
        _ => None,
    }
}

/// `isModuleBinding`: whether the value is exactly `path` taken from `module`.
pub fn is_module_binding<'a>(
    expression: &'a Expression<'a>,
    semantic: &Semantic<'a>,
    module: &str,
    path: &[&str],
) -> bool {
    module_binding(expression, semantic)
        .is_some_and(|binding| binding.module == module && binding.path == path)
}

/// [`is_module_binding`] with every name looked up from `scope_id`.
///
/// For originals that keep one scope while they follow a variable to its initializer.
pub fn is_module_binding_from<'a>(
    expression: &'a Expression<'a>,
    scope_id: ScopeId,
    semantic: &Semantic<'a>,
    module: &str,
    path: &[&str],
) -> bool {
    resolve_module(expression, scope_id, semantic, &mut Vec::new())
        .is_some_and(|binding| binding.module == module && binding.path == path)
}

/// The function that declares the variable as a parameter, `def.node` in `eslint-scope`.
pub fn parameter_function(symbol_id: SymbolId, semantic: &Semantic<'_>) -> Option<NodeId> {
    let declaration = semantic.scoping().symbol_declaration(symbol_id);
    let is_parameter = match semantic.nodes().kind(declaration) {
        AstKind::FormalParameter(_) | AstKind::FormalParameterRest(_) => true,
        AstKind::BindingRestElement(_) => {
            matches!(semantic.nodes().parent_kind(declaration), AstKind::FormalParameters(_))
        }
        _ => false,
    };
    if !is_parameter {
        return None;
    }
    semantic
        .nodes()
        .ancestors(declaration)
        .find(|node| {
            matches!(node.kind(), AstKind::Function(_) | AstKind::ArrowFunctionExpression(_))
        })
        .map(oxc_semantic::AstNode::id)
}

/// The parents of a node as an ESTree tree has them, nearest first.
///
/// Rules that walk `node.parent` use it, so a depth limit counts the same steps.
pub fn estree_ancestors<'a, 's>(
    node_id: NodeId,
    semantic: &'s Semantic<'a>,
) -> impl Iterator<Item = AstKind<'a>> + use<'a, 's> {
    semantic.nodes().ancestors(node_id).map(oxc_semantic::AstNode::kind).filter(|kind| match kind {
        AstKind::ParenthesizedExpression(_)
        | AstKind::FormalParameters(_)
        | AstKind::CatchParameter(_) => false,
        // A parameter with a default is an `AssignmentPattern` there
        AstKind::FormalParameter(parameter) => parameter.initializer.is_some(),
        _ => true,
    })
}

/// `resolveStringKey` of the plugin: a string, what a variable holds, or the variable's name.
pub fn resolve_string_key<'a>(
    expression: &'a Expression<'a>,
    semantic: &Semantic<'a>,
) -> Option<Cow<'a, str>> {
    match expression.without_parentheses() {
        Expression::StringLiteral(literal) => Some(js_text(literal.value)),
        Expression::Identifier(identifier) => match resolve_initializer(identifier, semantic) {
            Some(Expression::StringLiteral(literal)) => Some(js_text(literal.value)),
            _ => Some(Cow::Borrowed(identifier.name.as_str())),
        },
        _ => None,
    }
}

/// The raw text of a template, with `separator` where each `${}` stood.
pub fn join_quasis(template: &TemplateLiteral<'_>, separator: &str) -> String {
    let quasis: Vec<&str> = template.quasis.iter().map(|quasi| quasi.value.raw.as_str()).collect();
    quasis.join(separator)
}

/// Marks a part of a cookie string that the code does not spell out.
const OPAQUE: &str = "\0";

/// `staticCookieText` of the plugin: the written parts of a cookie string.
pub fn static_cookie_text<'a>(
    expression: &'a Expression<'a>,
    semantic: &Semantic<'a>,
    follow_binding: bool,
) -> Option<String> {
    match expression.without_parentheses() {
        Expression::StringLiteral(literal) => Some(js_text(literal.value).into_owned()),
        Expression::TemplateLiteral(template) => Some(join_quasis(template, OPAQUE)),
        Expression::BinaryExpression(binary) if binary.operator == BinaryOperator::Addition => {
            let left = static_cookie_text(&binary.left, semantic, follow_binding);
            let right = static_cookie_text(&binary.right, semantic, follow_binding);
            if left.is_none() && right.is_none() {
                return None;
            }
            let part = |text: Option<String>| text.unwrap_or_else(|| OPAQUE.to_string());
            Some(part(left) + &part(right))
        }
        Expression::Identifier(identifier) if follow_binding => {
            static_cookie_text(resolve_initializer(identifier, semantic)?, semantic, false)
        }
        _ => None,
    }
}

/// `cookieNameFrom` of the plugin: the name before the first `=`, if it is written out.
pub fn cookie_name_from(text: &str) -> Option<&str> {
    let equals = text.find('=')?;
    let name = js_trim(&text[..equals]);
    (equals > 0 && !name.contains(OPAQUE)).then_some(name)
}

static COOKIE_EXPIRY: LazyLock<Regex> =
    LazyLock::new(|| js_regex(r";\s*(?:max-age\s*=\s*(?:0|-[0-9]+)|expires\s*=)"));

/// `isCookieDeletion` of the plugin: an empty value with an expiry only removes a cookie.
pub fn is_cookie_deletion(text: &str) -> bool {
    let pair = text.split(';').next().unwrap_or_default();
    pair.find('=').is_some_and(|equals| {
        js_trim(&pair[equals + 1..]).is_empty()
            && COOKIE_EXPIRY.is_match(&text.cow_to_ascii_lowercase())
    })
}

/// Whether the assignment writes `document.cookie`.
pub fn is_document_cookie(member: &Member<'_>) -> bool {
    member.member_name(None).is_some_and(|name| name == "cookie")
        && global_object(member.object, &["document"]).is_some()
}

/// Compiles a pattern copied from the original, with `\s` meaning what it means in JavaScript.
///
/// For the `i` flag, write the pattern in lowercase and match `to_ascii_lowercase` of the text.
///
/// # Panics
/// Panics if the pattern is not valid, which only a typo in a rule can cause.
pub fn js_regex(pattern: &str) -> Regex {
    Regex::new(&pattern.cow_replace(r"\s", JS_SPACE)).unwrap()
}

/// `\s` of a JavaScript regular expression.
const JS_SPACE: &str = r"[\t\n\x0B\x0C\r\x20\xA0\x{1680}\x{2000}-\x{200A}\x{2028}\x{2029}\x{202F}\x{205F}\x{3000}\x{FEFF}]";

/// A user's pattern that matches as `new RegExp(pattern, "i")` does, as far as Rust can.
///
/// The rules with `ignorePatterns` hold these.
#[derive(Debug, Clone)]
pub struct UserRegex(Regex);

impl UserRegex {
    /// Returns `None` for a pattern that Rust cannot compile, such as one with lookaround.
    pub fn new(pattern: &str) -> Option<Self> {
        compile_user_pattern(&without_unicode_folds(pattern)).map(Self)
    }

    pub fn is_match(&self, text: &str) -> bool {
        self.0.is_match(&without_unicode_folds(text))
    }
}

/// Swaps `ſ` and the Kelvin sign for private characters. Unicode case folding pairs them with `s`
/// and `k`, which JavaScript without the `u` flag does not.
fn without_unicode_folds(text: &str) -> Cow<'_, str> {
    if !text.contains(['\u{17F}', '\u{212A}']) {
        return Cow::Borrowed(text);
    }
    let swapped = text.cow_replace('\u{17F}', "\u{E17F}");
    Cow::Owned(swapped.cow_replace('\u{212A}', "\u{E12A}").into_owned())
}

/// `\d`, `\w`, `\s` and `\b` become ASCII or JavaScript's spaces, not Unicode's.
fn compile_user_pattern(pattern: &str) -> Option<Regex> {
    let mut translated = String::with_capacity(pattern.len());
    let mut chars = pattern.chars();
    let mut in_class = false;
    while let Some(char) = chars.next() {
        if char != '\\' {
            // Rust reads these as set operations inside a class, JavaScript as themselves
            if in_class && matches!(char, '[' | '&' | '~') {
                translated.push('\\');
            }
            in_class = char != ']' && (in_class || char == '[');
            translated.push(char);
            continue;
        }
        let Some(escaped) = chars.next() else {
            translated.push(char);
            break;
        };
        let class = match escaped {
            'd' => Cow::Borrowed("[0-9]"),
            'D' => Cow::Borrowed("[^0-9]"),
            'w' => Cow::Borrowed("[0-9A-Za-z_]"),
            'W' => Cow::Borrowed("[^0-9A-Za-z_]"),
            's' => Cow::Borrowed(JS_SPACE),
            'S' => Cow::Owned(JS_SPACE.cow_replace('[', "[^").into_owned()),
            'b' if in_class => Cow::Borrowed(r"\x08"),
            'b' => Cow::Borrowed(r"(?-u:\b)"),
            other => {
                translated.push('\\');
                translated.push(other);
                continue;
            }
        };
        translated.push_str(&class);
    }
    RegexBuilder::new(&translated).case_insensitive(true).build().ok()
}

/// Whether JavaScript counts the character as white space.
pub fn is_js_space(char: char) -> bool {
    matches!(
        char,
        '\t' | '\n' | '\u{B}' | '\u{C}' | '\r' | ' ' | '\u{A0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200A}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202F}'
                | '\u{205F}'
                | '\u{3000}'
                | '\u{FEFF}'
    )
}

/// `String.prototype.trim`.
pub fn js_trim(text: &str) -> &str {
    text.trim_matches(is_js_space)
}

/// `identifierWords` of `@interlace/eslint-devkit`: the lowercase words of a name in any casing.
pub fn identifier_words(name: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut current = String::new();
    let mut chars = name.chars().peekable();
    while let Some(char) = chars.next() {
        if matches!(char, '_' | '-' | '.' | '$') || is_js_space(char) {
            if !current.is_empty() {
                words.push(current.cow_to_lowercase().into_owned());
                current.clear();
            }
            continue;
        }
        if let Some(previous) = current.chars().next_back() {
            let is_boundary = ((previous.is_ascii_lowercase() || previous.is_ascii_digit())
                && char.is_ascii_uppercase())
                || (previous.is_ascii_alphabetic() && char.is_ascii_digit())
                || (previous.is_ascii_digit() && char.is_ascii_alphabetic())
                // The last capital of an acronym starts the next word
                || (previous.is_ascii_uppercase()
                    && char.is_ascii_uppercase()
                    && chars.peek().is_some_and(char::is_ascii_lowercase));
            if is_boundary {
                words.push(current.cow_to_lowercase().into_owned());
                current.clear();
            }
        }
        current.push(char);
    }
    if !current.is_empty() {
        words.push(current.cow_to_lowercase().into_owned());
    }
    words
}

/// `nameHasAnyWord` of `@interlace/eslint-devkit`: whether a term is a run of whole words.
pub fn name_has_any_word<T: AsRef<str>>(name: &str, terms: &[T]) -> bool {
    let words = identifier_words(name);
    terms.iter().any(|term| {
        let needle = identifier_words(term.as_ref());
        !needle.is_empty() && words.windows(needle.len()).any(|window| window == needle)
    })
}

/// Words that name a credential whose holder can act as the user.
pub const BEARER_CREDENTIAL_TERMS: [&str; 9] = [
    "jwt",
    "token",
    "bearer",
    "auth",
    "authorization",
    "session",
    "sid",
    "credential",
    "credentials",
];

/// Words that name a secret that is not a bearer credential.
pub const NON_BEARER_SECRET_TERMS: [&str; 21] = [
    "password",
    "passwd",
    "pwd",
    "passphrase",
    "secret",
    "api key",
    "apikey",
    "private key",
    "secret key",
    "encryption key",
    "signing key",
    "client secret",
    "credit card",
    "card number",
    "cvv",
    "cvc",
    "ssn",
    "social security",
    "seed phrase",
    "mnemonic",
    "recovery code",
];

/// Words that say a value measures something, such as `tokenCount`.
const MEASUREMENT_TERMS: [&str; 15] = [
    "count",
    "length",
    "size",
    "limit",
    "total",
    "index",
    "offset",
    "expiry",
    "expires",
    "expiration",
    "ttl",
    "timeout",
    "version",
    "enabled",
    "visible",
];

/// The words of a storage key in the singular, so `tokens` matches `token`.
fn singular_words(key: &str) -> String {
    let mut normalized = String::with_capacity(key.len());
    for char in key.chars() {
        if !matches!(char, '/' | '?' | '&' | '=' | ':' | '#' | '%' | '+' | '*') {
            normalized.push(char);
        } else if !normalized.ends_with('-') {
            normalized.push('-');
        }
    }
    let words: Vec<String> = identifier_words(&normalized)
        .into_iter()
        .map(|mut word| {
            if word.encode_utf16().count() > 3 && word.ends_with('s') && !word.ends_with("ss") {
                word.pop();
            }
            word
        })
        .collect();
    words.join(" ")
}

/// Whether the key names a measure of something, such as a count, and not the thing itself.
pub fn names_measurement_only(key: &str) -> bool {
    name_has_any_word(&singular_words(key), &MEASUREMENT_TERMS)
}

/// Whether the key names one of `terms` and not only a measure of it.
///
/// Serves both `namesBearerCredential` and `namesNonBearerSecret`, which differ in the terms.
pub fn names_secret<T: AsRef<str>>(key: &str, terms: &[T]) -> bool {
    !names_measurement_only(key) && name_has_any_word(&singular_words(key), terms)
}

const TEST_DIRECTORIES: [&str; 11] = [
    "__tests__",
    "__test__",
    "test",
    "tests",
    "spec",
    "specs",
    "e2e",
    "__mocks__",
    "mocks",
    "fixtures",
    "__fixtures__",
];
static TEST_BASENAME: LazyLock<Regex> = LazyLock::new(|| {
    js_regex(r"\.(?:(?:[a-z0-9]+[-_])?(?:test|spec)|fixture|mock|stories|story)\.[cm]?[jt]sx?$")
});
static TEST_DIRECTORY_SUFFIX: LazyLock<Regex> =
    LazyLock::new(|| js_regex(r"[-_](?:tests?|specs?)$"));
static TEST_SUPPORT_DIRECTORY: LazyLock<Regex> = LazyLock::new(|| {
    js_regex(
        r"^test(?:[-_]?(?:utils?|helpers?|support|data|doubles?|factories|fixtures?|setup))$|^testing$",
    )
});
/// `process.cwd()`, which the original takes off a path before it looks at folder names.
static CURRENT_DIRECTORY: LazyLock<Option<PathBuf>> =
    LazyLock::new(|| std::env::current_dir().ok());

/// `isTestFilePath` of `@interlace/eslint-devkit`.
///
/// Rules with `allowInTests` call it from `should_run`.
pub fn is_test_file(path: &Path) -> bool {
    let filename = path.to_string_lossy();
    let slash = filename.rfind(['/', '\\']);
    if TEST_BASENAME.is_match(&filename[slash.map_or(0, |slash| slash + 1)..]) {
        return true;
    }
    let Some(slash) = slash else { return false };
    let directory = &filename[..slash];
    let own = CURRENT_DIRECTORY
        .as_deref()
        .and_then(Path::to_str)
        .and_then(|cwd| directory.strip_prefix(cwd))
        .filter(|rest| rest.is_empty() || rest.starts_with(['/', '\\']))
        .unwrap_or(directory);
    own.split(['/', '\\']).any(|segment| {
        TEST_DIRECTORIES.contains(&segment)
            || TEST_DIRECTORY_SUFFIX.is_match(segment)
            || TEST_SUPPORT_DIRECTORY.is_match(&segment.cow_to_ascii_lowercase())
    })
}

/// The value of a JSX attribute string. ESTree parsers decode `&amp;` and friends, Oxc does not.
pub fn jsx_text<'a>(literal: &'a StringLiteral<'a>) -> Cow<'a, str> {
    let text = js_text(literal.value);
    if !text.contains('&') {
        return text;
    }
    let mut decoded = String::with_capacity(text.len());
    let mut rest = text.as_ref();
    while let Some(start) = rest.find('&') {
        decoded.push_str(&rest[..start]);
        rest = &rest[start..];
        let entity =
            rest.find(';').and_then(|end| Some((end, decode_entity(&rest[1..end])?.to_char()?)));
        if let Some((end, character)) = entity {
            decoded.push(character);
            rest = &rest[end + 1..];
        } else {
            decoded.push('&');
            rest = &rest[1..];
        }
    }
    decoded.push_str(rest);
    Cow::Owned(decoded)
}

/// What `node.value` is for a string literal in an ESTree tree.
///
/// Rules that listen to `Literal` call it, because only a JSX attribute decodes entities.
pub fn literal_value<'a>(literal: &'a StringLiteral<'a>, semantic: &Semantic<'a>) -> Cow<'a, str> {
    if matches!(semantic.nodes().parent_kind(literal.node_id.get()), AstKind::JSXAttribute(_)) {
        jsx_text(literal)
    } else {
        js_text(literal.value)
    }
}

/// `isAnalyticsTransmission` of the plugin: a call that sends data to an analytics service.
///
/// `extra_methods` count on the `analytics` client only.
pub fn is_analytics_call<T: AsRef<str>>(call: &CallExpression<'_>, extra_methods: &[T]) -> bool {
    if identifier_name(&call.callee) == Some("gtag") {
        return true;
    }
    let Some(callee) = Member::of(&call.callee) else { return false };
    let Some(method) = callee.property_name() else { return false };
    let methods_of = |client: &str| -> Option<&'static [&'static str]> {
        Some(match client {
            "analytics" => &["track", "identify", "page", "screen", "group"],
            "mixpanel" => &["track", "identify", "register"],
            "posthog" => &["capture", "identify", "setPersonProperties"],
            "amplitude" => &["track", "logEvent", "identify"],
            "Sentry" => &["setUser", "setContext"],
            "dataLayer" => &["push"],
            _ => return None,
        })
    };
    // The client is a name, or a property of the global object such as `window.posthog`
    let client = identifier_name(callee.object).map(Cow::Borrowed).or_else(|| {
        let member = Member::of(callee.object)?;
        matches!(identifier_name(member.object), Some("window" | "self" | "globalThis"))
            .then(|| member.property_name())
            .flatten()
    });
    let Some(client) = client else { return false };
    let Some(methods) = methods_of(&client) else { return false };
    methods.contains(&method.as_ref())
        || (client == "analytics" && extra_methods.iter().any(|extra| extra.as_ref() == method))
}
