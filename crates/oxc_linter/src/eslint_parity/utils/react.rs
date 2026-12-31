//! Component detection of `eslint-plugin-react`, with its quirks.
//!
//! The plugin's `Components.detect` walks the file once more for every rule. [`ReactFile`] does
//! that walk once per file. It keeps the ESTree view, the detected components, and at which point
//! of the walk each one was found. Some rules ask in the middle of the walk, and what the plugin
//! knows at that point changes the answer. That is why most functions take a [`Time`].
//!
//! `LintContext::react` gives rules a [`React`]. What the plugin knows about props is in
//! `utils/react_prop_types.rs`.

use std::{
    borrow::Cow,
    cell::{Cell, Ref, RefCell},
    cmp::Ordering,
    rc::Rc,
    sync::LazyLock,
};

use cow_utils::CowUtils;
use rustc_hash::FxHashMap;
use serde_json::Value as Json;

use oxc_ast::{
    AstKind, AstType, Comment,
    ast::{Expression, FunctionType},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_index::IndexVec;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};
use oxc_str::CompactStr;
use oxc_syntax::number::ToJsString;

use super::{
    estree_tree::{EstreeId, EstreeTree, Value},
    js_text::decode_jsx,
    react_prop_types::{self, DefaultProps, PropTypes, UsedProp},
    scope_manager::{
        Definition, DefinitionKind, ScopeIndex, ScopeKind, ScopeManager, VariableIndex,
    },
};
use crate::{
    context::LintContext,
    eslint_parity::source_code::{is_line_break, is_whitespace},
    utils::AllowedOrDisallowInFunc,
};

macro_rules! kinds {
    ($($name:ident)*) => {
        /// ESTree node types that this plugin asks for. All others are `Other`.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum Kind {
            Other,
            $($name,)*
        }

        impl Kind {
            const COUNT: usize = [$(stringify!($name)),*].len() + 1;

            fn all() -> &'static FxHashMap<&'static str, Self> {
                static ALL: LazyLock<FxHashMap<&'static str, Kind>> =
                    LazyLock::new(|| FxHashMap::from_iter([$((stringify!($name), Kind::$name),)*]));
                &ALL
            }
        }
    };
}

kinds! {
    AccessorProperty ArrayExpression ArrayPattern ArrowFunctionExpression AssignmentExpression AssignmentPattern
    BinaryExpression BlockStatement CallExpression CatchClause ChainExpression ClassBody
    ClassDeclaration ClassExpression ConditionalExpression Decorator ExportAllDeclaration
    ExportDefaultDeclaration ExportNamedDeclaration ExportSpecifier ExpressionStatement
    ForInStatement ForOfStatement ForStatement FunctionDeclaration FunctionExpression Identifier
    IfStatement ImportDeclaration ImportDefaultSpecifier ImportNamespaceSpecifier ImportSpecifier
    JSXAttribute JSXElement JSXExpressionContainer JSXFragment JSXIdentifier JSXOpeningElement
    JSXSpreadAttribute JSXText Literal LogicalExpression MemberExpression MethodDefinition NewExpression
    ObjectExpression ObjectPattern PrivateIdentifier Program Property PropertyDefinition
    RestElement ReturnStatement SequenceExpression SpreadElement StaticBlock Super SwitchCase
    SwitchStatement TemplateLiteral ThisExpression UpdateExpression VariableDeclaration
    VariableDeclarator WhileStatement WithStatement
    TSAsExpression TSBooleanKeyword TSCallSignatureDeclaration TSConditionalType
    TSConstructSignatureDeclaration TSConstructorType TSDeclareFunction
    TSEmptyBodyFunctionExpression TSEnumDeclaration TSExportAssignment TSFunctionType
    TSImportEqualsDeclaration TSInterfaceBody TSInterfaceDeclaration TSInterfaceHeritage
    TSIntersectionType TSMappedType TSMethodSignature TSModuleDeclaration TSNeverKeyword
    TSPropertySignature TSQualifiedName TSTypeAliasDeclaration TSTypeAnnotation TSTypeLiteral
    TSTypeParameter TSTypeParameterInstantiation TSTypeQuery TSTypeReference TSUnionType
}

impl Kind {
    /// Whether the name of the type ends in `FunctionExpression` or `FunctionDeclaration`.
    pub fn is_function(self) -> bool {
        matches!(
            self,
            Self::ArrowFunctionExpression
                | Self::FunctionDeclaration
                | Self::FunctionExpression
                | Self::TSEmptyBodyFunctionExpression
        )
    }

    pub fn is_function_like(self) -> bool {
        self == Self::FunctionDeclaration || self.is_function_like_expression()
    }

    pub fn is_function_like_expression(self) -> bool {
        matches!(self, Self::FunctionExpression | Self::ArrowFunctionExpression)
    }

    pub fn is_class(self) -> bool {
        matches!(self, Self::ClassDeclaration | Self::ClassExpression)
    }

    /// ESTree type of a node that opens a scope or declares a variable.
    fn of_ast(kind: AstKind<'_>) -> Self {
        match kind {
            AstKind::Program(_) => Self::Program,
            AstKind::Function(function) => match function.r#type {
                FunctionType::FunctionDeclaration => Self::FunctionDeclaration,
                FunctionType::FunctionExpression => Self::FunctionExpression,
                FunctionType::TSDeclareFunction => Self::TSDeclareFunction,
                FunctionType::TSEmptyBodyFunctionExpression => Self::TSEmptyBodyFunctionExpression,
            },
            AstKind::ArrowFunctionExpression(_) => Self::ArrowFunctionExpression,
            AstKind::Class(class) if class.is_declaration() => Self::ClassDeclaration,
            AstKind::Class(_) => Self::ClassExpression,
            AstKind::BlockStatement(_) => Self::BlockStatement,
            AstKind::CatchClause(_) => Self::CatchClause,
            AstKind::ForInStatement(_) => Self::ForInStatement,
            AstKind::ForOfStatement(_) => Self::ForOfStatement,
            AstKind::ForStatement(_) => Self::ForStatement,
            AstKind::StaticBlock(_) => Self::StaticBlock,
            AstKind::SwitchStatement(_) => Self::SwitchStatement,
            AstKind::WithStatement(_) => Self::WithStatement,
            AstKind::VariableDeclarator(_) => Self::VariableDeclarator,
            AstKind::ImportSpecifier(_) => Self::ImportSpecifier,
            AstKind::ImportDefaultSpecifier(_) => Self::ImportDefaultSpecifier,
            AstKind::ImportNamespaceSpecifier(_) => Self::ImportNamespaceSpecifier,
            AstKind::TSCallSignatureDeclaration(_) => Self::TSCallSignatureDeclaration,
            AstKind::TSConditionalType(_) => Self::TSConditionalType,
            AstKind::TSConstructSignatureDeclaration(_) => Self::TSConstructSignatureDeclaration,
            AstKind::TSConstructorType(_) => Self::TSConstructorType,
            AstKind::TSEnumDeclaration(_) => Self::TSEnumDeclaration,
            AstKind::TSFunctionType(_) => Self::TSFunctionType,
            AstKind::TSImportEqualsDeclaration(_) => Self::TSImportEqualsDeclaration,
            AstKind::TSInterfaceDeclaration(_) => Self::TSInterfaceDeclaration,
            AstKind::TSMappedType(_) => Self::TSMappedType,
            AstKind::TSMethodSignature(_) => Self::TSMethodSignature,
            AstKind::TSExternalModuleDeclaration(_)
            | AstKind::TSNamespaceDeclaration(_)
            | AstKind::TSGlobalDeclaration(_) => Self::TSModuleDeclaration,
            AstKind::TSTypeAliasDeclaration(_) => Self::TSTypeAliasDeclaration,
            AstKind::TSTypeParameter(_) => Self::TSTypeParameter,
            _ => Self::Other,
        }
    }

    /// Whether [`Kind::of_ast`] can return this type, so that a scope or variable can name it.
    fn is_scope_or_declaration(self) -> bool {
        matches!(
            self,
            Self::Program
                | Self::FunctionDeclaration
                | Self::FunctionExpression
                | Self::TSDeclareFunction
                | Self::TSEmptyBodyFunctionExpression
                | Self::ArrowFunctionExpression
                | Self::ClassDeclaration
                | Self::ClassExpression
                | Self::BlockStatement
                | Self::CatchClause
                | Self::ForInStatement
                | Self::ForOfStatement
                | Self::ForStatement
                | Self::StaticBlock
                | Self::SwitchStatement
                | Self::WithStatement
                | Self::VariableDeclarator
                | Self::ImportSpecifier
                | Self::ImportDefaultSpecifier
                | Self::ImportNamespaceSpecifier
                | Self::TSCallSignatureDeclaration
                | Self::TSConditionalType
                | Self::TSConstructSignatureDeclaration
                | Self::TSConstructorType
                | Self::TSEnumDeclaration
                | Self::TSFunctionType
                | Self::TSImportEqualsDeclaration
                | Self::TSInterfaceDeclaration
                | Self::TSMappedType
                | Self::TSMethodSignature
                | Self::TSModuleDeclaration
                | Self::TSTypeAliasDeclaration
                | Self::TSTypeParameter
        )
    }
}

/// A value that the originals read without knowing its type, such as `node.key.value`.
#[derive(Debug, Clone, PartialEq)]
pub enum JsValue {
    Undefined,
    Null,
    Bool(bool),
    Number(f64),
    String(CompactStr),
    /// A regular expression or a bigint, as `String(value)` prints it.
    Other(CompactStr),
}

impl JsValue {
    pub fn of(text: Option<&str>) -> Self {
        text.map_or(Self::Undefined, |text| Self::String(text.into()))
    }

    /// What `String(value)` gives. An object key has the same text.
    pub fn to_text(&self) -> CompactStr {
        match self {
            Self::Undefined => "undefined".into(),
            Self::Null => "null".into(),
            Self::Bool(value) => if *value { "true" } else { "false" }.into(),
            Self::Number(value) => value.to_js_string().into(),
            Self::String(text) | Self::Other(text) => text.clone(),
        }
    }

    /// What `[value].join()` gives.
    pub fn to_joined(&self) -> CompactStr {
        match self {
            Self::Undefined | Self::Null => "".into(),
            value => value.to_text(),
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(text) => Some(text),
            _ => None,
        }
    }

    pub fn is_truthy(&self) -> bool {
        match self {
            Self::Undefined | Self::Null => false,
            Self::Bool(value) => *value,
            Self::Number(value) => *value != 0.0 && !value.is_nan(),
            Self::String(text) => !text.is_empty(),
            Self::Other(_) => true,
        }
    }
}

/// Names of lifecycle methods that React calls on the component.
pub const INSTANCE_LIFECYCLE_METHODS: [&str; 16] = [
    "getDefaultProps",
    "getInitialState",
    "getChildContext",
    "componentWillMount",
    "UNSAFE_componentWillMount",
    "componentDidMount",
    "componentWillReceiveProps",
    "UNSAFE_componentWillReceiveProps",
    "shouldComponentUpdate",
    "componentWillUpdate",
    "UNSAFE_componentWillUpdate",
    "getSnapshotBeforeUpdate",
    "componentDidUpdate",
    "componentDidCatch",
    "componentWillUnmount",
    "render",
];

/// Name of the only lifecycle method that React calls on the class.
pub const STATIC_LIFECYCLE_METHOD: &str = "getDerivedStateFromProps";

/// Whether `name in Object.prototype` holds.
pub fn is_object_method(name: &str) -> bool {
    matches!(
        name,
        "constructor"
            | "__defineGetter__"
            | "__defineSetter__"
            | "hasOwnProperty"
            | "__lookupGetter__"
            | "__lookupSetter__"
            | "isPrototypeOf"
            | "propertyIsEnumerable"
            | "toString"
            | "valueOf"
            | "__proto__"
            | "toLocaleString"
    )
}

/// Whether a callee could name `createElement`, so that `is_create_element` is worth asking.
///
/// Rules that look for such calls use it before `ctx.react()`, which reads the whole file.
pub fn may_be_create_element(callee: &Expression<'_>) -> bool {
    let name = match callee.without_parentheses() {
        Expression::Identifier(identifier) => identifier.name.as_str(),
        Expression::StaticMemberExpression(member) => member.property.name.as_str(),
        Expression::ComputedMemberExpression(member) => {
            match member.expression.without_parentheses() {
                Expression::Identifier(property) => property.name.as_str(),
                _ => return false,
            }
        }
        Expression::PrivateFieldExpression(member) => member.field.name.as_str(),
        _ => return false,
    };
    name == "createElement"
}

/// Orders two strings like `<` in JavaScript, which compares UTF-16 units.
pub fn compare_utf16(one: &str, other: &str) -> Ordering {
    if one.is_ascii() && other.is_ascii() {
        return one.cmp(other);
    }
    one.encode_utf16().cmp(other.encode_utf16())
}

/// Fills `{{ name }}` in a message like ESLint. Unknown names stay as they are.
///
/// Rules call it for a message from the options, which may name what the rule reports.
pub fn fill_placeholders<'t>(message: &str, value_of: impl Fn(&str) -> Option<&'t str>) -> String {
    let mut filled = String::new();
    let mut rest = message;
    while let Some(start) = rest.find("{{") {
        // A name has no braces, so the last two in front of it open the placeholder
        let braces = rest[start..].chars().take_while(|char| *char == '{').count();
        let name_start = start + braces;
        filled.push_str(&rest[..name_start - 2]);
        let name = &rest[name_start..];
        let length = name.find(['{', '}']).unwrap_or(name.len());
        let value = name[length..].starts_with("}}").then(|| {
            let name = name[..length].trim_matches(is_whitespace);
            value_of(name).map(Cow::Borrowed).or_else(|| object_method_text(name))
        });
        if let Some(value) = value.flatten() {
            filled.push_str(&value);
            rest = &name[length + 2..];
        } else {
            filled.push_str("{{");
            rest = name;
        }
    }
    filled + rest
}

/// What `String({}[name])` gives for a name that every object has. ESLint asks `name in data`.
fn object_method_text(name: &str) -> Option<Cow<'static, str>> {
    is_object_method(name).then(|| match name {
        "__proto__" => Cow::Borrowed("[object Object]"),
        "constructor" => Cow::Borrowed("function Object() { [native code] }"),
        name => Cow::Owned(format!("function {name}() {{ [native code] }}")),
    })
}

/// Whether `name[0] !== name[0].toUpperCase()`, which the plugin takes for a DOM element.
///
/// Rules that treat components and DOM elements apart call it with the name of a tag.
pub fn starts_with_lower_case(name: &str) -> bool {
    // JavaScript looks at one UTF-16 unit, and half an emoji has no case
    name.chars()
        .next()
        .is_some_and(|first| first.len_utf16() == 1 && !first.to_uppercase().eq([first]))
}

/// `isFirstLetterCapitalized` of the plugin. Signs without case, such as `$`, count as capitals.
pub fn is_first_letter_capitalized(word: Option<&str>) -> bool {
    let Some(word) = word.filter(|word| !word.is_empty()) else { return false };
    match word.trim_start_matches('_').chars().next() {
        // The plugin looks at one UTF-16 unit, and half an emoji has no case
        Some(first) => first.len_utf16() == 2 || first.to_uppercase().eq([first]),
        None => true,
    }
}

/// Position in the walk. Entering and leaving a node each count as one step.
pub type Time = u32;

/// The point behind the whole walk, where the plugin runs its `Program:exit` handlers.
pub const END: Time = Time::MAX;

/// A step of the walk.
#[derive(Debug, Clone, Copy)]
pub enum Step<'c, 'a> {
    Enter(Node<'c, 'a>),
    Exit(Node<'c, 'a>),
}

/// Settings that `eslint-plugin-react` reads for a file.
struct Settings {
    pragma: String,
    create_class: String,
    wrappers: Vec<Wrapper>,
    prop_wrappers: Vec<PropWrapper>,
    react_version: Version,
    flow_version: Option<Version>,
}

/// Function that makes a component out of another one, such as `React.memo`.
struct Wrapper {
    object: Option<String>,
    property: Option<String>,
}

/// Entry of the `propWrapperFunctions` setting.
#[derive(Debug, Clone)]
pub struct PropWrapper {
    /// Set if the setting names the function by a string.
    pub name: Option<String>,
    pub object: Option<String>,
    pub property: Option<String>,
    pub exact: bool,
}

/// Major, minor and patch.
pub type Version = (u64, u64, u64);

/// The plugin assumes this version of React if the settings name none.
pub const LATEST: Version = (999, 999, 999);

impl Settings {
    fn new(ctx: &LintContext) -> Self {
        let json = ctx.settings().json.as_ref();
        let top = |key: &str| json.and_then(|settings| settings.get(key));
        let text = |value: Option<&Json>| {
            value.and_then(Json::as_str).filter(|text| !text.is_empty()).map(ToString::to_string)
        };
        let field = |entry: &Json, key: &str| text(entry.get(key));
        let list = |key: &str| top(key).and_then(Json::as_array).into_iter().flatten();

        let pragma = pragma(ctx).to_string();
        let mut wrappers: Vec<Wrapper> = list("componentWrapperFunctions")
            .map(|entry| match entry.as_str() {
                Some(name) => Wrapper { object: None, property: Some(name.to_string()) },
                None => Wrapper {
                    object: field(entry, "object")
                        .map(|object| if object == "<pragma>" { pragma.clone() } else { object }),
                    property: field(entry, "property"),
                },
            })
            .collect();
        for property in ["forwardRef", "memo"] {
            wrappers.push(Wrapper {
                object: Some(pragma.clone()),
                property: Some(property.to_string()),
            });
        }
        let prop_wrappers = list("propWrapperFunctions")
            .map(|entry| PropWrapper {
                name: text(Some(entry)),
                object: field(entry, "object"),
                property: field(entry, "property"),
                exact: entry.get("exact") == Some(&Json::Bool(true)),
            })
            .collect();
        Self {
            create_class: text(react_setting(ctx, "createClass"))
                .unwrap_or_else(|| "createReactClass".to_string()),
            wrappers,
            prop_wrappers,
            react_version: react_version(ctx),
            flow_version: react_setting(ctx, "flowVersion").and_then(coerce_version),
            pragma,
        }
    }
}

/// A setting under `react` that JavaScript counts as true, as the plugin asks for each.
pub(super) fn react_setting<'c>(ctx: &'c LintContext, key: &str) -> Option<&'c Json> {
    let value = ctx.settings().json.as_ref()?.get("react")?.get(key)?;
    let is_truthy = match value {
        Json::Null | Json::Bool(false) => false,
        Json::Number(number) => number.as_f64() != Some(0.0),
        Json::String(text) => !text.is_empty(),
        _ => true,
    };
    is_truthy.then_some(value)
}

/// `pragmaUtil.getFromContext`: the name that the classic JSX transform calls, `React` unless a
/// `@jsx` comment or `settings.react.pragma` names another.
///
/// Rules that look for `React` without the components of the file call it. `ctx.react()` keeps the
/// answer for the others.
pub fn pragma<'c>(ctx: &'c LintContext) -> &'c str {
    jsx_annotation(ctx)
        .or_else(|| react_setting(ctx, "pragma").and_then(Json::as_str))
        .filter(|pragma| is_ascii_identifier(pragma))
        .unwrap_or("React")
}

/// `pragmaUtil.getFragmentFromContext`: the name of the fragment component.
///
/// Rules that look for `<Fragment>` call it.
pub fn fragment_name<'c>(ctx: &'c LintContext) -> &'c str {
    react_setting(ctx, "fragment").and_then(Json::as_str).unwrap_or("Fragment")
}

/// The version that `testReactVersion` of the plugin compares with: the one in the settings, the
/// installed one for `detect`, or else the latest.
///
/// Rules that depend on the React version call it. With `detect` it reads files, so call it once
/// per file or only where the answer matters.
pub fn react_version(ctx: &LintContext) -> Version {
    let default_version =
        react_setting(ctx, "defaultVersion").and_then(coerce_version).unwrap_or(LATEST);
    match react_setting(ctx, "version") {
        Some(version) if version == "detect" => installed_react(ctx).unwrap_or(default_version),
        Some(version) => coerce_version(version).unwrap_or(default_version),
        None => default_version,
    }
}

/// First name in a `/* @jsx h */` comment.
fn jsx_annotation<'c>(ctx: &'c LintContext) -> Option<&'c str> {
    // ESLint also counts the `#!` line as a comment
    let hashbang = ctx.source_text().strip_prefix("#!").and_then(|line| line.lines().next());
    let comments = ctx.comments().iter().map(|comment| ctx.source_range(comment.content_span()));
    hashbang.into_iter().chain(comments).find_map(|mut text| {
        while let Some(at) = text.find("@jsx") {
            text = &text[at + "@jsx".len()..];
            let name = text.trim_start_matches(is_whitespace);
            if name.len() < text.len() && !name.is_empty() {
                let name = name.split(is_whitespace).next().unwrap_or_default();
                return Some(name.split('.').next().unwrap_or_default());
            }
        }
        None
    })
}

fn is_ascii_identifier(text: &str) -> bool {
    let is_start = |byte: u8| byte.is_ascii_alphabetic() || byte == b'_' || byte == b'$';
    text.bytes().next().is_some_and(is_start)
        && text.bytes().all(|byte| is_start(byte) || byte.is_ascii_digit())
}

/// Reads a version out of a setting like the plugin does with `semver.coerce`.
fn coerce_version(version: &Json) -> Option<Version> {
    let text = match version {
        Json::String(text) => text.clone(),
        other => other.to_string(),
    };
    // The plugin turns each part into a number first, so `>16.3.0` becomes `NaN.3.0`
    let parts = text.split('.').map(|part| {
        let part = part.trim();
        if part.is_empty() { Some(0) } else { part.parse::<u64>().ok() }
    });
    let parts: Vec<Option<u64>> = parts.collect();
    let start = parts.iter().position(Option::is_some)?;
    let mut numbers = parts[start..].iter().map_while(|part| *part);
    Some((numbers.next()?, numbers.next().unwrap_or_default(), numbers.next().unwrap_or_default()))
}

/// Version of the `react` package that the file would import, for the setting `detect`.
fn installed_react(ctx: &LintContext) -> Option<Version> {
    ctx.file_path().ancestors().skip(1).find_map(|folder| {
        let package = std::fs::read_to_string(folder.join("node_modules/react/package.json")).ok();
        let package: Json = serde_json::from_str(&package?).ok()?;
        coerce_version(package.get("version")?)
    })
}

/// The ESTree view of a file with the components that the plugin detects in it.
///
/// `FileCache` holds one per file, and `LintContext::react` hands it to rules.
pub struct ReactFile<'a> {
    /// The same view that `indent` reads, one for the file.
    tree: Rc<EstreeTree>,
    kinds: Vec<Kind>,
    source: &'a str,
    comments: &'a [Comment],
    is_typescript: bool,
    settings: Settings,
    /// Nodes in the order of the walk. The highest bit marks a step that leaves the node.
    steps: Vec<u32>,
    /// The nodes of each type, in the order of the walk. The ones of a type stand together.
    ///
    /// About 40 rules look for a few types, and going through the whole file for each took longer
    /// than their checks.
    by_kind: Vec<EstreeId>,
    /// Where each type starts in `by_kind`, by its number. The last entry is the end of the list.
    kind_starts: [u32; Kind::COUNT + 1],
    enter: Vec<Time>,
    exit: Vec<Time>,
    scope_of: Vec<ScopeIndex>,
    /// Node that ESLint calls `scope.block`.
    blocks: IndexVec<ScopeIndex, Option<EstreeId>>,
    /// Nodes that open a scope or declare a variable, by start and type.
    declarations: FxHashMap<(u32, Kind), EstreeId>,
    /// Identifiers by start. Filled when a rule first looks for the uses of a variable.
    identifiers: RefCell<FxHashMap<u32, EstreeId>>,
    pub(super) components: RefCell<Components>,
    /// Whether one of the components is a class or an object for `createReactClass`.
    has_class_component: Cell<bool>,
    /// Whether the walk that fills `components` still runs.
    is_detecting: Cell<bool>,
    es6_components: RefCell<FxHashMap<EstreeId, bool>>,
    /// Closest class or `createReactClass` component around a scope.
    class_components: RefCell<FxHashMap<ScopeIndex, Option<EstreeId>>>,
    /// Answers of `is_returning_jsx`, by function, `strict` and `ignore_null`.
    returns: RefCell<FxHashMap<(EstreeId, bool, bool), bool>>,
    stateless_components: RefCell<FxHashMap<EstreeId, Option<EstreeId>>>,
    /// Set when an answer depended on the components that were known at that time.
    depends_on_time: Cell<bool>,
}

const EXIT: u32 = 1 << 31;

impl<'a> ReactFile<'a> {
    /// Walks the file the way `Components.detect` does.
    ///
    /// @param `custom_validators` - Option of the same name. Only two rules have it, and they build
    /// a view of their own if it is set.
    pub fn new(ctx: &LintContext<'a>, custom_validators: &[String]) -> Self {
        let program = ctx.nodes().program();
        let tree = ctx.estree_tree();
        let names = Kind::all();
        let count = tree.len();
        let kinds: Vec<Kind> = (0..count)
            .map(|id| names.get(tree.r#type(id)).copied().unwrap_or(Kind::Other))
            .collect();

        let scopes = ctx.scope_manager();
        let mut declarations = FxHashMap::default();
        let mut field_values = FxHashMap::default();
        for id in 0..count {
            let kind = kinds[id as usize];
            if matches!(kind, Kind::PropertyDefinition | Kind::AccessorProperty)
                && let Some(value) = tree.node(id, "value")
            {
                field_values.insert(tree.span(value).start, value);
            }
            if kind.is_scope_or_declaration() {
                let start = if kind == Kind::Program { 0 } else { tree.span(id).start };
                declarations.insert((start, kind), id);
            }
        }
        let find = |node: NodeId| find_declaration(ctx, &declarations, node);

        // Scopes by the node that opens them. A field's value opens one, whatever its type is.
        let mut blocks: IndexVec<ScopeIndex, Option<EstreeId>> =
            scopes.scopes.iter().map(|_| None).collect();
        let mut inner_scopes: FxHashMap<EstreeId, ScopeIndex> = FxHashMap::default();
        for (node, opened) in scopes.nodes_with_scopes() {
            let block = if scopes.scopes[opened[0]].kind == ScopeKind::ClassFieldInitializer {
                field_values.get(&ctx.nodes().kind(node).span().start).copied()
            } else {
                find(node)
            };
            for scope in opened {
                blocks[*scope] = block;
            }
            if let (Some(block), Some(scope)) = (block, opened.last()) {
                inner_scopes.insert(block, *scope);
            }
        }
        let mut scope_of = vec![ScopeManager::GLOBAL; count as usize];
        // A parent has a lower id than its children
        for id in 0..count {
            let around = tree.parent(id).map(|parent| {
                if kinds[parent as usize] == Kind::Program {
                    inner_scopes.get(&parent).copied().unwrap_or(ScopeManager::GLOBAL)
                } else {
                    scope_of[parent as usize]
                }
            });
            if let Some(around) = around {
                scope_of[id as usize] = inner_scopes.get(&id).copied().unwrap_or(around);
            }
        }

        let mut enter = vec![0; count as usize];
        let mut exit = vec![0; count as usize];
        let mut steps = Vec::with_capacity(count as usize * 2);
        let mut stack = vec![tree.root()];
        let mut children = vec![];
        while let Some(step) = stack.pop() {
            let time = Time::try_from(steps.len()).unwrap_or(END);
            steps.push(step);
            if step & EXIT != 0 {
                exit[(step & !EXIT) as usize] = time;
                continue;
            }
            enter[step as usize] = time;
            stack.push(step | EXIT);
            // ESLint visits a body behind the types of its function or class
            let has_late_body =
                kinds[step as usize].is_function() || kinds[step as usize].is_class();
            tree.push_children(step, has_late_body.then_some("body"), &mut children);
            while let Some(child) = children.pop() {
                stack.push(child);
            }
        }

        // The walk leaves out plain objects and pairs of parentheses, so this counts its steps
        let entered = || steps.iter().filter(|step| *step & EXIT == 0);
        let mut kind_starts = [0; Kind::COUNT + 1];
        for id in entered() {
            kind_starts[kinds[*id as usize] as usize + 1] += 1;
        }
        for kind in 0..Kind::COUNT {
            kind_starts[kind + 1] += kind_starts[kind];
        }
        let mut by_kind = vec![0; steps.len() / 2];
        let mut next = kind_starts;
        for id in entered() {
            let place = &mut next[kinds[*id as usize] as usize];
            by_kind[*place as usize] = *id;
            *place += 1;
        }

        let file = Self {
            tree,
            kinds,
            source: ctx.source_text(),
            comments: &program.comments,
            is_typescript: program.source_type.is_typescript(),
            settings: Settings::new(ctx),
            steps,
            by_kind,
            kind_starts,
            enter,
            exit,
            scope_of,
            blocks,
            declarations,
            identifiers: RefCell::default(),
            components: RefCell::default(),
            has_class_component: Cell::new(false),
            is_detecting: Cell::new(true),
            es6_components: RefCell::default(),
            class_components: RefCell::default(),
            returns: RefCell::default(),
            stateless_components: RefCell::default(),
            depends_on_time: Cell::new(false),
        };
        React { file: &file, ctx, scopes }.detect(custom_validators);
        file.is_detecting.set(false);
        file
    }

    fn at(&self, id: EstreeId) -> Node<'_, 'a> {
        Node { file: self, id }
    }
}

/// Finds the ESTree node of a node that opens a scope or declares a variable.
fn find_declaration(
    ctx: &LintContext,
    declarations: &FxHashMap<(u32, Kind), EstreeId>,
    node: NodeId,
) -> Option<EstreeId> {
    let ast_kind = ctx.nodes().kind(node);
    let kind = Kind::of_ast(ast_kind);
    let start = if kind == Kind::Program { 0 } else { ast_kind.span().start };
    declarations.get(&(start, kind)).copied()
}

/// Runs a rule that has the option `customValidators`.
///
/// The option changes which props the plugin knows, so such a file needs a view of its own. Without
/// it, the rule reads the shared one.
pub fn with_custom_validators<'a>(
    ctx: &LintContext<'a>,
    custom_validators: &[String],
    run: impl FnOnce(React<'_, 'a>),
) {
    if !ctx.may_have_components() {
        return;
    }
    if custom_validators.is_empty() {
        run(ctx.react());
    } else {
        run(React::new(&ReactFile::new(ctx, custom_validators), ctx));
    }
}

/// A node of the ESTree view, with the names that the originals use.
#[derive(Clone, Copy)]
pub struct Node<'c, 'a> {
    file: &'c ReactFile<'a>,
    id: EstreeId,
}

impl PartialEq for Node<'_, '_> {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

impl std::fmt::Debug for Node<'_, '_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {:?}", self.file.tree.r#type(self.id), self.text())
    }
}

impl<'c, 'a> Node<'c, 'a> {
    pub fn id(self) -> EstreeId {
        self.id
    }

    pub fn kind(self) -> Kind {
        self.file.kinds[self.id as usize]
    }

    pub fn is(self, kind: Kind) -> bool {
        self.kind() == kind
    }

    pub fn span(self) -> Span {
        self.file.tree.span(self.id)
    }

    /// What `sourceCode.getText(node)` gives.
    pub fn text(self) -> &'a str {
        self.span().source_text(self.file.source)
    }

    pub fn parent(self) -> Option<Self> {
        self.file.tree.parent(self.id).map(|id| self.file.at(id))
    }

    /// The nodes around this one, from the inside out.
    pub fn ancestors(self) -> impl Iterator<Item = Self> {
        std::iter::successors(self.parent(), |node| node.parent())
    }

    /// When the walk enters this node. The plugin has already looked at the node itself then.
    pub fn enter(self) -> Time {
        self.file.enter[self.id as usize]
    }

    /// When the walk leaves this node.
    pub fn exit(self) -> Time {
        self.file.exit[self.id as usize]
    }

    /// Node in a field, or `None` if the field holds none.
    pub fn get(self, field: &str) -> Option<Self> {
        self.file.tree.node(self.id, field).map(|id| self.file.at(id))
    }

    /// Whether the node type has this field, which the originals ask as `'field' in node`.
    pub fn has(self, field: &str) -> bool {
        self.file.tree.field(self.id, field).is_some()
    }

    /// Whether a field holds a list, which the originals ask as `if (node.properties)`.
    pub fn has_list(self, field: &str) -> bool {
        matches!(self.file.tree.field(self.id, field), Some(Value::List(..)))
    }

    /// Entries of a list. A hole in an array is `None`.
    pub fn list(self, field: &str) -> impl DoubleEndedIterator<Item = Option<Self>> + use<'c, 'a> {
        let file = self.file;
        let list = match file.tree.field(self.id, field) {
            Some(list @ Value::List(..)) => file.tree.items(list),
            _ => &[],
        };
        list.iter().map(move |item| match item {
            Value::Node(id) => Some(file.at(*id)),
            _ => None,
        })
    }

    /// Nodes in a list, without holes.
    pub fn nodes(self, field: &str) -> impl DoubleEndedIterator<Item = Self> + use<'c, 'a> {
        self.list(field).flatten()
    }

    /// Number of entries in a list, with holes.
    pub fn count(self, field: &str) -> usize {
        self.list(field).count()
    }

    pub fn is_true(self, field: &str) -> bool {
        self.file.tree.is_true(self.id, field)
    }

    /// Text in a field, which fits names and operators.
    pub fn string(self, field: &str) -> Option<&'c str> {
        let value = self.file.tree.field(self.id, field)?;
        self.file.tree.json(value).strip_prefix('"')?.strip_suffix('"')
    }

    /// `node.name` if it is a string.
    pub fn name(self) -> Option<&'c str> {
        self.string("name")
    }

    /// `node.value`, which is only a plain value for literals.
    pub fn value(self) -> JsValue {
        let tree = &self.file.tree;
        let Some(value) = tree.field(self.id, "value") else { return JsValue::Undefined };
        let json = match value {
            Value::Primitive(..) => tree.json(value),
            _ => return JsValue::Other("[object Object]".into()),
        };
        if tree.field(self.id, "regex").is_some() {
            return JsValue::Other(self.text().into());
        }
        if let Some(bigint) = self.string("bigint") {
            return JsValue::Other(bigint.into());
        }
        match serde_json::from_str(json) {
            Ok(Json::Null) => JsValue::Null,
            Ok(Json::Bool(value)) => JsValue::Bool(value),
            Ok(Json::Number(value)) => JsValue::Number(value.as_f64().unwrap_or(f64::NAN)),
            // Oxc keeps entities such as `&amp;`, which only a JSX attribute has
            Ok(Json::String(value))
                if self.parent().is_some_and(|parent| parent.is(Kind::JSXAttribute)) =>
            {
                JsValue::String(decode_jsx(&value, false, self.file.is_typescript).into())
            }
            Ok(Json::String(value)) => JsValue::String(value.into()),
            // Half a surrogate pair is no valid JSON for this parser
            _ => JsValue::String(json.trim_matches('"').into()),
        }
    }

    /// Whether `node.value === null`.
    pub fn is_null_value(self) -> bool {
        self.value() == JsValue::Null
    }

    /// Name of the property of a member expression or the like, which is `node.property.name`.
    pub fn property_name(self) -> Option<&'c str> {
        self.get("property")?.name()
    }

    /// Name of the object of a member expression, which is `node.object.name`.
    pub fn object_name(self) -> Option<&'c str> {
        self.get("object")?.name()
    }

    /// Name of a JSX tag as `a` or `a.b`, for rules that compare it with names in the options.
    ///
    /// Only the last two parts count, so `a.b.c` is `undefined.c`.
    ///
    /// @returns `None` for `a:b`, where the originals have a node in place of a string.
    pub fn tag_name(self) -> Option<CompactStr> {
        match self.get("object") {
            Some(object) => {
                let object = object.name().unwrap_or("undefined");
                let property = self.property_name().unwrap_or("undefined");
                Some(format!("{object}.{property}").into())
            }
            None => self.name().map(Into::into),
        }
    }

    /// Name that a key or the property of a member expression has without running the code.
    ///
    /// Two rules have this as `getName`. It gives the name of the variable for `[a]` too.
    pub fn static_name(self) -> Option<CompactStr> {
        match self.kind() {
            Kind::Identifier => self.name().map(Into::into),
            Kind::Literal => Some(self.value().to_text()),
            Kind::TemplateLiteral if self.count("expressions") == 0 => {
                let text = self.text();
                let text = text.strip_prefix('`').and_then(|text| text.strip_suffix('`'))?;
                // The TypeScript parser keeps line breaks as they are in `raw`
                if self.file.is_typescript {
                    return Some(text.into());
                }
                Some((&*text.cow_replace("\r\n", "\n")).into())
            }
            _ => None,
        }
    }

    /// Whether the parent is an assignment to this node.
    pub fn is_assignment_target(self) -> bool {
        self.parent().is_some_and(|parent| {
            parent.is(Kind::AssignmentExpression) && parent.get("left") == Some(self)
        })
    }

    /// `propsUtil.getTypeArguments`.
    pub fn type_arguments(self) -> Option<Self> {
        if self.has("typeArguments") {
            self.get("typeArguments")
        } else {
            self.get("typeParameters")
        }
    }

    /// The expression inside of one `as` assertion.
    pub fn unwrap_as(self) -> Self {
        if self.is(Kind::TSAsExpression) { self.get("expression").unwrap_or(self) } else { self }
    }

    /// Whether this is `this.props`, also with `this as any`.
    pub fn is_this_props(self) -> bool {
        self.is(Kind::MemberExpression)
            && self.get("object").is_some_and(|object| object.unwrap_as().is(Kind::ThisExpression))
            && self.property_name() == Some("props")
    }

    /// `astUtil.getPropertyNameNode`.
    pub fn property_name_node(self) -> Option<Self> {
        if let Some(key) = self.get("key") {
            return Some(key);
        }
        if self.is(Kind::MemberExpression) { self.get("property") } else { None }
    }

    /// `astUtil.getPropertyName`. It gives the name of the variable for `a[b]` too.
    pub fn key_name(self) -> Option<&'c str> {
        self.property_name_node().map_or(Some(""), Self::name)
    }

    /// `astUtil.getKeyValue`.
    pub fn key_value(self) -> JsValue {
        match self.get("key").or_else(|| self.get("argument")) {
            Some(key) if key.is(Kind::Identifier) => JsValue::of(key.name()),
            Some(key) => key.value(),
            None => JsValue::Undefined,
        }
    }

    /// Members of a class or an object, which `astUtil.getComponentProperties` gives.
    pub fn component_properties(self) -> impl DoubleEndedIterator<Item = Self> + use<'c, 'a> {
        let (owner, field) = match self.kind() {
            Kind::ClassDeclaration | Kind::ClassExpression => {
                (self.get("body").unwrap_or(self), "body")
            }
            Kind::ObjectExpression => (self, "properties"),
            _ => (self, ""),
        };
        owner.nodes(field)
    }

    /// `propsUtil.isPropTypesDeclaration`.
    pub fn is_prop_types_declaration(self) -> bool {
        self.is_typed_field("props") || self.key_name() == Some("propTypes")
    }

    /// `propsUtil.isContextTypesDeclaration`.
    pub fn is_context_types_declaration(self) -> bool {
        self.is_typed_field("context") || self.key_name() == Some("contextTypes")
    }

    /// `propsUtil.isDefaultPropsDeclaration`.
    pub fn is_default_props_declaration(self) -> bool {
        matches!(self.key_name(), Some("defaultProps" | "getDefaultProps"))
    }

    /// `propsUtil.isDisplayNameDeclaration`.
    pub fn is_display_name_declaration(self) -> bool {
        match self.kind() {
            Kind::PropertyDefinition => self.get("key").and_then(Self::name) == Some("displayName"),
            Kind::Identifier => self.name() == Some("displayName"),
            Kind::Literal => self.value().as_str() == Some("displayName"),
            _ => false,
        }
    }

    fn is_typed_field(self, name: &str) -> bool {
        self.is(Kind::PropertyDefinition)
            && self.get("typeAnnotation").is_some()
            && self.get("key").and_then(Self::name) == Some(name)
    }

    /// Whether the first or second token of the node is `props`.
    pub fn starts_with_props(self) -> bool {
        let mut text = self.text();
        for _ in 0..2 {
            let length = text
                .find(|char: char| !(char.is_alphanumeric() || char == '_' || char == '$'))
                .unwrap_or(text.len());
            if &text[..length] == "props" {
                return true;
            }
            let sign = if text.starts_with("...") {
                3
            } else {
                text.chars().next().map_or(0, char::len_utf8)
            };
            text = skip_trivia(&text[length.max(sign)..]);
        }
        false
    }

    /// `astUtil.findReturnStatement`. It finds none in nested blocks, except for the last `case`.
    pub fn find_return_statement(self) -> Option<Self> {
        let owner = self.get("value").unwrap_or(self);
        let body = owner.get("body")?;
        last_return(body.nodes("body"))
    }

    /// Whether the node is `this.state`.
    pub fn is_state_member(self) -> bool {
        self.is(Kind::MemberExpression)
            && self.get("object").is_some_and(|object| object.is(Kind::ThisExpression))
            && self.property_name() == Some("state")
    }
}

fn last_return<'c, 'a>(
    nodes: impl DoubleEndedIterator<Item = Node<'c, 'a>>,
) -> Option<Node<'c, 'a>> {
    for node in nodes.rev() {
        if node.is(Kind::ReturnStatement) {
            return Some(node);
        }
        if node.is(Kind::SwitchStatement)
            && let Some(case) = node.nodes("cases").next_back()
        {
            return last_return(case.nodes("consequent"));
        }
    }
    None
}

/// Text behind the spaces and comments at its start.
fn skip_trivia(text: &str) -> &str {
    let mut text = text.trim_start_matches(is_whitespace);
    loop {
        let rest = if let Some(comment) = text.strip_prefix("/*") {
            comment.split_once("*/").map_or("", |(_, rest)| rest)
        } else if let Some(comment) = text.strip_prefix("//") {
            comment.find(is_line_break).map_or("", |end| &comment[end..])
        } else {
            return text;
        };
        text = rest.trim_start_matches(is_whitespace);
    }
}

/// A component as the plugin stores it.
pub struct Component {
    pub node: EstreeId,
    /// When the plugin was sure, at least a bit, and not at all that this is a component.
    maybe_since: Option<Time>,
    sure_since: Option<Time>,
    banned_since: Option<Time>,
    /// Missing if the plugin found no declaration.
    pub declared_prop_types: Option<PropTypes>,
    pub ignore_props_validation: bool,
    /// Shared like the array of the original, because it adds to one list from two places.
    pub(super) used: Option<Rc<RefCell<Vec<UsedProp>>>>,
    pub ignore_unused_prop_types_validation: bool,
    pub default_props: Option<DefaultProps>,
}

impl Component {
    fn confidence(&self, at: Time) -> u8 {
        let is_past = |time: Option<Time>| time.is_some_and(|time| time <= at);
        if is_past(self.banned_since) {
            0
        } else if is_past(self.sure_since) {
            2
        } else {
            u8::from(is_past(self.maybe_since))
        }
    }

    /// Whether the plugin is sure that this is a component, seen from the end of the walk.
    pub(super) fn is_sure(&self) -> bool {
        self.confidence(END) >= 2
    }

    /// Whether the plugin looked for used props here, even if it found none.
    pub fn has_used_prop_types(&self) -> bool {
        self.used.is_some()
    }

    /// Props that the component reads.
    pub fn used_prop_types(&self) -> Vec<UsedProp> {
        self.used.as_ref().map_or_else(Vec::new, |used| used.borrow().clone())
    }

    /// Merges a list into the used props, and starts a new list like `concat` does.
    pub(super) fn add_used(&mut self, props: &[UsedProp]) {
        let mut merged = self.used_prop_types();
        let known = merged.len();
        for prop in props {
            if !merged[..known].iter().any(|other| other.is_same(prop)) {
                merged.push(prop.clone());
            }
        }
        self.used = Some(Rc::new(RefCell::new(merged)));
    }
}

/// The list of components. A key is a range, so two nodes with the same range are one component.
#[derive(Default)]
pub(super) struct Components {
    pub list: Vec<Component>,
    by_span: FxHashMap<Span, usize>,
}

impl Components {
    /// Index of the component at a node, if the plugin is at least a bit sure.
    pub fn get(&self, node: Node, at: Time) -> Option<usize> {
        let index = *self.by_span.get(&node.span())?;
        (self.list[index].confidence(at) >= 1).then_some(index)
    }

    /// Index of the closest component at or around a node.
    pub fn closest(&self, node: Node, at: Time) -> Option<usize> {
        std::iter::once(node).chain(node.ancestors()).find_map(|node| self.get(node, at))
    }

    pub fn add(&mut self, node: Node, confidence: u8, now: Time) -> usize {
        let span = node.span();
        let index = *self.by_span.entry(span).or_insert_with(|| {
            self.list.push(Component {
                node: node.id,
                maybe_since: None,
                sure_since: None,
                banned_since: None,
                declared_prop_types: None,
                ignore_props_validation: false,
                used: None,
                ignore_unused_prop_types_validation: false,
                default_props: None,
            });
            self.list.len() - 1
        });
        let component = &mut self.list[index];
        match confidence {
            0 => component.banned_since.get_or_insert(now),
            1 => component.maybe_since.get_or_insert(now),
            _ => component.sure_since.get_or_insert(now),
        };
        index
    }

    /// `components.list()`: gives the used props of an unsure component to the one around it.
    fn merge_used_props(&mut self, file: &ReactFile, now: Time) {
        let mut merged: Vec<(usize, Vec<UsedProp>)> = vec![];
        for component in &self.list {
            if component.confidence(now) >= 2 {
                continue;
            }
            let around = file
                .at(component.node)
                .ancestors()
                .take_while(|node| !node.is(Kind::Decorator))
                .find_map(|node| self.get(node, now));
            let Some(around) = around else { continue };
            // A property of a pattern has the kind `init`, which the plugin leaves out
            let props = component
                .used_prop_types()
                .into_iter()
                .filter(|prop| file.at(prop.node).string("kind") != Some("init"));
            match merged.iter_mut().find(|(index, _)| *index == around) {
                Some((_, list)) => {
                    let known = list.len();
                    for prop in props {
                        if !list[..known].iter().any(|other| other.is_same(&prop)) {
                            list.push(prop);
                        }
                    }
                }
                None => merged.push((around, props.collect())),
            }
        }
        for (index, props) in merged {
            if self.list[index].confidence(now) >= 2 {
                self.list[index].add_used(&props);
            }
        }
    }
}

/// What `Components.detect` gives a rule: the components of a file and the helpers around them.
#[derive(Clone, Copy)]
pub struct React<'c, 'a> {
    pub(super) file: &'c ReactFile<'a>,
    pub(super) ctx: &'c LintContext<'a>,
    pub(super) scopes: &'c ScopeManager<'a>,
}

impl<'c, 'a> React<'c, 'a> {
    pub fn new(file: &'c ReactFile<'a>, ctx: &'c LintContext<'a>) -> Self {
        Self { file, ctx, scopes: ctx.scope_manager() }
    }

    pub fn program(self) -> Node<'c, 'a> {
        self.file.at(self.file.tree.root())
    }

    pub fn node(self, id: EstreeId) -> Node<'c, 'a> {
        self.file.at(id)
    }

    /// Every step of the walk through the file, in the order in which ESLint calls a rule.
    pub fn steps(self) -> impl Iterator<Item = Step<'c, 'a>> {
        self.file.steps.iter().map(move |step| self.step(*step))
    }

    fn step(self, step: u32) -> Step<'c, 'a> {
        if step & EXIT == 0 {
            Step::Enter(self.node(step))
        } else {
            Step::Exit(self.node(step & !EXIT))
        }
    }

    /// The steps of the walk that enter or leave a node of these types.
    pub fn steps_of<const N: usize>(self, kinds: [Kind; N]) -> impl Iterator<Item = Step<'c, 'a>> {
        let ReactFile { enter, exit, .. } = self.file;
        let mut steps: Vec<(Time, u32)> = kinds
            .into_iter()
            .flat_map(|kind| self.ids_of(kind))
            .flat_map(|id| [(enter[*id as usize], *id), (exit[*id as usize], *id | EXIT)])
            .collect();
        steps.sort_unstable();
        steps.into_iter().map(move |(_, step)| self.step(step))
    }

    /// Every node of these types, in the order in which ESLint enters them.
    pub fn nodes_of<const N: usize>(self, kinds: [Kind; N]) -> impl Iterator<Item = Node<'c, 'a>> {
        let mut ids: Vec<EstreeId> =
            kinds.into_iter().flat_map(|kind| self.ids_of(kind)).copied().collect();
        if N > 1 {
            ids.sort_by_key(|id| self.file.enter[*id as usize]);
        }
        ids.into_iter().map(move |id| self.node(id))
    }

    /// Whether the file has a node of this type.
    pub fn has(self, kind: Kind) -> bool {
        !self.ids_of(kind).is_empty()
    }

    /// Whether a component of the file is a class or an object for `createReactClass`.
    ///
    /// Rules about such components ask it first, because few files have one today.
    pub fn has_class_component(self) -> bool {
        self.file.has_class_component.get()
    }

    fn ids_of(self, kind: Kind) -> &'c [EstreeId] {
        let starts = &self.file.kind_starts[kind as usize..];
        &self.file.by_kind[starts[0] as usize..starts[1] as usize]
    }

    pub fn pragma(self) -> &'c str {
        &self.file.settings.pragma
    }

    pub fn react_version(self) -> Version {
        self.file.settings.react_version
    }

    pub fn flow_version(self) -> Option<Version> {
        self.file.settings.flow_version
    }

    pub fn is_typescript(self) -> bool {
        self.file.is_typescript
    }

    /// The components that the plugin is sure about, in the order in which it found them.
    ///
    /// Rules read it where the original reads `components.list()` in `Program:exit`.
    pub fn components(self) -> Vec<Ref<'c, Component>> {
        let components = self.file.components.borrow();
        (0..components.list.len())
            .filter(|index| components.list[*index].confidence(END) >= 2)
            .map(|index| Ref::map(self.file.components.borrow(), |found| &found.list[index]))
            .collect()
    }

    /// Whether [`Self::components`] would find any.
    pub fn has_components(self) -> bool {
        let components = self.file.components.borrow();
        components.list.iter().any(|component| component.confidence(END) >= 2)
    }

    /// `components.get(node)`: the component at exactly this node.
    pub fn component(self, node: Node, at: Time) -> Option<Node<'c, 'a>> {
        let components = self.file.components.borrow();
        components.get(node, at).map(|index| self.node(components.list[index].node))
    }

    /// Whether the plugin is sure at the end that this node is a component.
    pub fn is_sure_component(self, node: Node) -> bool {
        let components = self.file.components.borrow();
        components.get(node, END).is_some_and(|index| components.list[index].confidence(END) >= 2)
    }

    /// `components.get(node)` for a rule that reads what the plugin stored there.
    pub fn component_data(self, node: Node) -> Option<Ref<'c, Component>> {
        let index = self.file.components.borrow().get(node, END)?;
        Some(Ref::map(self.file.components.borrow(), |components| &components.list[index]))
    }

    // Scopes and variables

    /// `sourceCode.getScope(node)`.
    pub fn scope_of(self, node: Node) -> ScopeIndex {
        self.file.scope_of[node.id as usize]
    }

    /// `scope.block`.
    pub fn block(self, scope: ScopeIndex) -> Option<Node<'c, 'a>> {
        self.file.blocks[scope].map(|id| self.node(id))
    }

    /// The scope of a node and all scopes around it, from the inside out.
    pub fn scopes_around(self, node: Node) -> impl Iterator<Item = ScopeIndex> {
        std::iter::successors(Some(self.scope_of(node)), move |scope| {
            self.scopes.scopes[*scope].upper
        })
    }

    /// `variableUtil.getVariableFromContext`. It also looks into the first scopes inside.
    pub fn variable(self, node: Node, name: &str) -> Option<VariableIndex> {
        self.scopes_around(node).find_map(|scope| {
            let mut scope = scope;
            for _ in 0..3 {
                if let Some(variable) = self.scopes.variable_in(scope, name) {
                    return Some(variable);
                }
                scope = *self.scopes.scopes[scope].child_scopes.first()?;
            }
            None
        })
    }

    /// Variable of the outermost scope that a function opens as the value of a class field.
    ///
    /// That scope holds the parameters, or only the function's own name if it has one.
    pub fn variable_of_function(self, function: Node, name: &str) -> Option<VariableIndex> {
        let function = self.node(function.id);
        let field = self
            .scopes_around(function)
            .find(|scope| self.scopes.scopes[*scope].kind == ScopeKind::ClassFieldInitializer)?;
        let scope = self.scopes.scopes[field]
            .child_scopes
            .iter()
            .find(|scope| self.block(**scope) == Some(function))?;
        self.scopes.variable_in(*scope, name)
    }

    /// How often a file uses a variable that the scope of this node itself holds.
    pub fn uses_in_scope(self, node: Node, name: &str) -> Option<usize> {
        let variable = self.scopes.variable_in(self.scope_of(node), name)?;
        Some(self.scopes.variables[variable].references.len())
    }

    /// The context of the rule, for helpers that report on their own.
    pub fn context(self) -> &'c LintContext<'a> {
        self.ctx
    }

    /// The text of the file.
    pub fn source(self) -> &'a str {
        self.file.source
    }

    /// The text of a range.
    pub fn text_of(self, span: Span) -> &'a str {
        span.source_text(self.file.source)
    }

    /// The node that ESLint calls `definition.node`.
    pub fn definition_node(self, definition: &Definition) -> Option<Node<'c, 'a>> {
        find_declaration(self.ctx, &self.file.declarations, definition.node).map(|id| self.node(id))
    }

    /// `variableUtil.findVariableByName`: the first value of a variable.
    pub fn variable_value(self, node: Node, name: &str) -> Option<Node<'c, 'a>> {
        let variable = self.variable(node, name)?;
        let definition = self.scopes.variables[variable].defs.first()?;
        let declaration = self.definition_node(definition)?;
        if definition.kind == DefinitionKind::ImportBinding {
            return Some(declaration);
        }
        declaration.get("init")
    }

    /// The identifier nodes that use a variable, in the order in which ESLint lists them.
    pub fn references(self, variable: VariableIndex) -> Vec<Node<'c, 'a>> {
        let mut identifiers = self.file.identifiers.borrow_mut();
        if identifiers.is_empty() {
            for (id, kind) in (0..).zip(&self.file.kinds) {
                if matches!(kind, Kind::Identifier | Kind::JSXIdentifier) {
                    identifiers.insert(self.file.tree.span(id).start, id);
                }
            }
        }
        self.scopes.variables[variable]
            .references
            .iter()
            .filter_map(|reference| {
                let start = self.scopes.references[*reference].identifier.span.start;
                identifiers.get(&start).map(|id| self.node(*id))
            })
            // ESLint 9 has no references for JSX names in JavaScript files
            .filter(|node| self.is_typescript() || !node.is(Kind::JSXIdentifier))
            .collect()
    }

    // `componentUtil`

    /// Whether the object is what `createReactClass` gets.
    pub fn is_es5_component(self, node: Node) -> bool {
        let Some(callee) = node.parent().and_then(|parent| parent.get("callee")) else {
            return false;
        };
        let Settings { pragma, create_class, .. } = &self.file.settings;
        match callee.kind() {
            Kind::MemberExpression => {
                callee.object_name() == Some(pragma) && callee.property_name() == Some(create_class)
            }
            Kind::Identifier => callee.name() == Some(create_class),
            _ => false,
        }
    }

    /// Whether the class extends `Component` or `PureComponent`, or its JSDoc comment says so.
    pub fn is_es6_component(self, node: Node) -> bool {
        if let Some(known) = self.file.es6_components.borrow().get(&node.id) {
            return *known;
        }
        let is_component = |name: Option<&str>| matches!(name, Some("Component" | "PureComponent"));
        let is_es6 = self.is_explicit_component(node)
            || node.get("superClass").is_some_and(|class| match class.kind() {
                Kind::MemberExpression => {
                    class.object_name() == Some(self.pragma())
                        && is_component(class.property_name())
                }
                Kind::Identifier => is_component(class.name()),
                _ => false,
            });
        self.file.es6_components.borrow_mut().insert(node.id, is_es6);
        is_es6
    }

    /// Whether the class extends `PureComponent`.
    pub fn is_pure_component(self, node: Node) -> bool {
        node.get("superClass").is_some_and(|class| {
            let text = class.text();
            // The plugin puts the pragma into a regular expression, where `$` has a meaning
            let text = match text.strip_prefix(self.pragma()) {
                Some(rest) if !self.pragma().contains('$') => {
                    rest.strip_prefix('.').unwrap_or(text)
                }
                _ => text,
            };
            text == "PureComponent"
        })
    }

    /// Whether a JSDoc comment has `@extends React.Component`.
    fn is_explicit_component(self, node: Node) -> bool {
        if self.file.comments.is_empty() {
            return false;
        }
        self.jsdoc_comment(node).is_some_and(|comment| {
            extends_react_component(self.ctx.source_range(comment.content_span()))
        })
    }

    /// `sourceCode.getJSDocComment(node)`.
    fn jsdoc_comment(self, node: Node) -> Option<&'a Comment> {
        let parent = node.parent()?;
        match node.kind() {
            Kind::ClassDeclaration | Kind::FunctionDeclaration => {
                let is_exported = matches!(
                    parent.kind(),
                    Kind::ExportDefaultDeclaration | Kind::ExportNamedDeclaration
                );
                self.jsdoc_before(if is_exported { parent } else { node })
            }
            Kind::ClassExpression => self.jsdoc_before(parent.parent()?),
            Kind::ArrowFunctionExpression | Kind::FunctionExpression => {
                if !matches!(parent.kind(), Kind::CallExpression | Kind::NewExpression) {
                    let target = std::iter::once(parent).chain(parent.ancestors()).find(|node| {
                        self.comment_before(*node).is_some()
                            || node.kind().is_function()
                            || matches!(
                                node.kind(),
                                Kind::MethodDefinition | Kind::Property | Kind::TSFunctionType
                            )
                    });
                    if let Some(target) = target
                        && !matches!(target.kind(), Kind::FunctionDeclaration | Kind::Program)
                    {
                        return self.jsdoc_before(target);
                    }
                }
                self.jsdoc_before(node)
            }
            _ => None,
        }
    }

    /// `sourceCode.getCommentsBefore(node)`, as one range from the first to the last comment.
    pub fn comments_before(self, node: Node) -> Option<(Span, &'a [Comment])> {
        let start = node.span().start;
        let comments = self.file.comments;
        let after = comments.partition_point(|comment| comment.span.end <= start);
        let mut first = after;
        while let Some(comment) = first.checked_sub(1).map(|index| &comments[index])
            && self.is_blank(
                comment.span.end,
                comments.get(first).filter(|_| first < after).map_or(start, |it| it.span.start),
            )
        {
            first -= 1;
        }
        let found = &comments[first..after];
        Some((Span::new(found.first()?.span.start, found.last()?.span.end), found))
    }

    /// `sourceCode.getCommentsAfter(node)`, as one range from the first to the last comment.
    pub fn comments_after(self, node: Node) -> Option<(Span, &'a [Comment])> {
        let end = node.span().end;
        let comments = self.file.comments;
        let first = comments.partition_point(|comment| comment.span.start < end);
        let mut last = first;
        while let Some(comment) = comments.get(last)
            && self.is_blank(
                comments[..last].last().filter(|_| last > first).map_or(end, |it| it.span.end),
                comment.span.start,
            )
        {
            last += 1;
        }
        let found = &comments[first..last];
        Some((Span::new(found.first()?.span.start, found.last()?.span.end), found))
    }

    fn is_blank(self, start: u32, end: u32) -> bool {
        Span::new(start, end).source_text(self.file.source).chars().all(is_whitespace)
    }

    /// The comment right before a node, with nothing but spaces in between.
    fn comment_before(self, node: Node) -> Option<&'a Comment> {
        // ESLint's program starts at its first token
        let start = if node.is(Kind::Program) {
            node.nodes("body").next()?.span().start
        } else {
            node.span().start
        };
        let after = self.file.comments.partition_point(|comment| comment.span.end <= start);
        let comment = &self.file.comments[after.checked_sub(1)?];
        self.is_blank(comment.span.end, start).then_some(comment)
    }

    fn jsdoc_before(self, node: Node) -> Option<&'a Comment> {
        let comment = self.comment_before(node)?;
        let between = Span::new(comment.span.end, node.span().start.max(comment.span.end));
        let between = between.source_text(self.file.source).cow_replace("\r\n", "\n");
        let is_jsdoc = comment.is_block()
            && self.ctx.source_range(comment.content_span()).starts_with('*')
            && between.chars().filter(|char| is_line_break(*char)).count() <= 1;
        is_jsdoc.then_some(comment)
    }

    /// `componentUtil.getParentES5Component`.
    pub fn parent_es5_component(self, node: Node) -> Option<Node<'c, 'a>> {
        self.scopes_around(node)
            .filter_map(|scope| self.block(scope)?.parent()?.parent())
            .find(|node| self.is_es5_component(*node))
    }

    /// `componentUtil.getParentES6Component`. It looks at the closest class only.
    pub fn parent_es6_component(self, node: Node) -> Option<Node<'c, 'a>> {
        self.scopes_around(node)
            .find(|scope| self.scopes.scopes[*scope].kind == ScopeKind::Class)
            .and_then(|scope| self.block(scope))
            .filter(|class| self.is_es6_component(*class))
    }

    /// The class or `createReactClass` component around a node.
    pub fn parent_class_component(self, node: Node) -> Option<Node<'c, 'a>> {
        let scope = self.scope_of(node);
        if let Some(known) = self.file.class_components.borrow().get(&scope) {
            return known.map(|id| self.node(id));
        }
        let found = self.parent_es6_component(node).or_else(|| self.parent_es5_component(node));
        self.file.class_components.borrow_mut().insert(scope, found.map(|node| node.id));
        found
    }

    // JSX

    /// `isCreateElement` of the plugin.
    pub fn is_create_element(self, node: Node) -> bool {
        let Some(callee) = node.get("callee") else { return false };
        if callee.is(Kind::MemberExpression)
            && callee.property_name() == Some("createElement")
            && callee.object_name() == Some(self.pragma())
        {
            return true;
        }
        callee.name() == Some("createElement")
            && self.is_destructured_from_pragma_import(node, "createElement")
    }

    /// Whether a variable comes from the `react` package, in one of the usual ways.
    pub fn is_destructured_from_pragma_import(self, node: Node, variable: &str) -> bool {
        let Some(variable) = self.variable(node, variable) else { return false };
        let Some(definition) = self.scopes.variables[variable].defs.last() else { return false };
        let Some(declaration) = self.definition_node(definition) else { return false };
        let package = self.pragma().cow_to_lowercase();
        if declaration.is(Kind::VariableDeclarator)
            && let Some(init) = declaration.get("init")
        {
            // `a = React.a`, `{ a } = React`
            if (init.is(Kind::MemberExpression)
                && init.get("object").is_some_and(|object| object.is(Kind::Identifier))
                && init.object_name() == Some(self.pragma()))
                || (init.is(Kind::Identifier) && init.name() == Some(self.pragma()))
            {
                return true;
            }
            // `{ a } = require("react")`, `a = require("react").a`
            let call =
                if init.is(Kind::MemberExpression) { init.get("object") } else { Some(init) };
            return call.filter(|call| call.is(Kind::CallExpression)).is_some_and(|call| {
                call.get("callee").and_then(Node::name) == Some("require")
                    && call
                        .nodes("arguments")
                        .next()
                        .is_some_and(|argument| argument.value().as_str() == Some(&*package))
            });
        }
        definition.kind == DefinitionKind::ImportBinding
            && declaration
                .parent()
                .filter(|parent| parent.is(Kind::ImportDeclaration))
                .and_then(|parent| parent.get("source"))
                .is_some_and(|source| source.value().as_str() == Some(&*package))
    }

    /// Whether a function returns JSX or `null` somewhere.
    pub fn is_returning_jsx_or_null(self, node: Node) -> bool {
        self.is_returning(node, false, false)
    }

    /// Whether a function returns JSX somewhere.
    pub fn is_returning_jsx(self, node: Node) -> bool {
        self.is_returning(node, false, true)
    }

    /// `jsxUtil.isReturningJSX`.
    ///
    /// @param `strict` - Whether both sides of a condition have to be JSX.
    /// @param `ignore_null` - Whether `null` does not count.
    pub fn is_returning(self, node: Node, strict: bool, ignore_null: bool) -> bool {
        let key = (node.id, strict, ignore_null);
        if let Some(known) = self.file.returns.borrow().get(&key) {
            return *known;
        }
        let mut is_found = false;
        traverse_returns(self.node(node.id), &mut |value| {
            is_found = value.is_some_and(|value| self.is_jsx_value(value, strict, ignore_null));
            is_found
        });
        self.file.returns.borrow_mut().insert(key, is_found);
        is_found
    }

    fn is_jsx_value(self, node: Node<'c, 'a>, strict: bool, ignore_null: bool) -> bool {
        let is_jsx = |field: &str| {
            node.get(field).is_some_and(|node| self.is_jsx_value(node, strict, ignore_null))
        };
        let is_either = |one: &str, other: &str| {
            if strict { is_jsx(one) && is_jsx(other) } else { is_jsx(one) || is_jsx(other) }
        };
        match node.kind() {
            Kind::ConditionalExpression => is_either("consequent", "alternate"),
            Kind::LogicalExpression => is_either("left", "right"),
            Kind::SequenceExpression => node
                .nodes("expressions")
                .next_back()
                .is_some_and(|node| self.is_jsx_value(node, strict, ignore_null)),
            Kind::JSXElement | Kind::JSXFragment => true,
            Kind::CallExpression => self.is_create_element(node),
            Kind::Literal => !ignore_null && node.is_null_value(),
            Kind::Identifier => node
                .name()
                .and_then(|name| self.variable_value(node, name))
                .is_some_and(|value| matches!(value.kind(), Kind::JSXElement | Kind::JSXFragment)),
            _ => false,
        }
    }

    /// `jsxUtil.isReturningOnlyNull`.
    pub fn is_returning_only_null(self, node: Node) -> bool {
        /// Notes whether a returned value is `null`, and whether it is something else.
        fn look(node: Node, has_null: &mut bool, has_other: &mut bool) {
            match node.kind() {
                Kind::ConditionalExpression => {
                    let parts = ["test", "consequent", "alternate"].map(|field| node.get(field));
                    let is_null = |part: Option<Node>| part.is_some_and(Node::is_null_value);
                    if is_null(parts[1]) && is_null(parts[2]) {
                        *has_null = true;
                        return;
                    }
                    for part in parts.into_iter().flatten() {
                        look(part, has_null, has_other);
                    }
                }
                Kind::Literal => *has_null |= node.is_null_value(),
                _ => *has_other = true,
            }
        }
        let (mut has_null, mut has_other) = (false, false);
        traverse_returns(self.node(node.id), &mut |value| {
            if let Some(value) = value {
                look(value, &mut has_null, &mut has_other);
            }
            false
        });
        has_null && !has_other
    }

    // `utils` of `Components.detect`

    /// `utils.getPragmaComponentWrapper`: the outermost of `memo(forwardRef(...))` around a node.
    pub fn pragma_component_wrapper(self, node: Node, at: Time) -> Option<Node<'c, 'a>> {
        self.node(node.id)
            .ancestors()
            .take_while(|node| self.is_pragma_component_wrapper(*node, at))
            .last()
    }

    /// `utils.isPragmaComponentWrapper`.
    pub fn is_pragma_component_wrapper(self, node: Node, at: Time) -> bool {
        if !node.is(Kind::CallExpression) {
            return false;
        }
        let Some(callee) = node.get("callee") else { return false };
        self.file.settings.wrappers.iter().any(|wrapper| {
            let (object, property) = (wrapper.object.as_deref(), wrapper.property.as_deref());
            if callee.is(Kind::MemberExpression) {
                return object.is_some()
                    && object == callee.object_name()
                    && property == callee.property_name()
                    && !self.wraps_known_component(node, at);
            }
            property == callee.name()
                && match (object, callee.name()) {
                    (None, _) => true,
                    // Only names from the current pragma have to be imported
                    (Some(object), Some(name)) => {
                        object == self.pragma()
                            && self.is_destructured_from_pragma_import(node, name)
                    }
                    _ => false,
                }
        })
    }

    /// `utils.nodeWrapsComponent`: whether the wrapped function renders a component that is already
    /// known, as in `React.memo((props) => <Known {...props} />)`.
    fn wraps_known_component(self, node: Node, at: Time) -> bool {
        // The original updates the list here, before it knows whether it needs it
        if self.file.is_detecting.get() {
            self.file.components.borrow_mut().merge_used_props(self.file, at);
        }
        let body = node.list("arguments").next().flatten().and_then(|node| node.get("body"));
        let element = match body {
            Some(body) if body.is(Kind::BlockStatement) => body
                .nodes("body")
                .find(|node| node.is(Kind::ReturnStatement))
                .and_then(|node| node.get("argument")),
            body => body,
        };
        let name = element
            .filter(|element| element.is(Kind::JSXElement))
            .and_then(|element| element.get("openingElement")?.get("name")?.name());
        let Some(name) = name else { return false };
        self.file.depends_on_time.set(true);
        self.file.components.borrow().list.iter().any(|component| {
            let node = self.node(component.node);
            let known = match node.kind() {
                Kind::ClassDeclaration => node.get("id"),
                Kind::ArrowFunctionExpression => node
                    .parent()
                    .filter(|parent| parent.is(Kind::VariableDeclarator))
                    .and_then(|parent| parent.get("id")),
                _ => None,
            };
            component.confidence(at) >= 2 && known.and_then(Node::name) == Some(name)
        })
    }

    /// `utils.getParentComponent`: the component around a node.
    pub fn parent_component(self, node: Node, at: Time) -> Option<Node<'c, 'a>> {
        self.parent_class_component(node).or_else(|| self.parent_stateless_component(node, at))
    }

    /// `utils.getParentStatelessComponent`.
    pub fn parent_stateless_component(self, node: Node, at: Time) -> Option<Node<'c, 'a>> {
        self.scopes_around(node).find_map(|scope| self.stateless_component(self.block(scope)?, at))
    }

    /// `utils.getStatelessComponent`: the function itself, or the `memo()` call around it.
    pub fn stateless_component(self, node: Node, at: Time) -> Option<Node<'c, 'a>> {
        if !node.kind().is_function_like() {
            return None;
        }
        if let Some(known) = self.file.stateless_components.borrow().get(&node.id) {
            return known.map(|id| self.node(id));
        }
        let depended = self.file.depends_on_time.replace(false);
        let found = self.find_stateless_component(self.node(node.id), at);
        if !self.file.depends_on_time.get() {
            let id = found.map(|node| node.id);
            self.file.stateless_components.borrow_mut().insert(node.id, id);
        }
        self.file.depends_on_time.set(self.file.depends_on_time.get() || depended);
        found
    }

    fn find_stateless_component(self, node: Node<'c, 'a>, at: Time) -> Option<Node<'c, 'a>> {
        let name = node.get("id").and_then(Node::name);
        if node.is(Kind::FunctionDeclaration) {
            let is_component = (node.get("id").is_none() || is_first_letter_capitalized(name))
                && self.is_returning_jsx_or_null(node);
            return is_component.then_some(node);
        }

        let returns_jsx = || self.is_returning_jsx(node);
        let returns_jsx_or_null = || self.is_returning_jsx_or_null(node);
        let named = |name: Option<&str>| is_first_letter_capitalized(name).then_some(node);
        let name_in = |node: Option<Node<'c, 'a>>, field: &str| node?.get(field)?.name();
        let parent = node.parent()?;
        let left = parent.get("left").filter(|_| parent.is(Kind::AssignmentExpression));
        let member = left.filter(|left| left.is(Kind::MemberExpression));
        let is_property_assignment = member.is_some();

        if parent.is(Kind::ExportDefaultDeclaration) {
            return returns_jsx().then_some(node);
        }
        if parent.is(Kind::VariableDeclarator) && returns_jsx_or_null() {
            return named(name_in(Some(parent), "id"));
        }
        let is_returned = parent.is(Kind::ReturnStatement);
        let is_arrow_body = parent.is(Kind::ArrowFunctionExpression);
        // `() => { return (props) => null }`, `() => (props) => null`
        if (is_returned || (is_arrow_body && parent.is_true("expression"))) && !returns_jsx() {
            return None;
        }
        // `any = () => null`
        if parent.is(Kind::AssignmentExpression) && !is_property_assignment && returns_jsx_or_null()
        {
            return named(name_in(Some(parent), "left"));
        }
        // `any = () => () => null`, `{ any: () => () => null }`
        if is_arrow_body && let Some(owner) = parent.parent() {
            if owner.is(Kind::AssignmentExpression) && returns_jsx_or_null() {
                return named(name_in(Some(owner), "left"));
            }
            if owner.is(Kind::Property) && returns_jsx_or_null() {
                return named(name_in(Some(owner), "key"));
            }
        }
        // `any = function () { return function () { return null } }`, also as a property
        if is_returned {
            if is_first_letter_capitalized(name) {
                return Some(node);
            }
            let owner = parent.parent().and_then(Node::parent).and_then(Node::parent);
            if let Some(owner) = owner {
                if owner.is(Kind::AssignmentExpression) && returns_jsx_or_null() {
                    return named(name_in(Some(owner), "left"));
                }
                if owner.is(Kind::Property) && returns_jsx_or_null() {
                    return named(name_in(Some(owner), "key"));
                }
            }
        }
        let key = parent.get("key");
        // `{ [object.key]: (props) => 1 }`
        if key.is_some_and(|key| key.is(Kind::MemberExpression))
            && !returns_jsx()
            && !self.is_returning_only_null(node)
        {
            return None;
        }
        if parent.is(Kind::Property)
            && !parent.is_true("computed")
            && (parent.is_true("method") || node.get("id").is_none())
        {
            let is_component =
                is_first_letter_capitalized(key.and_then(Node::name)) && returns_jsx();
            return is_component.then_some(node);
        }
        if let Some(wrapper) = self.pragma_component_wrapper(node, at)
            && returns_jsx_or_null()
        {
            return Some(wrapper);
        }
        if !(is_in_allowed_position(node) && returns_jsx_or_null()) {
            return None;
        }
        // A render function in a property has a small first letter and parameters
        if let Some(key) = key.filter(|key| key.is(Kind::Identifier))
            && let Some(first) = key.name().and_then(|name| name.chars().next())
            && (first.len_utf16() == 2 || first.to_lowercase().eq([first]))
            && node.count("params") > 0
        {
            return None;
        }
        if node.get("id").is_some() {
            return named(name);
        }
        if let Some(member) = member {
            let is_module_exports =
                member.object_name() == Some("module") && member.property_name() == Some("exports");
            if !is_module_exports && !is_first_letter_capitalized(member.property_name()) {
                return None;
            }
        }
        if parent.is(Kind::Property) && self.is_returning_only_null(node) {
            return None;
        }
        Some(node)
    }

    /// `utils.getRelatedComponent`: what `a.b` in `a.b.propTypes` stands for.
    pub fn related_node(self, node: Node<'c, 'a>) -> Option<Node<'c, 'a>> {
        let mut path = vec![];
        let mut current = Some(node);
        while let Some(node) = current {
            for field in ["property", "object"] {
                if let Some(name) = node.get(field).filter(|node| node.is(Kind::Identifier)) {
                    path.push(name.name()?);
                }
            }
            current = node.get("object");
        }
        path.reverse();
        let variable = self.variable(node, path.first()?)?;
        let component_name = path[..path.len() - 1].join(".");

        // A use of the variable with the same text comes first
        for reference in self.references(variable) {
            let parent = reference.parent();
            let member = parent.filter(|parent| parent.is(Kind::MemberExpression));
            if member.unwrap_or(reference).text() != component_name {
                continue;
            }
            let value = match member {
                Some(member) => member.parent().and_then(|parent| parent.get("right")),
                None => parent
                    .filter(|parent| parent.is(Kind::VariableDeclarator))
                    .and_then(|parent| parent.get("init"))
                    .filter(|init| !init.is(Kind::Identifier)),
            };
            if value.is_some() {
                return value;
            }
            break;
        }

        let definition = self.scopes.variables[variable].defs.iter().find(|definition| {
            matches!(
                definition.kind,
                DefinitionKind::ClassName | DefinitionKind::FunctionName | DefinitionKind::Variable
            )
        })?;
        let declaration = self.definition_node(definition)?;
        let mut component = declaration.get("init").unwrap_or(declaration);
        for name in &path[1..] {
            if !component.has_list("properties") {
                continue;
            }
            let property = component
                .nodes("properties")
                .find(|property| property.get("key").and_then(Node::name) == Some(name));
            component = property?.get("value")?;
        }
        Some(component)
    }

    /// `utils.getRelatedComponent` for a rule that stores nothing in the component.
    pub fn related_component(self, node: Node<'c, 'a>) -> Option<Node<'c, 'a>> {
        let related = self.related_node(node)?;
        let components = self.file.components.borrow();
        let index = components.by_span.get(&related.span());
        Some(index.map_or(related, |index| self.node(components.list[*index].node)))
    }

    // Detection

    /// Runs the handlers of `Components.detect` over the file.
    fn detect(self, custom_validators: &[String]) {
        let mut prop_types = react_prop_types::Detector::new(self, custom_validators);
        for step in self.steps() {
            match step {
                Step::Enter(node) => {
                    self.detect_component(node);
                    prop_types.enter(node);
                }
                Step::Exit(node) => prop_types.exit(node),
            }
        }
    }

    fn detect_component(self, node: Node<'c, 'a>) {
        let now = node.enter();
        let add = |node: Node, confidence: u8| {
            self.file.components.borrow_mut().add(node, confidence, now);
        };
        match node.kind() {
            Kind::CallExpression => {
                let wraps_function = |node: Node<'c, 'a>| {
                    let first = node.list("arguments").next().flatten();
                    first.is_some_and(|node| node.kind().is_function_like_expression())
                };
                if self.is_pragma_component_wrapper(node, now) && wraps_function(node) {
                    add(node, 2);
                }
            }
            Kind::ClassExpression | Kind::ClassDeclaration if self.is_es6_component(node) => {
                self.file.has_class_component.set(true);
                add(node, 2);
            }
            Kind::ObjectExpression if self.is_es5_component(node) => {
                self.file.has_class_component.set(true);
                add(node, 2);
            }
            Kind::FunctionExpression | Kind::FunctionDeclaration
                if node.is_true("async") && node.is_true("generator") =>
            {
                add(node, 0);
            }
            Kind::FunctionExpression
            | Kind::FunctionDeclaration
            | Kind::ArrowFunctionExpression => {
                if let Some(component) = self.stateless_component(node, now) {
                    add(component, 2);
                }
            }
            // The original means to ban the function, but bans the `this`
            Kind::ThisExpression
                if node.parent().is_some_and(|parent| parent.get("property").is_some())
                    && self
                        .parent_stateless_component(node, now)
                        .is_some_and(|component| component.kind().is_function_like()) =>
            {
                add(node, 0);
            }
            _ => {}
        }
    }

    /// `components.list()` in the middle of the detection.
    pub(super) fn merge_used_props(self, now: Time) {
        self.file.components.borrow_mut().merge_used_props(self.file, now);
    }

    pub(super) fn prop_wrappers(self) -> &'c [PropWrapper] {
        &self.file.settings.prop_wrappers
    }
}

/// `utils.isInAllowedPositionForComponent`.
fn is_in_allowed_position(node: Node) -> bool {
    let Some(parent) = node.parent() else { return false };
    match parent.kind() {
        Kind::VariableDeclarator
        | Kind::AssignmentExpression
        | Kind::Property
        | Kind::ReturnStatement
        | Kind::ExportDefaultDeclaration
        | Kind::ArrowFunctionExpression => true,
        Kind::SequenceExpression => {
            is_in_allowed_position(parent) && parent.nodes("expressions").next_back() == Some(node)
        }
        _ => false,
    }
}

/// `astUtil.traverseReturns`: calls `on_return` with each returned value until it gives `true`.
///
/// It looks into fewer statements than one expects. A `return` in a `try` is not found.
pub fn traverse_returns<'c, 'a>(
    node: Node<'c, 'a>,
    on_return: &mut impl FnMut(Option<Node<'c, 'a>>) -> bool,
) {
    fn walk<'c, 'a>(
        node: Node<'c, 'a>,
        on_return: &mut impl FnMut(Option<Node<'c, 'a>>) -> bool,
    ) -> bool {
        let fields: &[&str] = match node.kind() {
            Kind::ReturnStatement => return on_return(node.get("argument")),
            Kind::BlockStatement | Kind::ForStatement | Kind::WhileStatement => &["body"],
            Kind::IfStatement => &["consequent", "alternate"],
            Kind::SwitchStatement => &["cases"],
            Kind::SwitchCase => &["consequent"],
            _ => return false,
        };
        fields.iter().any(|field| {
            node.get(field).into_iter().chain(node.nodes(field)).any(|node| walk(node, on_return))
        })
    }
    match node.kind() {
        Kind::ReturnStatement => {
            on_return(node.get("argument"));
        }
        Kind::ArrowFunctionExpression if node.is_true("expression") => {
            on_return(node.get("body"));
        }
        Kind::FunctionExpression | Kind::FunctionDeclaration | Kind::ArrowFunctionExpression => {
            if let Some(body) = node.get("body") {
                walk(body, on_return);
            }
        }
        _ => {}
    }
}

/// What a rule stores in components with `components.set`, by the range of the component.
///
/// A rule can also add components that the plugin is not sure about. Those only live here, so that
/// one rule cannot change what the next one sees.
pub struct RuleComponents<'c, 'a, T> {
    react: React<'c, 'a>,
    added: FxHashMap<Span, EstreeId>,
    data: FxHashMap<Span, T>,
}

impl<'c, 'a, T: Default> RuleComponents<'c, 'a, T> {
    pub fn new(react: React<'c, 'a>) -> Self {
        Self { react, added: FxHashMap::default(), data: FxHashMap::default() }
    }

    /// `components.get(node)`.
    pub fn get(&self, node: Node, at: Time) -> Option<Node<'c, 'a>> {
        self.react
            .component(node, at)
            .or_else(|| self.added.get(&node.span()).map(|id| self.react.node(*id)))
    }

    /// `utils.getRelatedComponent`, which adds the node it finds as a possible component.
    pub fn add_related(&mut self, node: Node<'c, 'a>) -> Option<Node<'c, 'a>> {
        let related = self.react.related_node(node)?;
        let is_banned = {
            let components = self.react.file.components.borrow();
            let index = components.by_span.get(&related.span());
            index.is_some_and(|index| components.list[*index].banned_since.is_some())
        };
        if !is_banned {
            self.added.entry(related.span()).or_insert(related.id());
        }
        Some(self.get(related, node.enter()).unwrap_or(related))
    }

    /// `components.set(node, ...)`: the data of the closest component at or around a node.
    pub fn set(&mut self, node: Node, at: Time) -> Option<&mut T> {
        let component =
            std::iter::once(node).chain(node.ancestors()).find_map(|node| self.get(node, at))?;
        Some(self.data.entry(component.span()).or_default())
    }

    /// The data that the rule stored for exactly this component.
    pub fn data(&self, component: Node) -> Option<&T> {
        self.data.get(&component.span())
    }
}

/// `makeNoMethodSetStateRule`: reports `this.setState` calls in a lifecycle method.
///
/// Three rules differ only in the name of the method.
///
/// @param `methods` - Names that the method can have.
/// @param `mode` - Whether calls in functions inside of the method count too.
pub fn report_set_state_in(ctx: &LintContext, methods: &[&str], mode: &AllowedOrDisallowInFunc) {
    if !ctx.nodes().contains(AstType::ThisExpression) {
        return;
    }
    let react = ctx.react();
    for node in react.nodes_of([Kind::CallExpression]) {
        let Some(callee) = node.get("callee").filter(|it| it.is(Kind::MemberExpression)) else {
            continue;
        };
        if !callee.get("object").is_some_and(|object| object.is(Kind::ThisExpression))
            || callee.property_name() != Some("setState")
        {
            continue;
        }
        let mut depth = 0;
        let method = node.ancestors().find_map(|ancestor| {
            depth += u32::from(ancestor.kind().is_function());
            let is_member = matches!(
                ancestor.kind(),
                Kind::MethodDefinition | Kind::Property | Kind::PropertyDefinition
            );
            let name = ancestor.get("key").filter(|_| is_member)?.name()?;
            let counts = depth <= 1 || *mode == AllowedOrDisallowInFunc::DisallowInFunc;
            (counts && methods.contains(&name)).then_some(name)
        });
        if let Some(method) = method {
            ctx.diagnostic(
                OxcDiagnostic::warn(format!("Do not use setState in {method}"))
                    .with_label(callee.span()),
            );
        }
    }
}

/// Whether a JSDoc comment names `React.Component` or `React.PureComponent` in an `@extends` or
/// `@augments` tag.
///
/// The plugin asks the `doctrine` package. That one stops at the first tag it cannot read, so an
/// `@extends` behind a bad tag does not count.
///
/// @param `comment` - Text between `/*` and `*/`.
fn extends_react_component(comment: &str) -> bool {
    if !(comment.contains("extends") || comment.contains("augments")) {
        return false;
    }
    let lines = comment.split_inclusive(is_line_break).map(|line| {
        let text = line.trim_end_matches(is_line_break);
        let is_blank = |char: char| is_whitespace(char) && !is_line_break(char);
        let content = text.trim_start_matches(is_blank);
        let content = content
            .strip_prefix('*')
            .map_or(content, |rest| rest.strip_prefix(is_blank).unwrap_or(rest));
        format!("{content}{}", &line[text.len()..])
    });
    let text: String = lines.collect();
    let mut text = text.trim_end_matches(is_whitespace);
    // Text before the first tag can hold an `@` that starts no tag, but `doctrine` takes it as one
    while let Some(at) = text.find('@') {
        text = &text[at + 1..];
        let title_end = text.find(|char: char| !char.is_ascii_alphanumeric()).unwrap_or(text.len());
        let (title, rest) = text.split_at(title_end);
        let content = &rest[..tag_end(rest)];
        let Some(name) = read_tag(&title.cow_to_ascii_lowercase(), content) else { return false };
        if matches!(title, "extends" | "augments")
            && matches!(name.as_str(), "React.Component" | "React.PureComponent")
        {
            return true;
        }
        text = &rest[content.len()..];
    }
    false
}

/// Length of the content of a tag. It ends before the next line that starts with an `@`.
fn tag_end(text: &str) -> usize {
    let mut is_line_start = false;
    for (index, char) in text.char_indices() {
        if is_line_break(char) {
            is_line_start = true;
        } else if is_line_start {
            if char == '@' {
                return index;
            }
            is_line_start = is_whitespace(char);
        }
    }
    text.len()
}

/// Reads one JSDoc tag.
///
/// @returns The name in the tag, or `None` if `doctrine` finds an error in it.
fn read_tag(title: &str, content: &str) -> Option<String> {
    /// Splits off a type in braces.
    fn split_type(content: &str) -> Result<(bool, &str), ()> {
        let trimmed = content.trim_start_matches(is_whitespace);
        if !trimmed.starts_with('{') {
            return Ok((false, content));
        }
        let mut depth = 0;
        for (index, char) in trimmed.char_indices() {
            match char {
                '{' => depth += 1,
                '}' => depth -= 1,
                _ => {}
            }
            if depth == 0 {
                return Ok((true, &trimmed[index + 1..]));
            }
        }
        Err(())
    }
    /// Splits off a name such as `module:a/b.c`.
    fn split_name(content: &str) -> (String, &str) {
        let content = content.trim_start_matches(is_whitespace);
        let is_part = |char: char| char.is_alphanumeric() || matches!(char, '_' | '$');
        let mut end = content.find(|char| !is_part(char)).unwrap_or(content.len());
        while let Some(rest) = content[end..].strip_prefix(['.', '/', '#', '-', '~', ':']) {
            end = content.len() - rest.len();
            end += rest.find(|char| !is_part(char)).unwrap_or(rest.len());
        }
        (content[..end].to_string(), &content[end..])
    }
    let is_empty = |text: &str| text.chars().all(is_whitespace);
    match title {
        "" => None,
        "augments" | "extends" | "constructor" | "class" | "member" | "module" | "var"
        | "namespace" => {
            // A type with an error is dropped, and the text behind it still counts
            let (_, rest) = split_type(content).unwrap_or((false, ""));
            let (name, rest) = split_name(rest);
            is_empty(rest).then_some(name)
        }
        "alias" | "mixes" | "name" | "requires" | "this" => {
            let (_, rest) = split_type(content).ok()?;
            let (name, rest) = split_name(rest);
            (!name.is_empty() && is_empty(rest)).then_some(name)
        }
        "mixin" | "method" | "func" | "function" => {
            let (name, rest) = split_name(content);
            is_empty(rest).then_some(name)
        }
        "global" | "inner" | "instance" | "readonly" | "static" => {
            is_empty(content).then(String::new)
        }
        "access" => matches!(content.trim(), "private" | "protected" | "public").then(String::new),
        "kind" => matches!(
            content.trim(),
            "class"
                | "constant"
                | "event"
                | "external"
                | "file"
                | "function"
                | "member"
                | "mixin"
                | "module"
                | "namespace"
                | "typedef"
        )
        .then(String::new),
        "variation" => {
            let first = content.trim().trim_start_matches(['+', '-', '.']).chars().next();
            first.is_some_and(|char| char.is_ascii_digit()).then(String::new)
        }
        "define" | "enum" | "implements" | "type" | "typedef" => {
            split_type(content).ok()?.0.then(String::new)
        }
        "param" | "argument" | "arg" | "property" | "prop" => {
            let (has_type, rest) = split_type(content).ok()?;
            let is_property = matches!(title, "property" | "prop");
            let (name, _) = split_name(rest);
            // The name of a parameter may also be in the place of its type
            let has_name = !name.is_empty() || (has_type && !is_property);
            ((has_type || !is_property) && has_name).then(String::new)
        }
        "return" | "returns" => split_type(content).ok().map(|_| String::new()),
        _ => Some(String::new()),
    }
}
