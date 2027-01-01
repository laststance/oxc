use rustc_hash::FxHashSet;

use oxc_ast::{
    AstKind,
    ast::{BindingIdentifier, BindingPattern, Expression, ObjectPattern, PropertyKey},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::Span;
use oxc_type_aware::{
    ast::{self, Kind, Node, Symbol},
    core::P,
};

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        eslint_react::{
            DEFAULT_COMPONENT_DETECTION_HINT, Param, function_components, is_same_node,
            is_type_or_chain_expression, params, parent,
        },
        js_text::js_text,
        ts_api_utils::{first_declaration_of_property, get_properties},
        type_utils::{node_of_parameter, symbol_name},
        typescript::unparenthesized,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoUnusedProps;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows props in the type of a component that the component never reads.
    ///
    /// ### Why is this bad?
    ///
    /// Other code keeps passing a value that has no effect.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```tsx
    /// function Greeting({ name }: { name: string; age: number }) {
    ///   return <p>{name}</p>;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```tsx
    /// function Greeting({ name }: { name: string }) {
    ///   return <p>{name}</p>;
    /// }
    /// ```
    NoUnusedProps,
    eslint_react,
    suspicious,
    types,
    alias = "x-no-unused-props",
    version = "1.100.0",
    short_description = "Disallow component props that are declared but never used.",
);

impl Rule for NoUnusedProps {
    fn run_once(&self, ctx: &LintContext) {
        // Two components can share a type, so a prop counts as used if one of them reads it
        let mut declared: Vec<(P<Node>, P<Symbol>)> = vec![];
        let mut used: FxHashSet<P<Node>> = FxHashSet::default();
        let mut known: FxHashSet<P<Node>> = FxHashSet::default();
        let types = ctx.types();
        for component in function_components(DEFAULT_COMPONENT_DETECTION_HINT, ctx) {
            let Some(parameter) = params(component.node).next() else { continue };
            let Some(node) = types.ts_node(component.node).parameters().first().copied() else {
                continue;
            };
            let properties: Vec<(P<Node>, P<Symbol>)> = {
                let mut checker = types.checker();
                let ty = checker.get_type_at_location(node_of_parameter(node));
                get_properties(&mut checker, types.program, ty)
                    .iter()
                    .filter_map(|property| {
                        let (program, property) = (types.program, *property);
                        first_declaration_of_property(&mut checker, program, ty, property)
                            .map(|declaration| (declaration, property))
                    })
                    .collect()
            };
            let mut keys = UsedKeys { ctx, keys: FxHashSet::default() };
            // `this.name` is no use of a `this` parameter for the original
            let is_complete = matches!(parameter, Param::This(_))
                || parameter.pattern().is_some_and(|pattern| keys.add_pattern(pattern));
            for (declaration, property) in properties {
                if known.insert(declaration) {
                    declared.push((declaration, property));
                }
                // Code that nobody can follow might read every prop
                if !is_complete || keys.keys.contains(symbol_name(property).as_ref()) {
                    used.insert(declaration);
                }
            }
        }
        if declared.is_empty() {
            return;
        }
        let file =
            ast::get_source_file_of_node(types.ts_node(AstKind::Program(ctx.nodes().program())));
        for (declaration, property) in declared {
            if used.contains(&declaration) || ast::get_source_file_of_node(declaration) != file {
                continue;
            }
            let mut node = declaration;
            if declaration.kind() == Kind::PropertySignature
                && let Some(name) = declaration.name()
            {
                node = if name.kind() == Kind::ComputedPropertyName {
                    name.as_computed_property_name().expression
                } else {
                    name
                };
            }
            let message = format!("Prop `{}` is declared but never used", symbol_name(property));
            let span = Span::new(types.start_of(node), node.end().expect_source("a parsed node"));
            ctx.diagnostic(OxcDiagnostic::warn(message).with_label(span));
        }
    }
}

/// Collects the props that a component reads. Each method gives `false` if it cannot follow the code.
struct UsedKeys<'c, 'a> {
    ctx: &'c LintContext<'a>,
    keys: FxHashSet<String>,
}

impl<'a> UsedKeys<'_, 'a> {
    /// Collects from `{ name, ...rest }` or from every use of the name.
    fn add_pattern(&mut self, pattern: &'a BindingPattern<'a>) -> bool {
        match pattern {
            BindingPattern::BindingIdentifier(it) => self.add_uses(it),
            BindingPattern::ObjectPattern(it) => self.add_object_pattern(it),
            _ => false,
        }
    }

    fn add_object_pattern(&mut self, pattern: &'a ObjectPattern<'a>) -> bool {
        for property in &pattern.properties {
            let Some(key) = key_of(&property.key) else { return false };
            self.keys.insert(key);
        }
        pattern.rest.as_ref().is_none_or(|rest| match &rest.argument {
            BindingPattern::BindingIdentifier(it) => self.add_uses(it),
            _ => false,
        })
    }

    fn add_uses(&mut self, name: &'a BindingIdentifier<'a>) -> bool {
        let ctx = self.ctx;
        let scopes = ctx.scope_manager();
        let scope = scopes.scope_of(name.node_id.get(), ctx);
        let Some(variable) = scopes.variable_in(scope, name.name.as_str()) else { return false };
        scopes.variables[variable].references.iter().all(|reference| {
            let identifier = scopes.references[*reference].identifier.node;
            // The declaration with a value is a reference, too
            identifier == name.node_id.get() || self.add_use(identifier)
        })
    }

    /// Collects from `props.name`, `const { name } = props` or `const alias = props`.
    fn add_use(&mut self, identifier: NodeId) -> bool {
        let mut value = self.ctx.nodes().kind(identifier);
        let mut around = parent(value, self.ctx);
        while is_type_or_chain_expression(around) {
            value = around;
            around = parent(value, self.ctx);
        }
        let is_value = |expression: &'a Expression<'a>| {
            is_same_node(AstKind::from_expression(unparenthesized(expression)), value)
        };
        let key = match around {
            AstKind::StaticMemberExpression(it) => Some(it.property.name.to_string()),
            // The value is no key in `a[props]` either
            AstKind::ComputedMemberExpression(it) => static_key(&it.expression),
            // `var props = other` also writes to the parameter
            AstKind::VariableDeclarator(it) if it.init.as_ref().is_some_and(is_value) => {
                return self.add_pattern(&it.id);
            }
            _ => None,
        };
        let Some(key) = key else { return false };
        self.keys.insert(key);
        true
    }
}

fn key_of(key: &PropertyKey<'_>) -> Option<String> {
    match key {
        PropertyKey::StaticIdentifier(it) => Some(it.name.to_string()),
        PropertyKey::StaticStringLiteral(it) => Some(js_text(it.value).into_owned()),
        key => static_key(key.as_expression()?),
    }
}

/// `'name'` or a template without `${…}`.
fn static_key(key: &Expression<'_>) -> Option<String> {
    match unparenthesized(key) {
        Expression::StringLiteral(it) => Some(js_text(it.value).into_owned()),
        Expression::TemplateLiteral(it) => Some(js_text(it.single_quasi()?).into_owned()),
        _ => None,
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUnusedProps>();
}
