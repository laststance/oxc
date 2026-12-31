use std::sync::LazyLock;

use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{
        Argument, AssignmentTarget, BindingPattern, Expression, MemberExpression,
        PropertyDefinitionType, PropertyKey,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;
use oxc_syntax::identifier::{is_identifier_part, is_identifier_start};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        ast_utils::{is_property_descriptor, static_member_name},
        ecma_regex::EcmaRegex,
        estree_nodes::parent,
        scope_manager::ecma_version,
    },
    rule::{Rule, TupleRuleConfig},
};

/// An identifier of ES5, which has no astral letters and fewer start characters than ES2015.
static ES5_NAME: LazyLock<EcmaRegex> = LazyLock::new(|| {
    let start = r"$_\p{Lu}\p{Ll}\p{Lt}\p{Lm}\p{Lo}\p{Nl}";
    let part = r"\p{Mn}\p{Mc}\p{Nd}\p{Pc}\u200C\u200D";
    let pattern = format!("^[{start}][{start}{part}]*$");
    EcmaRegex::new(&pattern, "u").expect("a fixed pattern of this rule")
});

#[derive(Debug, Default, Clone)]
pub struct FuncNameMatching(Box<Config>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default)]
struct Config(Option<ModeOrOptions>, Option<Options>);

/// The first option may be left out.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(untagged)]
enum ModeOrOptions {
    Mode(Mode),
    Options(Options),
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Mode {
    /// The two names have to be equal.
    #[default]
    Always,
    /// The two names have to differ.
    Never,
}

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct Options {
    /// Compares the function of a property descriptor with the name of the property.
    consider_property_descriptor: bool,
    /// Also checks `module.exports`.
    #[serde(rename = "includeCommonJSModuleExports")]
    include_common_js_module_exports: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires the name of a function expression to match the variable or property that it is
    /// assigned to.
    ///
    /// ### Why is this bad?
    ///
    /// Two names for one function make stack traces and searches confusing.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// var foo = function bar() {};
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// var foo = function foo() {};
    /// ```
    FuncNameMatching,
    eslint,
    style,
    config = Config,
    version = "1.100.0",
    short_description = "Require function names to match the name of the variable or property.",
);

/// Whether the text can be written as an identifier, as `esutils` decides.
fn is_identifier(name: &str, es2015: bool) -> bool {
    const RESERVED: [&str; 37] = [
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
        "export",
        "extends",
        "false",
        "finally",
        "for",
        "function",
        "if",
        "import",
        "in",
        "instanceof",
        "new",
        "null",
        "return",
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
    // Before ES2015, sloppy code could use `yield` as a name
    let is_reserved = RESERVED.contains(&name) && (es2015 || name != "yield");
    if is_reserved {
        return false;
    }
    if es2015 {
        let mut chars = name.chars();
        chars.next().is_some_and(is_identifier_start) && chars.all(is_identifier_part)
    } else {
        // ES5 reads an astral character as two surrogates, which are no letters
        name.chars().all(|char| char <= '\u{ffff}') && ES5_NAME.is_match(name)
    }
}

/// The name of a property that a function name can be compared with.
fn key_name<'k>(key: &'k PropertyKey, es2015: bool) -> Option<&'k str> {
    let literal = match key {
        PropertyKey::StaticIdentifier(id) => return Some(id.name.as_str()),
        PropertyKey::StaticStringLiteral(literal) => literal,
        key => match key.as_expression()?.without_parentheses() {
            Expression::StringLiteral(literal) => literal,
            _ => return None,
        },
    };
    let value = literal.value.as_str()?;
    is_identifier(value, es2015).then_some(value)
}

/// Whether the member is `module.exports`.
fn is_module_exports(member: &MemberExpression) -> bool {
    matches!(
        member.object().without_parentheses(),
        Expression::Identifier(id) if id.name == "module"
    ) && match member {
        MemberExpression::StaticMemberExpression(member) => member.property.name == "exports",
        MemberExpression::ComputedMemberExpression(member) => {
            match member.expression.without_parentheses() {
                Expression::Identifier(id) => id.name == "exports",
                Expression::StringLiteral(literal) => literal.value == "exports",
                _ => false,
            }
        }
        MemberExpression::PrivateFieldExpression(_) => false,
    }
}

impl Rule for FuncNameMatching {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<TupleRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            AstKind::VariableDeclarator(declarator) => {
                let BindingPattern::BindingIdentifier(id) = &declarator.id else { return };
                if let Some(function) = declarator.init.as_ref().and_then(function_name) {
                    self.check(declarator.span, &id.name, function, false, ctx);
                }
            }
            AstKind::AssignmentExpression(assignment) => {
                let Some(function) = function_name(&assignment.right) else { return };
                let span = assignment.span;
                if let AssignmentTarget::AssignmentTargetIdentifier(id) = &assignment.left {
                    self.check_assigned(span, &id.name, function, false, ctx);
                } else if let Some(member) = assignment.left.as_member_expression() {
                    if let MemberExpression::ComputedMemberExpression(member) = member
                        && !member.expression.without_parentheses().is_literal()
                    {
                        return;
                    }
                    if !self.options().include_common_js_module_exports && is_module_exports(member)
                    {
                        return;
                    }
                    if let Some(name) = static_member_name(member) {
                        self.check_assigned(span, &name, function, true, ctx);
                    }
                }
            }
            AstKind::ObjectProperty(property) => {
                let Some(function) = function_name(&property.value) else { return };
                self.check_property(node, &property.key, property.span, function, ctx);
            }
            AstKind::PropertyDefinition(property)
                if property.r#type == PropertyDefinitionType::PropertyDefinition =>
            {
                let Some(function) = property.value.as_ref().and_then(function_name) else {
                    return;
                };
                self.check_property(node, &property.key, property.span, function, ctx);
            }
            _ => {}
        }
    }
}

/// The name of a function expression.
fn function_name<'a>(expression: &Expression<'a>) -> Option<&'a str> {
    match expression.without_parentheses() {
        Expression::FunctionExpression(function) => function.id.as_ref().map(|id| id.name.as_str()),
        _ => None,
    }
}

impl FuncNameMatching {
    /// The first option if it is a string, `always` otherwise.
    fn mode(&self) -> Mode {
        match self.0.0 {
            Some(ModeOrOptions::Mode(mode)) => mode,
            _ => Mode::Always,
        }
    }

    /// The options object, which can stand first or second.
    fn options(&self) -> Options {
        match &self.0.0 {
            Some(ModeOrOptions::Options(options)) => *options,
            _ => self.0.1.unwrap_or_default(),
        }
    }

    /// Checks `name = function other() {}`, if the name can be a function name at all.
    fn check_assigned(
        &self,
        span: Span,
        name: &str,
        function: &str,
        is_property: bool,
        ctx: &LintContext,
    ) {
        if is_identifier(name, ecma_version(ctx) >= 2015) {
            self.check(span, name, function, is_property, ctx);
        }
    }

    /// Checks `name: function` and a class field.
    fn check_property<'a>(
        &self,
        node: &AstNode<'a>,
        key: &PropertyKey<'a>,
        span: Span,
        function: &str,
        ctx: &LintContext<'a>,
    ) {
        let es2015 = ecma_version(ctx) >= 2015;
        let mut name = key_name(key, es2015);
        if self.options().consider_property_descriptor && name == Some("value") {
            let object = parent(node.id(), ctx);
            if matches!(object.kind(), AstKind::ObjectExpression(_))
                && is_property_descriptor(object, ctx)
            {
                name = match parent(object.id(), ctx).kind() {
                    // `Object.defineProperty(target, "name", { value })`
                    AstKind::CallExpression(call) => call
                        .arguments
                        .get(1)
                        .and_then(Argument::as_expression)
                        .and_then(|argument| match argument.without_parentheses() {
                            Expression::StringLiteral(literal) => literal.value.as_str(),
                            _ => None,
                        })
                        .filter(|name| is_identifier(name, es2015)),
                    // `Object.create(proto, { name: { value } })`
                    AstKind::ObjectProperty(outer) => key_name(&outer.key, es2015),
                    _ => None,
                };
            }
        }
        if let Some(name) = name {
            self.check(span, name, function, true, ctx);
        }
    }

    /// Reports the two names if they break the mode.
    fn check(&self, span: Span, name: &str, function: &str, is_property: bool, ctx: &LintContext) {
        let mode = self.mode();
        if (mode == Mode::Always) == (name == function) {
            return;
        }
        let should = if mode == Mode::Always { "should" } else { "should not" };
        let what = if is_property { "property" } else { "variable" };
        ctx.diagnostic(
            OxcDiagnostic::warn(format!(
                "Function name `{function}` {should} match {what} name `{name}`."
            ))
            .with_label(span),
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<FuncNameMatching>();
}
