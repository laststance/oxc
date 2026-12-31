use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::utils::react::{Kind, Node, React, Version},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoDeprecated;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows functions and lifecycle methods that React has deprecated.
    ///
    /// The setting `react.version` says which version counts. Without it, the rule reports all deprecations.
    ///
    /// ### Why is this bad?
    ///
    /// React removes deprecated functions in a later version, and code that still calls them breaks then.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// React.render(<MyComponent />, root);
    ///
    /// class Bar extends React.Component {
    ///   componentWillMount() {}
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// import { createRoot } from "react-dom/client";
    ///
    /// createRoot(root).render(<MyComponent />);
    ///
    /// class Bar extends React.Component {
    ///   componentDidMount() {}
    /// }
    /// ```
    NoDeprecated,
    react,
    correctness,
    version = "1.100.0",
    short_description = "Disallow deprecated functions and lifecycle methods of React.",
);

/// Version of the deprecation, what to use instead, and a link.
type Deprecation = (Version, Option<String>, Option<&'static str>);

impl Rule for NoDeprecated {
    fn run_once(&self, ctx: &LintContext) {
        let react = ctx.react();
        for node in react.nodes_of([
            Kind::MemberExpression,
            Kind::ImportDeclaration,
            Kind::VariableDeclarator,
            Kind::ClassDeclaration,
            Kind::ClassExpression,
            Kind::ObjectExpression,
        ]) {
            match node.kind() {
                Kind::MemberExpression => check(react, node, node.text()),
                Kind::ImportDeclaration => {
                    let source = node.get("source").map(Node::value);
                    let module = source.as_ref().and_then(|source| module_name(source.as_str()?));
                    let Some(module) = module else { continue };
                    for specifier in node.nodes("specifiers") {
                        if let Some(name) = specifier.get("imported").and_then(Node::name) {
                            check(react, specifier, &format!("{module}.{name}"));
                        }
                    }
                }
                Kind::VariableDeclarator => {
                    let pattern = node.get("id").filter(|id| id.is(Kind::ObjectPattern));
                    let Some(pattern) = pattern else { continue };
                    let Some(module) = node.get("init").and_then(assigned_module) else { continue };
                    for property in pattern.nodes("properties") {
                        if let Some(name) = property.get("key").and_then(Node::name) {
                            check(react, property, &format!("{module}.{name}"));
                        }
                    }
                }
                Kind::ClassDeclaration | Kind::ClassExpression | Kind::ObjectExpression => {
                    if !react.is_es5_component(node) && !react.is_es6_component(node) {
                        continue;
                    }
                    for member in node.component_properties() {
                        if let Some(key) = member.property_name_node()
                            && let Some(name) = key.name()
                        {
                            check(react, key, name);
                        }
                    }
                }
                _ => {}
            }
        }
    }
}

/// `checkDeprecation`: reports the node if its name is deprecated in the version of the settings.
fn check(react: React, node: Node, name: &str) {
    let Some((version, replacement, link)) = deprecation(react.pragma(), name) else { return };
    if react.react_version() < version {
        return;
    }
    let (major, minor, patch) = version;
    let replacement = replacement.map_or(String::new(), |name| format!(", use {name} instead"));
    let link = link.map_or(String::new(), |link| format!(", see {link}"));
    react.context().diagnostic(
        OxcDiagnostic::warn(format!(
            "{name} is deprecated since React {major}.{minor}.{patch}{replacement}{link}"
        ))
        .with_label(node.span()),
    );
}

/// The name that the documentation of React gives to a module.
fn module_name(source: &str) -> Option<&'static str> {
    Some(match source {
        "react" => "React",
        "react-addons-perf" => "ReactPerf",
        "react-dom" => "ReactDOM",
        "react-dom/server" => "ReactDOMServer",
        _ => return None,
    })
}

/// `getReactModuleName`: the module in `require("react")`, or a variable with a module's name.
fn assigned_module(init: Node) -> Option<&'static str> {
    // The original asks for each module in turn, so the name can win over the argument
    ["react", "react-addons-perf", "react-dom", "react-dom/server"].into_iter().find_map(|source| {
        let argument = init.nodes("arguments").next();
        if argument.is_some_and(|argument| argument.value().as_str() == Some(source)) {
            return module_name(source);
        }
        match (source, init.name()?) {
            ("react", "React") => Some("React"),
            ("react-addons-perf", "ReactPerf") => Some("ReactPerf"),
            ("react-addons-perf", "Perf") => Some("Perf"),
            ("react-dom", "ReactDOM") => Some("ReactDOM"),
            ("react-dom/server", "ReactDOMServer") => Some("ReactDOMServer"),
            _ => None,
        }
    })
}

/// `getDeprecated`: what the plugin knows about a name.
fn deprecation(pragma: &str, name: &str) -> Option<Deprecation> {
    let create_root = Some("https://reactjs.org/link/switch-to-createroot");
    let (version, replacement, link) = match name {
        "componentWillMount" => (
            (16, 9, 0),
            "UNSAFE_componentWillMount",
            Some(
                "https://reactjs.org/docs/react-component.html#unsafe_componentwillmount. Use https://github.com/reactjs/react-codemod#rename-unsafe-lifecycles to automatically update your components.",
            ),
        ),
        "componentWillReceiveProps" => (
            (16, 9, 0),
            "UNSAFE_componentWillReceiveProps",
            Some(
                "https://reactjs.org/docs/react-component.html#unsafe_componentwillreceiveprops. Use https://github.com/reactjs/react-codemod#rename-unsafe-lifecycles to automatically update your components.",
            ),
        ),
        "componentWillUpdate" => (
            (16, 9, 0),
            "UNSAFE_componentWillUpdate",
            Some(
                "https://reactjs.org/docs/react-component.html#unsafe_componentwillupdate. Use https://github.com/reactjs/react-codemod#rename-unsafe-lifecycles to automatically update your components.",
            ),
        ),
        "ReactDOM.render" => ((18, 0, 0), "createRoot", create_root),
        "ReactDOM.hydrate" => ((18, 0, 0), "hydrateRoot", create_root),
        "ReactDOM.unmountComponentAtNode" => ((18, 0, 0), "root.unmount", create_root),
        "ReactDOMServer.renderToNodeStream" => (
            (18, 0, 0),
            "renderToPipeableStream",
            Some("https://reactjs.org/docs/react-dom-server.html#rendertonodestream"),
        ),
        "ReactPerf.printDOM" => ((15, 0, 0), "ReactPerf.printOperations", None),
        "Perf.printDOM" => ((15, 0, 0), "Perf.printOperations", None),
        "ReactPerf.getMeasurementsSummaryMap" => ((15, 0, 0), "ReactPerf.getWasted", None),
        "Perf.getMeasurementsSummaryMap" => ((15, 0, 0), "Perf.getWasted", None),
        "this.transferPropsTo" => ((0, 12, 0), "spread operator ({...})", None),
        _ => {
            // The rest belongs to the package that the pragma names
            let name = name.strip_prefix(pragma)?.strip_prefix('.')?;
            let (version, replacement) = match name {
                "renderComponent" => ((0, 12, 0), ".render"),
                "renderComponentToString" => ((0, 12, 0), ".renderToString"),
                "renderComponentToStaticMarkup" => ((0, 12, 0), ".renderToStaticMarkup"),
                "isValidComponent" => ((0, 12, 0), ".isValidElement"),
                "PropTypes.component" => ((0, 12, 0), ".PropTypes.element"),
                "PropTypes.renderable" => ((0, 12, 0), ".PropTypes.node"),
                "isValidClass" => return Some(((0, 12, 0), None, None)),
                "addons.classSet" => ((0, 13, 0), "the npm module classnames"),
                "addons.cloneWithProps" => ((0, 13, 0), ".cloneElement"),
                "render" => ((0, 14, 0), "ReactDOM.render"),
                "unmountComponentAtNode" => ((0, 14, 0), "ReactDOM.unmountComponentAtNode"),
                "findDOMNode" => ((0, 14, 0), "ReactDOM.findDOMNode"),
                "renderToString" => ((0, 14, 0), "ReactDOMServer.renderToString"),
                "renderToStaticMarkup" => ((0, 14, 0), "ReactDOMServer.renderToStaticMarkup"),
                "addons.LinkedStateMixin" => return Some(((15, 0, 0), None, None)),
                "createClass" => ((15, 5, 0), "the npm module create-react-class"),
                "addons.TestUtils" => ((15, 5, 0), "ReactDOM.TestUtils"),
                "PropTypes" => ((15, 5, 0), "the npm module prop-types"),
                "DOM" => ((15, 6, 0), "the npm module react-dom-factories"),
                _ => return None,
            };
            let owner = if replacement.starts_with('.') { pragma } else { "" };
            return Some((version, Some(format!("{owner}{replacement}")), None));
        }
    };
    Some((version, Some(replacement.to_string()), link))
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoDeprecated>();
}
