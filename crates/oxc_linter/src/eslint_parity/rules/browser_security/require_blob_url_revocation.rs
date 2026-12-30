use rustc_hash::{FxHashMap, FxHashSet};
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{
        Argument, AssignmentExpression, AssignmentTarget, BindingPattern, CallExpression,
        Expression, IdentifierReference, ModuleExportName,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::{NodeId, SymbolId};
use oxc_span::{GetSpan, Span};

use crate::{
    context::{ContextHost, LintContext},
    eslint_parity::utils::browser_security_b::{
        Member, MemberKey, declarator_of, estree_ancestors, find_variable, global_object,
        identifier_name, is_test_file, parameter_function,
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct RequireBlobUrlRevocation(Box<Config>);

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct Config {
    /// Skips test files.
    allow_in_tests: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self { allow_in_tests: true }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires every URL from `URL.createObjectURL` to reach `URL.revokeObjectURL`.
    ///
    /// ### Why is this bad?
    ///
    /// The browser keeps the data in memory until the URL is revoked.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// const url = URL.createObjectURL(blob);
    /// image.src = url;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const url = URL.createObjectURL(blob);
    /// image.onload = () => URL.revokeObjectURL(url);
    /// image.src = url;
    /// ```
    RequireBlobUrlRevocation,
    browser_security,
    correctness,
    config = Config,
    version = "1.100.0",
    short_description = "Require revoking Blob URLs.",
);

/// What holds a URL, or the collection it was put in.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Key {
    Variable(SymbolId),
    /// An undeclared name, a member path, or a collection.
    Text(String),
}

/// `this.a.#b`: the path of a name or member access, if every step is written out.
fn path_key(expression: &Expression<'_>) -> Option<String> {
    match expression.without_parentheses() {
        Expression::Identifier(identifier) => Some(identifier.name.to_string()),
        Expression::ThisExpression(_) => Some("this".to_string()),
        expression => member_path_key(&Member::of(expression)?),
    }
}

fn member_path_key(member: &Member<'_>) -> Option<String> {
    let segment = match member.key {
        MemberKey::Private(name) => format!("#{name}"),
        _ => member.property_name()?.into_owned(),
    };
    Some(format!("{}.{segment}", path_key(member.object)?))
}

/// The key of everything put into a collection.
fn collection_key(expression: &Expression<'_>) -> Option<Key> {
    path_key(expression).map(|path| Key::Text(format!("[]{path}")))
}

/// The variable a name stands for, or the name when nothing declares it.
fn owner_of(identifier: &IdentifierReference<'_>, ctx: &LintContext<'_>) -> Key {
    find_variable(identifier, ctx.semantic())
        .map_or_else(|| Key::Text(identifier.name.to_string()), Key::Variable)
}

fn key_of(expression: &Expression<'_>, ctx: &LintContext<'_>) -> Option<Key> {
    match expression.without_parentheses() {
        Expression::Identifier(identifier) => Some(owner_of(identifier, ctx)),
        expression => path_key(expression).map(Key::Text),
    }
}

/// `variableOf`: the variable of a name that is declared exactly once.
fn variable_of(expression: &Expression<'_>, ctx: &LintContext<'_>) -> Option<SymbolId> {
    let Expression::Identifier(identifier) = expression.without_parentheses() else { return None };
    let symbol_id = find_variable(identifier, ctx.semantic())?;
    ctx.scoping().symbol_redeclarations(symbol_id).is_empty().then_some(symbol_id)
}

/// The methods that add what they are given to a collection.
fn adds_to_collection(method: &str) -> bool {
    matches!(method, "set" | "add" | "push" | "unshift")
}

/// The collection that a loop or callback walks, behind `Object.values` or `.entries()`.
fn enumerated_collection<'a>(expression: &'a Expression<'a>) -> &'a Expression<'a> {
    let mut current = expression.without_parentheses();
    while let Expression::CallExpression(call) = current {
        let Some(callee) = Member::of(&call.callee) else { break };
        let is_static = matches!(identifier_name(callee.object), Some("Object" | "Array"));
        let enumerates = callee.property_name().is_some_and(|method| {
            if is_static {
                matches!(method.as_ref(), "values" | "entries" | "from")
            } else {
                matches!(method.as_ref(), "values" | "entries" | "keys")
            }
        });
        if !enumerates {
            break;
        }
        let next = if is_static {
            call.arguments.first().and_then(Argument::as_expression)
        } else {
            Some(callee.object)
        };
        let Some(next) = next else { break };
        current = next.without_parentheses();
    }
    current
}

/// What the variable walks, if it is a `for…of` binding or a parameter of `forEach` and friends.
fn ranges_over<'a>(symbol_id: SymbolId, ctx: &LintContext<'a>) -> Option<&'a Expression<'a>> {
    if let Some(function) = parameter_function(symbol_id, ctx.semantic()) {
        let AstKind::CallExpression(call) = estree_ancestors(function, ctx.semantic()).next()?
        else {
            return None;
        };
        let callee = Member::of(&call.callee)?;
        return callee.is_named_one_of(&["forEach", "map", "filter", "some"])
            .then_some(callee.object);
    }
    let declaration = ctx.scoping().symbol_declaration(symbol_id);
    if !matches!(ctx.nodes().kind(declaration), AstKind::VariableDeclarator(_)) {
        return None;
    }
    let variable_declaration = ctx.nodes().parent_id(declaration);
    match ctx.nodes().parent_kind(variable_declaration) {
        AstKind::ForOfStatement(statement) => Some(&statement.right),
        _ => None,
    }
}

/// Where the parameter stands in its function, if it is a plain or defaulted name.
fn parameter_index(symbol_id: SymbolId, ctx: &LintContext<'_>) -> Option<(NodeId, usize)> {
    let function = parameter_function(symbol_id, ctx.semantic())?;
    let (parameters, has_this) = match ctx.nodes().kind(function) {
        AstKind::Function(function) => (&function.params, function.this_param.is_some()),
        AstKind::ArrowFunctionExpression(arrow) => (&arrow.params, false),
        _ => return None,
    };
    let index = parameters.items.iter().position(|parameter| {
        !parameter.has_modifier()
            && matches!(&parameter.pattern, BindingPattern::BindingIdentifier(name)
                if name.symbol_id() == symbol_id)
    })?;
    Some((function, index + usize::from(has_this)))
}

/// The function that the call reaches, when it calls a local one by name.
fn called_function<'a>(call: &CallExpression<'a>, ctx: &LintContext<'a>) -> Option<NodeId> {
    let symbol_id = variable_of(&call.callee, ctx)?;
    match ctx.nodes().kind(ctx.scoping().symbol_declaration(symbol_id)) {
        AstKind::Function(function) => Some(function.node_id.get()),
        AstKind::VariableDeclarator(declarator) => {
            match declarator.init.as_ref()?.without_parentheses() {
                Expression::FunctionExpression(function) => Some(function.node_id.get()),
                Expression::ArrowFunctionExpression(arrow) => Some(arrow.node_id.get()),
                _ => None,
            }
        }
        _ => None,
    }
}

/// The state variable behind a setter from React's `const [value, setValue] = useState()`.
fn state_of_setter(setter: SymbolId, ctx: &LintContext<'_>) -> Option<SymbolId> {
    let declaration = ctx.nodes().kind(ctx.scoping().symbol_declaration(setter));
    let AstKind::VariableDeclarator(declarator) = declaration else { return None };
    let BindingPattern::ArrayPattern(pattern) = &declarator.id else { return None };
    let binding_at = |index: usize| {
        match pattern.elements.get(index)?.as_binding_pattern()? {
            BindingPattern::BindingIdentifier(identifier) => Some(identifier.symbol_id()),
            _ => None,
        }
    };
    if binding_at(1) != Some(setter) {
        return None;
    }
    let state = binding_at(0)?;
    let Expression::CallExpression(init) = declarator.init.as_ref()?.without_parentheses() else {
        return None;
    };
    let hook = init.callee.without_parentheses();
    let namespace = Member::of(hook)
        .filter(|member| member.is_named_one_of(&["useState"]))
        .map(|member| member.object);
    let root = if matches!(hook, Expression::Identifier(_)) { hook } else { namespace? };
    let imported = variable_of(root, ctx)?;
    let declaration = ctx.scoping().symbol_declaration(imported);
    let is_use_state = match ctx.nodes().kind(declaration) {
        AstKind::ImportSpecifier(specifier) => match &specifier.imported {
            ModuleExportName::IdentifierName(name) => name.name == "useState",
            ModuleExportName::IdentifierReference(name) => name.name == "useState",
            // The original compares the code, quotes and all
            ModuleExportName::StringLiteral(_) => false,
        },
        AstKind::ImportDefaultSpecifier(_)
        | AstKind::ImportNamespaceSpecifier(_)
        | AstKind::TSImportEqualsDeclaration(_) => false,
        _ => return None,
    };
    (namespace.is_some() || is_use_state).then_some(state)
}

/// Everything the file does with blob URLs, judged once all of it is read.
#[derive(Default)]
struct Tracked {
    by_owner: FxHashMap<Key, Span>,
    by_path: FxHashMap<String, Span>,
    unreachable: Vec<Span>,
    released: FxHashSet<Key>,
    /// Releasing any of these releases the key too.
    released_with: FxHashMap<Key, Vec<Key>>,
    /// Which arguments each local function revokes.
    helper_revokes: FxHashMap<NodeId, FxHashSet<usize>>,
}

impl Tracked {
    fn release_with(&mut self, handle: Key, key: Option<Key>) {
        if let Some(key) = key {
            self.released_with.entry(handle).or_default().push(key);
        }
    }

    fn mark(&mut self, key: Option<Key>) {
        self.released.extend(key);
    }

    /// Notes what holds the new URL.
    fn creation<'a>(&mut self, node_id: NodeId, span: Span, ctx: &LintContext<'a>) {
        let Some(parent) = estree_ancestors(node_id, ctx.semantic()).next() else { return };
        match parent {
            AstKind::VariableDeclarator(declarator) => {
                if let BindingPattern::BindingIdentifier(id) = &declarator.id {
                    self.by_owner.insert(Key::Variable(id.symbol_id()), declarator.span);
                    return;
                }
            }
            AstKind::AssignmentExpression(assignment) => {
                if let AssignmentTarget::AssignmentTargetIdentifier(identifier) = &assignment.left
                {
                    self.by_owner.insert(owner_of(identifier, ctx), assignment.span);
                } else if let Some(path) = Member::of_target(&assignment.left)
                    .and_then(|member| member_path_key(&member))
                {
                    self.by_path.insert(path, assignment.span);
                }
                return;
            }
            _ => {}
        }
        // Someone else gets the URL, and may well revoke it
        if !matches!(
            parent,
            AstKind::ReturnStatement(_)
                | AstKind::ArrowFunctionExpression(_)
                | AstKind::CallExpression(_)
                | AstKind::ObjectProperty(_)
                | AstKind::ObjectMethodProperty(_)
                | AstKind::BindingProperty(_)
                | AstKind::AssignmentTargetPropertyIdentifier(_)
                | AstKind::AssignmentTargetPropertyProperty(_)
                | AstKind::ArrayExpression(_)
        ) {
            self.unreachable.push(span);
        }
    }

    /// Notes what a `revokeObjectURL` call releases.
    fn revocation<'a>(&mut self, call: &'a CallExpression<'a>, ctx: &LintContext<'a>) {
        let Some(argument) = call.arguments.first().and_then(Argument::as_expression) else {
            return;
        };
        self.mark(key_of(argument, ctx));
        let Some(variable) = variable_of(argument, ctx) else { return };
        if let Some((_, alias)) = declarator_of(variable, ctx.semantic()) {
            self.mark(key_of(alias, ctx));
        }
        if let Some(range) = ranges_over(variable, ctx) {
            self.mark(collection_key(enumerated_collection(range)));
        }
        if let Some((function, index)) = parameter_index(variable, ctx) {
            self.helper_revokes.entry(function).or_default().insert(index);
        }
    }

    /// `urls.push(url)` and friends.
    fn store<'a>(&mut self, call: &'a CallExpression<'a>, ctx: &LintContext<'a>) {
        let Some(callee) = Member::of(&call.callee) else { return };
        if !callee.property_name().is_some_and(|method| adds_to_collection(&method)) {
            return;
        }
        let collection = collection_key(callee.object);
        for argument in call.arguments.iter().filter_map(Argument::as_expression) {
            if let Expression::Identifier(identifier) = argument.without_parentheses() {
                self.release_with(owner_of(identifier, ctx), collection.clone());
            }
        }
    }

    /// `cache[id] = url` and `this.url = url`.
    fn parking<'a>(
        &mut self,
        assignment: &'a AssignmentExpression<'a>,
        ctx: &LintContext<'a>,
    ) {
        let Expression::Identifier(value) = assignment.right.without_parentheses() else { return };
        let key = if let AssignmentTarget::AssignmentTargetIdentifier(identifier) =
            &assignment.left
        {
            Some(owner_of(identifier, ctx))
        } else {
            Member::of_target(&assignment.left).and_then(|member| match member.key {
                MemberKey::Computed(_) => collection_key(member.object),
                _ => member_path_key(&member).map(Key::Text),
            })
        };
        self.release_with(owner_of(value, ctx), key);
    }

    /// Follows calls of helpers that revoke, and of React state setters.
    fn resolve_calls<'a>(&mut self, calls: &[&'a CallExpression<'a>], ctx: &LintContext<'a>) {
        for call in calls {
            if let Some(positions) = called_function(call, ctx)
                .and_then(|function| self.helper_revokes.get(&function))
            {
                let keys: Vec<Key> = positions
                    .iter()
                    .filter_map(|position| call.arguments.get(*position)?.as_expression())
                    .filter_map(|argument| key_of(argument, ctx))
                    .collect();
                self.released.extend(keys);
            }
            let state = variable_of(&call.callee, ctx)
                .and_then(|setter| state_of_setter(setter, ctx))
                .map(Key::Variable);
            for argument in call.arguments.iter().filter_map(Argument::as_expression) {
                if let Expression::Identifier(identifier) = argument.without_parentheses() {
                    self.release_with(owner_of(identifier, ctx), state.clone());
                }
            }
        }
    }

    fn is_released(&self, handle: &Key) -> bool {
        self.released.contains(handle)
            || self
                .released_with
                .get(handle)
                .is_some_and(|keys| keys.iter().any(|key| self.released.contains(key)))
    }

    /// The URLs that nothing revokes.
    fn leaks(&self) -> Vec<Span> {
        let mut leaks: Vec<Span> = self
            .by_owner
            .iter()
            .filter(|(owner, _)| !self.is_released(owner))
            .map(|(_, site)| *site)
            .chain(
                self.by_path
                    .iter()
                    .filter(|(path, _)| !self.is_released(&Key::Text((*path).clone())))
                    .map(|(_, site)| *site),
            )
            .chain(self.unreachable.iter().copied())
            .collect();
        leaks.sort_unstable_by_key(|span| (span.start, span.end));
        leaks
    }
}

/// Whether the call is `URL.method(…)`.
fn is_url_method(call: &CallExpression<'_>, method: &str) -> bool {
    Member::of(&call.callee).is_some_and(|callee| {
        callee.property_name().is_some_and(|name| name == method)
            && global_object(callee.object, &["URL"]).is_some()
    })
}

impl Rule for RequireBlobUrlRevocation {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn should_run(&self, ctx: &ContextHost) -> bool {
        !(self.0.allow_in_tests && is_test_file(ctx.file_path()))
    }

    // One pass, because a revoke anywhere in the file counts
    fn run_once(&self, ctx: &LintContext) {
        let mut tracked = Tracked::default();
        let mut calls = Vec::new();
        for node in ctx.nodes() {
            match node.kind() {
                AstKind::CallExpression(call) => {
                    if is_url_method(call, "createObjectURL") {
                        tracked.creation(node.id(), call.span, ctx);
                    }
                    if is_url_method(call, "revokeObjectURL") {
                        tracked.revocation(call, ctx);
                    }
                    tracked.store(call, ctx);
                    if !call.arguments.is_empty() {
                        calls.push(call);
                    }
                }
                AstKind::AssignmentExpression(assignment) => tracked.parking(assignment, ctx),
                _ => {}
            }
        }
        tracked.resolve_calls(&calls, ctx);
        for span in tracked.leaks() {
            ctx.diagnostic(
                OxcDiagnostic::warn("🔒 CWE-401 OWASP:A06-Vulnerable CVSS:5.3 | URL.createObjectURL() creates a reference that persists until explicitly revoked. Without revokeObjectURL(), memory leaks occur. | MEDIUM\n   Fix: Call URL.revokeObjectURL(blobUrl) when the URL is no longer needed. | https://developer.mozilla.org/en-US/docs/Web/API/URL/revokeObjectURL")
                    .with_label(span.span()),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<RequireBlobUrlRevocation>();
}
