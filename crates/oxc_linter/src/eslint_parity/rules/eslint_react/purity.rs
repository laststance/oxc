use rustc_hash::FxHashSet;

use oxc_ast::{
    AstKind,
    ast::{BindingPattern, ObjectPattern, PropertyKey},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        eslint_react::{
            DEFAULT_COMPONENT_DETECTION_HINT, enclosing_function, function_components, hooks,
            identifier_name, text_of, unwrap, unwrap_expression,
        },
        eslint_react_values::{initializer, variable_named},
        scope_manager::DefinitionKind,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct Purity;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows built-in functions such as `Math.random()` and `Date.now()` while a component or
    /// Hook renders.
    ///
    /// ### Why is this bad?
    ///
    /// React may render a component at any time and more than once. With the same props and state it
    /// must give the same result each time, and it must not change anything outside.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// function Greeting() {
    ///   const id = Math.random();
    ///   return <p id={id}>Hello</p>;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// function Greeting() {
    ///   const [id] = useState(() => Math.random());
    ///   return <p id={id}>Hello</p>;
    /// }
    /// ```
    Purity,
    eslint_react,
    correctness,
    alias = "x-purity",
    version = "1.100.0",
    short_description = "Disallow impure functions during render.",
);

/// `IMPURE_CTORS`: classes whose objects depend on the moment or do something outside.
const IMPURE_CLASSES: [&str; 23] = [
    "Audio",
    "AudioContext",
    "BroadcastChannel",
    "Date",
    "EventSource",
    "FileReader",
    "Image",
    "IntersectionObserver",
    "MediaRecorder",
    "MediaSource",
    "MediaStream",
    "MessageChannel",
    "MutationObserver",
    "Notification",
    "OfflineAudioContext",
    "PerformanceObserver",
    "ReportingObserver",
    "ResizeObserver",
    "RTCPeerConnection",
    "SharedWorker",
    "WebSocket",
    "Worker",
    "XMLHttpRequest",
];

/// `IMPURE_FUNCS`: functions of a built-in object that give another result each time or change something.
fn impure_functions(object: &str) -> &'static [&'static str] {
    match object {
        "Atomics" => &[
            "add",
            "and",
            "compareExchange",
            "exchange",
            "load",
            "notify",
            "or",
            "store",
            "sub",
            "wait",
            "waitAsync",
            "xor",
        ],
        "caches" => &["delete", "has", "keys", "match", "open"],
        "clipboard" => &["read", "readText", "write", "writeText"],
        "cookieStore" => &["delete", "get", "getAll", "set"],
        "crypto" => &["getRandomValues", "randomUUID"],
        "Date" => &["now"],
        "document" => &[
            "adoptNode",
            "append",
            "close",
            "createAttribute",
            "createAttributeNS",
            "createCDATASection",
            "createComment",
            "createDocumentFragment",
            "createDocumentType",
            "createElement",
            "createElementNS",
            "createEvent",
            "createNodeIterator",
            "createProcessingInstruction",
            "createRange",
            "createTextNode",
            "createTreeWalker",
            "elementFromPoint",
            "elementsFromPoint",
            "execCommand",
            "exitFullscreen",
            "exitPictureInPicture",
            "exitPointerLock",
            "getAnimations",
            "getElementById",
            "getElementsByClassName",
            "getElementsByName",
            "getElementsByTagName",
            "getElementsByTagNameNS",
            "getSelection",
            "hasFocus",
            "importNode",
            "open",
            "prepend",
            "querySelector",
            "querySelectorAll",
            "replaceChildren",
            "requestStorageAccess",
            "startViewTransition",
            "write",
            "writeln",
        ],
        "globalThis" | "window" => &[
            "addEventListener",
            "alert",
            "blur",
            "cancelAnimationFrame",
            "cancelIdleCallback",
            "clearInterval",
            "clearTimeout",
            "close",
            "confirm",
            "Date",
            "dispatchEvent",
            "fetch",
            "focus",
            "getComputedStyle",
            "getSelection",
            "matchMedia",
            "moveBy",
            "moveTo",
            "open",
            "postMessage",
            "print",
            "prompt",
            "queueMicrotask",
            "removeEventListener",
            "reportError",
            "requestAnimationFrame",
            "requestIdleCallback",
            "resizeBy",
            "resizeTo",
            "scroll",
            "scrollBy",
            "scrollTo",
            "setInterval",
            "setTimeout",
            "stop",
            "structuredClone",
        ],
        "history" => &["back", "forward", "go", "pushState", "replaceState"],
        "indexedDB" => &["databases", "deleteDatabase", "open"],
        "localStorage" | "sessionStorage" => &["clear", "getItem", "key", "removeItem", "setItem"],
        "location" => &["assign", "reload", "replace"],
        "Math" => &["random"],
        "navigation" => {
            &["back", "forward", "navigate", "reload", "traverseTo", "updateCurrentEntry"]
        }
        "navigator" => &[
            "canShare",
            "getBattery",
            "getGamepads",
            "getUserMedia",
            "javaEnabled",
            "registerProtocolHandler",
            "requestMediaKeySystemAccess",
            "requestMIDIAccess",
            "sendBeacon",
            "share",
            "vibrate",
        ],
        "Notification" => &["requestPermission"],
        "Object" => &[
            "assign",
            "defineProperties",
            "defineProperty",
            "freeze",
            "preventExtensions",
            "seal",
            "setPrototypeOf",
        ],
        "performance" => &[
            "clearMarks",
            "clearMeasures",
            "getEntries",
            "getEntriesByName",
            "getEntriesByType",
            "mark",
            "measure",
            "now",
        ],
        "process" => &[
            "abort",
            "chdir",
            "cpuUsage",
            "emitWarning",
            "exit",
            "hrtime",
            "kill",
            "memoryUsage",
            "nextTick",
            "send",
            "stderr",
            "stdout",
        ],
        "Reflect" => {
            &["defineProperty", "deleteProperty", "preventExtensions", "set", "setPrototypeOf"]
        }
        "scheduler" => &["postTask", "yield"],
        "URL" => &["createObjectURL", "revokeObjectURL"],
        _ => &[],
    }
}

/// `isCatalogObject`: built-in objects whose functions the original knows, pure ones included.
const CATALOG_OBJECTS: [&str; 29] = [
    "Array",
    "Atomics",
    "BigInt",
    "Date",
    "JSON",
    "Math",
    "Notification",
    "Number",
    "Object",
    "Reflect",
    "String",
    "URL",
    "caches",
    "clipboard",
    "cookieStore",
    "crypto",
    "document",
    "globalThis",
    "history",
    "indexedDB",
    "localStorage",
    "location",
    "navigation",
    "navigator",
    "performance",
    "process",
    "scheduler",
    "sessionStorage",
    "window",
];

/// A built-in object, and the member of it that a variable or callee means.
#[derive(Clone, Copy)]
struct Builtin<'a> {
    object: &'a str,
    property: Option<&'a str>,
}

/// `getDestructuredPropertyName`: the key that gives a variable its value in `const { now } = Date`.
fn destructured_key<'a>(pattern: &'a ObjectPattern<'a>, name: Span) -> Option<&'a str> {
    let property = pattern.properties.iter().find(|property| {
        let value = match &property.value {
            BindingPattern::AssignmentPattern(it) => &it.left,
            value => value,
        };
        value.span() == name
    })?;
    match &property.key {
        PropertyKey::StaticIdentifier(id) => Some(id.name.as_str()),
        PropertyKey::StaticStringLiteral(text) => text.value.as_str(),
        key => match unwrap_expression(key.as_expression()?) {
            AstKind::StringLiteral(text) => text.value.as_str(),
            AstKind::TemplateLiteral(text) if text.expressions.is_empty() => {
                text.quasis.first()?.value.cooked.as_ref()?.as_str()
            }
            _ => None,
        },
    }
}

/// `resolveBuiltinMember`: what `Date.now` or `window.performance.now` means.
fn builtin_member<'a>(
    node: AstKind<'a>,
    seen: &mut Vec<&'a str>,
    ctx: &LintContext<'a>,
) -> Option<Builtin<'a>> {
    let mut root = unwrap(node);
    let mut names = Vec::new();
    while let AstKind::StaticMemberExpression(member) = root {
        names.push(member.property.name.as_str());
        root = unwrap_expression(&member.object);
    }
    identifier_name(root)?;
    // The names stand in reverse, so the last member comes first
    let (property, between) = names.split_first()?;
    let resolved = builtin_object(root, seen, ctx)?;
    let mut object = resolved.property.unwrap_or(resolved.object);
    if CATALOG_OBJECTS.contains(&object) {
        for name in between.iter().rev() {
            if !CATALOG_OBJECTS.contains(name) {
                return None;
            }
            object = name;
        }
    }
    Some(Builtin { object, property: Some(property) })
}

/// `resolveBuiltinObjectName`: the global that a name means, also through variables.
fn builtin_object<'a>(
    node: AstKind<'a>,
    seen: &mut Vec<&'a str>,
    ctx: &LintContext<'a>,
) -> Option<Builtin<'a>> {
    let name = identifier_name(node)?;
    if seen.contains(&name) {
        return None;
    }
    seen.push(name);
    let Some(definition) = variable_named(name, node, ctx).and_then(|it| it.defs.first()) else {
        return Some(Builtin { object: name, property: None });
    };
    if definition.kind != DefinitionKind::Variable {
        return None;
    }
    let declarator = ctx.nodes().kind(definition.node);
    let value = unwrap_expression(initializer(declarator)?);
    let resolved = if identifier_name(value).is_some() {
        builtin_object(value, seen, ctx)
    } else {
        builtin_member(value, seen, ctx)
    }?;
    let AstKind::VariableDeclarator(declarator) = declarator else { return None };
    match &declarator.id {
        BindingPattern::ObjectPattern(pattern) => Some(Builtin {
            object: resolved.property.unwrap_or(resolved.object),
            property: Some(destructured_key(pattern, definition.name)?),
        }),
        BindingPattern::ArrayPattern(_) => None,
        _ => Some(resolved),
    }
}

/// Whether a node calls an impure function or makes an object of an impure class.
fn is_impure<'a>(node: AstKind<'a>, ctx: &LintContext<'a>) -> bool {
    let is_impure_call = |callee: AstKind<'a>| {
        if identifier_name(callee).is_none() {
            return builtin_member(callee, &mut Vec::new(), ctx).is_some_and(|it| {
                it.property.is_some_and(|property| impure_functions(it.object).contains(&property))
            });
        }
        builtin_object(callee, &mut Vec::new(), ctx).is_some_and(|it| match it.property {
            Some(property) => impure_functions(it.object).contains(&property),
            None => impure_functions("globalThis").contains(&it.object),
        })
    };
    match node {
        AstKind::CallExpression(call) => is_impure_call(unwrap_expression(&call.callee)),
        AstKind::NewExpression(new) => {
            let callee = unwrap_expression(&new.callee);
            identifier_name(callee).is_some()
                && builtin_object(callee, &mut Vec::new(), ctx).is_some_and(|it| {
                    let class = it
                        .property
                        .filter(|_| CATALOG_OBJECTS.contains(&it.object))
                        .unwrap_or(it.object);
                    // `new Date(0)` is always the same
                    IMPURE_CLASSES.contains(&class) && (class != "Date" || new.arguments.is_empty())
                })
        }
        _ => false,
    }
}

impl Rule for Purity {
    fn run_once(&self, ctx: &LintContext<'_>) {
        let mut found: Vec<_> = ctx
            .nodes()
            .iter()
            .filter(|node| is_impure(node.kind(), ctx))
            .filter_map(|node| Some((node.kind(), enclosing_function(node.kind(), ctx)?)))
            .collect();
        // Finding the components costs more than the rest, and few files need it
        if found.is_empty() {
            return;
        }
        // The original reports calls before `new`, which matters if both start at one place
        found.sort_by_key(|(node, _)| matches!(node, AstKind::NewExpression(_)));
        let components: FxHashSet<_> = function_components(DEFAULT_COMPONENT_DETECTION_HINT, ctx)
            .iter()
            .map(|component| component.node.node_id())
            .collect();
        let hooks: FxHashSet<_> = hooks(ctx).iter().map(|hook| hook.node.node_id()).collect();
        let is_client_module = ctx
            .nodes()
            .program()
            .directives
            .iter()
            .any(|directive| directive.directive == "use client");
        for (node, function) in found {
            let id = function.node_id();
            let is_async = match function {
                AstKind::Function(it) => it.r#async,
                AstKind::ArrowFunctionExpression(it) => it.r#async,
                _ => false,
            };
            // An async component runs once on the server
            let is_server_component = is_async && !is_client_module && components.contains(&id);
            if is_server_component || !components.contains(&id) && !hooks.contains(&id) {
                continue;
            }
            ctx.diagnostic(
                OxcDiagnostic::warn(format!(
                    "Do not call '{}' during render. Components and hooks must be pure. Move this call into an event handler, effect, or state initializer.",
                    text_of(node, ctx)
                ))
                .with_label(node.span()),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<Purity>();
}
