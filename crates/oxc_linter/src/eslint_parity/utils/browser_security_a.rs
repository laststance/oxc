//! Helpers that one half of the `browser_security` parity rules shares.
//!
//! The originals walk an ESTree tree. Oxc's tree differs in places, and these helpers close
//! that gap: parentheses are nodes in Oxc, and a member access is three node types.

use std::borrow::Cow;

use cow_utils::CowUtils;
use lazy_regex::{Lazy, Regex, lazy_regex};
use oxc_ast::{AstKind, ast::*};
use oxc_diagnostics::OxcDiagnostic;
use oxc_semantic::{AstNode, Reference};
use oxc_span::{GetSpan, Span};
use oxc_str::{Ident, JSStr};
use oxc_syntax::{
    node::NodeId, number::ToJsString, operator::BinaryOperator, scope::ScopeId, symbol::SymbolId,
    xml_entities::decode_entities,
};
use schemars::JsonSchema;
use serde::Deserialize;
use smallvec::SmallVec;

use crate::{context::LintContext, eslint_parity::source_code::is_whitespace};

/// The text of a JavaScript string. A lone surrogate, which UTF-8 cannot hold, is replaced.
pub fn js_text(value: JSStr<'_>) -> Cow<'_, str> {
    value.as_str().map_or_else(|| Cow::Owned(value.display().to_string()), Cow::Borrowed)
}

/// The value of a string literal as ESTree has it.
///
/// ESLint's parsers decode `&amp;` and its like in a JSX attribute, Oxc keeps them.
/// Rules that read every literal call this in place of [`js_text`].
pub fn literal_value<'a>(
    ctx: &LintContext<'a>,
    node_id: NodeId,
    literal: &'a StringLiteral<'a>,
) -> Cow<'a, str> {
    let value = js_text(literal.value);
    if !matches!(ctx.nodes().parent_kind(node_id), AstKind::JSXAttribute(_)) {
        return value;
    }
    let mut decoded = None;
    decode_entities(&value, &mut decoded, value.len(), ctx.allocator());
    decoded.map_or(value, |decoded| Cow::Owned(js_text(decoded.into_js_str()).into_owned()))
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

    /// Reads any node that ESTree calls a `MemberExpression`.
    pub fn of_kind(kind: AstKind<'a>) -> Option<Self> {
        match kind {
            AstKind::StaticMemberExpression(member) => Some(Self::of_static(member)),
            AstKind::ComputedMemberExpression(member) => Some(Self::of_computed(member)),
            AstKind::PrivateFieldExpression(member) => Some(Self::of_private(member)),
            _ => None,
        }
    }

    /// Reads the outermost part of a `ChainExpression`.
    pub fn of_chain_element(element: &'a ChainElement<'a>) -> Option<Self> {
        match element {
            ChainElement::StaticMemberExpression(member) => Some(Self::of_static(member)),
            ChainElement::ComputedMemberExpression(member) => Some(Self::of_computed(member)),
            ChainElement::PrivateFieldExpression(member) => Some(Self::of_private(member)),
            _ => None,
        }
    }

    pub fn is_computed(&self) -> bool {
        matches!(self.key, MemberKey::Computed(_))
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
}

/// `staticString` of `@interlace/eslint-devkit`: a string literal, or a template without `${}`.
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

/// `objectKeyName` of `@interlace/eslint-devkit`: the name that a property key writes down.
pub fn object_key_name<'a>(key: &'a PropertyKey<'a>) -> Option<Cow<'a, str>> {
    match key {
        PropertyKey::StaticIdentifier(identifier) => Some(Cow::Borrowed(identifier.name.as_str())),
        PropertyKey::StaticStringLiteral(literal) => Some(js_text(literal.value)),
        PropertyKey::StaticNumericLiteral(literal) => {
            Some(Cow::Owned(literal.value.to_js_string()))
        }
        PropertyKey::StaticBigIntLiteral(_) | PropertyKey::PrivateIdentifier(_) => None,
        // The rest are computed keys
        _ => match key.as_expression()?.without_parentheses() {
            Expression::NumericLiteral(literal) => Some(Cow::Owned(literal.value.to_js_string())),
            expression => static_string(expression),
        },
    }
}

/// Whether the expression is this identifier.
pub fn identifier_name<'a>(expression: &'a Expression<'a>) -> Option<&'a str> {
    match expression.without_parentheses() {
        Expression::Identifier(identifier) => Some(identifier.name.as_str()),
        _ => None,
    }
}

/// `resolveGlobalObject` of the plugin: `name`, or `window.name` and its other spellings.
pub fn is_global_object<'a>(expression: &'a Expression<'a>, names: &[&str]) -> bool {
    if let Some(name) = identifier_name(expression) {
        return names.contains(&name);
    }
    Member::of(expression).is_some_and(|member| {
        member.is_named_one_of(names)
            && identifier_name(member.object)
                .is_some_and(|name| matches!(name, "window" | "self" | "globalThis"))
    })
}

/// The node around `node_id`, the way ESTree counts.
///
/// ESTree has no node for parentheses or for a parameter list.
pub fn es_parent<'a, 'c>(ctx: &'c LintContext<'a>, node_id: NodeId) -> &'c AstNode<'a> {
    let nodes = ctx.nodes();
    let mut parent = nodes.parent_node(node_id);
    while matches!(
        parent.kind(),
        AstKind::ParenthesizedExpression(_) | AstKind::FormalParameters(_)
    ) {
        parent = nodes.parent_node(parent.id());
    }
    parent
}

/// The one option of most rules, for those that skip test files unless told otherwise.
#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct SkipTests {
    /// Report nothing in test files.
    pub allow_in_tests: bool,
}

impl Default for SkipTests {
    fn default() -> Self {
        Self { allow_in_tests: true }
    }
}

// ----- Scope analysis, as `scope.variables.find(name)` sees it in ESLint -----

/// A name that ESLint's scope analysis knows.
#[derive(Clone, Copy)]
pub struct Variable<'n> {
    /// `None` for a global that no code declares, and for a function's `arguments`.
    symbol: Option<SymbolId>,
    name: &'n str,
    /// Oxc keeps a block's function and a `var` of the same name in one symbol, ESLint does not.
    /// This picks the declarations: those of this block, or the ones outside any such block.
    block: Option<ScopeId>,
}

/// What ESLint calls `variable.defs[n]`.
#[derive(Clone, Copy)]
pub enum Definition<'a> {
    /// `def.type === "Variable"`
    Variable(&'a VariableDeclarator<'a>),
    /// `def.type === "Parameter"`, with the function that declares it.
    Parameter(NodeId),
    /// `def.type === "FunctionName"`
    Function(&'a Function<'a>),
    /// `def.type === "ImportBinding"`, with the specifier or `import x =`.
    Import(NodeId),
    /// A class, a `catch` parameter or a TypeScript declaration.
    Other,
}

/// What ESLint calls a write reference.
#[derive(Clone, Copy)]
pub struct Write<'a> {
    /// `reference.writeExpr`, which `x++` does not have.
    pub expression: Option<&'a Expression<'a>>,
    /// `reference.init`
    pub is_initializer: bool,
}

/// The scope that `sourceCode.getScope(node)` returns.
pub fn scope_of(ctx: &LintContext<'_>, node_id: NodeId) -> ScopeId {
    ctx.nodes().get_node(node_id).scope_id()
}

/// Looks `name` up from `scope` outwards, and tells which scope has it.
///
/// A global has no scope of its own.
pub fn find_declaring_scope<'n>(
    ctx: &LintContext<'_>,
    scope: ScopeId,
    name: &'n str,
) -> Option<(Variable<'n>, Option<ScopeId>)> {
    let scoping = ctx.scoping();
    let mut passed: SmallVec<ScopeId, 8> = SmallVec::new();
    let mut current = Some(scope);
    while let Some(id) = current {
        passed.push(id);
        if let Some(symbol) = scoping.get_binding(id, Ident::from(name)) {
            let blocks: SmallVec<Option<ScopeId>, 2> = declarations_of(ctx, symbol)
                .map(|declaration| hoisted_from(ctx, declaration, id))
                .collect();
            // A function of a block that the lookup passed, else what is declared here. Oxc
            // also binds a sloppy-mode function of a block outside of it, ESLint does not.
            let block = blocks.iter().flatten().find(|block| passed.contains(block)).copied();
            if block.is_some() || blocks.contains(&None) {
                let variable = Variable { symbol: Some(symbol), name, block };
                return Some((variable, Some(id)));
            }
        }
        let flags = scoping.scope_flags(id);
        if name == "arguments" && flags.is_function() && !flags.is_arrow() {
            return Some((Variable { symbol: None, name, block: None }, Some(id)));
        }
        current = scoping.scope_parent_id(id);
    }
    ctx.is_global_defined(name).then_some((Variable { symbol: None, name, block: None }, None))
}

/// Looks `name` up from `scope` outwards.
pub fn find_variable<'n>(
    ctx: &LintContext<'_>,
    scope: ScopeId,
    name: &'n str,
) -> Option<Variable<'n>> {
    find_declaring_scope(ctx, scope, name).map(|(variable, _)| variable)
}

/// Every node that declares a symbol.
fn declarations_of<'c>(
    ctx: &'c LintContext<'_>,
    symbol: SymbolId,
) -> impl Iterator<Item = NodeId> + 'c {
    let redeclarations = ctx.scoping().symbol_redeclarations(symbol);
    let only = redeclarations.is_empty().then(|| ctx.scoping().symbol_declaration(symbol));
    only.into_iter().chain(redeclarations.iter().map(|redeclaration| redeclaration.declaration))
}

/// The scope that ESLint puts a declaration in, if Oxc bound its name in another one: a
/// function of a block stays in the block, and a `var` belongs to its function or program.
fn hoisted_from(ctx: &LintContext<'_>, declaration: NodeId, bound_in: ScopeId) -> Option<ScopeId> {
    let scoping = ctx.scoping();
    let home = match ctx.nodes().kind(declaration) {
        AstKind::Function(function) if function.is_declaration() => {
            scoping.scope_parent_id(function.scope_id())
        }
        AstKind::VariableDeclarator(_)
            if matches!(
                ctx.nodes().parent_kind(declaration),
                AstKind::VariableDeclaration(list) if list.kind.is_var()
            ) =>
        {
            scoping
                .scope_ancestors(scope_of(ctx, declaration))
                .find(|scope| scoping.scope_flags(*scope).is_var())
        }
        _ => None,
    };
    home.filter(|home| *home != bound_in)
}

/// The variable that a declaration declares, as `getDeclaredVariables` lists it.
pub fn declared_variable<'n>(
    ctx: &LintContext<'_>,
    declaration: NodeId,
    identifier: &'n BindingIdentifier<'_>,
) -> Variable<'n> {
    let symbol = identifier.symbol_id();
    let block = hoisted_from(ctx, declaration, ctx.scoping().symbol_scope_id(symbol));
    Variable { symbol: Some(symbol), name: identifier.name.as_str(), block }
}

/// The variable that an identifier names, looked up from where it stands.
pub fn variable_of<'n>(
    ctx: &LintContext<'_>,
    identifier: &'n IdentifierReference<'_>,
) -> Option<Variable<'n>> {
    find_variable(ctx, scope_of(ctx, identifier.node_id()), identifier.name.as_str())
}

impl Variable<'_> {
    /// The nodes that declare this variable.
    fn declarations(&self, ctx: &LintContext<'_>) -> Vec<NodeId> {
        let Some(symbol) = self.symbol else { return Vec::new() };
        let bound_in = ctx.scoping().symbol_scope_id(symbol);
        declarations_of(ctx, symbol)
            .filter(|declaration| hoisted_from(ctx, *declaration, bound_in) == self.block)
            .collect()
    }

    /// The Oxc symbol, which tells two variables apart. A global has none.
    pub fn symbol(&self) -> Option<SymbolId> {
        self.symbol
    }

    /// The nodes of `variable.references`, without the writes of declarations.
    pub fn reference_nodes(&self, ctx: &LintContext<'_>) -> Vec<NodeId> {
        self.references(ctx).iter().map(|reference| reference.node_id()).collect()
    }

    /// The references that ESLint resolves to this variable.
    fn references<'r>(&self, ctx: &'r LintContext<'_>) -> Vec<&'r Reference> {
        let scoping = ctx.scoping();
        let Some(symbol) = self.symbol else {
            let ids = scoping.root_unresolved_references().get(&Ident::from(self.name));
            return ids
                .map_or(&[][..], |ids| ids.as_slice())
                .iter()
                .map(|id| scoping.get_reference(*id))
                .collect();
        };
        // A block's function is only seen inside its block, though Oxc links outer uses to it
        let bound_in = scoping.symbol_scope_id(symbol);
        let blocks: SmallVec<ScopeId, 2> = declarations_of(ctx, symbol)
            .filter_map(|declaration| hoisted_from(ctx, declaration, bound_in))
            .filter(|block| scoping.scope_is_descendant_of(*block, bound_in))
            .collect();
        scoping
            .get_resolved_reference_ids(symbol)
            .iter()
            .map(|id| scoping.get_reference(*id))
            .filter(|reference| {
                if blocks.is_empty() {
                    return true;
                }
                let scope = scope_of(ctx, reference.node_id());
                let is_inside = |block: ScopeId| {
                    scoping.scope_ancestors(scope).any(|ancestor| ancestor == block)
                };
                match self.block {
                    Some(block) => is_inside(block),
                    None => !blocks.iter().any(|block| is_inside(*block)),
                }
            })
            .collect()
    }

    pub fn definitions<'a>(&self, ctx: &LintContext<'a>) -> Vec<Definition<'a>> {
        self.declarations(ctx).into_iter().map(|node_id| definition_of(ctx, node_id)).collect()
    }

    /// Every write reference, with the ones that declarations and defaults make.
    pub fn writes<'a>(&self, ctx: &LintContext<'a>) -> Vec<Write<'a>> {
        let mut writes = Vec::new();
        for node_id in self.declarations(ctx) {
            declaration_writes(ctx, node_id, self.name, &mut writes);
        }
        for reference in self.references(ctx) {
            if reference.is_write() {
                reference_writes(ctx, reference.node_id(), &mut writes);
            }
        }
        writes
    }
}

fn definition_of<'a>(ctx: &LintContext<'a>, declaration: NodeId) -> Definition<'a> {
    let nodes = ctx.nodes();
    let mut node = nodes.get_node(declaration);
    let mut in_parameters = false;
    loop {
        match node.kind() {
            AstKind::VariableDeclarator(declarator) => return Definition::Variable(declarator),
            AstKind::FormalParameters(_) => in_parameters = true,
            AstKind::Function(_) | AstKind::ArrowFunctionExpression(_) if in_parameters => {
                return Definition::Parameter(node.id());
            }
            AstKind::Function(function) => return Definition::Function(function),
            AstKind::ImportSpecifier(_)
            | AstKind::ImportDefaultSpecifier(_)
            | AstKind::ImportNamespaceSpecifier(_)
            | AstKind::TSImportEqualsDeclaration(_) => return Definition::Import(node.id()),
            AstKind::CatchParameter(_)
            | AstKind::Class(_)
            | AstKind::TSTypeAliasDeclaration(_)
            | AstKind::TSInterfaceDeclaration(_)
            | AstKind::TSEnumDeclaration(_)
            | AstKind::TSEnumMember(_)
            | AstKind::TSNamespaceDeclaration(_)
            | AstKind::TSTypeParameter(_)
            | AstKind::Program(_) => return Definition::Other,
            _ => {}
        }
        node = nodes.parent_node(node.id());
    }
}

/// Collects the defaults that stand between a pattern and the name it binds.
fn pattern_defaults<'a>(
    pattern: &'a BindingPattern<'a>,
    name: &str,
    defaults: &mut Vec<&'a Expression<'a>>,
) -> bool {
    match pattern {
        BindingPattern::BindingIdentifier(identifier) => identifier.name == name,
        BindingPattern::AssignmentPattern(assignment) => {
            let found = pattern_defaults(&assignment.left, name, defaults);
            if found {
                defaults.push(&assignment.right);
            }
            found
        }
        BindingPattern::ObjectPattern(object) => {
            object
                .properties
                .iter()
                .any(|property| pattern_defaults(&property.value, name, defaults))
                || object
                    .rest
                    .as_ref()
                    .is_some_and(|rest| pattern_defaults(&rest.argument, name, defaults))
        }
        BindingPattern::ArrayPattern(array) => {
            array.elements.iter().any(|element| {
                element
                    .as_binding_pattern()
                    .is_some_and(|element| pattern_defaults(element, name, defaults))
            }) || array
                .rest
                .as_ref()
                .is_some_and(|rest| pattern_defaults(&rest.argument, name, defaults))
        }
    }
}

fn declaration_writes<'a>(
    ctx: &LintContext<'a>,
    declaration: NodeId,
    name: &str,
    writes: &mut Vec<Write<'a>>,
) {
    let nodes = ctx.nodes();
    let mut node = nodes.get_node(declaration);
    let mut defaults = Vec::new();
    let mut initializer = None;
    loop {
        match node.kind() {
            AstKind::VariableDeclarator(declarator) => {
                pattern_defaults(&declarator.id, name, &mut defaults);
                initializer = declarator.init.as_ref();
                // `for (const x of y)` writes `y` into `x`
                let declaration = nodes.parent_node(node.id());
                if initializer.is_none() {
                    initializer = match nodes.parent_kind(declaration.id()) {
                        AstKind::ForOfStatement(statement) => Some(&statement.right),
                        AstKind::ForInStatement(statement) => Some(&statement.right),
                        _ => None,
                    };
                }
                break;
            }
            AstKind::FormalParameter(parameter) => {
                pattern_defaults(&parameter.pattern, name, &mut defaults);
                defaults.extend(parameter.initializer.as_deref());
                break;
            }
            AstKind::FormalParameterRest(rest) => {
                pattern_defaults(&rest.rest.argument, name, &mut defaults);
                break;
            }
            AstKind::CatchParameter(parameter) => {
                pattern_defaults(&parameter.pattern, name, &mut defaults);
                break;
            }
            AstKind::Function(_)
            | AstKind::Class(_)
            | AstKind::FormalParameters(_)
            | AstKind::Program(_) => break,
            _ => node = nodes.parent_node(node.id()),
        }
    }
    writes.extend(
        defaults
            .into_iter()
            .chain(initializer)
            .map(|expression| Write { expression: Some(expression), is_initializer: true }),
    );
}

/// The writes that one reference on the left of an assignment or a loop makes.
fn reference_writes<'a>(ctx: &LintContext<'a>, reference: NodeId, writes: &mut Vec<Write<'a>>) {
    let nodes = ctx.nodes();
    let mut current = nodes.get_node(reference);
    let mut push = |expression| writes.push(Write { expression, is_initializer: false });
    loop {
        let parent = nodes.parent_node(current.id());
        let from = current.kind().span();
        match parent.kind() {
            // A default in a destructuring assignment is a write of its own
            AstKind::AssignmentTargetWithDefault(target) => {
                if target.binding.span().contains_inclusive(from) {
                    push(Some(&target.init));
                }
            }
            AstKind::AssignmentTargetPropertyIdentifier(property) => {
                if property.binding.span == from
                    && let Some(init) = &property.init
                {
                    push(Some(init));
                }
            }
            AstKind::AssignmentExpression(assignment) => {
                push(Some(&assignment.right));
                return;
            }
            AstKind::ForOfStatement(statement) => {
                push(Some(&statement.right));
                return;
            }
            AstKind::ForInStatement(statement) => {
                push(Some(&statement.right));
                return;
            }
            AstKind::ArrayAssignmentTarget(_)
            | AstKind::ObjectAssignmentTarget(_)
            | AstKind::AssignmentTargetPropertyProperty(_)
            | AstKind::AssignmentTargetRest(_)
            | AstKind::TSAsExpression(_)
            | AstKind::TSSatisfiesExpression(_)
            | AstKind::TSNonNullExpression(_)
            | AstKind::TSTypeAssertion(_)
            | AstKind::ParenthesizedExpression(_) => {}
            _ => {
                push(None);
                return;
            }
        }
        current = parent;
    }
}

/// `resolveInitializer` of the plugin: what a variable with one declaration and at most one
/// write was declared with.
pub fn resolve_initializer<'a>(
    ctx: &LintContext<'a>,
    identifier: &IdentifierReference<'a>,
) -> Option<&'a Expression<'a>> {
    let variable = variable_of(ctx, identifier)?;
    let definitions = variable.definitions(ctx);
    let [Definition::Variable(declarator)] = definitions.as_slice() else { return None };
    if variable.writes(ctx).len() > 1 {
        return None;
    }
    declarator.init.as_ref().map(Expression::without_parentheses)
}

/// The identifier that the expression is.
pub fn identifier<'a>(expression: &'a Expression<'a>) -> Option<&'a IdentifierReference<'a>> {
    match expression.without_parentheses() {
        Expression::Identifier(identifier) => Some(identifier),
        _ => None,
    }
}

// ----- Test files -----

static TEST_BASENAME: Lazy<Regex> =
    lazy_regex!(r"\.(?:(?:[a-z0-9]+[-_])?(?:test|spec)|fixture|mock|stories|story)\.[cm]?[jt]sx?$");
static TEST_DIRECTORY: Lazy<Regex> = lazy_regex!(
    r"^(?:__tests__|__test__|test|tests|spec|specs|e2e|__mocks__|mocks|fixtures|__fixtures__)$|[-_](?:tests?|specs?)$|^(?i:test(?:[-_]?(?:utils?|helpers?|support|data|doubles?|factories|fixtures?|setup))|testing)$"
);

/// `isTestFilePath` of `@interlace/eslint-devkit`, for the file that is being linted.
pub fn is_test_file(ctx: &LintContext<'_>) -> bool {
    let filename = ctx.file_path().to_string_lossy();
    let slash = filename.rfind(['/', '\\']);
    if TEST_BASENAME.is_match(&filename[slash.map_or(0, |slash| slash + 1)..]) {
        return true;
    }
    let Some(slash) = slash else { return false };
    let directory = &filename[..slash];
    // Folders above the working directory say nothing about the file
    let cwd = std::env::current_dir().unwrap_or_default();
    let cwd = cwd.to_string_lossy();
    let own = directory
        .strip_prefix(cwd.as_ref())
        .filter(|rest| !cwd.is_empty() && (rest.is_empty() || rest.starts_with(['/', '\\'])))
        .unwrap_or(directory);
    own.split(['/', '\\']).any(|segment| TEST_DIRECTORY.is_match(segment))
}

// ----- `utils/dynamic-code-sinks.js` of the plugin -----

/// A call that runs a string as code.
pub struct DynamicCodeSink<'a> {
    pub kind: SinkKind,
    /// `eval`, `Function` or `execScript`. A timer has none.
    pub name: Option<&'static str>,
    pub label: Cow<'static, str>,
    pub code_arguments: &'a [Argument<'a>],
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SinkKind {
    Direct,
    Indirect,
    Timer,
}

const GLOBAL_RECEIVERS: [&str; 4] = ["window", "self", "globalThis", "global"];
const TIMER_NAMES: [&str; 3] = ["setTimeout", "setInterval", "setImmediate"];

fn dynamic_code_name(name: &str) -> Option<&'static str> {
    ["eval", "Function", "execScript"].into_iter().find(|known| *known == name)
}

/// Whether no code declares this name.
fn is_unshadowed_global(ctx: &LintContext<'_>, identifier: &IdentifierReference<'_>) -> bool {
    variable_of(ctx, identifier).is_none_or(|variable| variable.definitions(ctx).is_empty())
}

fn bare_global<'a>(ctx: &LintContext<'a>, expression: &'a Expression<'a>) -> Option<&'static str> {
    let identifier = identifier(expression)?;
    let name = dynamic_code_name(&identifier.name)?;
    is_unshadowed_global(ctx, identifier).then_some(name)
}

/// Whether the expression is `window`, `self`, `globalThis` or `global`, and nothing shadows it.
fn is_global_receiver<'a>(ctx: &LintContext<'a>, expression: &'a Expression<'a>) -> bool {
    identifier(expression).is_some_and(|identifier| {
        GLOBAL_RECEIVERS.contains(&identifier.name.as_str())
            && is_unshadowed_global(ctx, identifier)
    })
}

fn qualified_global<'a>(
    ctx: &LintContext<'a>,
    expression: &'a Expression<'a>,
) -> Option<&'static str> {
    let member = Member::of(expression)?;
    if !is_global_receiver(ctx, member.object) {
        return None;
    }
    match member.key {
        // A computed key counts only as a quoted string, and `window.#eval` counts as `eval`
        MemberKey::Identifier(name) | MemberKey::Private(name) => dynamic_code_name(name),
        MemberKey::Computed(Expression::StringLiteral(key)) => {
            dynamic_code_name(&js_text(key.value))
        }
        MemberKey::Computed(_) => None,
    }
}

/// `x.constructor.constructor` is `Function`.
fn constructor_chain<'a>(expression: &'a Expression<'a>) -> Option<&'static str> {
    let constructor_access = |expression: &'a Expression<'a>| {
        Member::of(expression).filter(|member| member.is_named_one_of(&["constructor"]))
    };
    let outer = constructor_access(expression)?;
    constructor_access(outer.object).map(|_| "Function")
}

fn aliased_global<'a>(
    ctx: &LintContext<'a>,
    expression: &'a Expression<'a>,
) -> Option<&'static str> {
    let init = resolve_initializer(ctx, identifier(expression)?)?;
    bare_global(ctx, init)
        .or_else(|| qualified_global(ctx, init))
        .or_else(|| constructor_chain(init))
}

fn is_provable_string(expression: &Expression<'_>) -> bool {
    match expression.without_parentheses() {
        Expression::StringLiteral(_) | Expression::TemplateLiteral(_) => true,
        Expression::BinaryExpression(binary) => {
            binary.operator == BinaryOperator::Addition
                && (is_provable_string(&binary.left) || is_provable_string(&binary.right))
        }
        _ => false,
    }
}

fn timer_name<'a>(ctx: &LintContext<'a>, callee: &'a Expression<'a>) -> Option<&'static str> {
    let known = |name: &str| TIMER_NAMES.into_iter().find(|known| *known == name);
    if let Some(identifier) = identifier(callee) {
        let name = known(&identifier.name)?;
        return is_unshadowed_global(ctx, identifier).then_some(name);
    }
    let member = Member::of(callee)?;
    if !is_global_receiver(ctx, member.object) {
        return None;
    }
    known(&member.property_name()?)
}

/// Reads a `CallExpression` or `NewExpression` as a sink.
///
/// @param `is_call` - A timer only counts as a call, never with `new`.
pub fn dynamic_code_sink<'a>(
    ctx: &LintContext<'a>,
    callee: &'a Expression<'a>,
    arguments: &'a [Argument<'a>],
    is_call: bool,
) -> Option<DynamicCodeSink<'a>> {
    let sink = |kind, name: &'static str| DynamicCodeSink {
        kind,
        name: Some(name),
        label: Cow::Borrowed(if name == "Function" { "Function constructor" } else { name }),
        code_arguments: arguments,
    };
    if let Some(name) = bare_global(ctx, callee) {
        return Some(sink(SinkKind::Direct, name));
    }
    let sequence = || match callee.without_parentheses() {
        Expression::SequenceExpression(sequence) => bare_global(ctx, sequence.expressions.last()?),
        _ => None,
    };
    if let Some(name) = qualified_global(ctx, callee)
        .or_else(|| constructor_chain(callee))
        .or_else(sequence)
        .or_else(|| aliased_global(ctx, callee))
    {
        return Some(sink(SinkKind::Indirect, name));
    }
    if !is_call {
        return None;
    }
    let timer = timer_name(ctx, callee)?;
    if !arguments.first()?.as_expression().is_some_and(is_provable_string) {
        return None;
    }
    Some(DynamicCodeSink {
        kind: SinkKind::Timer,
        name: None,
        label: Cow::Owned(format!("{timer} with string")),
        code_arguments: &arguments[..1],
    })
}

// ----- Where a value comes from: `utils/payload-source.js` and the devkit's message source -----

/// The kind of object whose messages an event handler reads.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PayloadSource {
    WebSocket,
    Worker,
    FileReader,
    PostMessage,
}

/// What a name was constructed as.
enum Receiver {
    Constructed(PayloadSource),
    /// Declared, but not as one known object.
    Shadowed,
}

/// `createReceiverResolver` of the devkit. `None` means that no code declares the name.
fn resolve_receiver(
    ctx: &LintContext<'_>,
    identifier: &IdentifierReference<'_>,
) -> Option<Receiver> {
    let variable = variable_of(ctx, identifier)?;
    let definitions = variable.definitions(ctx);
    if definitions.is_empty() {
        return None;
    }
    if definitions.len() != 1 || variable.writes(ctx).len() > 1 {
        return Some(Receiver::Shadowed);
    }
    let Definition::Variable(declarator) = definitions[0] else { return Some(Receiver::Shadowed) };
    Some(
        declarator
            .init
            .as_ref()
            .and_then(constructed_source)
            .map_or(Receiver::Shadowed, Receiver::Constructed),
    )
}

/// `new WebSocket(…)` and its like.
fn constructed_source(expression: &Expression<'_>) -> Option<PayloadSource> {
    let Expression::NewExpression(new) = expression.without_parentheses() else { return None };
    let Expression::Identifier(callee) = new.callee.without_parentheses() else { return None };
    match callee.name.as_str() {
        "WebSocket" => Some(PayloadSource::WebSocket),
        "Worker" | "SharedWorker" => Some(PayloadSource::Worker),
        "FileReader" => Some(PayloadSource::FileReader),
        _ => None,
    }
}

fn receiver_source<'a>(
    ctx: &LintContext<'a>,
    receiver: &'a Expression<'a>,
) -> Option<PayloadSource> {
    let Some(identifier) = identifier(receiver) else { return constructed_source(receiver) };
    match resolve_receiver(ctx, identifier) {
        None => {
            matches!(identifier.name.as_str(), "window" | "self" | "globalThis" | "parent" | "top")
                .then_some(PayloadSource::PostMessage)
        }
        Some(Receiver::Shadowed) => None,
        Some(Receiver::Constructed(source)) => Some(source),
    }
}

/// The source of the event handler that a `node` registers, with the handler itself.
fn registered_handler<'a>(
    ctx: &LintContext<'a>,
    kind: AstKind<'a>,
) -> Option<(PayloadSource, &'a Expression<'a>)> {
    let (source, handler) = match kind {
        AstKind::AssignmentExpression(assignment) => {
            let target = Member::of_target(&assignment.left)?;
            let property = target.property_name()?;
            let source = receiver_source(ctx, target.object)?;
            let is_handler = match source {
                PayloadSource::FileReader => matches!(property.as_ref(), "onload" | "onloadend"),
                _ => property == "onmessage",
            };
            if !is_handler {
                return None;
            }
            (source, &assignment.right)
        }
        AstKind::CallExpression(call) => {
            let callee = Member::of(&call.callee)?;
            if !callee.is_named_one_of(&["addEventListener"]) {
                return None;
            }
            let Some(Expression::StringLiteral(event)) = call
                .arguments
                .first()
                .and_then(Argument::as_expression)
                .map(Expression::without_parentheses)
            else {
                return None;
            };
            let source = receiver_source(ctx, callee.object)?;
            let event = js_text(event.value);
            let is_handled = match source {
                PayloadSource::FileReader => matches!(event.as_ref(), "load" | "loadend"),
                _ => event == "message",
            };
            if !is_handled {
                return None;
            }
            (source, call.arguments.get(1)?.as_expression()?)
        }
        _ => return None,
    };
    let handler = handler.without_parentheses();
    has_plain_first_parameter(handler).then_some((source, handler))
}

/// Whether this is a function whose first ESTree parameter is an `Identifier`.
fn has_plain_first_parameter(handler: &Expression<'_>) -> bool {
    let parameters = match handler {
        Expression::ArrowFunctionExpression(arrow) => &arrow.params,
        Expression::FunctionExpression(function) => {
            // TypeScript's `this` is the first parameter in ESTree
            if function.this_param.is_some() {
                return true;
            }
            &function.params
        }
        _ => return false,
    };
    parameters.items.first().is_some_and(|parameter| {
        matches!(parameter.pattern, BindingPattern::BindingIdentifier(_))
            && parameter.initializer.is_none()
            && parameter.accessibility.is_none()
            && !parameter.readonly
            && !parameter.r#override
    })
}

/// `payloadRoot` of the devkit: the identifier that a member chain starts from.
pub fn payload_root<'a>(expression: &'a Expression<'a>) -> Option<&'a IdentifierReference<'a>> {
    let mut current = expression;
    while let Some(member) = Member::of(current) {
        current = member.object;
    }
    identifier(current)
}

/// Tells which handler's message a value reads.
///
/// The rules build it once per file, because it has to know every handler up front.
pub struct PayloadResolver<'a, 'c> {
    ctx: &'c LintContext<'a>,
    /// Handlers, the smallest first, so the innermost one wins.
    handlers: Vec<(PayloadSource, NodeId, Span)>,
}

impl<'a, 'c> PayloadResolver<'a, 'c> {
    pub fn new(ctx: &'c LintContext<'a>) -> Self {
        let mut handlers: Vec<_> = ctx
            .nodes()
            .iter()
            .filter_map(|node| registered_handler(ctx, node.kind()))
            .map(|(source, handler)| (source, handler.node_id(), handler.span()))
            .collect();
        handlers.sort_by_key(|(_, _, span)| span.size());
        Self { ctx, handlers }
    }

    /// The source of the value, or `None` if it is no handler's message.
    pub fn source_of(&self, expression: &'a Expression<'a>) -> Option<PayloadSource> {
        let expression = expression.without_parentheses();
        self.handler_payload(expression)
            .or_else(|| self.reader_result(expression))
            .or_else(|| self.port_payload(expression))
    }

    /// The variable's definitions, if the value starts from a plain name.
    fn root_definitions(&self, expression: &'a Expression<'a>) -> Vec<Definition<'a>> {
        payload_root(expression)
            .and_then(|root| variable_of(self.ctx, root))
            .map_or_else(Vec::new, |variable| variable.definitions(self.ctx))
    }

    fn handler_payload(&self, expression: &'a Expression<'a>) -> Option<PayloadSource> {
        let span = expression.span();
        let mut around =
            self.handlers.iter().filter(|(_, _, handler)| handler.contains_inclusive(span));
        let first = around.next()?;
        let definitions = self.root_definitions(expression);
        std::iter::once(first)
            .chain(around)
            .find(|(_, handler, _)| {
                definitions.iter().any(
                    |definition| matches!(definition, Definition::Parameter(id) if id == handler),
                )
            })
            .map(|(source, _, _)| *source)
    }

    /// `reader.result`, with anything read from it.
    fn reader_result(&self, expression: &'a Expression<'a>) -> Option<PayloadSource> {
        let mut current = Member::of(expression)?;
        while let Some(object) = Member::of(current.object) {
            current = object;
        }
        if !current.is_named_one_of(&["result"]) {
            return None;
        }
        matches!(
            resolve_receiver(self.ctx, identifier(current.object)?),
            Some(Receiver::Constructed(PayloadSource::FileReader))
        )
        .then_some(PayloadSource::FileReader)
    }

    /// The message of a `SharedWorker`'s port.
    fn port_payload(&self, expression: &'a Expression<'a>) -> Option<PayloadSource> {
        self.root_definitions(expression)
            .iter()
            .any(|definition| {
                matches!(definition, Definition::Parameter(function) if self.is_port_handler(*function))
            })
            .then_some(PayloadSource::Worker)
    }

    /// `port.onmessage = fn` or `port.addEventListener("message", fn)` of a worker.
    fn is_port_handler(&self, function: NodeId) -> bool {
        match es_parent(self.ctx, function).kind() {
            AstKind::AssignmentExpression(assignment) => {
                assignment.right.without_parentheses().node_id() == function
                    && Member::of_target(&assignment.left).is_some_and(|target| {
                        target.is_named_one_of(&["onmessage"]) && self.is_worker_port(target.object)
                    })
            }
            AstKind::CallExpression(call) => {
                let argument = |index: usize| {
                    call.arguments
                        .get(index)
                        .and_then(Argument::as_expression)
                        .map(Expression::without_parentheses)
                };
                argument(1).is_some_and(|handler| handler.node_id() == function)
                    && Member::of(&call.callee).is_some_and(|callee| {
                        callee.is_named_one_of(&["addEventListener"])
                            && argument(0)
                                .and_then(static_string)
                                .is_some_and(|name| name == "message")
                            && self.is_worker_port(callee.object)
                    })
            }
            _ => false,
        }
    }

    fn is_worker_port(&self, expression: &'a Expression<'a>) -> bool {
        Member::of(expression).is_some_and(|port| {
            port.is_named_one_of(&["port"])
                && match identifier(port.object) {
                    Some(owner) => matches!(
                        resolve_receiver(self.ctx, owner),
                        Some(Receiver::Constructed(PayloadSource::Worker))
                    ),
                    None => constructed_source(port.object) == Some(PayloadSource::Worker),
                }
        })
    }
}

// ----- `utils/csp-directive.js` of the plugin -----

const CSP_FETCH_DIRECTIVES: [&str; 18] = [
    "child-src",
    "connect-src",
    "default-src",
    "fenced-frame-src",
    "font-src",
    "frame-src",
    "img-src",
    "manifest-src",
    "media-src",
    "object-src",
    "prefetch-src",
    "script-src",
    "script-src-elem",
    "script-src-attr",
    "style-src",
    "style-src-elem",
    "style-src-attr",
    "worker-src",
];
const CSP_OTHER_DIRECTIVES: [&str; 12] = [
    "base-uri",
    "sandbox",
    "form-action",
    "frame-ancestors",
    "navigate-to",
    "report-uri",
    "report-to",
    "require-trusted-types-for",
    "trusted-types",
    "upgrade-insecure-requests",
    "block-all-mixed-content",
    "require-sri-for",
];

/// Whether `name` is `kebab` or its camelCase spelling.
fn is_kebab_or_camel(name: &str, kebab: &str) -> bool {
    if name == kebab {
        return true;
    }
    let mut parts = kebab.split('-');
    let Some(mut rest) = parts.next().and_then(|first| name.strip_prefix(first)) else {
        return false;
    };
    for part in parts {
        let mut letters = part.chars();
        let Some(first) = letters.next() else { return false };
        let Some(after) = rest
            .strip_prefix(first.to_ascii_uppercase())
            .and_then(|after| after.strip_prefix(letters.as_str()))
        else {
            return false;
        };
        rest = after;
    }
    rest.is_empty()
}

/// Whether a lowercase name is a directive that limits what the page may load.
pub fn is_fetch_directive_name(name: &str) -> bool {
    CSP_FETCH_DIRECTIVES
        .iter()
        .any(|kebab| name == *kebab || name == kebab.cow_replace('-', "").as_ref())
}

pub fn is_csp_directive_name(name: &str) -> bool {
    let lower = name.cow_to_lowercase();
    CSP_FETCH_DIRECTIVES
        .iter()
        .chain(&CSP_OTHER_DIRECTIVES)
        .any(|kebab| is_kebab_or_camel(&lower, kebab) || is_kebab_or_camel(name, kebab))
}

/// Splits on `\s+` as JavaScript does.
pub fn split_whitespace(text: &str) -> impl Iterator<Item = &str> {
    text.split(is_whitespace).filter(|token| !token.is_empty())
}

/// `String.prototype.trim` of JavaScript.
pub fn js_trim(text: &str) -> &str {
    text.trim_matches(is_whitespace)
}

/// The CSP keyword that a source stands for, quoted or not.
pub fn csp_source_keyword(source: &str) -> Option<&'static str> {
    let trimmed = js_trim(source).cow_to_lowercase();
    let unquoted =
        trimmed.strip_prefix('\'').and_then(|rest| rest.strip_suffix('\'')).unwrap_or(&trimmed);
    [
        "self",
        "none",
        "unsafe-eval",
        "wasm-unsafe-eval",
        "unsafe-inline",
        "unsafe-hashes",
        "strict-dynamic",
        "report-sample",
        "inline-speculation-rules",
        "unsafe-allow-redirects",
    ]
    .into_iter()
    .find(|keyword| *keyword == unquoted)
}

/// Whether a directive in the policy text lists this keyword.
pub fn policy_grants_keyword(policy: &str, keyword: &str) -> bool {
    policy.split(';').any(|segment| {
        let mut tokens = split_whitespace(segment);
        tokens.next().is_some_and(is_csp_directive_name)
            && tokens.any(|source| csp_source_keyword(source) == Some(keyword))
    })
}

/// Whether a string literal is an item of a CSP source list written as an array.
pub fn is_csp_source_list_element(ctx: &LintContext<'_>, literal: NodeId) -> bool {
    let array = es_parent(ctx, literal);
    if !matches!(array.kind(), AstKind::ArrayExpression(_)) {
        return false;
    }
    match es_parent(ctx, array.id()).kind() {
        // A computed key is none of these variants
        AstKind::ObjectProperty(property) => match &property.key {
            PropertyKey::StaticIdentifier(key) => is_csp_directive_name(&key.name),
            PropertyKey::StaticStringLiteral(key) => is_csp_directive_name(&js_text(key.value)),
            _ => false,
        },
        AstKind::VariableDeclarator(declarator) => {
            let BindingPattern::BindingIdentifier(id) = &declarator.id else { return false };
            let scoping = ctx.scoping();
            scoping.get_resolved_reference_ids(id.symbol_id()).iter().any(|reference| {
                let node_id = scoping.get_reference(*reference).node_id();
                ctx.nodes().kind(node_id).span().start >= declarator.span.end
                    && follows_directive_name(ctx, node_id)
            })
        }
        _ => false,
    }
}

/// Whether a template puts the value right after a directive name.
fn follows_directive_name(ctx: &LintContext<'_>, node_id: NodeId) -> bool {
    let mut current = node_id;
    // The original looks six nodes up
    for _ in 0..6 {
        if matches!(ctx.nodes().kind(current), AstKind::Program(_)) {
            return false;
        }
        let parent = es_parent(ctx, current);
        if let AstKind::TemplateLiteral(template) = parent.kind() {
            let slot = template
                .expressions
                .iter()
                .position(|expression| expression.without_parentheses().node_id() == current);
            let Some(before) = slot.and_then(|slot| template.quasis.get(slot)) else {
                return false;
            };
            return before
                .value
                .raw
                .split(|char| is_whitespace(char) || char == ';')
                .rfind(|token| !token.is_empty())
                .is_some_and(is_csp_directive_name);
        }
        current = parent.id();
    }
    false
}

// ----- `ast/module-binding.js` and `ast/static-expression.js` of the devkit -----

/// Where a name was imported or required from.
pub struct ModuleBinding<'a> {
    /// The specifier without a `node:` prefix.
    pub module: Cow<'a, str>,
    /// The members read from the module, outermost first.
    pub path: Vec<Cow<'a, str>>,
}

/// `resolveModuleBinding` of the devkit.
///
/// @param `scope` - Every name in the chain is looked up from here, as the original does.
pub fn resolve_module_binding<'a>(
    ctx: &LintContext<'a>,
    expression: &'a Expression<'a>,
    scope: ScopeId,
) -> Option<ModuleBinding<'a>> {
    module_binding(ctx, expression, scope, &mut SmallVec::new())
}

fn bare_module(specifier: Cow<'_, str>) -> Cow<'_, str> {
    match specifier {
        Cow::Borrowed(name) => Cow::Borrowed(name.strip_prefix("node:").unwrap_or(name)),
        Cow::Owned(name) => {
            Cow::Owned(name.strip_prefix("node:").map(str::to_string).unwrap_or(name))
        }
    }
}

fn module_binding<'a>(
    ctx: &LintContext<'a>,
    expression: &'a Expression<'a>,
    scope: ScopeId,
    seen: &mut SmallVec<NodeId, 8>,
) -> Option<ModuleBinding<'a>> {
    let expression = expression.without_parentheses();
    if seen.contains(&expression.node_id()) {
        return None;
    }
    seen.push(expression.node_id());
    if let Expression::CallExpression(call) = expression
        && let Some(required) = require_binding(ctx, call, scope)
    {
        return required;
    }
    if let Some(member) = Member::of(expression) {
        let property = member.property_name()?;
        let mut base = module_binding(ctx, member.object, scope, seen)?;
        base.path.push(property);
        return Some(base);
    }
    let name = identifier(expression)?.name.as_str();
    name_binding(ctx, name, scope, seen)
}

/// [`resolve_module_binding`] for a name that stands in a type, not in an expression.
pub fn module_binding_of_name<'a>(
    ctx: &LintContext<'a>,
    name: &str,
    scope: ScopeId,
) -> Option<ModuleBinding<'a>> {
    name_binding(ctx, name, scope, &mut SmallVec::new())
}

/// What `require("x")` gives. `None` if the call is something else, `Some(None)` if the code
/// declares its own `require`.
pub fn require_binding<'a>(
    ctx: &LintContext<'a>,
    call: &'a CallExpression<'a>,
    scope: ScopeId,
) -> Option<Option<ModuleBinding<'a>>> {
    if identifier(&call.callee).is_none_or(|callee| callee.name != "require") {
        return None;
    }
    let Expression::StringLiteral(specifier) =
        call.arguments.first()?.as_expression()?.without_parentheses()
    else {
        return None;
    };
    let declared = find_variable(ctx, scope, "require")
        .is_some_and(|require| !require.definitions(ctx).is_empty());
    Some(
        (!declared).then(|| ModuleBinding {
            module: bare_module(js_text(specifier.value)),
            path: Vec::new(),
        }),
    )
}

fn name_binding<'a>(
    ctx: &LintContext<'a>,
    name: &str,
    scope: ScopeId,
    seen: &mut SmallVec<NodeId, 8>,
) -> Option<ModuleBinding<'a>> {
    let variable = find_variable(ctx, scope, name)?;
    let definitions = variable.definitions(ctx);
    match definitions.first()? {
        Definition::Import(node_id) => import_binding(ctx, *node_id),
        Definition::Variable(declarator) => {
            let init = declarator.init.as_ref()?;
            if definitions.len() != 1
                || variable.writes(ctx).iter().any(|write| !write.is_initializer)
            {
                return None;
            }
            let mut base = module_binding(ctx, init, scope, seen)?;
            base.path.extend(destructured_path(&declarator.id, name)?);
            Some(base)
        }
        _ => None,
    }
}

/// What an `import` binds, from its specifier or `import x = require(…)`.
fn import_binding<'a>(ctx: &LintContext<'a>, node_id: NodeId) -> Option<ModuleBinding<'a>> {
    let kind = ctx.nodes().kind(node_id);
    if let AstKind::TSImportEqualsDeclaration(declaration) = kind {
        let TSModuleReference::ExternalModuleReference(reference) = &declaration.module_reference
        else {
            return None;
        };
        return Some(ModuleBinding {
            module: bare_module(js_text(reference.expression.value)),
            path: Vec::new(),
        });
    }
    let AstKind::ImportDeclaration(declaration) = ctx.nodes().parent_kind(node_id) else {
        return None;
    };
    let path = match kind {
        AstKind::ImportSpecifier(specifier) => vec![match &specifier.imported {
            ModuleExportName::IdentifierName(name) => Cow::Borrowed(name.name.as_str()),
            ModuleExportName::IdentifierReference(name) => Cow::Borrowed(name.name.as_str()),
            ModuleExportName::StringLiteral(name) => js_text(name.value),
        }],
        _ => Vec::new(),
    };
    Some(ModuleBinding { module: bare_module(js_text(declaration.source.value)), path })
}

/// The keys that a destructuring pattern reads before it binds `name`.
fn destructured_path<'a>(pattern: &'a BindingPattern<'a>, name: &str) -> Option<Vec<Cow<'a, str>>> {
    match pattern {
        BindingPattern::BindingIdentifier(identifier) => (identifier.name == name).then(Vec::new),
        BindingPattern::AssignmentPattern(assignment) => destructured_path(&assignment.left, name),
        BindingPattern::ArrayPattern(_) => None,
        BindingPattern::ObjectPattern(object) => {
            for property in &object.properties {
                if let Some(mut inner) = destructured_path(&property.value, name) {
                    inner.insert(0, object_key_name(&property.key)?);
                    return Some(inner);
                }
            }
            // A rest element keeps the path of the object it takes the rest of
            destructured_path(&object.rest.as_ref()?.argument, name)
        }
    }
}

/// `isStaticExpression` of the devkit: whether no runtime data can reach the value.
///
/// @param `scope` - Where names are looked up, the scope of the node in the original.
pub fn is_static_expression<'a>(
    ctx: &LintContext<'a>,
    expression: &'a Expression<'a>,
    scope: ScopeId,
) -> bool {
    evaluate_static(ctx, expression, scope, &mut SmallVec::new())
}

fn evaluate_static<'a>(
    ctx: &LintContext<'a>,
    expression: &'a Expression<'a>,
    scope: ScopeId,
    seen: &mut SmallVec<NodeId, 8>,
) -> bool {
    let expression = expression.without_parentheses();
    let node_id = expression.node_id();
    if seen.contains(&node_id) {
        return false;
    }
    seen.push(node_id);
    let result = match expression {
        Expression::BooleanLiteral(_)
        | Expression::NullLiteral(_)
        | Expression::NumericLiteral(_)
        | Expression::BigIntLiteral(_)
        | Expression::RegExpLiteral(_)
        | Expression::StringLiteral(_) => true,
        Expression::TemplateLiteral(template) => template
            .expressions
            .iter()
            .all(|expression| evaluate_static(ctx, expression, scope, seen)),
        Expression::BinaryExpression(binary) => {
            !matches!(binary.operator, BinaryOperator::In | BinaryOperator::Instanceof)
                && evaluate_static(ctx, &binary.left, scope, seen)
                && evaluate_static(ctx, &binary.right, scope, seen)
        }
        Expression::UnaryExpression(unary) => evaluate_static(ctx, &unary.argument, scope, seen),
        Expression::ConditionalExpression(conditional) => {
            evaluate_static(ctx, &conditional.consequent, scope, seen)
                && evaluate_static(ctx, &conditional.alternate, scope, seen)
        }
        Expression::TSAsExpression(wrapper) => {
            evaluate_static(ctx, &wrapper.expression, scope, seen)
        }
        Expression::TSSatisfiesExpression(wrapper) => {
            evaluate_static(ctx, &wrapper.expression, scope, seen)
        }
        Expression::TSNonNullExpression(wrapper) => {
            evaluate_static(ctx, &wrapper.expression, scope, seen)
        }
        Expression::Identifier(identifier) => {
            is_static_name(ctx, identifier.name.as_str(), scope, seen)
        }
        Expression::StaticMemberExpression(_)
        | Expression::ComputedMemberExpression(_)
        | Expression::PrivateFieldExpression(_) => Member::of(expression).is_some_and(|member| {
            if matches!(member.object, Expression::ImportMeta(_)) {
                return member.is_named_one_of(&["url", "dirname", "filename"]);
            }
            is_path_member(ctx, expression, scope, &["sep", "delimiter"])
        }),
        Expression::CallExpression(call) => {
            let is_require_resolve = Member::of(&call.callee).is_some_and(|callee| {
                identifier(callee.object).is_some_and(|object| object.name == "require")
                    && callee.is_named_one_of(&["resolve"])
            }) && is_undeclared(ctx, scope, "require");
            (is_require_resolve
                || is_path_member(
                    ctx,
                    &call.callee,
                    scope,
                    &[
                        "basename",
                        "dirname",
                        "extname",
                        "join",
                        "normalize",
                        "relative",
                        "resolve",
                        "format",
                        "toNamespacedPath",
                    ],
                ))
                && call.arguments.iter().all(|argument| {
                    argument
                        .as_expression()
                        .is_some_and(|argument| evaluate_static(ctx, argument, scope, seen))
                })
        }
        _ => false,
    };
    seen.pop();
    result
}

fn is_undeclared(ctx: &LintContext<'_>, scope: ScopeId, name: &str) -> bool {
    find_variable(ctx, scope, name).is_none_or(|variable| variable.definitions(ctx).is_empty())
}

/// A name is static if it is `__dirname`, or written once with a static value.
fn is_static_name(
    ctx: &LintContext<'_>,
    name: &str,
    scope: ScopeId,
    seen: &mut SmallVec<NodeId, 8>,
) -> bool {
    if matches!(name, "__dirname" | "__filename") && is_undeclared(ctx, scope, name) {
        return true;
    }
    let Some((variable, Some(declaring))) = find_declaring_scope(ctx, scope, name) else {
        return false;
    };
    if variable.writes(ctx).len() != 1 {
        return false;
    }
    let definitions = variable.definitions(ctx);
    let Some(Definition::Variable(declarator)) = definitions.first() else { return false };
    declarator.init.as_ref().is_some_and(|init| evaluate_static(ctx, init, declaring, seen))
}

fn is_path_member<'a>(
    ctx: &LintContext<'a>,
    expression: &'a Expression<'a>,
    scope: ScopeId,
    members: &[&str],
) -> bool {
    let Some(binding) = resolve_module_binding(ctx, expression, scope) else { return false };
    if !matches!(binding.module.as_ref(), "path" | "path/posix" | "path/win32") {
        return false;
    }
    let mut path = binding.path.as_slice();
    if path.first().is_some_and(|first| matches!(first.as_ref(), "posix" | "win32")) {
        path = &path[1..];
    }
    matches!(path, [member] if members.contains(&member.as_ref()))
}

/// Reports each HTML sink that receives a handler's message.
///
/// The four `no-…-innerhtml` rules of one message source each call it once per file.
///
/// @param `source` - The handler whose messages count.
/// @param `accepts` - An extra condition on the value that reaches the sink.
/// @param `message` - Builds the report text from the name of the sink.
pub fn report_message_sinks<'a>(
    ctx: &LintContext<'a>,
    source: PayloadSource,
    accepts: impl Fn(&'a Expression<'a>) -> bool,
    message: impl Fn(&str) -> String,
) {
    let payloads = PayloadResolver::new(ctx);
    let reaches = |value: &'a Expression<'a>| {
        payloads.source_of(value) == Some(source) && accepts(value.without_parentheses())
    };
    let report = |span: Span, sink: &str| {
        ctx.diagnostic(OxcDiagnostic::warn(message(sink)).with_label(span));
    };
    for node in ctx.nodes().iter() {
        match node.kind() {
            AstKind::AssignmentExpression(assignment) => {
                let Some(target) = Member::of_target(&assignment.left) else { continue };
                let Some(sink) = target.property_name() else { continue };
                if matches!(sink.as_ref(), "innerHTML" | "outerHTML") && reaches(&assignment.right)
                {
                    report(assignment.span, &sink);
                }
            }
            AstKind::CallExpression(call) => {
                let Some(callee) = Member::of(&call.callee) else { continue };
                let Some(sink) = callee.property_name() else { continue };
                if matches!(sink.as_ref(), "insertAdjacentHTML" | "write" | "writeln")
                    && call.arguments.iter().filter_map(Argument::as_expression).any(&reaches)
                {
                    report(call.span, &sink);
                }
            }
            _ => {}
        }
    }
}

// ----- `utils/regexp-anchoring.js` of the plugin -----

/// Whether a pattern is anchored at both ends and leaves no `.` unescaped.
pub fn is_anchored_host_pattern(pattern: &str) -> bool {
    if !pattern.starts_with('^') || !pattern.ends_with('$') || pattern.ends_with("\\$") {
        return false;
    }
    let (mut escaped, mut in_class) = (false, false);
    for char in pattern.chars() {
        match char {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            ']' if in_class => in_class = false,
            _ if in_class => {}
            '[' => in_class = true,
            '.' => return false,
            _ => {}
        }
    }
    true
}

/// `pattern.test(…)` with an anchored pattern, written here or held in a variable.
pub fn is_anchored_regexp_test<'a>(ctx: &LintContext<'a>, call: &'a CallExpression<'a>) -> bool {
    let Expression::StaticMemberExpression(callee) = call.callee.without_parentheses() else {
        return false;
    };
    if callee.property.name != "test" {
        return false;
    }
    let mut object = callee.object.without_parentheses();
    if let Some(name) = identifier(object) {
        let Some(init) = resolve_initializer(ctx, name) else { return false };
        object = init;
    }
    matches!(object, Expression::RegExpLiteral(literal)
        if is_anchored_host_pattern(literal.regex.pattern.text.as_str()))
}

// ----- `utils/loopback-hosts.js` of the plugin -----

static URL_AUTHORITY: Lazy<Regex> = lazy_regex!(r"^([a-zA-Z][a-zA-Z0-9+.-]*:)//([^/?#]*)");

/// The lowercase host of a URL that is written with `//`, without user and port.
fn host_of(value: &str) -> Option<String> {
    let authority = URL_AUTHORITY.captures(value)?.get(2)?.as_str();
    let mut host = &authority[authority.rfind('@').map_or(0, |at| at + 1)..];
    if let Some((before, port)) = host.rsplit_once(':')
        && !port.is_empty()
        && port.bytes().all(|byte| byte.is_ascii_digit())
    {
        host = before;
    }
    Some(host.cow_to_lowercase().into_owned())
}

/// Whether the host stays on the machine, whatever the scheme is.
pub fn is_loopback_host(value: &str) -> bool {
    host_of(value).is_some_and(|host| {
        matches!(host.as_str(), "localhost" | "127.0.0.1" | "0.0.0.0" | "[::1]" | "::1")
    })
}

/// An `http:` or `ws:` URL to this machine.
pub fn is_loopback_url(value: &str) -> bool {
    let is_web = URL_AUTHORITY.captures(value).is_some_and(|captures| {
        let scheme = &captures[1];
        scheme.eq_ignore_ascii_case("http:") || scheme.eq_ignore_ascii_case("ws:")
    });
    is_web && is_loopback_host(value)
}

/// A URL of a domain that is reserved for examples and tests.
pub fn is_reserved_example_url(value: &str) -> bool {
    host_of(value).is_some_and(|host| {
        matches!(host.as_str(), "example.com" | "example.org" | "example.net" | "example.edu")
            || [".example", ".invalid", ".localhost", ".test"].iter().any(|top| host.ends_with(top))
    })
}

/// A URL that sends nothing to another machine.
pub fn is_non_transmitting_url(value: &str) -> bool {
    is_loopback_url(value) || is_reserved_example_url(value)
}

// ----- `utils/protocol-inspection.js` of the plugin -----

/// Whether the text is what code looks for, not what it connects to.
///
/// @param `relational` - Whether `<` and its like count as comparisons too.
pub fn is_protocol_inspection(ctx: &LintContext<'_>, node_id: NodeId, relational: bool) -> bool {
    match es_parent(ctx, node_id).kind() {
        AstKind::CallExpression(call) => {
            let Some(method) = Member::of(&call.callee).and_then(|callee| callee.property_name())
            else {
                return false;
            };
            match method.as_ref() {
                // Only the first argument of `replace` is looked for, the second is written
                "replace" | "replaceAll" => argument_is(&call.arguments, 0, node_id),
                "startsWith" | "endsWith" | "includes" | "indexOf" | "lastIndexOf" | "search"
                | "match" | "matchAll" | "test" | "split" => true,
                _ => false,
            }
        }
        AstKind::BinaryExpression(binary) => {
            binary.operator.is_equality() || (relational && binary.operator.is_compare())
        }
        _ => false,
    }
}

/// Whether `arguments[index]` is this node.
pub fn argument_is(arguments: &[Argument<'_>], index: usize, node_id: NodeId) -> bool {
    arguments
        .get(index)
        .and_then(Argument::as_expression)
        .is_some_and(|argument| argument.without_parentheses().node_id() == node_id)
}

// ----- `utils/transport-ownership.js` of the plugin -----

/// The string that the node is a part of, through templates and `+`.
fn argument_ancestor(ctx: &LintContext<'_>, node_id: NodeId) -> NodeId {
    let mut current = node_id;
    loop {
        let parent = es_parent(ctx, current);
        let joins = match parent.kind() {
            AstKind::TemplateLiteral(_) => true,
            AstKind::BinaryExpression(binary) => binary.operator == BinaryOperator::Addition,
            _ => false,
        };
        if !joins {
            return current;
        }
        current = parent.id();
    }
}

/// The property name, where a template as a key does not count.
fn quoted_property_name<'a>(member: &Member<'a>) -> Option<Cow<'a, str>> {
    match member.key {
        MemberKey::Identifier(name) => Some(Cow::Borrowed(name)),
        MemberKey::Computed(Expression::StringLiteral(key)) => Some(js_text(key.value)),
        _ => None,
    }
}

/// `fetch(…)`, or a request method of `axios`.
pub fn is_request_call<'a>(
    ctx: &LintContext<'a>,
    call: &'a CallExpression<'a>,
    scope: ScopeId,
) -> bool {
    let callee = call.callee.without_parentheses();
    if is_global_object(callee, &["fetch"]) {
        return true;
    }
    let Some(member) = Member::of(callee) else { return false };
    if !quoted_property_name(&member).is_some_and(|name| {
        matches!(name.as_ref(), "get" | "post" | "put" | "delete" | "patch" | "head" | "options")
    }) {
        return false;
    }
    resolve_module_binding(ctx, member.object, scope).is_some_and(|bound| bound.module == "axios")
        || identifier(member.object).is_some_and(|object| object.name == "axios")
}

/// Whether the node is the URL that a request call gets.
pub fn is_request_call_site_url(ctx: &LintContext<'_>, node_id: NodeId) -> bool {
    let argument = argument_ancestor(ctx, node_id);
    let AstKind::CallExpression(call) = es_parent(ctx, argument).kind() else { return false };
    argument_is(&call.arguments, 0, argument) && is_request_call(ctx, call, scope_of(ctx, node_id))
}

pub fn is_websocket_constructor<'a>(callee: &'a Expression<'a>) -> bool {
    is_global_object(callee, &["WebSocket"])
}

/// Whether the node is the URL that `new WebSocket` gets.
pub fn is_websocket_constructor_url(ctx: &LintContext<'_>, node_id: NodeId) -> bool {
    let argument = argument_ancestor(ctx, node_id);
    matches!(es_parent(ctx, argument).kind(), AstKind::NewExpression(new)
        if is_websocket_constructor(&new.callee) && argument_is(&new.arguments, 0, argument))
}

/// Whether the browser loads something from the node's text into the page.
pub fn is_subresource_position(ctx: &LintContext<'_>, node_id: NodeId) -> bool {
    let value = argument_ancestor(ctx, node_id);
    let parent = es_parent(ctx, value);
    match parent.kind() {
        AstKind::JSXAttribute(_) => is_subresource_attribute(ctx, parent.id()),
        AstKind::JSXExpressionContainer(_) => {
            let attribute = es_parent(ctx, parent.id());
            matches!(attribute.kind(), AstKind::JSXAttribute(_))
                && is_subresource_attribute(ctx, attribute.id())
        }
        AstKind::AssignmentExpression(assignment) => {
            assignment.right.without_parentheses().node_id() == value
                && Member::of_target(&assignment.left)
                    .and_then(|target| quoted_property_name(&target))
                    .is_some_and(|name| matches!(name.as_ref(), "src" | "srcset" | "poster"))
        }
        AstKind::CallExpression(call) => {
            let is_argument = || {
                (0..call.arguments.len()).any(|index| argument_is(&call.arguments, index, value))
            };
            if identifier(&call.callee).is_some_and(|callee| callee.name == "importScripts") {
                return is_argument();
            }
            let method = Member::of(&call.callee).and_then(|callee| quoted_property_name(&callee));
            match method.as_deref() {
                Some("importScripts") => is_argument(),
                Some("setAttribute") => {
                    argument_is(&call.arguments, 1, value)
                        && matches!(
                            call.arguments.first().and_then(Argument::as_expression)
                                .map(Expression::without_parentheses),
                            Some(Expression::StringLiteral(name)) if matches!(
                                js_text(name.value).cow_to_lowercase().as_ref(),
                                "src" | "srcset" | "poster"
                            )
                        )
                }
                _ => false,
            }
        }
        _ => false,
    }
}

/// An attribute such as `<img src>` that makes the browser fetch.
fn is_subresource_attribute(ctx: &LintContext<'_>, attribute: NodeId) -> bool {
    let AstKind::JSXAttribute(found) = ctx.nodes().kind(attribute) else { return false };
    let JSXAttributeName::Identifier(attribute_name) = &found.name else { return false };
    let AstKind::JSXOpeningElement(element) = es_parent(ctx, attribute).kind() else {
        return false;
    };
    let JSXElementName::Identifier(tag) = &element.name else { return false };
    let attributes: &[&str] = match tag.name.as_str() {
        "img" | "source" => &["src", "srcSet", "srcset"],
        "image" => &["src", "href", "xlinkHref"],
        "script" | "iframe" | "frame" | "embed" | "audio" | "track" | "input" => &["src"],
        "link" => &["href"],
        "object" => &["data"],
        "video" => &["src", "poster"],
        "form" => &["action"],
        _ => return false,
    };
    attributes.contains(&attribute_name.name.as_str())
        && (tag.name != "link" || has_fetching_rel(ctx, element))
}

/// Whether the first `rel` of a `<link>` is one that loads the `href`.
fn has_fetching_rel<'a>(ctx: &LintContext<'a>, element: &'a JSXOpeningElement<'a>) -> bool {
    let rel = element.attributes.iter().find_map(|item| {
        let JSXAttributeItem::Attribute(attribute) = item else { return None };
        let JSXAttributeName::Identifier(name) = &attribute.name else { return None };
        (name.name == "rel").then_some(&attribute.value)
    });
    let Some(Some(JSXAttributeValue::StringLiteral(value))) = rel else { return false };
    let value = literal_value(ctx, value.node_id(), value);
    split_whitespace(&value.cow_to_lowercase()).any(|token| {
        matches!(
            token,
            "stylesheet"
                | "preload"
                | "modulepreload"
                | "prefetch"
                | "prerender"
                | "icon"
                | "apple-touch-icon"
                | "apple-touch-startup-image"
                | "mask-icon"
                | "manifest"
                | "preconnect"
                | "dns-prefetch"
        )
    })
}

// ----- `utils/namespace-uris.js` of the plugin -----

/// `new URL(value).hostname`, or `None` where that throws.
pub fn url_hostname(value: &str) -> Option<String> {
    url::Url::parse(value).ok().map(|url| url.host_str().unwrap_or_default().to_string())
}

/// A URL that browsers treat as safe to reach over `http:`.
pub fn is_trustworthy_local_url(value: &str) -> bool {
    url_hostname(value).is_some_and(|host| {
        matches!(host.as_str(), "localhost" | "127.0.0.1" | "::1" | "[::1]" | "0.0.0.0")
            || host.ends_with(".localhost")
    })
}

// ----- `rules/no-http-urls/scheme-prefix-table.js` of the plugin -----

static BARE_SCHEME: Lazy<Regex> = lazy_regex!(r"^[a-zA-Z][a-zA-Z0-9+.-]*:$");
static AUTHORITY_PREFIX: Lazy<Regex> =
    lazy_regex!(r"^[a-zA-Z][a-zA-Z0-9+.-]*://(?:|[a-zA-Z0-9-]+\.|[^/@?#]*@)$");

/// Whether the node is one entry of a list of URL prefixes, which code matches against.
pub fn is_in_scheme_prefix_table(ctx: &LintContext<'_>, node_id: NodeId) -> bool {
    let AstKind::ArrayExpression(array) = es_parent(ctx, node_id).kind() else { return false };
    array.elements.len() >= 2
        && array.elements.iter().all(|element| {
            let Some(Expression::StringLiteral(literal)) =
                element.as_expression().map(Expression::without_parentheses)
            else {
                return false;
            };
            let value = js_text(literal.value);
            value.is_empty() || BARE_SCHEME.is_match(&value) || AUTHORITY_PREFIX.is_match(&value)
        })
}

/// The range that ESTree gives a `TemplateElement`, with its backtick, `}` or `${`.
pub fn template_element_span(element: &TemplateElement<'_>) -> Span {
    Span::new(element.span.start - 1, element.span.end + if element.tail { 1 } else { 2 })
}

// ----- Constant tables, which the header rules and `no-clickjacking` read -----

/// `array.elements[String(index.value)]` for a literal index of an array literal.
pub fn element_at<'a>(
    array: &'a ArrayExpression<'a>,
    index: &Expression<'a>,
) -> Option<&'a Expression<'a>> {
    let key = match index {
        Expression::NumericLiteral(number) => number.value.to_js_string(),
        Expression::StringLiteral(text) => js_text(text.value).into_owned(),
        // `values[0n]` reads the first element
        Expression::BigIntLiteral(number) => number.value.as_str().to_string(),
        _ => return None,
    };
    let position: usize = key.parse().ok()?;
    if position.to_string() != key {
        return None;
    }
    array.elements.get(position)?.as_expression().map(Expression::without_parentheses)
}

/// The array literal that the expression stands for, through variables and other tables.
///
/// @param `seen` - Nodes already followed, which stops cycles.
pub fn fold_to_array<'a>(
    ctx: &LintContext<'a>,
    expression: &'a Expression<'a>,
    seen: &mut SmallVec<NodeId, 8>,
) -> Option<&'a ArrayExpression<'a>> {
    let expression = expression.without_parentheses();
    if seen.contains(&expression.node_id()) {
        return None;
    }
    seen.push(expression.node_id());
    match expression {
        Expression::ArrayExpression(array) => Some(array),
        Expression::Identifier(name) => fold_to_array(ctx, resolve_initializer(ctx, name)?, seen),
        _ => fold_to_array(ctx, table_element(ctx, expression, seen)?, seen),
    }
}

/// The element that `table[0]` reads.
pub fn table_element<'a>(
    ctx: &LintContext<'a>,
    expression: &'a Expression<'a>,
    seen: &mut SmallVec<NodeId, 8>,
) -> Option<&'a Expression<'a>> {
    let member = Member::of(expression)?;
    let MemberKey::Computed(index) = member.key else { return None };
    element_at(fold_to_array(ctx, member.object, seen)?, index)
}

// ----- `security/security-utils.js` of the devkit, as far as `createSafetyChecker` needs it -----

/// Whether the devkit's safety checker accepts a node: it has a comment such as `@safe`, or it
/// sits in a call that looks like a database client.
///
/// @param `annotations` - Comment words from the config, besides the usual ones.
pub fn is_input_safe(ctx: &LintContext<'_>, node_id: NodeId, annotations: &[String]) -> bool {
    has_safe_annotation(ctx, node_id, annotations) || is_in_orm_call(ctx, node_id)
}

/// The comments that have no token between them and `start`.
fn comments_before<'a>(ctx: &LintContext<'a>, start: u32) -> impl Iterator<Item = &'a str> {
    let source = ctx.source_text();
    let comments = ctx.semantic().comments();
    let mut index = comments.partition_point(|comment| comment.span.end <= start);
    let mut at = start as usize;
    std::iter::from_fn(move || {
        let comment = comments.get(index.checked_sub(1)?)?;
        if !source[comment.span.end as usize..at].chars().all(is_whitespace) {
            return None;
        }
        index -= 1;
        at = comment.span.start as usize;
        Some(comment.content_span().source_text(source))
    })
}

fn has_safe_annotation(ctx: &LintContext<'_>, node_id: NodeId, annotations: &[String]) -> bool {
    let has_annotation = |comment: &str| {
        let comment = comment.cow_to_lowercase();
        // `@safe` also matches the longer words of the devkit's list
        [
            "@safe",
            "@validated",
            "@sanitized",
            "@trusted",
            "@escaped",
            "@clean",
            "@verified",
            "@timing-safe",
        ]
        .iter()
        .any(|annotation| comment.contains(annotation))
            || annotations
                .iter()
                .any(|annotation| comment.contains(annotation.cow_to_lowercase().as_ref()))
    };
    let mut current = node_id;
    loop {
        let node = ctx.nodes().get_node(current);
        // ESLint's `Program` spans the whole file, so no comment stands before it
        if matches!(node.kind(), AstKind::Program(_)) {
            return false;
        }
        if comments_before(ctx, node.kind().span().start).any(has_annotation) {
            return true;
        }
        if matches!(
            node.kind(),
            AstKind::Function(_)
                | AstKind::ArrowFunctionExpression(_)
                | AstKind::MethodDefinition(_)
        ) {
            return false;
        }
        current = es_parent(ctx, current).id();
    }
}

/// Whether a call around the node is, by its text or name, a database query.
fn is_in_orm_call(ctx: &LintContext<'_>, node_id: NodeId) -> bool {
    let mut current = node_id;
    loop {
        let node = ctx.nodes().get_node(current);
        if let AstKind::CallExpression(call) = node.kind()
            && (has_orm_pattern(ctx.source_range(call.span)) || is_orm_receiver(&call.callee))
        {
            return true;
        }
        if matches!(node.kind(), AstKind::Program(_)) {
            return false;
        }
        current = es_parent(ctx, current).id();
    }
}

fn has_orm_pattern(text: &str) -> bool {
    [
        "prisma.",
        ".findUnique(",
        ".findFirst(",
        ".findMany(",
        ".create(",
        ".createMany(",
        ".update(",
        ".updateMany(",
        ".upsert(",
        ".delete(",
        ".deleteMany(",
        ".aggregate(",
        ".groupBy(",
        ".count(",
        ".createQueryBuilder(",
        ".getRepository(",
        ".find(",
        ".findOne(",
        ".findOneBy(",
        ".save(",
        ".remove(",
        ".softDelete(",
        "Model.findAll",
        "Model.findOne",
        "Model.findByPk",
        "Model.create",
        "Model.update",
        "Model.destroy",
        ".where(",
        ".andWhere(",
        ".orWhere(",
        ".whereIn(",
        ".whereNotIn(",
        ".whereBetween(",
        ".insert(",
        ".returning(",
        ".findById(",
        ".findByIdAndUpdate(",
        ".findByIdAndDelete(",
        ".find({",
        ".findOne({",
        ".updateOne({",
        ".updateMany({",
        ".deleteOne({",
        ".deleteMany({",
    ]
    .iter()
    .any(|pattern| text.contains(pattern))
}

/// Whether the dotted path of the callee starts with `prisma`, `db` and their like.
fn is_orm_receiver<'a>(callee: &'a Expression<'a>) -> bool {
    let Some(member) = Member::of(callee) else { return false };
    let mut parts = Vec::new();
    let mut current = member;
    let root = loop {
        match current.key {
            MemberKey::Identifier(name) => parts.push(name),
            // A computed name counts too
            MemberKey::Computed(key) => parts.extend(identifier(key).map(|key| key.name.as_str())),
            MemberKey::Private(_) => {}
        }
        match Member::of(current.object) {
            Some(object) => current = object,
            None => break current.object,
        }
    };
    parts.extend(identifier(root).map(|root| root.name.as_str()));
    parts.reverse();
    let path = parts.join(".");
    let path = path.cow_to_lowercase();
    ["prisma", "sequelize", "knex", "db", "repository", "model"]
        .iter()
        .any(|orm| path.starts_with(orm))
}

/// The directives of a policy text, each with its lowercase name and its sources.
pub fn parse_policy(text: &str) -> Vec<(String, Vec<&str>)> {
    text.split(';')
        .filter_map(|segment| {
            let mut tokens = split_whitespace(segment);
            let name = tokens.next().filter(|name| is_csp_directive_name(name))?;
            Some((name.cow_to_lowercase().into_owned(), tokens.collect()))
        })
        .collect()
}
