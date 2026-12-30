use oxc_ast::{AstKind, ast::JSXAttributeValue};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;
use oxc_syntax::node::NodeId;
use rustc_hash::FxHashMap;

use crate::{
    context::LintContext,
    eslint_parity::utils::eslint_react::{
        CompilationMode, DEFAULT_COMPONENT_DETECTION_HINT, ObjectKind, ObjectType, Settings,
        element_name, enclosing_function, find_plain_attribute, function_components, has_directive,
        human_readable_kind, jsx_expression_kind, object_type,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoUnstableContextValue;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows a value for a context provider that is new on every render.
    ///
    /// ### Why is this bad?
    ///
    /// Every component that reads the context renders again when the value changes. An object or a
    /// function made in the component is another one each time, even if its content is the same.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// function App({ children }) {
    ///   const [theme, setTheme] = useState("light");
    ///   return <ThemeContext value={{ theme, setTheme }}>{children}</ThemeContext>;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// function App({ children }) {
    ///   const [theme, setTheme] = useState("light");
    ///   const value = useMemo(() => ({ theme, setTheme }), [theme]);
    ///   return <ThemeContext value={value}>{children}</ThemeContext>;
    /// }
    /// ```
    NoUnstableContextValue,
    eslint_react,
    perf,
    alias = "x-no-unstable-context-value",
    version = "1.100.0",
    short_description = "Disallow context values that change on every render.",
);

impl Rule for NoUnstableContextValue {
    fn run_once(&self, ctx: &LintContext) {
        let settings = Settings::from_context(ctx);
        let is_annotation_mode = settings.compilation_mode == CompilationMode::Annotation;
        // The React Compiler keeps such values stable
        if matches!(settings.compilation_mode, CompilationMode::Infer | CompilationMode::All)
            || (is_annotation_mode && has_file_directive(ctx))
        {
            return;
        }
        let is_react_18_or_below = settings.is_react_below(19);
        let mut objects: FxHashMap<NodeId, Vec<ObjectType<'_>>> = FxHashMap::default();
        for node in ctx.nodes().iter() {
            let AstKind::JSXOpeningElement(element) = node.kind() else { continue };
            let name = element_name(element);
            if !is_context_name(name.rsplit('.').next().unwrap_or_default(), is_react_18_or_below) {
                continue;
            }
            let Some(function) = enclosing_function(node.kind(), ctx) else { continue };
            if is_annotation_mode && has_directive(function, "use memo") {
                continue;
            }
            let object = find_plain_attribute(element, "value")
                .and_then(|attribute| match attribute.value.as_ref()? {
                    JSXAttributeValue::ExpressionContainer(container) => {
                        jsx_expression_kind(&container.expression)
                    }
                    _ => None,
                })
                .and_then(|value| object_type(value, ctx))
                .filter(|object| !object.is_from_hook());
            if let Some(object) = object {
                objects.entry(function.node_id()).or_default().push(object);
            }
        }
        if objects.is_empty() {
            return;
        }
        for component in function_components(DEFAULT_COMPONENT_DETECTION_HINT, ctx) {
            for object in objects.get(&component.node.node_id()).into_iter().flatten() {
                let kind = human_readable_kind(object.node);
                let hook =
                    if object.kind == ObjectKind::Function { "useCallback" } else { "useMemo" };
                ctx.diagnostic(
                    OxcDiagnostic::warn(format!("A/an '{kind}' passed as the value prop to the context provider should not be constructed. It will change on every render. Consider wrapping it in a {hook} hook."))
                        .with_label(object.node.span()),
                );
            }
        }
    }
}

/// Whether the whole file has the directive `"use memo"`.
fn has_file_directive(ctx: &LintContext<'_>) -> bool {
    ctx.nodes().program().directives.iter().any(|directive| directive.directive == "use memo")
}

/// Whether an element name stands for a provider. React 19 renders the context itself as one.
fn is_context_name(name: &str, is_react_18_or_below: bool) -> bool {
    name == "Provider"
        || (!is_react_18_or_below && (name.ends_with("Context") || name.ends_with("CONTEXT")))
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUnstableContextValue>();
}
