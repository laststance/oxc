//! Helpers that one half of the `browser_security` parity rules share.
//!
//! The originals walk an ESTree tree and ask `eslint-scope` about names. Oxc differs in places,
//! and these helpers close that gap: parentheses are nodes, a member access is three node types,
//! and a computed object key is told apart from a written one by its variant.

use std::{borrow::Cow, path::Path, path::PathBuf, sync::LazyLock};

use lazy_regex::Regex;

use oxc_ast::{AstKind, ast::*};
use oxc_semantic::{Semantic, SymbolId};
use oxc_span::Span;
use oxc_str::JSStr;
use oxc_syntax::{number::ToJsString, operator::BinaryOperator};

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
    Private,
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
    pub span: Span,
}

impl<'a> Member<'a> {
    fn of_static(member: &'a StaticMemberExpression<'a>) -> Self {
        Self {
            object: member.object.without_parentheses(),
            key: MemberKey::Identifier(member.property.name.as_str()),
            span: member.span,
        }
    }

    fn of_computed(member: &'a ComputedMemberExpression<'a>) -> Self {
        Self {
            object: member.object.without_parentheses(),
            key: MemberKey::Computed(member.expression.without_parentheses()),
            span: member.span,
        }
    }

    fn of_private(member: &'a PrivateFieldExpression<'a>) -> Self {
        Self {
            object: member.object.without_parentheses(),
            key: MemberKey::Private,
            span: member.span,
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

    /// `propertyName` of `@interlace/eslint-devkit`: the name, or a key that is a written string.
    pub fn property_name(&self) -> Option<Cow<'a, str>> {
        match self.key {
            MemberKey::Identifier(name) => Some(Cow::Borrowed(name)),
            MemberKey::Private => None,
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
            MemberKey::Private => None,
            MemberKey::Computed(Expression::StringLiteral(literal)) => Some(js_text(literal.value)),
            MemberKey::Computed(Expression::Identifier(identifier)) => {
                match resolve_initializer(identifier, semantic?)? {
                    Expression::StringLiteral(literal) => Some(js_text(literal.value)),
                    _ => None,
                }
            }
            MemberKey::Computed(_) => None,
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
    let symbol_id = find_variable(identifier, semantic)?;
    let scoping = semantic.scoping();
    if !scoping.symbol_redeclarations(symbol_id).is_empty() {
        return None;
    }
    let declaration = semantic.nodes().kind(scoping.symbol_declaration(symbol_id));
    let AstKind::VariableDeclarator(declarator) = declaration else { return None };
    let init = declarator.init.as_ref()?;
    // The initializer is one write. A default or an assignment is one more.
    if count_defaults(&declarator.id, symbol_id).unwrap_or(0) > 0
        || scoping.get_resolved_references(symbol_id).any(|reference| reference.is_write())
    {
        return None;
    }
    Some(init.without_parentheses())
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
            && COOKIE_EXPIRY.is_match(&text.to_ascii_lowercase())
    })
}

/// Whether the assignment writes `document.cookie`.
pub fn is_document_cookie<'a>(member: &Member<'a>) -> bool {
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
    let space = r"[\t\n\x0B\x0C\r\x20\xA0\x{1680}\x{2000}-\x{200A}\x{2028}\x{2029}\x{202F}\x{205F}\x{3000}\x{FEFF}]";
    Regex::new(&pattern.replace(r"\s", space)).unwrap()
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
                words.push(current.to_lowercase());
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
                words.push(current.to_lowercase());
                current.clear();
            }
        }
        current.push(char);
    }
    if !current.is_empty() {
        words.push(current.to_lowercase());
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
            || TEST_SUPPORT_DIRECTORY.is_match(&segment.to_ascii_lowercase())
    })
}
