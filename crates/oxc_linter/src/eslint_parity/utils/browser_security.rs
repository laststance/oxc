//! Names, strings, member accesses and test files, as the originals of the `browser_security` rules
//! read them.
//!
//! The originals walk an ESTree tree. Oxc differs in places, and these helpers close that gap:
//! parentheses are nodes, a member access is three node types, and a computed object key is told
//! apart from a written one by its variant.

use std::{borrow::Cow, path::Path};

use cow_utils::CowUtils;
use lazy_regex::{Lazy, Regex, lazy_regex};
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{AstKind, ast::*};
use oxc_semantic::{AstNode, NodeId};
use oxc_span::Span;
use oxc_syntax::number::ToJsString;

use super::{browser_security_scope::resolve_initializer, ecma_regex::EcmaRegex, js_text::js_text};
use crate::context::LintContext;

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
        PropertyKey::StaticNumericLiteral(literal) => {
            Some(Cow::Owned(literal.value.to_js_string()))
        }
        PropertyKey::StaticBigIntLiteral(_) | PropertyKey::PrivateIdentifier(_) => None,
        _ => {
            let expression = key.to_expression().without_parentheses();
            match expression {
                Expression::NumericLiteral(literal) => {
                    Some(Cow::Owned(literal.value.to_js_string()))
                }
                _ => static_string(expression),
            }
        }
    }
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

    /// Reads any node that ESTree calls a `MemberExpression`.
    pub fn of_kind(kind: AstKind<'a>) -> Option<Self> {
        match kind {
            AstKind::StaticMemberExpression(member) => Some(Self::of_static(member)),
            AstKind::ComputedMemberExpression(member) => Some(Self::of_computed(member)),
            AstKind::PrivateFieldExpression(member) => Some(Self::of_private(member)),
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

    /// `memberName` of the plugin. Unlike [`Self::property_name`] it refuses templates, and
    /// follows `object[name]` to a string when `ctx` is given.
    pub fn member_name(&self, ctx: Option<&LintContext<'a>>) -> Option<Cow<'a, str>> {
        match self.key {
            MemberKey::Identifier(name) => Some(Cow::Borrowed(name)),
            MemberKey::Computed(Expression::StringLiteral(literal)) => Some(js_text(literal.value)),
            MemberKey::Computed(Expression::Identifier(identifier)) => {
                match resolve_initializer(identifier, ctx?)? {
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

/// The identifier that the expression is.
pub fn identifier<'a>(expression: &'a Expression<'a>) -> Option<&'a IdentifierReference<'a>> {
    match expression.without_parentheses() {
        Expression::Identifier(identifier) => Some(identifier),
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

/// The raw text of a template, with `separator` where each `${}` stood.
pub fn join_quasis(template: &TemplateLiteral<'_>, separator: &str) -> String {
    let quasis: Vec<&str> = template.quasis.iter().map(|quasi| quasi.value.raw.as_str()).collect();
    quasis.join(separator)
}

/// Whether `arguments[index]` is this node.
pub fn argument_is(arguments: &[Argument<'_>], index: usize, node_id: NodeId) -> bool {
    arguments
        .get(index)
        .and_then(Argument::as_expression)
        .is_some_and(|argument| argument.without_parentheses().node_id() == node_id)
}

/// The range that ESTree gives a `TemplateElement`, with its backtick, `}` or `${`.
pub fn template_element_span(element: &TemplateElement<'_>) -> Span {
    Span::new(element.span.start - 1, element.span.end + if element.tail { 1 } else { 2 })
}

/// The parent of a node as an ESTree tree has it.
pub fn es_parent<'a, 'c>(node_id: NodeId, ctx: &'c LintContext<'a>) -> &'c AstNode<'a> {
    // Only the program has no parent, and the loops that climb end there
    es_ancestors(node_id, ctx).next().unwrap_or_else(|| ctx.nodes().get_node(node_id))
}

/// The parents of a node as an ESTree tree has them, nearest first.
///
/// Rules that walk `node.parent` use it, so a depth limit counts the same steps.
pub fn es_ancestors<'a, 'c>(
    node_id: NodeId,
    ctx: &'c LintContext<'a>,
) -> impl Iterator<Item = &'c AstNode<'a>> {
    ctx.nodes().ancestors(node_id).filter(|node| match node.kind() {
        AstKind::ParenthesizedExpression(_)
        | AstKind::FormalParameters(_)
        | AstKind::CatchParameter(_) => false,
        // A parameter with a default is an `AssignmentPattern` there
        AstKind::FormalParameter(parameter) => parameter.initializer.is_some(),
        _ => true,
    })
}

/// [`es_ancestors`] for callers that only look at the kind.
pub fn estree_ancestors<'a, 'c>(
    node_id: NodeId,
    ctx: &'c LintContext<'a>,
) -> impl Iterator<Item = AstKind<'a>> + use<'a, 'c> {
    es_ancestors(node_id, ctx).map(AstNode::kind)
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

static TEST_BASENAME: Lazy<Regex> =
    lazy_regex!(r"\.(?:(?:[a-z0-9]+[-_])?(?:test|spec)|fixture|mock|stories|story)\.[cm]?[jt]sx?$");

static TEST_DIRECTORY: Lazy<Regex> = lazy_regex!(
    r"^(?:__tests__|__test__|test|tests|spec|specs|e2e|__mocks__|mocks|fixtures|__fixtures__)$|[-_](?:tests?|specs?)$|^(?i-u:test(?:[-_]?(?:utils?|helpers?|support|data|doubles?|factories|fixtures?|setup))|testing)$"
);

/// `isTestFilePath` of `@interlace/eslint-devkit`.
///
/// @param cwd - `ctx.cwd()`. Folders above it say nothing about the file.
pub fn is_test_file(path: &Path, cwd: &Path) -> bool {
    let filename = path.to_string_lossy();
    let slash = filename.rfind(['/', '\\']);
    if TEST_BASENAME.is_match(&filename[slash.map_or(0, |slash| slash + 1)..]) {
        return true;
    }
    let Some(slash) = slash else { return false };
    let directory = &filename[..slash];
    let own = directory
        .strip_prefix(cwd.to_string_lossy().as_ref())
        .filter(|rest| rest.is_empty() || rest.starts_with(['/', '\\']))
        .unwrap_or(directory);
    own.split(['/', '\\']).any(|segment| TEST_DIRECTORY.is_match(segment))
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

/// A pattern of the option `ignorePatterns`, or the text to look for if it is not a valid one.
#[derive(Debug, Clone)]
pub enum IgnorePattern {
    Regex(EcmaRegex),
    Text(String),
}

impl IgnorePattern {
    pub fn new(pattern: &str) -> Self {
        EcmaRegex::new(pattern, "i").map_or_else(|_| Self::text(pattern), Self::Regex)
    }

    pub fn text(pattern: &str) -> Self {
        Self::Text(pattern.cow_to_lowercase().into_owned())
    }

    pub fn is_match(&self, text: &str) -> bool {
        match self {
            Self::Regex(regex) => regex.is_match(text),
            Self::Text(needle) => text.cow_to_lowercase().contains(needle),
        }
    }
}
