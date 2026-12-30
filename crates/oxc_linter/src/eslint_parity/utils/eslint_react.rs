//! Shared parts of `@eslint-react/eslint-plugin`, ported from its packages `ast`, `core`, `jsx`,
//! `shared` and `var`.
//!
//! The original walks an ESTree. The helpers here take an Oxc [`AstKind`] and answer as if it were
//! the ESTree node of the same code, so a rule can follow the original line by line.

use std::{
    borrow::Cow,
    cell::Cell,
    cmp::Ordering,
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex, PoisonError},
};

use bitflags::bitflags;
use rustc_hash::{FxHashMap, FxHashSet};

use oxc_ast::{
    AstKind,
    ast::{
        Argument, ArrayExpressionElement, AssignmentTarget, BindingPattern, CallExpression,
        ChainElement, Class, ClassElement, Expression, FormalParameter, FormalParameterRest,
        FunctionBody, FunctionType, JSXAttribute, JSXAttributeItem, JSXAttributeName,
        JSXElementName, JSXExpression, JSXMemberExpression, JSXMemberExpressionObject,
        JSXOpeningElement, MethodDefinitionType, PropertyDefinitionType, PropertyKey, TSEnumMember,
        TSThisParameter, VariableDeclarator,
    },
};
use oxc_span::{GetSpan, Span};
use oxc_syntax::operator::AssignmentOperator;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        ecma_regex::EcmaRegex,
        estree_nodes::{annotated_span, is_expression},
        scope_manager::{self, DefinitionKind, VariableIndex},
        static_value::static_node_value,
    },
};

// #region ESTree view (package `ast`)

/// Removes parentheses, which ESTree does not have.
pub fn strip_parentheses(mut node: AstKind<'_>) -> AstKind<'_> {
    while let AstKind::ParenthesizedExpression(it) = node {
        node = AstKind::from_expression(&it.expression);
    }
    node
}

/// The ESTree node of an expression, which never is a pair of parentheses.
pub fn expression_kind<'a>(expression: &'a Expression<'a>) -> AstKind<'a> {
    strip_parentheses(AstKind::from_expression(expression))
}

/// The ESTree node of a call argument.
pub fn argument_kind<'a>(argument: &'a Argument<'a>) -> AstKind<'a> {
    match argument {
        Argument::SpreadElement(it) => AstKind::SpreadElement(it),
        _ => expression_kind(argument.to_expression()),
    }
}

pub fn chain_element_kind<'a>(element: &'a ChainElement<'a>) -> AstKind<'a> {
    match element {
        ChainElement::CallExpression(it) => AstKind::CallExpression(it),
        ChainElement::TSNonNullExpression(it) => AstKind::TSNonNullExpression(it),
        ChainElement::ComputedMemberExpression(it) => AstKind::ComputedMemberExpression(it),
        ChainElement::StaticMemberExpression(it) => AstKind::StaticMemberExpression(it),
        ChainElement::PrivateFieldExpression(it) => AstKind::PrivateFieldExpression(it),
    }
}

pub fn binding_pattern_kind<'a>(pattern: &'a BindingPattern<'a>) -> AstKind<'a> {
    match pattern {
        BindingPattern::BindingIdentifier(it) => AstKind::BindingIdentifier(it),
        BindingPattern::ObjectPattern(it) => AstKind::ObjectPattern(it),
        BindingPattern::ArrayPattern(it) => AstKind::ArrayPattern(it),
        BindingPattern::AssignmentPattern(it) => AstKind::AssignmentPattern(it),
    }
}

pub fn assignment_target_kind<'a>(
    target: &AssignmentTarget<'a>,
    ctx: &LintContext<'a>,
) -> AstKind<'a> {
    strip_parentheses(ctx.nodes().kind(target.node_id()))
}

pub fn property_key_kind<'a>(key: &PropertyKey<'a>, ctx: &LintContext<'a>) -> AstKind<'a> {
    strip_parentheses(ctx.nodes().kind(key.node_id()))
}

/// Whether both are the same node of the file.
pub fn is_same_node(a: AstKind<'_>, b: AstKind<'_>) -> bool {
    a.node_id() == b.node_id()
}

/// Whether a node is `as`, `satisfies`, `<T>x`, `x!` or `x<T>`.
///
/// Same as `Check.isTypeExpression`.
pub fn is_type_expression(node: AstKind<'_>) -> bool {
    matches!(node, AstKind::TSInstantiationExpression(_)) || is_type_assertion(node)
}

/// Same as `Check.isTypeAssertionExpression`, which leaves out `x<T>`.
fn is_type_assertion(node: AstKind<'_>) -> bool {
    matches!(
        node,
        AstKind::TSNonNullExpression(_)
            | AstKind::TSAsExpression(_)
            | AstKind::TSSatisfiesExpression(_)
            | AstKind::TSTypeAssertion(_)
    )
}

/// Same as `Check.isTypeOrChainExpression`.
pub fn is_type_or_chain_expression(node: AstKind<'_>) -> bool {
    matches!(node, AstKind::ChainExpression(_)) || is_type_expression(node)
}

/// Removes type assertions, `!`, `<T>` arguments and optional chains around an expression.
///
/// Same as `Extract.unwrap`.
pub fn unwrap(mut node: AstKind<'_>) -> AstKind<'_> {
    loop {
        node = match node {
            AstKind::ParenthesizedExpression(it) => AstKind::from_expression(&it.expression),
            AstKind::TSAsExpression(it) => AstKind::from_expression(&it.expression),
            AstKind::TSSatisfiesExpression(it) => AstKind::from_expression(&it.expression),
            AstKind::TSTypeAssertion(it) => AstKind::from_expression(&it.expression),
            AstKind::TSNonNullExpression(it) => AstKind::from_expression(&it.expression),
            AstKind::TSInstantiationExpression(it) => AstKind::from_expression(&it.expression),
            AstKind::ChainExpression(it) => chain_element_kind(&it.expression),
            _ => return node,
        };
    }
}

/// [`unwrap`] for a typed expression.
pub fn unwrap_expression<'a>(expression: &'a Expression<'a>) -> AstKind<'a> {
    unwrap(AstKind::from_expression(expression))
}

/// Parent of a node in the ESTree.
///
/// Skips the nodes that only Oxc has. A parameter with a default value stays, because it is an
/// `AssignmentPattern` in ESTree. The program is its own parent.
pub fn parent<'a>(node: AstKind<'a>, ctx: &LintContext<'a>) -> AstKind<'a> {
    let mut parent = ctx.nodes().parent_node(node.node_id()).kind();
    while match parent {
        AstKind::ParenthesizedExpression(_)
        | AstKind::FormalParameters(_)
        | AstKind::FormalParameterRest(_)
        | AstKind::CatchParameter(_) => true,
        AstKind::FormalParameter(it) => it.initializer.is_none(),
        _ => false,
    } {
        parent = ctx.nodes().parent_node(parent.node_id()).kind();
    }
    parent
}

/// Every ancestor in the ESTree, from the parent up to the program.
pub fn ancestors<'a, 'c>(
    node: AstKind<'a>,
    ctx: &'c LintContext<'a>,
) -> impl Iterator<Item = AstKind<'a>> + use<'a, 'c> {
    let mut current = Some(node);
    std::iter::from_fn(move || {
        current = match current? {
            AstKind::Program(_) => None,
            node => Some(parent(node, ctx)),
        };
        current
    })
}

/// Climbs over type expressions.
///
/// Returns the outermost type expression around `node`, or `node` itself, and the parent of that.
pub fn climb_type_expressions<'a>(
    node: AstKind<'a>,
    ctx: &LintContext<'a>,
) -> (AstKind<'a>, AstKind<'a>) {
    let mut child = node;
    loop {
        let above = parent(child, ctx);
        if !is_type_expression(above) {
            return (child, above);
        }
        child = above;
    }
}

/// Whether ESTree calls a node a function. Overloads and `declare function` are none.
///
/// Same as `Check.isFunction`.
pub fn is_function(node: AstKind<'_>) -> bool {
    match node {
        AstKind::ArrowFunctionExpression(_) => true,
        AstKind::Function(it) => {
            matches!(
                it.r#type,
                FunctionType::FunctionDeclaration | FunctionType::FunctionExpression
            )
        }
        _ => false,
    }
}

/// Same as `Check.isFunctionOrClass`.
pub fn is_function_or_class(node: AstKind<'_>) -> bool {
    matches!(node, AstKind::Class(_)) || is_function(node)
}

/// Innermost function around a node.
pub fn enclosing_function<'a>(node: AstKind<'a>, ctx: &LintContext<'a>) -> Option<AstKind<'a>> {
    ancestors(node, ctx).find(|kind| is_function(*kind))
}

/// Whether ESTree calls a node a `Property`, in an object or in a pattern.
pub fn is_property(node: AstKind<'_>) -> bool {
    matches!(
        node,
        AstKind::ObjectProperty(_)
            | AstKind::ObjectMethodProperty(_)
            | AstKind::BindingProperty(_)
            | AstKind::AssignmentTargetPropertyIdentifier(_)
            | AstKind::AssignmentTargetPropertyProperty(_)
    )
}

/// Name of a node that ESTree calls an `Identifier`.
pub fn identifier_name(node: AstKind<'_>) -> Option<&str> {
    match node {
        AstKind::IdentifierReference(it) => Some(it.name.as_str()),
        AstKind::BindingIdentifier(it) => Some(it.name.as_str()),
        AstKind::IdentifierName(it) => Some(it.name.as_str()),
        _ => None,
    }
}

/// `object` in `object.name`, `object[name]` and `object.#name`.
pub fn member_object(node: AstKind<'_>) -> Option<&Expression<'_>> {
    match node {
        AstKind::StaticMemberExpression(it) => Some(&it.object),
        AstKind::ComputedMemberExpression(it) => Some(&it.object),
        AstKind::PrivateFieldExpression(it) => Some(&it.object),
        _ => None,
    }
}

/// Text of a node, like `sourceCode.getText`.
pub fn text_of<'a>(node: AstKind<'a>, ctx: &LintContext<'a>) -> &'a str {
    ctx.source_range(node.span())
}

/// Name of the called function, or of the called method. Computed calls have none.
///
/// Same as `Extract.getCalleeName`.
pub fn callee_name<'a>(callee: &'a Expression<'a>) -> Option<&'a str> {
    match unwrap_expression(callee) {
        AstKind::IdentifierReference(it) => Some(it.name.as_str()),
        AstKind::StaticMemberExpression(it) => Some(it.property.name.as_str()),
        _ => None,
    }
}

/// An argument of a call. A spread or a missing one gives `None`.
pub fn argument<'a>(call: &'a CallExpression<'a>, index: usize) -> Option<&'a Expression<'a>> {
    call.arguments.get(index).and_then(Argument::as_expression)
}

/// Dotted name of an expression, such as `React.useState`. Other code gives its text.
///
/// Same as `Extract.getFullyQualifiedName`.
pub fn qualified_name<'a>(node: AstKind<'a>, ctx: &LintContext<'a>) -> Cow<'a, str> {
    let node = unwrap(node);
    if let Some(name) = identifier_name(node) {
        return Cow::Borrowed(name);
    }
    match node {
        AstKind::PrivateIdentifier(it) => Cow::Owned(format!("#{}", it.name)),
        AstKind::StaticMemberExpression(it) => {
            let object = qualified_name(AstKind::from_expression(&it.object), ctx);
            Cow::Owned(format!("{object}.{}", it.property.name))
        }
        AstKind::PrivateFieldExpression(it) => {
            let object = qualified_name(AstKind::from_expression(&it.object), ctx);
            Cow::Owned(format!("{object}.#{}", it.field.name))
        }
        _ => Cow::Borrowed(text_of(node, ctx)),
    }
}

/// A parameter as ESTree lists it. `this: T` is an ordinary identifier there.
#[derive(Clone, Copy)]
pub enum Param<'a> {
    This(&'a TSThisParameter<'a>),
    Formal(&'a FormalParameter<'a>),
    Rest(&'a FormalParameterRest<'a>),
}

impl<'a> Param<'a> {
    /// The name or pattern of a parameter without a default value.
    pub fn plain_pattern(self) -> Option<&'a BindingPattern<'a>> {
        match self {
            Self::Formal(it) if it.initializer.is_none() && !it.has_modifier() => Some(&it.pattern),
            _ => None,
        }
    }

    /// The name or pattern of a parameter, whether it has a default value or not.
    pub fn pattern(self) -> Option<&'a BindingPattern<'a>> {
        match self {
            Self::Formal(it) if !it.has_modifier() => Some(&it.pattern),
            _ => None,
        }
    }
}

impl GetSpan for Param<'_> {
    fn span(&self) -> Span {
        match self {
            Self::This(it) => it.span,
            Self::Formal(it) => it.span,
            Self::Rest(it) => it.span,
        }
    }
}

/// Parameters of a function in the order ESTree lists them.
pub fn params(function: AstKind<'_>) -> impl Iterator<Item = Param<'_>> {
    let (this_param, params) = match function {
        AstKind::Function(it) => (it.this_param.as_deref(), Some(&it.params)),
        AstKind::ArrowFunctionExpression(it) => (None, Some(&it.params)),
        _ => (None, None),
    };
    this_param.map(Param::This).into_iter().chain(params.into_iter().flat_map(|params| {
        params.items.iter().map(Param::Formal).chain(params.rest.as_deref().map(Param::Rest))
    }))
}

/// Whether both nodes are written the same, apart from spacing.
///
/// Same as `Compare.isEqual`. Only names, member accesses, calls and literals can be equal.
pub fn is_equal(a: AstKind<'_>, b: AstKind<'_>) -> bool {
    let unwrap_types = |node| if is_type_expression(node) { unwrap(node) } else { node };
    let (a, b) = (unwrap_types(strip_parentheses(a)), unwrap_types(strip_parentheses(b)));
    if is_same_node(a, b) {
        return true;
    }
    if let (Some(a), Some(b)) = (identifier_name(a), identifier_name(b)) {
        return a == b;
    }
    if let Some(is_equal) = are_literals_equal(a, b) {
        return is_equal;
    }
    match (a, b) {
        (AstKind::TemplateLiteral(a), AstKind::TemplateLiteral(b)) => {
            a.quasis.len() == b.quasis.len()
                && a.quasis.iter().zip(&b.quasis).all(|(a, b)| a.value.raw == b.value.raw)
                && a.expressions.iter().zip(&b.expressions).all(|(a, b)| {
                    is_equal(AstKind::from_expression(a), AstKind::from_expression(b))
                })
        }
        (AstKind::PrivateIdentifier(a), AstKind::PrivateIdentifier(b)) => a.name == b.name,
        (AstKind::ChainExpression(a), AstKind::ChainExpression(b)) => {
            is_equal(chain_element_kind(&a.expression), chain_element_kind(&b.expression))
        }
        (AstKind::StaticMemberExpression(a), AstKind::StaticMemberExpression(b)) => {
            a.optional == b.optional
                && a.property.name == b.property.name
                && are_expressions_equal(&a.object, &b.object)
        }
        (AstKind::PrivateFieldExpression(a), AstKind::PrivateFieldExpression(b)) => {
            a.optional == b.optional
                && a.field.name == b.field.name
                && are_expressions_equal(&a.object, &b.object)
        }
        (AstKind::ComputedMemberExpression(a), AstKind::ComputedMemberExpression(b)) => {
            a.optional == b.optional
                && are_expressions_equal(&a.expression, &b.expression)
                && are_expressions_equal(&a.object, &b.object)
        }
        (AstKind::CallExpression(a), AstKind::CallExpression(b)) => {
            a.optional == b.optional
                && a.arguments.len() == b.arguments.len()
                && are_expressions_equal(&a.callee, &b.callee)
                && a.arguments
                    .iter()
                    .zip(&b.arguments)
                    .all(|(a, b)| is_equal(argument_kind(a), argument_kind(b)))
        }
        (AstKind::ThisExpression(_), AstKind::ThisExpression(_)) => true,
        _ => false,
    }
}

fn are_expressions_equal(a: &Expression<'_>, b: &Expression<'_>) -> bool {
    is_equal(AstKind::from_expression(a), AstKind::from_expression(b))
}

/// Compares two literals by value, or returns `None` if one of them is no literal.
fn are_literals_equal(a: AstKind<'_>, b: AstKind<'_>) -> Option<bool> {
    let is_literal =
        |node: AstKind<'_>| node.is_literal() && !matches!(node, AstKind::TemplateLiteral(_));
    if !is_literal(a) || !is_literal(b) {
        return None;
    }
    Some(match (a, b) {
        (AstKind::StringLiteral(a), AstKind::StringLiteral(b)) => a.value == b.value,
        #[expect(clippy::float_cmp, reason = "the original uses `===`")]
        (AstKind::NumericLiteral(a), AstKind::NumericLiteral(b)) => a.value == b.value,
        (AstKind::BooleanLiteral(a), AstKind::BooleanLiteral(b)) => a.value == b.value,
        (AstKind::BigIntLiteral(a), AstKind::BigIntLiteral(b)) => a.value == b.value,
        (AstKind::RegExpLiteral(a), AstKind::RegExpLiteral(b)) => {
            a.regex.pattern.text == b.regex.pattern.text && a.regex.flags == b.regex.flags
        }
        (AstKind::NullLiteral(_), AstKind::NullLiteral(_)) => true,
        _ => false,
    })
}

// #endregion

// #region Settings (package `shared`)

/// When the React Compiler compiles a component, from `compilationMode` in the settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompilationMode {
    Off,
    Infer,
    Annotation,
    Syntax,
    All,
}

/// A name or a `/pattern/flags` from the settings or the options.
///
/// Same as `toRegExp`. [`NamePattern::matcher`] tests names with it.
#[derive(Debug, Clone)]
pub enum NamePattern {
    Name(String),
    Regex(EcmaRegex),
    /// The setting is missing.
    Never,
}

impl NamePattern {
    /// # Errors
    /// Returns the reason if the pattern is not valid. The original throws then.
    pub fn new(text: &str) -> Result<Self, String> {
        let regex = text.strip_prefix('/').and_then(|rest| rest.rsplit_once('/')).filter(
            |(pattern, flags)| {
                !pattern.is_empty()
                    && !pattern.contains(['\n', '\r', '\u{2028}', '\u{2029}'])
                    && flags.bytes().all(|flag| flag.is_ascii_alphabetic())
            },
        );
        match regex {
            Some((pattern, flags)) => EcmaRegex::new(pattern, flags).map(Self::Regex),
            None => Ok(Self::Name(text.to_string())),
        }
    }

    pub fn matcher(&self) -> NameMatcher<'_> {
        NameMatcher { pattern: self, last_index: Cell::new(0) }
    }
}

/// Tests the names of one file against a [`NamePattern`].
pub struct NameMatcher<'p> {
    pattern: &'p NamePattern,
    last_index: Cell<usize>,
}

impl NameMatcher<'_> {
    pub fn is_match(&self, name: &str) -> bool {
        match self.pattern {
            NamePattern::Name(expected) => expected == name,
            NamePattern::Regex(regex) => regex.test(name, &self.last_index),
            NamePattern::Never => false,
        }
    }
}

/// The `react-x` settings. One value of a wrong type makes the original drop all of them.
fn settings_object<'c>(
    ctx: &'c LintContext<'_>,
) -> Option<&'c serde_json::Map<String, serde_json::Value>> {
    const NAMES: [&str; 7] = [
        "importSource",
        "compilationMode",
        "polymorphicPropName",
        "version",
        "additionalRefHooks",
        "additionalStateHooks",
        "additionalEffectHooks",
    ];
    let settings = ctx.settings().json.as_ref()?.get("react-x")?.as_object()?;
    let has_strings =
        NAMES.iter().all(|name| settings.get(*name).is_none_or(serde_json::Value::is_string));
    let mode = settings.get("compilationMode").and_then(serde_json::Value::as_str);
    (has_strings
        && mode.is_none_or(|mode| matches!(mode, "infer" | "annotation" | "syntax" | "all")))
    .then_some(settings)
}

/// One of the `react-x` settings.
///
/// Rules that need no more than that call it. [`Settings`] prepares the ones with patterns.
pub fn setting<'c>(name: &str, ctx: &'c LintContext<'_>) -> Option<&'c str> {
    settings_object(ctx)?.get(name)?.as_str()
}

/// Settings under the key `react-x`, with the defaults of the original filled in.
pub struct Settings<'c> {
    version: Option<&'c str>,
    folder: &'c Path,
    pub import_source: &'c str,
    pub compilation_mode: CompilationMode,
    pub additional_ref_hooks: NamePattern,
    pub additional_state_hooks: NamePattern,
    pub additional_effect_hooks: NamePattern,
}

impl<'c> Settings<'c> {
    /// Same as `getSettingsFromContext`. One value of a wrong type resets all settings.
    pub fn from_context(ctx: &'c LintContext<'_>) -> Self {
        let settings = settings_object(ctx);
        let get = |name: &str| settings.and_then(|settings| settings.get(name)?.as_str());
        // The original crashes on a pattern that is not valid
        let hooks = |name: &str| {
            get(name).and_then(|text| NamePattern::new(text).ok()).unwrap_or(NamePattern::Never)
        };
        Self {
            version: get("version"),
            folder: ctx.cwd(),
            import_source: get("importSource").unwrap_or("react"),
            compilation_mode: match get("compilationMode") {
                Some("infer") => CompilationMode::Infer,
                Some("annotation") => CompilationMode::Annotation,
                Some("syntax") => CompilationMode::Syntax,
                Some("all") => CompilationMode::All,
                _ => CompilationMode::Off,
            },
            additional_ref_hooks: hooks("additionalRefHooks"),
            additional_state_hooks: hooks("additionalStateHooks"),
            additional_effect_hooks: hooks("additionalEffectHooks"),
        }
    }

    /// Whether the React version comes before `<major>.0.0`.
    ///
    /// The original crashes if the version is not valid. Here it counts as old, which turns off
    /// the rules about new versions.
    pub fn is_react_below(&self, major: u32) -> bool {
        compare_installed(self.version, self.folder, &format!("{major}.0.0"))
            .is_none_or(Ordering::is_lt)
    }
}

/// How the React version of the project stands to another one: `compare` of `compare-versions`.
///
/// Rules about one version call it. The version is the one from the settings, or the installed one.
///
/// @returns `None` for a setting that is not a version. The original crashes on it.
pub fn compare_react(version: &str, ctx: &LintContext<'_>) -> Option<Ordering> {
    compare_installed(setting("version", ctx), ctx.cwd(), version)
}

fn compare_installed(setting: Option<&str>, folder: &Path, version: &str) -> Option<Ordering> {
    match setting {
        None | Some("" | "detect") => compare_versions(&installed_react_version(folder), version),
        Some(own) => compare_versions(own, version),
    }
}

/// Version of the `react` package that a file in the folder of the linter would import.
///
/// Same as `getReactVersion`, which the original also calls once per process. An editor has one
/// process for several projects, so this keeps one version per folder.
fn installed_react_version(folder: &Path) -> Arc<str> {
    static VERSIONS: LazyLock<Mutex<FxHashMap<PathBuf, Arc<str>>>> = LazyLock::new(Mutex::default);
    let mut versions = VERSIONS.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(version) = versions.get(folder) {
        return Arc::clone(version);
    }
    let read_version = |folder: &Path| {
        let manifest =
            std::fs::read_to_string(folder.join("node_modules/react/package.json")).ok()?;
        let manifest: serde_json::Value = serde_json::from_str(&manifest).ok()?;
        manifest.get("version")?.as_str().map(Arc::from)
    };
    let version = folder.ancestors().find_map(read_version).unwrap_or_else(|| Arc::from("19.3.0"));
    versions.insert(folder.to_path_buf(), Arc::clone(&version));
    version
}

/// `compare(a, b)` of the `compare-versions` package.
///
/// @returns `None` where the package throws because a text is not a version.
fn compare_versions(a: &str, b: &str) -> Option<Ordering> {
    let pattern = lazy_regex::regex!(
        r"(?i-u)^[v^~<>=]*?([0-9]+)(?:\.([x*]|[0-9]+)(?:\.([x*]|[0-9]+)(?:\.([x*]|[0-9]+))?(?:-([0-9a-z\-]+(?:\.[0-9a-z\-]+)*))?(?:\+[0-9a-z\-]+(?:\.[0-9a-z\-]+)*)?)?)?$"
    );
    let a = pattern.captures(a)?;
    let b = pattern.captures(b)?;
    let part = |captures: &lazy_regex::Captures, index: usize| {
        captures.get(index).map_or_else(|| "0".to_string(), |found| found.as_str().to_string())
    };
    let compare = |a: &str, b: &str| {
        let is_wildcard = |text: &str| matches!(text, "*" | "x" | "X");
        if is_wildcard(a) || is_wildcard(b) {
            return Ordering::Equal;
        }
        match (a.parse::<u64>(), b.parse::<u64>()) {
            (Ok(a), Ok(b)) => a.cmp(&b),
            _ => a.cmp(b),
        }
    };
    for index in 1..=4 {
        let order = compare(&part(&a, index), &part(&b, index));
        if order.is_ne() {
            return Some(order);
        }
    }
    // A pre-release comes before its release
    Some(match (a.get(5), b.get(5)) {
        (Some(a), Some(b)) => {
            let a: Vec<&str> = a.as_str().split('.').collect();
            let b: Vec<&str> = b.as_str().split('.').collect();
            (0..a.len().max(b.len()))
                .map(|i| compare(a.get(i).unwrap_or(&"0"), b.get(i).unwrap_or(&"0")))
                .find(|order| order.is_ne())
                .unwrap_or(Ordering::Equal)
        }
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    })
}

// #endregion

// #region Variables (package `var`)

/// Finds a variable by name from the scope of a node, like `findVariable`.
pub fn find_variable<'a>(
    name: &str,
    node: AstKind<'a>,
    ctx: &LintContext<'a>,
) -> Option<VariableIndex> {
    let scopes = ctx.scope_manager();
    scopes.variable_by_name(scopes.scope_of(node.node_id(), ctx), name)
}

/// Where a variable gets its value from. The variants follow the definition types of ESLint.
#[derive(Clone, Copy)]
pub enum Definition<'a> {
    Variable(&'a VariableDeclarator<'a>),
    /// A function, class or enum. It is its own value.
    Declaration(AstKind<'a>),
    EnumMember(&'a TSEnumMember<'a>),
    /// Holds the function that takes the parameter.
    Parameter(AstKind<'a>),
    /// Holds the import specifier.
    Import(AstKind<'a>),
    /// A caught error, a type or a namespace.
    Other,
}

impl<'a> Definition<'a> {
    fn new(definition: &scope_manager::Definition, ctx: &LintContext<'a>) -> Self {
        let node = ctx.nodes().kind(definition.node);
        match (definition.kind, node) {
            (_, AstKind::VariableDeclarator(it)) => Self::Variable(it),
            (_, AstKind::TSEnumMember(it)) => Self::EnumMember(it),
            (
                DefinitionKind::FunctionName
                | DefinitionKind::ClassName
                | DefinitionKind::TsEnumName,
                _,
            ) => Self::Declaration(node),
            (DefinitionKind::Parameter, _) => Self::Parameter(node),
            (DefinitionKind::ImportBinding, _) => Self::Import(node),
            _ => Self::Other,
        }
    }

    /// The expression or declaration that a variable stands for, if the file shows it.
    ///
    /// Same as `projectBinding(definition, "value")`.
    pub fn value(self) -> Option<AstKind<'a>> {
        match self {
            // `const { a } = b` does not show the value of `a`
            Self::Variable(it) if !it.id.is_binding_identifier() => None,
            Self::Variable(it) => it.init.as_ref().map(expression_kind),
            Self::Declaration(node) => Some(node),
            Self::EnumMember(it) => it.initializer.as_ref().map(expression_kind),
            Self::Parameter(_) | Self::Import(_) | Self::Other => None,
        }
    }

    /// The closest node that the variable comes from.
    ///
    /// Same as `projectBinding(definition, "origin")`.
    pub fn origin(self) -> Option<AstKind<'a>> {
        match self {
            Self::Variable(it) => it.init.as_ref().map(expression_kind),
            Self::Parameter(function) => is_function(function).then_some(function),
            Self::Import(node) => Some(node),
            _ => self.value(),
        }
    }
}

/// All definitions of a variable, in source order. A global has none.
pub fn definitions<'a>(
    variable: VariableIndex,
    ctx: &LintContext<'a>,
) -> impl DoubleEndedIterator<Item = Definition<'a>> {
    let definitions = &ctx.scope_manager().variables[variable].defs;
    definitions.iter().map(|definition| Definition::new(definition, ctx))
}

/// First definition of the variable that an identifier names, like `resolve` with `at: 0`.
pub fn first_definition<'a>(node: AstKind<'a>, ctx: &LintContext<'a>) -> Option<Definition<'a>> {
    definitions(find_variable(identifier_name(node)?, node, ctx)?, ctx).next()
}

/// Last definition of the variable that an identifier names, like `resolve` with `at: -1`.
pub fn last_definition<'a>(node: AstKind<'a>, ctx: &LintContext<'a>) -> Option<Definition<'a>> {
    definitions(find_variable(identifier_name(node)?, node, ctx)?, ctx).next_back()
}

/// Whether a name is not declared anywhere, so it means the global.
fn is_unshadowed_global<'a>(node: AstKind<'a>, name: &str, ctx: &LintContext<'a>) -> bool {
    find_variable(name, node, ctx)
        .is_none_or(|variable| ctx.scope_manager().variables[variable].defs.is_empty())
}

/// Module that a name was imported or required from.
///
/// Same as `resolveImportSource`. `scope_node` gives the scope where the search starts.
pub fn import_source<'a>(
    name: &'a str,
    scope_node: AstKind<'a>,
    ctx: &LintContext<'a>,
) -> Option<&'a str> {
    let mut name = name;
    let mut seen = Vec::new();
    loop {
        // `const a = b; const b = a;` has no source
        if seen.contains(&name) {
            return None;
        }
        seen.push(name);
        let definition = definitions(find_variable(name, scope_node, ctx)?, ctx).next_back()?;
        let init = match definition {
            Definition::Variable(it) => unwrap_expression(it.init.as_ref()?),
            Definition::Import(node) => {
                return match parent(node, ctx) {
                    AstKind::ImportDeclaration(it) => it.source.value.as_str(),
                    _ => None,
                };
            }
            _ => return None,
        };
        name = match init {
            // `const x = Source.x`
            _ if let Some(AstKind::IdentifierReference(object)) =
                member_object(init).map(expression_kind) =>
            {
                object.name.as_str()
            }
            // `const { x } = Source`
            AstKind::IdentifierReference(it) => it.name.as_str(),
            _ => return required_module(init),
        };
    }
}

/// `"react"` in `require("react")` and `require("react").x`.
fn required_module(node: AstKind<'_>) -> Option<&str> {
    match unwrap(node) {
        AstKind::CallExpression(call) => {
            let AstKind::IdentifierReference(callee) = unwrap_expression(&call.callee) else {
                return None;
            };
            match argument_kind(call.arguments.first()?) {
                AstKind::StringLiteral(source) if callee.name == "require" => source.value.as_str(),
                _ => None,
            }
        }
        node => required_module(AstKind::from_expression(member_object(node)?)),
    }
}

/// Whether a name comes from the React package. A name `React` always does.
///
/// Same as `isInitializedFromReact`.
pub fn is_from_react<'a>(
    name: &'a str,
    scope_node: AstKind<'a>,
    react_source: &str,
    ctx: &LintContext<'a>,
) -> bool {
    name.eq_ignore_ascii_case("react")
        || import_source(name, scope_node, ctx)
            .is_some_and(|source| source.starts_with(react_source))
}

/// Whether a name comes from React Native, by its module or by its spelling.
///
/// Same as `isInitializedFromReactNative`.
pub fn is_from_react_native<'a>(
    name: &'a str,
    scope_node: AstKind<'a>,
    ctx: &LintContext<'a>,
) -> bool {
    ["react_native", "reactnative", "rn"].iter().any(|own| name.eq_ignore_ascii_case(own))
        || import_source(name, scope_node, ctx)
            .is_some_and(|source| source.starts_with("react-native"))
}

/// What an expression makes, for rules about values that change on every render.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ObjectKind {
    Jsx,
    Array,
    Plain,
    Class,
    Instance,
    Function,
    RegExp,
    /// A call that could return anything.
    Unknown,
}

/// An [`ObjectKind`] with the node that makes it.
#[derive(Clone, Copy)]
pub struct ObjectType<'a> {
    pub kind: ObjectKind,
    pub node: AstKind<'a>,
}

impl ObjectType<'_> {
    /// Whether the object is the result of a Hook call, which can be the same on every render.
    pub fn is_from_hook(self) -> bool {
        matches!(self.node, AstKind::CallExpression(call) if is_hook_call(call))
    }
}

/// Words that messages use for an expression, such as `arrow function expression`.
///
/// Same as `getHumanReadableKind`, which splits the ESTree type of a node into words. Covers every
/// node that [`object_type`] finds an object for, and every node that it looks through.
pub fn human_readable_kind(node: AstKind<'_>) -> &'static str {
    match node {
        AstKind::ArrayExpression(_) => "array expression",
        AstKind::ArrowFunctionExpression(_) => "arrow function expression",
        AstKind::AssignmentExpression(_) => "assignment expression",
        AstKind::CallExpression(_) => "call expression",
        AstKind::ChainExpression(_) => "chain expression",
        AstKind::Class(it) if it.is_declaration() => "class declaration",
        AstKind::Class(_) => "class expression",
        AstKind::ConditionalExpression(_) => "conditional expression",
        AstKind::Function(it) if it.is_declaration() => "function declaration",
        AstKind::Function(_) => "function expression",
        AstKind::IdentifierReference(_) => "identifier",
        AstKind::JSXElement(_) => "jsx element",
        AstKind::JSXFragment(_) => "jsx fragment",
        AstKind::LogicalExpression(_) => "logical expression",
        AstKind::NewExpression(_) => "new expression",
        AstKind::ObjectExpression(_) => "object expression",
        AstKind::RegExpLiteral(_) => "regexp literal",
        AstKind::SequenceExpression(_) => "sequence expression",
        AstKind::TSAsExpression(_) => "ts as expression",
        AstKind::TSInstantiationExpression(_) => "ts instantiation expression",
        AstKind::TSNonNullExpression(_) => "ts non null expression",
        AstKind::TSSatisfiesExpression(_) => "ts satisfies expression",
        AstKind::TSTypeAssertion(_) => "ts type assertion",
        AstKind::ThisExpression(_) => "this expression",
        _ => "member expression",
    }
}

/// Finds out whether an expression makes a new object, function or other reference.
///
/// Same as `resolveObjectType` with its default options, which follow a variable to its last
/// definition in the same scope only.
pub fn object_type<'a>(node: AstKind<'a>, ctx: &LintContext<'a>) -> Option<ObjectType<'a>> {
    object_type_inner(node, &mut Vec::new(), ctx)
}

fn object_type_inner<'a>(
    node: AstKind<'a>,
    seen: &mut Vec<AstKind<'a>>,
    ctx: &LintContext<'a>,
) -> Option<ObjectType<'a>> {
    let node = strip_parentheses(node);
    let found = |kind| Some(ObjectType { kind, node });
    // Both sides of a branch start with the same `seen`
    let either = |a: &'a Expression<'a>, b: &'a Expression<'a>| {
        object_type_inner(AstKind::from_expression(a), &mut seen.clone(), ctx)
            .or_else(|| object_type_inner(AstKind::from_expression(b), &mut seen.clone(), ctx))
    };
    match node {
        AstKind::JSXElement(_) | AstKind::JSXFragment(_) => found(ObjectKind::Jsx),
        AstKind::ArrayExpression(_) => found(ObjectKind::Array),
        AstKind::ObjectExpression(_) => found(ObjectKind::Plain),
        AstKind::Class(_) => found(ObjectKind::Class),
        AstKind::NewExpression(_) | AstKind::ThisExpression(_) => found(ObjectKind::Instance),
        _ if is_function(node) => found(ObjectKind::Function),
        AstKind::RegExpLiteral(_) => found(ObjectKind::RegExp),
        AstKind::IdentifierReference(it) => {
            if seen.iter().any(|other| is_same_node(*other, node)) {
                return None;
            }
            seen.push(node);
            // Only the innermost scope counts
            let scopes = ctx.scope_manager();
            let scope = scopes.scope_of(it.node_id(), ctx);
            let variable = scopes.variable_in(scope, &it.name)?;
            object_type_inner(definitions(variable, ctx).next_back()?.value()?, seen, ctx)
        }
        AstKind::StaticMemberExpression(_)
        | AstKind::ComputedMemberExpression(_)
        | AstKind::PrivateFieldExpression(_) => {
            object_type_inner(AstKind::from_expression(member_object(node)?), seen, ctx)
        }
        AstKind::AssignmentExpression(it) => {
            object_type_inner(AstKind::from_expression(&it.right), seen, ctx)
        }
        AstKind::LogicalExpression(it) => either(&it.left, &it.right),
        AstKind::ConditionalExpression(it) => either(&it.consequent, &it.alternate),
        AstKind::SequenceExpression(it) => {
            object_type_inner(AstKind::from_expression(it.expressions.last()?), seen, ctx)
        }
        AstKind::CallExpression(call) => called_object_kind(call, ctx).and_then(found),
        _ if is_type_or_chain_expression(node) => object_type_inner(
            match node {
                AstKind::ChainExpression(it) => chain_element_kind(&it.expression),
                _ => unwrap(node),
            },
            seen,
            ctx,
        ),
        _ => None,
    }
}

/// What a call returns, as far as its name shows it.
fn called_object_kind<'a>(
    call: &'a CallExpression<'a>,
    ctx: &LintContext<'a>,
) -> Option<ObjectKind> {
    let callee = unwrap_expression(&call.callee);
    if let AstKind::IdentifierReference(it) = callee {
        let kind = match it.name.as_str() {
            // These return primitives, and the original does not check for a shadowed name here
            "Boolean" | "String" | "Number" => return None,
            "Object" => ObjectKind::Plain,
            "Array" => ObjectKind::Array,
            "RegExp" => ObjectKind::RegExp,
            _ => return Some(ObjectKind::Unknown),
        };
        let is_global = is_unshadowed_global(callee, &it.name, ctx);
        return Some(if is_global { kind } else { ObjectKind::Unknown });
    }
    if let AstKind::StaticMemberExpression(it) = callee
        && let AstKind::IdentifierReference(object) = expression_kind(&it.object)
        && is_unshadowed_global(AstKind::IdentifierReference(object), &object.name, ctx)
    {
        return Some(match (object.name.as_str(), it.property.name.as_str()) {
            ("Array", "from" | "of") => ObjectKind::Array,
            ("Object", "create" | "assign" | "fromEntries") => ObjectKind::Plain,
            _ => ObjectKind::Unknown,
        });
    }
    Some(ObjectKind::Unknown)
}

/// Whether two assignment targets mean the same variable or member.
///
/// Same as `isAssignmentTargetEqual`.
pub fn is_same_assignment_target<'a>(
    a: AstKind<'a>,
    b: AstKind<'a>,
    ctx: &LintContext<'a>,
) -> bool {
    let unwrap_types = |node| if is_type_expression(node) { unwrap(node) } else { node };
    let (a, b) = (unwrap_types(strip_parentheses(a)), unwrap_types(strip_parentheses(b)));
    if identifier_name(a).is_some() && identifier_name(b).is_some() {
        return has_same_provenance(a, b, ctx);
    }
    is_equal(a, b) || has_same_provenance(a, b, ctx)
}

/// Whether two expressions give the same value because their variables come from the same place.
///
/// Same as `isProvenanceEqual`.
pub fn has_same_provenance<'a>(a: AstKind<'a>, b: AstKind<'a>, ctx: &LintContext<'a>) -> bool {
    let unwrap_node = |node| {
        let node = strip_parentheses(node);
        let node = if is_type_expression(node) { unwrap(node) } else { node };
        match node {
            AstKind::ChainExpression(it) => chain_element_kind(&it.expression),
            _ => node,
        }
    };
    let (a, b) = (unwrap_node(a), unwrap_node(b));
    if is_same_node(a, b) {
        return true;
    }
    if let (Some(a_name), Some(b_name)) = (identifier_name(a), identifier_name(b)) {
        return have_same_variable((a, a_name), (b, b_name), ctx);
    }
    if let Some(is_equal) = are_literals_equal(a, b) {
        return is_equal;
    }
    let has_same_object = |a: &'a Expression<'a>, b: &'a Expression<'a>| {
        has_same_provenance(AstKind::from_expression(a), AstKind::from_expression(b), ctx)
    };
    match (a, b) {
        (AstKind::StaticMemberExpression(a), AstKind::StaticMemberExpression(b)) => {
            a.optional == b.optional
                && a.property.name == b.property.name
                && has_same_object(&a.object, &b.object)
        }
        (AstKind::PrivateFieldExpression(a), AstKind::PrivateFieldExpression(b)) => {
            a.optional == b.optional
                && a.field.name == b.field.name
                && has_same_object(&a.object, &b.object)
        }
        (AstKind::ComputedMemberExpression(a), AstKind::ComputedMemberExpression(b)) => {
            a.optional == b.optional
                && has_same_object(&a.expression, &b.expression)
                && has_same_object(&a.object, &b.object)
        }
        (AstKind::ThisExpression(_), AstKind::ThisExpression(_)) => {
            let this_owner = |node| {
                ancestors(node, ctx).find(|kind| {
                    matches!(
                        kind,
                        AstKind::Function(_) | AstKind::ClassBody(_) | AstKind::Program(_)
                    )
                })
            };
            let scope_of = |node: AstKind<'a>| ctx.scope_manager().scope_of(node.node_id(), ctx);
            scope_of(a) == scope_of(b)
                || this_owner(a).map(|it| it.node_id()) == this_owner(b).map(|it| it.node_id())
        }
        _ => static_node_value(a, ctx)
            .is_some_and(|a| static_node_value(b, ctx).is_some_and(|b| a.is_strictly_equal(&b))),
    }
}

/// Compares the variables of two identifiers.
///
/// The same parameter of two equal calls counts as one variable. So do the variables of two
/// `for...of` loops over the same thing.
fn have_same_variable<'a>(
    (a, a_name): (AstKind<'a>, &str),
    (b, b_name): (AstKind<'a>, &str),
    ctx: &LintContext<'a>,
) -> bool {
    let (a_variable, b_variable) = (find_variable(a_name, a, ctx), find_variable(b_name, b, ctx));
    let is_same_variable = a_variable.is_some() && a_variable == b_variable;
    let (Some(a_definition), Some(b_definition)) =
        (first_definition(a, ctx), first_definition(b, ctx))
    else {
        return is_same_variable;
    };

    let callback = |definition: Definition<'a>| {
        let function = definition.origin().filter(|node| is_function(*node))?;
        match parent(function, ctx) {
            AstKind::CallExpression(call) => Some((function, call)),
            _ => None,
        }
    };
    if let (Some((a_function, a_call)), Some((b_function, b_call))) =
        (callback(a_definition), callback(b_definition))
    {
        let position = |function, name| {
            params(function).position(|param| match param {
                Param::This(_) => name == "this",
                _ => param
                    .plain_pattern()
                    .and_then(BindingPattern::get_identifier_name)
                    .is_some_and(|param| param == name),
            })
        };
        let position_of_a = position(a_function, a_name);
        return are_expressions_equal(&a_call.callee, &b_call.callee)
            && position_of_a.is_some()
            && position_of_a == position(b_function, b_name);
    }

    let for_of = |definition: Definition<'a>| {
        let Definition::Variable(it) = definition else { return None };
        match parent(parent(AstKind::VariableDeclarator(it), ctx), ctx) {
            AstKind::ForOfStatement(it) => Some(it),
            _ => None,
        }
    };
    if let (Some(a_loop), Some(b_loop)) = (for_of(a_definition), for_of(b_definition)) {
        return are_expressions_equal(&a_loop.right, &b_loop.right)
            && (a_loop.node_id() != b_loop.node_id() || is_same_variable);
    }
    is_same_variable
}

// #endregion

// #region JSX (package `jsx`)

fn member_name(node: &JSXMemberExpression<'_>) -> String {
    let object = match &node.object {
        JSXMemberExpressionObject::IdentifierReference(it) => it.name.to_string(),
        JSXMemberExpressionObject::MemberExpression(it) => member_name(it),
        JSXMemberExpressionObject::ThisExpression(_) => "this".to_string(),
    };
    format!("{object}.{}", node.property.name)
}

/// Name of an element as written, such as `div`, `Foo.Bar` or `svg:rect`.
///
/// Same as `getElementFullType`.
pub fn element_name<'a>(element: &'a JSXOpeningElement<'a>) -> Cow<'a, str> {
    match &element.name {
        JSXElementName::Identifier(it) => Cow::Borrowed(it.name.as_str()),
        JSXElementName::IdentifierReference(it) => Cow::Borrowed(it.name.as_str()),
        JSXElementName::NamespacedName(it) => {
            Cow::Owned(format!("{}:{}", it.namespace.name, it.name.name))
        }
        JSXElementName::MemberExpression(it) => Cow::Owned(member_name(it)),
        JSXElementName::ThisExpression(_) => Cow::Borrowed("this"),
    }
}

/// Whether an attribute has a plain name, without a namespace.
///
/// Same as `isPlainAttribute`.
pub fn is_plain_attribute(attribute: &JSXAttribute<'_>, name: &str) -> bool {
    matches!(&attribute.name, JSXAttributeName::Identifier(it) if it.name == name)
}

/// Last attribute with a plain name.
pub fn find_plain_attribute<'a>(
    element: &'a JSXOpeningElement<'a>,
    name: &str,
) -> Option<&'a JSXAttribute<'a>> {
    element
        .attributes
        .iter()
        .rev()
        .filter_map(JSXAttributeItem::as_attribute)
        .find(|attribute| is_plain_attribute(attribute, name))
}

/// The ESTree node inside `{}`, or `None` if the braces are empty.
pub fn jsx_expression_kind<'a>(expression: &'a JSXExpression<'a>) -> Option<AstKind<'a>> {
    expression.as_expression().map(expression_kind)
}

/// Whether a node is a child in `createElement(type, props, ...children)`.
///
/// Same as `isCreateElementChildrenArgument`.
fn is_create_element_child<'a>(node: AstKind<'a>, ctx: &LintContext<'a>) -> bool {
    let Some(AstKind::CallExpression(call)) =
        ancestors(node, ctx).find(|kind| !is_type_or_chain_expression(*kind))
    else {
        return false;
    };
    let target = unwrap(node);
    call.arguments
        .iter()
        .skip(2)
        .any(|argument| is_same_node(unwrap(argument_kind(argument)), target))
        && is_api_call(AstKind::CallExpression(call), "createElement", ctx)
}

/// Whether a node sits in the props object of a `createElement` call.
///
/// Same as `isInsideCreateElementProps`, which compares the closest call with the closest object.
pub fn is_inside_create_element_props<'a>(node: AstKind<'a>, ctx: &LintContext<'a>) -> bool {
    let Some(AstKind::CallExpression(call)) =
        ancestors(node, ctx).find(|kind| is_api_call(*kind, "createElement", ctx))
    else {
        return false;
    };
    let Some(props) = call.arguments.get(1) else { return false };
    ancestors(node, ctx)
        .find(|kind| matches!(kind, AstKind::ObjectExpression(_)))
        .is_some_and(|object| is_same_node(object, unwrap(argument_kind(props))))
}

// #endregion

// #region React APIs (package `core`)

/// Whether a node reads the React API `api`, such as `createRef` or `Children.count`.
///
/// Same as `isAPI`. Only names count: `React.createRef`, `x.createRef` and `createRef` all match,
/// no matter where they come from. Text also counts, so `(new a.createRef)()` matches.
pub fn is_api(node: AstKind<'_>, api: &str, ctx: &LintContext<'_>) -> bool {
    let (rest, last) = match api.rsplit_once('.') {
        Some((rest, last)) => (Some(rest), last),
        None => (None, api),
    };
    match unwrap(node) {
        AstKind::IdentifierReference(it) => it.name == api,
        AstKind::StaticMemberExpression(it) => {
            it.property.name == last
                && rest.is_none_or(|rest| is_api(AstKind::from_expression(&it.object), rest, ctx))
        }
        // ESTree has a member expression for `React.Children` after `implements`
        AstKind::TSQualifiedName(it) => {
            it.right.name == last
                && rest.is_none_or(|rest| is_api(ctx.nodes().kind(it.left.node_id()), rest, ctx))
        }
        // `#name` never equals an API name
        AstKind::PrivateFieldExpression(_) => false,
        node => {
            let text = ctx.source_range(node.span());
            text.strip_suffix(api).is_some_and(|before| before.is_empty() || before.ends_with('.'))
        }
    }
}

/// Whether a node calls the React API `api`. Same as `isAPICall`.
pub fn is_api_call(node: AstKind<'_>, api: &str, ctx: &LintContext<'_>) -> bool {
    matches!(node, AstKind::CallExpression(it)
        if is_api(AstKind::from_expression(&it.callee), api, ctx))
}

/// Span of `count` in `Children.count`, if a node reads the API `api` as a member.
///
/// The `no-children-*` rules call it for every member expression. ESTree also uses a member
/// expression after `implements` and for what an interface extends, where Oxc has a qualified
/// name.
pub fn member_api_property(node: AstKind<'_>, api: &str, ctx: &LintContext<'_>) -> Option<Span> {
    match node {
        AstKind::StaticMemberExpression(it) if is_api(node, api, ctx) => Some(it.property.span),
        AstKind::TSQualifiedName(it)
            if is_api(node, api, ctx)
                && ctx
                    .nodes()
                    .ancestor_kinds(it.node_id())
                    .find(|kind| !matches!(kind, AstKind::TSQualifiedName(_)))
                    .is_some_and(|kind| {
                        matches!(
                            kind,
                            AstKind::TSClassImplements(_) | AstKind::TSInterfaceHeritage(_)
                        )
                    }) =>
        {
            Some(it.right.span)
        }
        _ => None,
    }
}

// #endregion

// #region Names of functions and classes (package `core`)

/// A property key that reads as a name: `a`, `"a"` or `["a"]`, but not `[a]`.
fn literal_key_name(key: &PropertyKey) -> Option<(Span, String)> {
    match key {
        PropertyKey::StaticIdentifier(name) => Some((name.span, name.name.to_string())),
        PropertyKey::StaticStringLiteral(literal) => {
            Some((literal.span, literal.value.display().to_string()))
        }
        _ => match key.as_expression()?.without_parentheses() {
            Expression::StringLiteral(literal) => {
                Some((literal.span, literal.value.display().to_string()))
            }
            _ => None,
        },
    }
}

/// The name of the left side of an assignment, and the node that stands for it.
fn assignment_name(left: &AssignmentTarget) -> Option<(Span, String)> {
    match left {
        AssignmentTarget::AssignmentTargetIdentifier(name) => {
            Some((name.span, name.name.to_string()))
        }
        AssignmentTarget::StaticMemberExpression(member) => {
            Some((member.span, member.property.name.to_string()))
        }
        AssignmentTarget::ComputedMemberExpression(member) => {
            match member.expression.without_parentheses() {
                Expression::StringLiteral(literal) => {
                    Some((member.span, literal.value.display().to_string()))
                }
                _ => None,
            }
        }
        _ => None,
    }
}

/// The name that the value of a call ends up with, and where it is written.
///
/// The naming rules call it. It walks out through conditions, objects and arguments, and takes
/// the name of the outermost property of an object literal that it passes.
pub fn naming_target<'a>(call: AstKind<'a>, ctx: &LintContext<'a>) -> Option<(Span, String)> {
    let mut node = call;
    let mut property_target = None;
    loop {
        let is_node = |expression: &Expression| is_expression(expression, node.node_id());
        let above = parent(node, ctx);
        match above {
            AstKind::ObjectProperty(property) => {
                if !is_node(&property.value) {
                    return None;
                }
                let target = literal_key_name(&property.key)?;
                property_target.get_or_insert(target);
            }
            AstKind::VariableDeclarator(declarator) => {
                let BindingPattern::BindingIdentifier(id) = &declarator.id else { return None };
                let span = annotated_span(&declarator.id, declarator.type_annotation.as_deref());
                return property_target.or_else(|| Some((span, id.name.to_string())));
            }
            AstKind::AssignmentExpression(assignment) => {
                let target = assignment_name(&assignment.left)?;
                return property_target.or(Some(target));
            }
            AstKind::PropertyDefinition(property) => {
                let target = literal_key_name(&property.key)?;
                return property_target.or(Some(target));
            }
            AstKind::ConditionalExpression(_)
            | AstKind::LogicalExpression(_)
            | AstKind::AwaitExpression(_)
            | AstKind::ObjectExpression(_) => {}
            _ if is_type_or_chain_expression(above) => {}
            AstKind::SequenceExpression(sequence) => {
                if !sequence.expressions.last().is_some_and(is_node) {
                    return None;
                }
            }
            AstKind::CallExpression(outer) => {
                if !outer.arguments.iter().filter_map(Argument::as_expression).any(is_node) {
                    return None;
                }
            }
            AstKind::NewExpression(outer) => {
                if !outer.arguments.iter().filter_map(Argument::as_expression).any(is_node) {
                    return None;
                }
            }
            _ => return None,
        }
        node = above;
    }
}

/// What a function or class is bound to: a variable, an assignment target or a property key.
#[derive(Clone, Copy)]
pub struct BoundName<'a> {
    pub node: AstKind<'a>,
    /// Includes a type annotation, because ESTree makes it a part of the identifier.
    pub span: Span,
}

impl<'a> BoundName<'a> {
    fn new(node: AstKind<'a>) -> Self {
        Self { node, span: node.span() }
    }

    fn of_declarator(declarator: &'a VariableDeclarator<'a>) -> Self {
        let node = binding_pattern_kind(&declarator.id);
        let annotation = declarator.type_annotation.as_ref().map_or(node.span(), |it| it.span);
        Self { node, span: node.span().merge(annotation) }
    }

    fn of_parameter(parameter: &'a FormalParameter<'a>) -> Self {
        let node = binding_pattern_kind(&parameter.pattern);
        let annotation = parameter.type_annotation.as_ref().map_or(node.span(), |it| it.span);
        Self { node, span: node.span().merge(annotation) }
    }
}

/// The name a function gets from where it stands. Works for any expression.
///
/// Same as `getFunctionId`.
pub fn function_id<'a>(node: AstKind<'a>, ctx: &LintContext<'a>) -> Option<BoundName<'a>> {
    if let AstKind::Function(it) = node
        && let Some(id) = &it.id
    {
        return Some(BoundName::new(AstKind::BindingIdentifier(id)));
    }
    let is_node = |expression: &'a Expression<'a>| is_same_node(expression_kind(expression), node);
    let parent = parent(node, ctx);
    match parent {
        AstKind::VariableDeclarator(it) if it.init.as_ref().is_some_and(is_node) => {
            Some(BoundName::of_declarator(it))
        }
        AstKind::AssignmentExpression(it)
            if it.operator == AssignmentOperator::Assign && is_node(&it.right) =>
        {
            Some(BoundName::new(assignment_target_kind(&it.left, ctx)))
        }
        // `{ Name: () => {} }`, `{ Name() {} }` and the same in a class
        AstKind::ObjectProperty(it) if !it.key.is_computed() && is_node(&it.value) => {
            Some(BoundName::new(property_key_kind(&it.key, ctx)))
        }
        AstKind::ObjectMethodProperty(it)
            if !it.key.is_computed() && it.value.node_id() == node.node_id() =>
        {
            Some(BoundName::new(property_key_kind(&it.key, ctx)))
        }
        AstKind::PropertyDefinition(it)
            if is_property_or_method(parent)
                && !it.key.is_computed()
                && it.value.as_ref().is_some_and(is_node) =>
        {
            Some(BoundName::new(property_key_kind(&it.key, ctx)))
        }
        AstKind::MethodDefinition(it)
            if is_property_or_method(parent)
                && !it.key.is_computed()
                && it.value.node_id() == node.node_id() =>
        {
            Some(BoundName::new(property_key_kind(&it.key, ctx)))
        }
        // `{ Name = () => {} }` in a pattern, and a parameter with a default value
        AstKind::AssignmentPattern(it) if is_node(&it.right) => {
            Some(BoundName::new(binding_pattern_kind(&it.left)))
        }
        AstKind::FormalParameter(it)
            if it.initializer.as_ref().is_some_and(|initializer| is_node(initializer)) =>
        {
            Some(BoundName::of_parameter(it))
        }
        AstKind::AssignmentTargetWithDefault(it) if is_node(&it.init) => {
            Some(BoundName::new(assignment_target_kind(&it.binding, ctx)))
        }
        AstKind::AssignmentTargetPropertyIdentifier(it)
            if it.init.as_ref().is_some_and(is_node) =>
        {
            Some(BoundName::new(AstKind::IdentifierReference(&it.binding)))
        }
        AstKind::ConditionalExpression(it) if is_node(&it.consequent) || is_node(&it.alternate) => {
            function_id(parent, ctx)
        }
        _ if is_type_assertion(parent) => function_id(parent, ctx),
        _ => None,
    }
}

/// [`function_id`] that also looks through `memo(...)` and `forwardRef(...)`.
///
/// Same as `getFunctionComponentId`.
pub fn function_component_id<'a>(
    node: AstKind<'a>,
    ctx: &LintContext<'a>,
) -> Option<BoundName<'a>> {
    if let Some(id) = function_id(node, ctx) {
        return Some(id);
    }
    let (child, call) = climb_type_expressions(node, ctx);
    if !is_wrapped_by(call, child, ctx) {
        return None;
    }
    match parent(call, ctx) {
        AstKind::VariableDeclarator(it) => Some(BoundName::of_declarator(it)),
        // The original looks through two calls at most
        outer if is_wrapped_by(outer, call, ctx) => match parent(outer, ctx) {
            AstKind::VariableDeclarator(it) => Some(BoundName::of_declarator(it)),
            _ => None,
        },
        _ => None,
    }
}

/// Whether `call` is `memo(argument)` or `forwardRef(argument)`.
fn is_wrapped_by<'a>(call: AstKind<'a>, argument: AstKind<'a>, ctx: &LintContext<'a>) -> bool {
    matches!(call, AstKind::CallExpression(it) if is_first_argument(it, argument))
        && is_component_wrapper_call(call, ctx)
}

fn is_first_argument<'a>(call: &'a CallExpression<'a>, node: AstKind<'a>) -> bool {
    call.arguments.first().is_some_and(|argument| is_same_node(argument_kind(argument), node))
}

/// Same as `isFunctionComponentWrapperCall`.
fn is_component_wrapper_call(node: AstKind<'_>, ctx: &LintContext<'_>) -> bool {
    is_api_call(node, "memo", ctx) || is_api_call(node, "forwardRef", ctx)
}

/// Whether a function is the first argument of `memo()` or `forwardRef()`.
///
/// Same as `isFunctionComponentWrapperCallback`.
pub fn is_component_wrapper_callback<'a>(node: AstKind<'a>, ctx: &LintContext<'a>) -> bool {
    let (child, call) = climb_type_expressions(node, ctx);
    is_wrapped_by(call, child, ctx)
}

/// The calls around a function that `const Name = memo(forwardRef(() => {}))` binds to a name.
///
/// These are the calls in what the original names `FunctionInitPath`.
fn calls_in_init_path<'a>(node: AstKind<'a>, ctx: &LintContext<'a>) -> Vec<&'a CallExpression<'a>> {
    // The later arguments of `memo` are no components
    let is_component_argument = |call: &'a CallExpression<'a>, child| {
        if matches!(callee_name(&call.callee), Some("memo" | "forwardRef")) {
            is_first_argument(call, child)
        } else {
            call.arguments.iter().any(|argument| is_same_node(argument_kind(argument), child))
        }
    };
    if matches!(node, AstKind::Function(it) if it.is_declaration()) {
        return vec![];
    }
    let (child, inner) = climb_type_expressions(node, ctx);
    let AstKind::CallExpression(inner_call) = inner else { return vec![] };
    if !is_component_argument(inner_call, child) {
        return vec![];
    }
    match parent(inner, ctx) {
        AstKind::VariableDeclarator(_) => vec![inner_call],
        outer @ AstKind::CallExpression(outer_call)
            if is_component_argument(outer_call, inner)
                && matches!(parent(outer, ctx), AstKind::VariableDeclarator(_)) =>
        {
            vec![outer_call, inner_call]
        }
        _ => vec![],
    }
}

/// Whether one of the calls is named `name`. Same as `isFunctionHasCallInInitPath`.
fn has_call_named(calls: &[&CallExpression<'_>], name: &str) -> bool {
    calls.iter().any(|call| match unwrap_expression(&call.callee) {
        AstKind::IdentifierReference(it) => it.name == name,
        AstKind::StaticMemberExpression(it) => it.property.name == name,
        AstKind::PrivateFieldExpression(it) => it.field.name == name,
        // The original reads the name of the property here, even in `React[memo]`
        AstKind::ComputedMemberExpression(it) => {
            identifier_name(expression_kind(&it.expression)) == Some(name)
        }
        _ => false,
    })
}

/// Body of a function, unless it is the expression of an arrow function.
pub fn function_body(node: AstKind<'_>) -> Option<&FunctionBody<'_>> {
    match node {
        AstKind::Function(it) => it.body.as_deref(),
        AstKind::ArrowFunctionExpression(it) => it.body.as_function_body(),
        _ => None,
    }
}

/// Whether a function starts with a directive such as `"use memo"`.
///
/// Same as `isFunctionHasDirective`.
pub fn has_directive(node: AstKind<'_>, name: &str) -> bool {
    function_body(node)
        .is_some_and(|body| body.directives.iter().any(|directive| directive.directive == name))
}

/// Whether a name looks like a component, with one leading `_` allowed.
///
/// Same as `isFunctionComponentNameLoose`.
pub fn is_component_name(name: &str) -> bool {
    name.strip_prefix('_').unwrap_or(name).starts_with(|char: char| char.is_ascii_uppercase())
}

/// Whether a name starts like a component. Same as `isFunctionComponentName`.
pub fn is_strict_component_name(name: &str) -> bool {
    name.starts_with(|char: char| char.is_ascii_uppercase())
}

/// Whether a function is named like a component. `None` means that it has no name.
fn has_component_name<'a>(node: AstKind<'a>, ctx: &LintContext<'a>) -> Option<bool> {
    let id = function_component_id(node, ctx)?.node;
    let name = identifier_name(id).or_else(|| match id {
        AstKind::StaticMemberExpression(it) => Some(it.property.name.as_str()),
        AstKind::ComputedMemberExpression(it) => identifier_name(expression_kind(&it.expression)),
        _ => None,
    });
    Some(name.is_some_and(is_component_name))
}

// #endregion

// #region Class components (package `core`)

/// Whether ESTree calls a node a `PropertyDefinition` or `MethodDefinition`.
///
/// Abstract members have other types there. Same as `Check.isPropertyOrMethod`.
pub fn is_property_or_method(node: AstKind<'_>) -> bool {
    match node {
        AstKind::PropertyDefinition(it) => it.r#type == PropertyDefinitionType::PropertyDefinition,
        AstKind::MethodDefinition(it) => it.r#type == MethodDefinitionType::MethodDefinition,
        _ => false,
    }
}

/// Class that a class component extends, without a namespace.
fn super_class_name<'a>(class: &'a Class<'a>) -> Option<&'a str> {
    match expression_kind(class.heritage_expression()?) {
        AstKind::IdentifierReference(it) => Some(it.name.as_str()),
        AstKind::StaticMemberExpression(it) => Some(it.property.name.as_str()),
        AstKind::ComputedMemberExpression(it) => match expression_kind(&it.expression) {
            AstKind::StringLiteral(name) => name.value.as_str(),
            _ => None,
        },
        _ => None,
    }
}

/// Whether a class extends `Component` or `PureComponent`. Same as `isClassComponent`.
pub fn is_class_component(class: &Class<'_>) -> bool {
    matches!(super_class_name(class), Some("Component" | "PureComponent"))
}

/// Same as `isPureComponent`.
pub fn is_pure_component(class: &Class<'_>) -> bool {
    super_class_name(class) == Some("PureComponent")
}

/// Name of a class, or of the variable that holds it. Same as `getClassId`.
pub fn class_id<'a>(class: &'a Class<'a>, ctx: &LintContext<'a>) -> Option<BoundName<'a>> {
    if let Some(id) = &class.id {
        return Some(BoundName::new(AstKind::BindingIdentifier(id)));
    }
    match parent(AstKind::Class(class), ctx) {
        AstKind::VariableDeclarator(it) => Some(BoundName::of_declarator(it)),
        _ => None,
    }
}

/// All class components of the file, in source order. Same as `getClassComponentCollector`.
pub fn class_components<'a, 'c>(
    ctx: &'c LintContext<'a>,
) -> impl Iterator<Item = &'a Class<'a>> + use<'a, 'c> {
    ctx.nodes().iter().filter_map(|node| match node.kind() {
        AstKind::Class(class) if is_class_component(class) => Some(class),
        _ => None,
    })
}

/// Name of a class member with a plain or quoted key. Computed keys have none.
fn member_key_name(node: AstKind<'_>) -> Option<&str> {
    let key = match node {
        AstKind::PropertyDefinition(it) => &it.key,
        AstKind::MethodDefinition(it) => &it.key,
        _ => return None,
    };
    match key {
        PropertyKey::StaticIdentifier(it) => Some(it.name.as_str()),
        PropertyKey::StaticStringLiteral(it) => it.value.as_str(),
        _ => None,
    }
}

/// Whether a class member is the lifecycle method `name`.
///
/// Same as the checks that `createLifecycleChecker` makes, such as `isComponentDidMount`.
pub fn is_lifecycle_method(node: AstKind<'_>, name: &str, is_static: bool) -> bool {
    let has_same_placement = match node {
        AstKind::PropertyDefinition(it) => it.r#static == is_static,
        AstKind::MethodDefinition(it) => it.r#static == is_static,
        _ => false,
    };
    has_same_placement && is_property_or_method(node) && member_key_name(node) == Some(name)
}

/// The ESTree node of a class member that can be a lifecycle method.
pub fn class_member_kind<'a>(element: &'a ClassElement<'a>) -> Option<AstKind<'a>> {
    match element {
        ClassElement::MethodDefinition(it) => Some(AstKind::MethodDefinition(it)),
        ClassElement::PropertyDefinition(it) => Some(AstKind::PropertyDefinition(it)),
        _ => None,
    }
}

/// Key span and node of every member of a class component that is the lifecycle method `name`.
///
/// The rules about deprecated lifecycle methods call it.
pub fn lifecycle_methods<'a, 'c>(
    name: &'c str,
    ctx: &'c LintContext<'a>,
) -> impl Iterator<Item = (Span, AstKind<'a>)> + use<'a, 'c> {
    class_components(ctx).flat_map(|class| &class.body.body).filter_map(move |element| {
        let member = class_member_kind(element)?;
        is_lifecycle_method(member, name, false).then_some((element.property_key()?.span(), member))
    })
}

/// Whether a member of a class component renders, like `render` or `renderItem`.
///
/// Same as `isRenderMethodLike` with `isClassComponent` for its class.
pub fn is_render_method<'a>(node: AstKind<'a>, ctx: &LintContext<'a>) -> bool {
    is_property_or_method(node)
        && member_key_name(node).is_some_and(|name| name.starts_with("render"))
        && matches!(parent(parent(node, ctx), ctx), AstKind::Class(class) if is_class_component(class))
}

/// Whether a call is `this.setState(...)`. Same as `isThisSetStateCall`.
pub fn is_this_set_state_call(node: AstKind<'_>) -> bool {
    matches!(node, AstKind::CallExpression(call)
        if matches!(unwrap_expression(&call.callee), AstKind::StaticMemberExpression(callee)
            if callee.property.name == "setState"
                && matches!(unwrap_expression(&callee.object), AstKind::ThisExpression(_))))
}

/// Whether a `this.setState` call runs directly in the lifecycle method `name` of its component.
///
/// The `no-set-state-in-component-*` rules call it. A callback or a nested class delays the call,
/// so those do not count.
pub fn is_set_state_in_lifecycle<'a>(node: AstKind<'a>, name: &str, ctx: &LintContext<'a>) -> bool {
    if !is_this_set_state_call(node) {
        return false;
    }
    let Some(method) = ancestors(node, ctx)
        // The search ends at the closest class component
        .take_while(|kind| !matches!(kind, AstKind::Class(class) if is_class_component(class)))
        .find(|kind| is_lifecycle_method(*kind, name, false))
    else {
        return false;
    };
    let AstKind::Class(class) = parent(parent(method, ctx), ctx) else { return false };
    let function = match method {
        AstKind::MethodDefinition(it) => Some(AstKind::Function(&it.value)),
        AstKind::PropertyDefinition(it) => it.value.as_ref().map(unwrap_expression),
        _ => None,
    };
    is_class_component(class)
        && function.is_some_and(|function| {
            ancestors(node, ctx)
                .find(|kind| is_function_or_class(*kind))
                .is_some_and(|kind| is_same_node(kind, function))
        })
}

// #endregion

// #region JSX values (package `core`)

bitflags! {
    /// What counts as a component, and what counts as JSX in its return value.
    ///
    /// Same as `FunctionComponentDetectionHint` and `JSXDetectionHint`.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct DetectionHint: u32 {
        const DO_NOT_INCLUDE_JSX_WITH_NULL_VALUE = 1 << 0;
        const DO_NOT_INCLUDE_JSX_WITH_NUMBER_VALUE = 1 << 1;
        const DO_NOT_INCLUDE_JSX_WITH_BIG_INT_VALUE = 1 << 2;
        const DO_NOT_INCLUDE_JSX_WITH_STRING_VALUE = 1 << 3;
        const DO_NOT_INCLUDE_JSX_WITH_BOOLEAN_VALUE = 1 << 4;
        const DO_NOT_INCLUDE_JSX_WITH_EMPTY_ARRAY_VALUE = 1 << 6;
        const DO_NOT_INCLUDE_JSX_WITH_CREATE_ELEMENT_VALUE = 1 << 7;
        const REQUIRE_ALL_ARRAY_ELEMENTS_TO_BE_JSX = 1 << 8;
        const REQUIRE_BOTH_SIDES_OF_LOGICAL_EXPRESSION_TO_BE_JSX = 1 << 9;
        const REQUIRE_BOTH_BRANCHES_OF_CONDITIONAL_EXPRESSION_TO_BE_JSX = 1 << 10;
        const DO_NOT_INCLUDE_FUNCTION_DEFINED_AS_CLASS_METHOD = 1 << 11;
        const DO_NOT_INCLUDE_FUNCTION_DEFINED_AS_CLASS_PROPERTY = 1 << 12;
        const DO_NOT_INCLUDE_FUNCTION_DEFINED_AS_OBJECT_METHOD = 1 << 13;
        const DO_NOT_INCLUDE_FUNCTION_DEFINED_AS_ARRAY_EXPRESSION_ELEMENT = 1 << 14;
        const DO_NOT_INCLUDE_FUNCTION_DEFINED_AS_ARRAY_PATTERN_ELEMENT = 1 << 15;
        const DO_NOT_INCLUDE_FUNCTION_DEFINED_AS_ARRAY_FLAT_MAP_CALLBACK = 1 << 16;
        const DO_NOT_INCLUDE_FUNCTION_DEFINED_AS_ARRAY_MAP_CALLBACK = 1 << 17;
        const DO_NOT_INCLUDE_FUNCTION_DEFINED_AS_ARBITRARY_CALL_EXPRESSION_CALLBACK = 1 << 18;
    }
}

/// Same as `DEFAULT_COMPONENT_DETECTION_HINT`.
pub const DEFAULT_COMPONENT_DETECTION_HINT: DetectionHint =
    DetectionHint::DO_NOT_INCLUDE_JSX_WITH_BIG_INT_VALUE
        .union(DetectionHint::DO_NOT_INCLUDE_JSX_WITH_BOOLEAN_VALUE)
        .union(DetectionHint::DO_NOT_INCLUDE_JSX_WITH_NUMBER_VALUE)
        .union(DetectionHint::DO_NOT_INCLUDE_JSX_WITH_STRING_VALUE)
        .union(DetectionHint::DO_NOT_INCLUDE_FUNCTION_DEFINED_AS_ARBITRARY_CALL_EXPRESSION_CALLBACK)
        .union(DetectionHint::DO_NOT_INCLUDE_FUNCTION_DEFINED_AS_ARRAY_EXPRESSION_ELEMENT)
        .union(DetectionHint::DO_NOT_INCLUDE_FUNCTION_DEFINED_AS_ARRAY_FLAT_MAP_CALLBACK)
        .union(DetectionHint::DO_NOT_INCLUDE_FUNCTION_DEFINED_AS_ARRAY_MAP_CALLBACK)
        .union(DetectionHint::DO_NOT_INCLUDE_FUNCTION_DEFINED_AS_ARRAY_PATTERN_ELEMENT)
        .union(DetectionHint::REQUIRE_ALL_ARRAY_ELEMENTS_TO_BE_JSX)
        .union(DetectionHint::REQUIRE_BOTH_BRANCHES_OF_CONDITIONAL_EXPRESSION_TO_BE_JSX)
        .union(DetectionHint::REQUIRE_BOTH_SIDES_OF_LOGICAL_EXPRESSION_TO_BE_JSX);

/// Whether an expression gives JSX, as far as the file shows it. Same as `isJSXLike`.
///
/// The hint `DoNotIncludeJSXWithUndefinedValue` has no counterpart here. It only applies if
/// `undefined` has no variable, but ESLint declares that global in every file.
pub fn is_jsx_like<'a>(node: AstKind<'a>, hint: DetectionHint, ctx: &LintContext<'a>) -> bool {
    is_jsx_like_inner(node, hint, &mut Vec::new(), ctx)
}

fn is_jsx_like_inner<'a>(
    node: AstKind<'a>,
    hint: DetectionHint,
    seen: &mut Vec<AstKind<'a>>,
    ctx: &LintContext<'a>,
) -> bool {
    let mut visit = |expression: &'a Expression<'a>| {
        is_jsx_like_inner(AstKind::from_expression(expression), hint, seen, ctx)
    };
    match unwrap(node) {
        AstKind::JSXElement(_) | AstKind::JSXFragment(_) => true,
        AstKind::AwaitExpression(it) => visit(&it.argument),
        AstKind::NullLiteral(_) => {
            !hint.contains(DetectionHint::DO_NOT_INCLUDE_JSX_WITH_NULL_VALUE)
        }
        AstKind::BooleanLiteral(_) => {
            !hint.contains(DetectionHint::DO_NOT_INCLUDE_JSX_WITH_BOOLEAN_VALUE)
        }
        AstKind::StringLiteral(_) | AstKind::TemplateLiteral(_) => {
            !hint.contains(DetectionHint::DO_NOT_INCLUDE_JSX_WITH_STRING_VALUE)
        }
        AstKind::NumericLiteral(_) => {
            !hint.contains(DetectionHint::DO_NOT_INCLUDE_JSX_WITH_NUMBER_VALUE)
        }
        AstKind::BigIntLiteral(_) => {
            !hint.contains(DetectionHint::DO_NOT_INCLUDE_JSX_WITH_BIG_INT_VALUE)
        }
        AstKind::ArrayExpression(it) => {
            if it.elements.is_empty() {
                return !hint.contains(DetectionHint::DO_NOT_INCLUDE_JSX_WITH_EMPTY_ARRAY_VALUE);
            }
            // Holes and spreads are never JSX
            let mut visit_element = |element: &'a ArrayExpressionElement<'a>| {
                element.as_expression().is_some_and(&mut visit)
            };
            if hint.contains(DetectionHint::REQUIRE_ALL_ARRAY_ELEMENTS_TO_BE_JSX) {
                it.elements.iter().all(visit_element)
            } else {
                it.elements.iter().any(&mut visit_element)
            }
        }
        AstKind::LogicalExpression(it) => {
            if hint.contains(DetectionHint::REQUIRE_BOTH_SIDES_OF_LOGICAL_EXPRESSION_TO_BE_JSX) {
                visit(&it.left) && visit(&it.right)
            } else {
                visit(&it.left) || visit(&it.right)
            }
        }
        AstKind::ConditionalExpression(it) => {
            if hint
                .contains(DetectionHint::REQUIRE_BOTH_BRANCHES_OF_CONDITIONAL_EXPRESSION_TO_BE_JSX)
            {
                visit(&it.consequent) && visit(&it.alternate)
            } else {
                visit(&it.consequent) || visit(&it.alternate)
            }
        }
        // Only the last expression is the value of a sequence
        AstKind::SequenceExpression(it) => it.expressions.last().is_some_and(visit),
        node @ AstKind::CallExpression(_) => {
            !hint.contains(DetectionHint::DO_NOT_INCLUDE_JSX_WITH_CREATE_ELEMENT_VALUE)
                && is_api_call(node, "createElement", ctx)
        }
        node @ AstKind::IdentifierReference(_) => {
            // `var a = b; var b = a;` never ends
            if seen.iter().any(|other| is_same_node(*other, node)) {
                return false;
            }
            let Some(value) = first_definition(node, ctx).and_then(Definition::value) else {
                return false;
            };
            seen.push(node);
            let result = is_jsx_like_inner(value, hint, seen, ctx);
            seen.pop();
            result
        }
        _ => false,
    }
}

// #endregion

// #region Function components and Hooks (package `core`)

/// Whether a function can be a component by its name and place. What it returns comes later.
///
/// Same as `isFunctionComponentDefinition`.
pub fn is_function_component_definition<'a>(
    node: AstKind<'a>,
    hint: DetectionHint,
    ctx: &LintContext<'a>,
) -> bool {
    if has_component_name(node, ctx) == Some(false) {
        return false;
    }
    let (child, parent_node) = climb_type_expressions(node, ctx);
    if is_render_method(parent_node, ctx) || is_create_element_child(node, ctx) {
        return false;
    }
    // The second argument of `memo` compares props
    if is_component_wrapper_call(parent_node, ctx)
        && !matches!(parent_node, AstKind::CallExpression(call) if is_first_argument(call, child))
    {
        return false;
    }

    let excluding_hint = match parent_node {
        AstKind::ObjectProperty(_) | AstKind::ObjectMethodProperty(_) => {
            DetectionHint::DO_NOT_INCLUDE_FUNCTION_DEFINED_AS_OBJECT_METHOD
        }
        AstKind::MethodDefinition(_) if is_property_or_method(parent_node) => {
            DetectionHint::DO_NOT_INCLUDE_FUNCTION_DEFINED_AS_CLASS_METHOD
        }
        AstKind::PropertyDefinition(_) if is_property_or_method(parent_node) => {
            DetectionHint::DO_NOT_INCLUDE_FUNCTION_DEFINED_AS_CLASS_PROPERTY
        }
        AstKind::ArrayPattern(_) | AstKind::ArrayAssignmentTarget(_) => {
            DetectionHint::DO_NOT_INCLUDE_FUNCTION_DEFINED_AS_ARRAY_PATTERN_ELEMENT
        }
        // `[Name = () => {}]` in a pattern
        AstKind::AssignmentPattern(_) | AstKind::AssignmentTargetWithDefault(_)
            if matches!(
                parent(parent_node, ctx),
                AstKind::ArrayPattern(_) | AstKind::ArrayAssignmentTarget(_)
            ) =>
        {
            DetectionHint::DO_NOT_INCLUDE_FUNCTION_DEFINED_AS_ARRAY_PATTERN_ELEMENT
        }
        AstKind::ArrayExpression(_) => {
            DetectionHint::DO_NOT_INCLUDE_FUNCTION_DEFINED_AS_ARRAY_EXPRESSION_ELEMENT
        }
        AstKind::CallExpression(call) => match unwrap_expression(&call.callee) {
            AstKind::StaticMemberExpression(callee) if callee.property.name == "map" => {
                DetectionHint::DO_NOT_INCLUDE_FUNCTION_DEFINED_AS_ARRAY_MAP_CALLBACK
            }
            AstKind::StaticMemberExpression(callee) if callee.property.name == "flatMap" => {
                DetectionHint::DO_NOT_INCLUDE_FUNCTION_DEFINED_AS_ARRAY_FLAT_MAP_CALLBACK
            }
            _ if function_id(node, ctx).is_none()
                && !is_component_wrapper_call(parent_node, ctx)
                && !is_api_call(parent_node, "createElement", ctx) =>
            {
                DetectionHint::DO_NOT_INCLUDE_FUNCTION_DEFINED_AS_ARBITRARY_CALL_EXPRESSION_CALLBACK
            }
            _ => DetectionHint::empty(),
        },
        _ => DetectionHint::empty(),
    };
    if hint.intersects(excluding_hint) {
        return false;
    }

    // Event handlers and render props are no components
    !ancestors(node, ctx)
        .find(|kind| {
            matches!(
                kind,
                AstKind::ArrowFunctionExpression(_)
                    | AstKind::ClassBody(_)
                    | AstKind::JSXExpressionContainer(_)
            ) || is_property(*kind)
                || matches!(kind, AstKind::Function(it) if it.is_expression())
        })
        .is_some_and(|kind| matches!(kind, AstKind::JSXExpressionContainer(_)))
}

/// A function that looks like a component.
pub struct FunctionComponent<'a> {
    pub node: AstKind<'a>,
    /// Dotted name, or the text of a pattern.
    pub name: Option<Cow<'a, str>>,
    pub is_memo: bool,
    pub is_forward_ref: bool,
    /// Whether the file sets `Name.displayName` after the component.
    pub has_display_name: bool,
}

/// Collects the function components of a file. Same as `getFunctionComponentCollector`.
///
/// A function is one if [`is_function_component_definition`] holds and it calls a Hook, returns
/// JSX, or has the directive `"use memo"` or `"use no memo"`.
pub fn function_components<'a>(
    hint: DetectionHint,
    ctx: &LintContext<'a>,
) -> Vec<FunctionComponent<'a>> {
    let mut components: Vec<FunctionComponent<'a>> = Vec::new();
    // What is known about each function: whether it can be a component, and whether it is one
    let mut can_be_component = FxHashMap::default();
    let mut found = FxHashSet::default();

    for node in ctx.nodes().iter() {
        let kind = node.kind();
        let function = match kind {
            AstKind::Function(_) if is_function(kind) => {
                has_compiler_directive(kind).then_some(kind)
            }
            AstKind::ArrowFunctionExpression(it) => (has_compiler_directive(kind)
                || it
                    .body
                    .as_expression()
                    .is_some_and(|body| is_jsx_like(AstKind::from_expression(body), hint, ctx)))
            .then_some(kind),
            AstKind::CallExpression(it) if is_hook_call(it) => enclosing_function(kind, ctx),
            AstKind::TaggedTemplateExpression(it) if is_hook_tag(&it.tag) => {
                enclosing_function(kind, ctx)
            }
            AstKind::ReturnStatement(it)
                if it.argument.as_ref().is_some_and(|argument| {
                    is_jsx_like(AstKind::from_expression(argument), hint, ctx)
                }) =>
            {
                enclosing_function(kind, ctx)
            }
            AstKind::AssignmentExpression(_) => {
                // The original matches by name only, so the last component of that name gets it
                if let Some(object) = display_name_target(kind)
                    && let Some(name) = identifier_name(object)
                    && let Some(component) = components
                        .iter_mut()
                        .rfind(|component| component.name.as_deref() == Some(name))
                {
                    component.has_display_name = true;
                }
                None
            }
            _ => None,
        };
        let Some(function) = function else { continue };
        let id = function.node_id();
        if found.contains(&id)
            || !*can_be_component
                .entry(id)
                .or_insert_with(|| is_function_component_definition(function, hint, ctx))
        {
            continue;
        }
        // A directive needs a component name, while the other signs also work without a name
        let is_by_directive_only = is_same_node(function, kind)
            && !matches!(function, AstKind::ArrowFunctionExpression(it) if it.body.is_expression());
        if is_by_directive_only && has_component_name(function, ctx) != Some(true) {
            continue;
        }
        found.insert(id);
        let calls = calls_in_init_path(function, ctx);
        components.push(FunctionComponent {
            node: function,
            name: function_component_id(function, ctx).map(|id| qualified_name(id.node, ctx)),
            is_memo: has_call_named(&calls, "memo"),
            is_forward_ref: has_call_named(&calls, "forwardRef"),
            has_display_name: false,
        });
    }
    components
}

/// Whether a function tells the React Compiler what to do with it.
fn has_compiler_directive(node: AstKind<'_>) -> bool {
    has_directive(node, "use memo") || has_directive(node, "use no memo")
}

/// `Name` in `Name.displayName = ...` and `Name["displayName"] = ...`.
///
/// Same as the selector `SEL_FUNCTION_DISPLAY_NAME_ASSIGNMENT`.
pub fn display_name_target(node: AstKind<'_>) -> Option<AstKind<'_>> {
    let AstKind::AssignmentExpression(it) = node else { return None };
    if it.operator != AssignmentOperator::Assign {
        return None;
    }
    let object = match &it.left {
        AssignmentTarget::StaticMemberExpression(left) if left.property.name == "displayName" => {
            &left.object
        }
        // The selector reads the name of the property, which has no `#`
        AssignmentTarget::PrivateFieldExpression(left) if left.field.name == "displayName" => {
            &left.object
        }
        AssignmentTarget::ComputedMemberExpression(left) if matches!(expression_kind(&left.expression), AstKind::StringLiteral(it) if it.value == "displayName") => {
            &left.object
        }
        _ => return None,
    };
    Some(expression_kind(object))
}

/// Whether a name is `use` or starts like `useState`. Same as `isHookName`.
pub fn is_hook_name(name: &str) -> bool {
    name.strip_prefix("use").is_some_and(|rest| {
        rest.is_empty()
            || rest.starts_with(|char: char| char.is_ascii_uppercase() || char.is_ascii_digit())
    })
}

/// Whether a call is a Hook call by its name. Same as `isHookCall`.
pub fn is_hook_call(call: &CallExpression<'_>) -> bool {
    callee_name(&call.callee).is_some_and(is_hook_name)
}

/// Same as `isHookId`.
fn is_hook_id(node: AstKind<'_>) -> bool {
    let name = identifier_name(node).or(match node {
        AstKind::StaticMemberExpression(it) => Some(it.property.name.as_str()),
        // The original reads the name of the property, which has no `#`
        AstKind::PrivateFieldExpression(it) => Some(it.field.name.as_str()),
        _ => None,
    });
    name.is_some_and(is_hook_name)
}

fn is_hook_tag(tag: &Expression<'_>) -> bool {
    is_hook_id(unwrap_expression(tag))
}

/// A function that is named like a Hook.
pub struct Hook<'a> {
    pub node: AstKind<'a>,
    pub id: BoundName<'a>,
    /// Whether it calls a Hook, directly or in a nested function that is no Hook.
    pub has_hook_call: bool,
}

/// Collects the Hooks that a file defines. Same as `getHookCollector`.
pub fn hooks<'a>(ctx: &LintContext<'a>) -> Vec<Hook<'a>> {
    let mut hooks: Vec<Hook<'a>> = Vec::new();
    for node in ctx.nodes().iter() {
        let kind = node.kind();
        let is_call = match kind {
            _ if is_function(kind) => {
                if let Some(id) = function_id(kind, ctx).filter(|id| is_hook_id(id.node)) {
                    hooks.push(Hook { node: kind, id, has_hook_call: false });
                }
                false
            }
            AstKind::CallExpression(it) => is_hook_call(it),
            AstKind::TaggedTemplateExpression(it) => is_hook_tag(&it.tag),
            _ => false,
        };
        // Nodes come in source order, so the Hooks around this call are known already
        if is_call
            && !hooks.is_empty()
            && let Some(index) = ancestors(kind, ctx)
                .find_map(|kind| hooks.iter().rposition(|hook| is_same_node(hook.node, kind)))
        {
            hooks[index].has_hook_call = true;
        }
    }
    hooks
}

// #endregion
