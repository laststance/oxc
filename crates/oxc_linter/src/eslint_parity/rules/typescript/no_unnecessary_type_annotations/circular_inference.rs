//! `createCircularInferenceChecker` of the original: finds variables whose value gets its type from
//! the variable itself. Without its annotation such a variable would be `any` (TS7022).
//!
//! TypeScript does not say which types it needs to infer another one. So this follows every name in
//! the value to all things of that name in the file. Two unrelated things of one name count as one,
//! as they do in the original.

use std::rc::Rc;

use rustc_hash::{FxHashMap, FxHashSet};

use oxc_ast::{AstKind, ast::VariableDeclarator};
use oxc_span::{GetSpan, Span};

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        estree_tree::{EstreeId, EstreeTree},
        scope_manager::ScopeKind,
    },
};

pub struct CircularInference {
    tree: Rc<EstreeTree>,
    /// Names whose type can come from what stands inside of a node.
    names_by_node: FxHashMap<EstreeId, FxHashSet<String>>,
    /// Names with the same number can reach each other.
    groups: FxHashMap<String, usize>,
    /// Identifiers by their place. A shorthand property has two in one place with the same parent.
    identifiers: FxHashMap<Span, EstreeId>,
}

impl CircularInference {
    pub fn new(ctx: &LintContext<'_>) -> Self {
        let tree = ctx.estree_tree();
        let mut sources = Sources { tree: &tree, by_node: FxHashMap::default(), by_name: vec![] };
        let mut identifiers = FxHashMap::default();
        let mut pending = vec![EstreeTree::ROOT];
        while let Some(node) = pending.pop() {
            if matches!(tree.r#type(node), "Identifier" | "JSXIdentifier") {
                identifiers.entry(tree.span(node)).or_insert(node);
            }
            sources.collect(node);
            pending.extend(tree.children(node));
        }
        let Sources { by_node: names_by_node, by_name, .. } = sources;
        let groups = group_by_cycle(&by_name);
        Self { tree, names_by_node, groups, identifiers }
    }

    pub fn is_circular(&self, declarator: &VariableDeclarator<'_>, ctx: &LintContext<'_>) -> bool {
        let scopes = ctx.scope_manager();
        let mut inferred: FxHashSet<&str> = FxHashSet::default();
        for variable in scopes.declared_variables(declarator.node_id.get()) {
            let variable = &scopes.variables[*variable];
            // Other parts of a namespace see the variable by its name
            if scopes.scopes[variable.scope].kind == ScopeKind::TsModule {
                inferred.insert(variable.name);
            }
            for reference in &variable.references {
                let reference = &scopes.references[*reference];
                if reference.is_init {
                    continue;
                }
                let mut node = self.identifiers.get(&reference.identifier.span).copied();
                while let Some(current) = node {
                    if let Some(names) = self.names_by_node.get(&current) {
                        inferred.extend(names.iter().map(String::as_str));
                    }
                    node = self.tree.parent(current);
                }
            }
        }
        // A name that leads nowhere has no group, and the original takes all of those for one group
        let groups: FxHashSet<Option<usize>> =
            inferred.into_iter().map(|name| self.groups.get(name).copied()).collect();
        let Some(init) = &declarator.init else { return false };
        let init = AstKind::from_expression(init.without_parentheses()).span();
        let Some(init) = self.node_at(init) else { return false };
        mentioned_names(&self.tree, init)
            .iter()
            .any(|name| groups.contains(&self.groups.get(name).copied()))
    }

    /// The value of the declarator with this place.
    fn node_at(&self, span: Span) -> Option<EstreeId> {
        let mut pending = vec![EstreeTree::ROOT];
        while let Some(node) = pending.pop() {
            if self.tree.r#type(node) == "VariableDeclarator"
                && let Some(init) = self.tree.node(node, "init")
                && self.tree.span(init) == span
            {
                return Some(init);
            }
            pending.extend(
                self.tree
                    .children(node)
                    .into_iter()
                    .filter(|child| self.tree.span(*child).contains_inclusive(span)),
            );
        }
        None
    }
}

struct Sources<'t> {
    tree: &'t EstreeTree,
    by_node: FxHashMap<EstreeId, FxHashSet<String>>,
    /// Each entry says that the type of the first name can come from the second.
    by_name: Vec<(String, String)>,
}

impl Sources<'_> {
    fn add(&mut self, names: &[String], nodes: impl IntoIterator<Item = EstreeId>) {
        for node in nodes {
            let mentioned = mentioned_names(self.tree, node);
            for name in names {
                self.by_node.entry(node).or_default().insert(name.clone());
                self.by_name.extend(mentioned.iter().map(|other| (name.clone(), other.clone())));
            }
        }
    }

    fn collect(&mut self, node: EstreeId) {
        let tree = self.tree;
        if is_function(tree, node) {
            // `--fix` can remove the annotations of parameters too, so they do not end the search
            let mut names = vec![];
            names.extend(tree.node(node, "id").map(|id| tree.string(id, "name").to_string()));
            for parameter in tree.nodes(node, "params") {
                pattern_names(tree, parameter, &mut names);
            }
            self.add(&names, tree.nodes(node, "params"));
        }
        match tree.r#type(node) {
            "ClassDeclaration" | "ClassExpression" => {
                let Some(body) = tree.node(node, "body") else { return };
                let mut names = vec![this_name(tree, body)];
                names.extend(tree.node(node, "id").map(|id| tree.string(id, "name").to_string()));
                // `value[key]` or a loop can use a member without its name
                let nodes: Vec<EstreeId> = ["superClass", "superTypeArguments"]
                    .into_iter()
                    .filter_map(|field| tree.node(node, field))
                    .chain(tree.nodes(body, "body").filter_map(|it| type_source(tree, it)))
                    .collect();
                self.add(&names, nodes);
            }
            "ObjectExpression" => {
                self.add(&[this_name(tree, node)], tree.nodes(node, "properties"));
            }
            "VariableDeclarator" => {
                let mut names = vec![];
                let id = tree.node(node, "id");
                if let Some(id) = id {
                    pattern_names(tree, id, &mut names);
                }
                self.add(&names, id.into_iter().chain(tree.node(node, "init")));
            }
            _ => {
                if let Some((name, sources)) = named_type_sources(tree, node) {
                    self.add(&mentioned_names(tree, name), sources);
                }
            }
        }
    }
}

fn is_function(tree: &EstreeTree, node: EstreeId) -> bool {
    matches!(
        tree.r#type(node),
        "ArrowFunctionExpression" | "FunctionDeclaration" | "FunctionExpression"
    )
}

/// Names that a pattern binds.
fn pattern_names(tree: &EstreeTree, pattern: EstreeId, names: &mut Vec<String>) {
    let inner = match tree.r#type(pattern) {
        "Identifier" => return names.push(tree.string(pattern, "name").to_string()),
        "ObjectPattern" => tree.nodes(pattern, "properties").collect(),
        "ArrayPattern" => tree.nodes(pattern, "elements").collect(),
        "Property" => tree.node(pattern, "value").into_iter().collect::<Vec<_>>(),
        "AssignmentPattern" => tree.node(pattern, "left").into_iter().collect(),
        "RestElement" => tree.node(pattern, "argument").into_iter().collect(),
        "TSParameterProperty" => tree.node(pattern, "parameter").into_iter().collect(),
        _ => vec![],
    };
    for pattern in inner {
        pattern_names(tree, pattern, names);
    }
}

/// A node that names something, and the nodes that its type can come from.
fn named_type_sources(tree: &EstreeTree, node: EstreeId) -> Option<(EstreeId, Vec<EstreeId>)> {
    let source = || type_source(tree, node).into_iter().collect();
    match tree.r#type(node) {
        "AssignmentExpression" | "ForInStatement" | "ForOfStatement" => {
            Some((tree.node(node, "left")?, tree.node(node, "right").into_iter().collect()))
        }
        // An empty array gets its type from what the code adds
        "CallExpression" => {
            let callee = tree.node(node, "callee")?;
            let property = tree.node(callee, "property")?;
            let is_adding = tree.r#type(callee) == "MemberExpression"
                && tree.r#type(property) == "Identifier"
                && matches!(tree.string(property, "name"), "push" | "unshift");
            is_adding
                .then(|| {
                    Some((tree.node(callee, "object")?, tree.nodes(node, "arguments").collect()))
                })
                .flatten()
        }
        "FunctionDeclaration" | "FunctionExpression" | "TSDeclareFunction" => {
            Some((tree.node(node, "id")?, source()))
        }
        "AccessorProperty"
        | "MethodDefinition"
        | "Property"
        | "PropertyDefinition"
        | "TSAbstractAccessorProperty"
        | "TSAbstractMethodDefinition"
        | "TSAbstractPropertyDefinition"
        | "TSMethodSignature"
        | "TSPropertySignature" => Some((tree.node(node, "key")?, source())),
        "TSImportEqualsDeclaration"
        | "TSInterfaceDeclaration"
        | "TSModuleDeclaration"
        | "TSTypeAliasDeclaration" => Some((tree.node(node, "id")?, vec![node])),
        "TSTypeParameter" => Some((tree.node(node, "name")?, vec![node])),
        _ => None,
    }
}

/// What the type of a function or member comes from: its annotation, if it has one.
fn type_source(tree: &EstreeTree, node: EstreeId) -> Option<EstreeId> {
    let is_annotated = matches!(
        tree.r#type(node),
        "AccessorProperty"
            | "PropertyDefinition"
            | "TSAbstractAccessorProperty"
            | "TSAbstractPropertyDefinition"
    );
    if is_annotated && let Some(annotation) = tree.node(node, "typeAnnotation") {
        return Some(annotation);
    }
    match tree.r#type(node) {
        "StaticBlock" => None,
        "TSIndexSignature" | "TSMethodSignature" | "TSPropertySignature" => Some(node),
        "AccessorProperty"
        | "PropertyDefinition"
        | "TSAbstractAccessorProperty"
        | "TSAbstractPropertyDefinition"
        | "MethodDefinition"
        | "Property"
        | "TSAbstractMethodDefinition" => {
            let value = tree.node(node, "value")?;
            if is_function(tree, value) { type_source(tree, value) } else { Some(value) }
        }
        _ => Some(tree.node(node, "returnType").unwrap_or(node)),
    }
}

/// A name for all members of a class or object, because `this` can stand for each of them.
fn this_name(tree: &EstreeTree, node: EstreeId) -> String {
    format!("this:{}", tree.span(node).start)
}

fn enclosing_this_name(tree: &EstreeTree, this: EstreeId) -> Option<String> {
    let mut current = tree.parent(this);
    while let Some(node) = current {
        let parent = tree.parent(node);
        match tree.r#type(node) {
            "ClassBody" => return Some(this_name(tree, node)),
            "FunctionDeclaration" | "FunctionExpression" => {
                match parent.map_or("", |parent| tree.r#type(parent)) {
                    "MethodDefinition" => {}
                    "Property" => {
                        return parent
                            .and_then(|parent| tree.parent(parent))
                            .map(|object| this_name(tree, object));
                    }
                    _ => return None,
                }
            }
            _ => {}
        }
        current = parent;
    }
    None
}

fn mentioned_names(tree: &EstreeTree, node: EstreeId) -> Vec<String> {
    let mut names = vec![];
    let mut pending = vec![node];
    while let Some(node) = pending.pop() {
        names.extend(mentioned_name(tree, node));
        pending.extend(tree.children(node));
    }
    names
}

fn mentioned_name(tree: &EstreeTree, node: EstreeId) -> Option<String> {
    match tree.r#type(node) {
        "Identifier" | "PrivateIdentifier" => Some(tree.string(node, "name").to_string()),
        "Literal" => {
            // `null` in JSON also stands for a regular expression and a `BigInt`
            let text = tree.field(node, "value").map_or("null", |value| tree.json(value));
            Some(serde_json::from_str(text).unwrap_or_else(|_| {
                let raw = tree.string(node, "raw");
                if text == "null" {
                    raw.trim_end_matches('n').to_string()
                } else {
                    text.to_string()
                }
            }))
        }
        // `this.name` mentions `name`, but `[...this]` can use every member
        "ThisExpression" => {
            let parent = tree.parent(node).map_or("", |parent| tree.r#type(parent));
            if parent == "MemberExpression" { None } else { enclosing_this_name(tree, node) }
        }
        "TemplateLiteral" if tree.nodes(node, "expressions").next().is_none() => {
            let quasi = tree.nodes(node, "quasis").next()?;
            let value = tree.node(quasi, "value")?;
            let raw = tree.field(value, "raw").map(|raw| tree.json(raw))?;
            serde_json::from_str(raw).ok()
        }
        _ => None,
    }
}

/// Numbers the names so that two of them share a number if each can reach the other.
fn group_by_cycle(edges: &[(String, String)]) -> FxHashMap<String, usize> {
    fn number<'n>(name: &'n str, numbers: &mut FxHashMap<&'n str, usize>) -> usize {
        let next = numbers.len();
        *numbers.entry(name).or_insert(next)
    }
    let mut numbers = FxHashMap::default();
    let pairs: Vec<(usize, usize)> = edges
        .iter()
        .map(|(from, to)| (number(from, &mut numbers), number(to, &mut numbers)))
        .collect();
    let (mut forward, mut backward) = (vec![vec![]; numbers.len()], vec![vec![]; numbers.len()]);
    for (from, to) in pairs {
        forward[from].push(to);
        backward[to].push(from);
    }
    // Kosaraju's algorithm: order the names by when a search leaves them, then search backwards
    let mut order = vec![];
    let mut is_seen = vec![false; numbers.len()];
    for root in 0..numbers.len() {
        let mut path = vec![(root, 0)];
        if std::mem::replace(&mut is_seen[root], true) {
            continue;
        }
        while let Some((node, at)) = path.last_mut() {
            if let Some(next) = forward[*node].get(*at) {
                *at += 1;
                if !std::mem::replace(&mut is_seen[*next], true) {
                    path.push((*next, 0));
                }
            } else {
                order.push(*node);
                path.pop();
            }
        }
    }
    let mut groups = vec![usize::MAX; numbers.len()];
    for root in order.into_iter().rev() {
        let mut pending = vec![root];
        while let Some(node) = pending.pop() {
            if groups[node] == usize::MAX {
                groups[node] = root;
                pending.extend(&backward[node]);
            }
        }
    }
    numbers.into_iter().map(|(name, number)| (name.to_string(), groups[number])).collect()
}
