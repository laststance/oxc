use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{Expression, JSXElementName, JSXMemberExpressionObject},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};
use oxc_syntax::number::ToJsString;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        import::{Original, declared_scope_of_tag},
        import_edits::Edits,
        import_member::{Member, TagMember, parent_of},
        minimatch::GlobOptions,
        scope_manager::{ScopeIndex, ScopeKind, ScopeManager, VariableIndex},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct NoNamespace(Box<NamespaceImportRule>);

/// The body of the rule. `rules/import_x/no_namespace.rs` runs it too.
#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default)]
pub struct NamespaceImportRule {
    /// Glob patterns of modules to allow, such as `*.json`.
    ignore: Vec<String>,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports `import * as a`.
    ///
    /// ### Why is this bad?
    ///
    /// The import does not say which parts of the module the file needs.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// import * as a from "a";
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// import { b, c } from "a";
    /// ```
    NoNamespace,
    import,
    style,
    fix,
    config = NamespaceImportRule,
    version = "1.100.0",
    short_description = "Disallow `import * as a`.",
);

impl Rule for NoNamespace {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        NamespaceImportRule::new(value).map(|rule| Self(Box::new(rule)))
    }

    fn run_once(&self, ctx: &LintContext) {
        self.0.run(ctx, Original::Import);
    }
}

/// `namespace.name` or `<namespace.name />` in the file.
struct Use {
    span: Span,
    name: String,
    is_tag: bool,
    /// The scope around it.
    scope: ScopeIndex,
}

/// `Foo` in `<Foo />` and `</Foo.Bar>`.
struct TagRoot<'a> {
    name: &'a str,
    node: NodeId,
}

impl NamespaceImportRule {
    /// # Errors
    /// Returns an error for options of the wrong type.
    pub fn new(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    pub fn run(&self, ctx: &LintContext, original: Original) {
        for node in ctx.nodes().iter() {
            let AstKind::ImportNamespaceSpecifier(specifier) = node.kind() else { continue };
            let AstKind::ImportDeclaration(import) = ctx.nodes().parent_kind(node.id()) else {
                continue;
            };
            let options = GlobOptions {
                match_base: true,
                nocomment: original == Original::ImportX,
                ..GlobOptions::default()
            };
            let source = import.source.value.as_str().unwrap_or_default();
            if self.ignore.iter().any(|glob| original.glob(glob, options).matches(source)) {
                continue;
            }
            let diagnostic =
                OxcDiagnostic::warn("Unexpected namespace import.").with_label(specifier.span);
            let edits = ctx
                .scope_manager()
                .declared_variables(node.id())
                .first()
                .and_then(|variable| name_all_uses(specifier.span, *variable, ctx, original))
                .and_then(|edits| edits.join(ctx.source_text()));
            match edits {
                Some((span, text)) => {
                    ctx.diagnostic_with_fix(diagnostic, |fixer| fixer.replace(span, text));
                }
                None => ctx.diagnostic(diagnostic),
            }
        }
    }
}

/// Turns `* as a` into `{ b, c }`, and `a.b` into `b`.
///
/// @returns `None` if the file uses the namespace in another way than `a.b`.
fn name_all_uses(
    specifier: Span,
    variable: VariableIndex,
    ctx: &LintContext,
    original: Original,
) -> Option<Edits> {
    let manager = ctx.scope_manager();
    let namespace = &manager.variables[variable];
    let roots = if original == Original::ImportX { tag_roots(ctx) } else { vec![] };
    let mut identifiers: Vec<NodeId> = namespace
        .references
        .iter()
        .map(|reference| manager.references[*reference].identifier.node)
        .filter(|node| original == Original::ImportX || !is_tag_without_types(*node, ctx))
        .collect();
    // Not every parser records the names of tags as references
    for root in &roots {
        if root.name == namespace.name
            && !identifiers.contains(&root.node)
            && declared_scope_of_tag(ctx, root.name, root.node) == Some(ScopeKind::Module)
        {
            identifiers.push(root.node);
        }
    }
    let uses: Vec<Use> =
        identifiers.iter().map(|it| find_use(*it, ctx, original)).collect::<Option<_>>()?;
    let is_import_x = original == Original::ImportX;
    // Without the name `React` in the file, an old JSX transform finds nothing
    if uses.is_empty() || (is_import_x && namespace.name == "React" && has_jsx(ctx)) {
        return None;
    }

    let mut names: Vec<&str> = vec![];
    for used in &uses {
        if !names.contains(&used.name.as_str()) {
            names.push(&used.name);
        }
    }
    // JavaScript lists the keys of an object that are numbers first
    names.sort_by_key(|name| array_index(name).map_or((1, 0), |index| (0, index)));

    let mut locals: Vec<(&str, String)> = vec![];
    for name in names {
        let is_taken = |local: &str| {
            let is_in_scope = uses.iter().filter(|used| used.name == name).any(|used| {
                let scopes = scopes_around(used.scope, manager);
                if is_import_x {
                    scopes
                        .take_while(|scope| *scope != namespace.scope)
                        .any(|scope| has_variable(scope, local, ctx))
                } else {
                    scopes.take(2).any(|scope| has_variable(scope, local, ctx))
                }
            });
            is_in_scope
                || (is_import_x
                    && (locals.iter().any(|(_, other)| other == local)
                        || is_known_outside(local, namespace.scope, ctx)
                        || roots.iter().any(|root| root.name == local)))
        };
        let is_tag = is_import_x && uses.iter().any(|used| used.is_tag && used.name == name);
        let local = local_name(name, namespace.name, is_tag, is_taken);
        locals.push((name, local));
    }

    let list =
        locals.iter().map(
            |(name, local)| {
                if name == local { local.clone() } else { format!("{name} as {local}") }
            },
        );
    let mut edits = Edits::default();
    edits.replace(specifier, format!("{{ {} }}", list.collect::<Vec<_>>().join(", ")));
    for used in &uses {
        let (_, local) = locals.iter().find(|(name, _)| *name == used.name)?;
        edits.replace(used.span, local.as_str());
    }
    Some(edits)
}

/// Whether a name is a part of `<a.B />` in a file that ESLint's own parser reads.
///
/// `eslint-plugin-import` needs ESLint 9, which does not count such a name as a use.
fn is_tag_without_types(identifier: NodeId, ctx: &LintContext) -> bool {
    !ctx.source_type().is_typescript()
        && matches!(
            ctx.nodes().parent_kind(identifier),
            AstKind::JSXMemberExpression(_) | AstKind::JSXOpeningElement(_)
        )
}

/// Finds a name for the import that the file does not have yet.
fn local_name(
    name: &str,
    namespace: &str,
    is_tag: bool,
    is_taken: impl Fn(&str) -> bool,
) -> String {
    // A tag has to start with a capital letter
    let name = if is_tag { capitalize(name) } else { name.to_string() };
    if !is_taken(&name) {
        return name;
    }
    let longer = if is_tag {
        format!("{}{name}", capitalize(namespace))
    } else {
        format!("{namespace}_{name}")
    };
    if !is_taken(&longer) {
        return longer;
    }
    let mut number = 1;
    loop {
        let numbered =
            if is_tag { format!("{longer}{number}") } else { format!("{longer}_{number}") };
        if !is_taken(&numbered) {
            return numbered;
        }
        number += 1;
    }
}

fn capitalize(name: &str) -> String {
    let mut name = name.to_string();
    if let Some(first) = name.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    name
}

fn array_index(name: &str) -> Option<u32> {
    name.parse::<u32>().ok().filter(|index| *index != u32::MAX && index.to_string() == name)
}

fn find_use(identifier: NodeId, ctx: &LintContext, original: Original) -> Option<Use> {
    let parent = parent_of(identifier, ctx);
    let tag = TagMember::new(parent);
    let name = match &tag {
        Some(tag) => {
            let is_object = tag.object.is_some_and(|(_, node)| node == identifier);
            (original == Original::ImportX && is_object).then(|| tag.property.to_string())
        }
        None => used_name(parent, identifier, ctx, original),
    }?;
    // A name that needs quotes cannot be a variable
    if original == Original::ImportX && !is_bindable(&name) {
        return None;
    }
    let scope = ctx.scope_manager().scope_of(parent.id(), ctx);
    Some(Use { span: parent.span(), name, is_tag: tag.is_some(), scope })
}

/// Name of the property that a member expression reads.
fn used_name<'a>(
    parent: &AstNode<'a>,
    identifier: NodeId,
    ctx: &LintContext<'a>,
    original: Original,
) -> Option<String> {
    let member = Member::new(parent, ctx)?;
    let is_import_x = original == Original::ImportX;
    // The other original also takes `b[a]` for a use of `a`
    if is_import_x && member.object.is_none_or(|(_, node)| node != identifier) {
        return None;
    }
    match parent.kind() {
        AstKind::PrivateFieldExpression(_) => None,
        AstKind::ComputedMemberExpression(computed) => {
            match computed.expression.without_parentheses() {
                Expression::StringLiteral(text) => text.value.as_str().map(String::from),
                _ if is_import_x => None,
                Expression::Identifier(name) => Some(name.name.to_string()),
                Expression::NumericLiteral(number) => Some(number.value.to_js_string()),
                Expression::BooleanLiteral(boolean) => Some(boolean.value.to_string()),
                Expression::NullLiteral(_) => Some("null".to_string()),
                Expression::BigIntLiteral(number) => Some(number.value.to_string()),
                Expression::RegExpLiteral(regex) => Some(regex.regex.to_string()),
                _ => None,
            }
        }
        _ => member.property.map(String::from),
    }
}

/// A scope and all scopes around it, from the inside to the outside.
fn scopes_around<'m>(
    scope: ScopeIndex,
    manager: &'m ScopeManager,
) -> impl Iterator<Item = ScopeIndex> + 'm {
    std::iter::successors(Some(scope), |scope| manager.scopes[*scope].upper)
}

fn has_variable(scope: ScopeIndex, name: &str, ctx: &LintContext) -> bool {
    let manager = ctx.scope_manager();
    manager.variable_in(scope, name).is_some()
        || (scope == ScopeManager::GLOBAL && manager.has_undeclared_global(name, ctx))
}

/// Whether the file has the name at the top, or uses a global of that name.
fn is_known_outside(name: &str, scope: ScopeIndex, ctx: &LintContext) -> bool {
    let manager = ctx.scope_manager();
    let mut globals = manager.global_scope().through.iter().map(|it| &manager.references[*it]);
    scopes_around(scope, manager).any(|scope| has_variable(scope, name, ctx))
        || globals.any(|reference| reference.identifier.name == name)
}

fn has_jsx(ctx: &LintContext) -> bool {
    ctx.nodes()
        .iter()
        .any(|node| matches!(node.kind(), AstKind::JSXElement(_) | AstKind::JSXFragment(_)))
}

/// The first names of all tags, apart from HTML tags.
fn tag_roots<'a>(ctx: &LintContext<'a>) -> Vec<TagRoot<'a>> {
    let mut roots = vec![];
    for node in ctx.nodes().iter() {
        let name = match node.kind() {
            AstKind::JSXOpeningElement(element) => &element.name,
            AstKind::JSXClosingElement(element) => &element.name,
            _ => continue,
        };
        roots.extend(match name {
            JSXElementName::IdentifierReference(name) => {
                Some(TagRoot { name: name.name.as_str(), node: name.node_id() })
            }
            JSXElementName::Identifier(name) if !name.name.starts_with(is_lower) => {
                Some(TagRoot { name: name.name.as_str(), node: name.node_id() })
            }
            JSXElementName::ThisExpression(this) => {
                Some(TagRoot { name: "this", node: this.node_id() })
            }
            JSXElementName::MemberExpression(member) => {
                let mut object = &member.object;
                while let JSXMemberExpressionObject::MemberExpression(member) = object {
                    object = &member.object;
                }
                Some(match object {
                    JSXMemberExpressionObject::IdentifierReference(name) => {
                        TagRoot { name: name.name.as_str(), node: name.node_id() }
                    }
                    object => TagRoot { name: "this", node: object.node_id() },
                })
            }
            _ => None,
        });
    }
    roots
}

fn is_lower(char: char) -> bool {
    char.is_ascii_lowercase()
}

/// Whether a name works in `import { name }`.
fn is_bindable(name: &str) -> bool {
    let is_start = |char: char| char.is_ascii_alphabetic() || matches!(char, '$' | '_');
    name.starts_with(is_start)
        && name.chars().all(|char| is_start(char) || char.is_ascii_digit())
        && !RESERVED_WORDS.contains(&name)
}

const RESERVED_WORDS: [&str; 48] = [
    "arguments",
    "await",
    "break",
    "case",
    "catch",
    "class",
    "const",
    "continue",
    "debugger",
    "default",
    "delete",
    "do",
    "else",
    "enum",
    "eval",
    "export",
    "extends",
    "false",
    "finally",
    "for",
    "function",
    "if",
    "implements",
    "import",
    "in",
    "instanceof",
    "interface",
    "let",
    "new",
    "null",
    "package",
    "private",
    "protected",
    "public",
    "return",
    "static",
    "super",
    "switch",
    "this",
    "throw",
    "true",
    "try",
    "typeof",
    "var",
    "void",
    "while",
    "with",
    "yield",
];

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoNamespace>();
}
