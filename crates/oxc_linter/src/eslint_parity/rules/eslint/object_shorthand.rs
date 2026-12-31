use lazy_regex::Lazy;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{AstKind, ast::*};
use oxc_ast_visit::Visit;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::{Kind, Token};
use oxc_span::{GetSpan, Span};
use oxc_syntax::scope::ScopeFlags;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        ast_utils::get_static_property_name, ecma_regex::EcmaRegex, scope_manager::ScopeKind,
    },
    fixer::RuleFixer,
    rule::{Rule, TupleRuleConfig},
};

#[derive(Debug, Default, Clone)]
pub struct ObjectShorthand(Box<Options>);

#[derive(Debug, Default, Clone)]
struct Options {
    apply: Apply,
    params: Params,
    ignore_pattern: Option<EcmaRegex>,
}

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default)]
pub struct Config(Apply, Params);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
enum Apply {
    /// Require the short form wherever it is possible.
    #[default]
    Always,
    /// Require it for methods.
    Methods,
    /// Require it for properties.
    Properties,
    /// Disallow it.
    Never,
    /// Use one form for all properties of an object.
    Consistent,
    /// Use the short form if all properties of an object allow it, else the long form.
    ConsistentAsNeeded,
}

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct Params {
    /// Leave functions alone whose name starts with a capital letter.
    ignore_constructors: bool,
    /// Leave methods alone whose name matches this regular expression.
    methods_ignore_pattern: String,
    /// Use the long form for keys in quotes.
    avoid_quotes: bool,
    /// Also report arrow functions with a block body that do not use `this`.
    avoid_explicit_return_arrows: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires or disallows the short forms `{ a }` and `{ b() {} }` in object literals.
    ///
    /// ### Why is this bad?
    ///
    /// The long form repeats the name, and mixed forms are harder to scan.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// const foo = { x: x, y: function () {} };
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const foo = { x, y() {} };
    /// ```
    ObjectShorthand,
    eslint,
    style,
    tokens,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Require or disallow method and property shorthand syntax.",
);

static LETTER: Lazy<EcmaRegex> = Lazy::new(|| EcmaRegex::new(r"\p{L}", "u").unwrap());

/// Whether the first character that is not `_`, `$` or a digit is a capital letter.
fn is_constructor(name: &str) -> bool {
    name.chars().find(|char| !matches!(char, '_' | '$' | '0'..='9')).is_some_and(|first| {
        LETTER.is_match(first.encode_utf8(&mut [0; 4])) && first.to_uppercase().eq([first])
    })
}

/// A property of an object literal, without spreads, getters and setters.
struct Property<'c, 'a> {
    span: Span,
    key: &'c PropertyKey<'a>,
    value: Value<'c, 'a>,
    is_shorthand: bool,
}

/// What a property holds.
enum Value<'c, 'a> {
    /// `a() {}`
    Method(&'c Function<'a>),
    Expression(&'c Expression<'a>),
}

impl<'c, 'a> Property<'c, 'a> {
    fn of(property: &'c ObjectPropertyKind<'a>) -> Option<Self> {
        match property {
            ObjectPropertyKind::ObjectProperty(property) => Some(Self::from(property)),
            ObjectPropertyKind::MethodProperty(method) => Self::from_method(method),
            ObjectPropertyKind::SpreadProperty(_) => None,
        }
    }

    fn from(property: &'c ObjectProperty<'a>) -> Self {
        Self {
            span: property.span,
            key: &property.key,
            value: Value::Expression(property.value.without_parentheses()),
            is_shorthand: property.shorthand,
        }
    }

    fn from_method(method: &'c ObjectMethodProperty<'a>) -> Option<Self> {
        (method.kind == ObjectMethodKind::Method).then(|| Self {
            span: method.span,
            key: &method.key,
            value: Value::Method(&method.value),
            is_shorthand: false,
        })
    }

    /// `__proto__: value` sets the prototype, which the short form does not.
    fn is_proto_key(&self) -> bool {
        !self.key.is_computed()
            && get_static_property_name(self.key).is_some_and(|name| name == "__proto__")
    }

    /// Whether the long form repeats what the key says.
    fn is_redundant(&self) -> bool {
        if self.is_proto_key() {
            return false;
        }
        match self.value {
            Value::Method(_) => true,
            Value::Expression(Expression::FunctionExpression(function)) => function.id.is_none(),
            Value::Expression(Expression::Identifier(id)) => {
                get_static_property_name(self.key).is_some_and(|name| name == id.name.as_str())
            }
            Value::Expression(_) => false,
        }
    }

    /// The text of the key in quotes, if it is a string literal.
    fn string_key(&self) -> Option<&'c str> {
        match self.key {
            PropertyKey::StaticStringLiteral(literal) => Some(literal.value.as_str().unwrap_or("")),
            key => match key.as_expression()?.without_parentheses() {
                Expression::StringLiteral(literal) => Some(literal.value.as_str().unwrap_or("")),
                _ => None,
            },
        }
    }
}

/// Looks for a `super` that means the object of the method that it walks.
struct SuperFinder {
    found: bool,
}

impl<'a> Visit<'a> for SuperFinder {
    fn visit_super(&mut self, _super: &Super) {
        self.found = true;
    }

    // These give `super` another meaning
    fn visit_function(&mut self, _function: &Function<'a>, _flags: ScopeFlags) {}

    fn visit_static_block(&mut self, _block: &StaticBlock<'a>) {}

    fn visit_property_definition(&mut self, property: &PropertyDefinition<'a>) {
        self.visit_property_key(&property.key);
    }
}

/// Looks for what would change its meaning if an arrow function became a method.
struct LexicalFinder<'c, 'a> {
    ctx: &'c LintContext<'a>,
    found: bool,
}

impl<'a> Visit<'a> for LexicalFinder<'_, 'a> {
    fn visit_this_expression(&mut self, _this: &ThisExpression) {
        self.found = true;
    }

    fn visit_super(&mut self, _super: &Super) {
        self.found = true;
    }

    fn visit_new_target(&mut self, _new_target: &NewTarget) {
        self.found = true;
    }

    fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
        if id.name != "arguments" {
            return;
        }
        // The `arguments` of a function or of a script, not one that a block or arrow declares
        let scopes = self.ctx.scope_manager();
        let scope = scopes.scope_of(id.node_id(), self.ctx);
        self.found |= scopes.variable_by_name(scope, "arguments").is_some_and(|variable| {
            let scope = &scopes.scopes[scopes.variables[variable].scope];
            scope.kind == ScopeKind::Global
                || (scope.kind == ScopeKind::Function
                    && matches!(self.ctx.nodes().kind(scope.block), AstKind::Function(_)))
        });
    }

    fn visit_function(&mut self, _function: &Function<'a>, _flags: ScopeFlags) {}

    // ESLint reads `<this.Foo />` as names only
    fn visit_jsx_element_name(&mut self, _name: &JSXElementName<'a>) {}
}

/// The `[` or first token, and the `]` or last token, of the key of a property.
fn key_tokens<'c>(
    property: &Property,
    value_start: u32,
    ctx: &'c LintContext,
) -> Option<(&'c Token, &'c Token)> {
    let source_code = ctx.source_code();
    if !property.key.is_computed() {
        let span = property.key.span();
        return Some((source_code.first_token(span)?, source_code.last_token(span)?));
    }
    let opening =
        source_code.tokens_in(property.span).iter().find(|token| token.kind() == Kind::LBrack)?;
    let key_end = property.key.as_expression()?.without_parentheses().span().end;
    let closing = source_code
        .tokens_in(Span::new(key_end, value_start))
        .iter()
        .find(|token| token.kind() == Kind::RBrack)?;
    Some((opening, closing))
}

fn function_header(is_async: bool, is_generator: bool) -> String {
    let prefix = if is_async { "async " } else { "" };
    let star = if is_generator { "*" } else { "" };
    format!("{prefix}function{star}")
}

/// Where the function of a method starts, at its type parameters or its `(`.
fn method_value_start(function: &Function) -> u32 {
    function.type_parameters.as_ref().map_or(function.params.span.start, |types| types.span.start)
}

/// Writes `a() {}` as `a: function() {}`.
fn report_long_method(
    property: &Property,
    function: &Function,
    message: &'static str,
    ctx: &LintContext,
) {
    let diagnostic = OxcDiagnostic::warn(message).with_label(property.span);
    let Some((first, last)) = key_tokens(property, method_value_start(function), ctx) else {
        ctx.diagnostic(diagnostic);
        return;
    };
    ctx.diagnostic_with_fix(diagnostic, |fixer| {
        let key = ctx.source_range(Span::new(first.start(), last.end()));
        let header = function_header(function.r#async, function.generator);
        fixer.replace(Span::new(property.span.start, last.end()), format!("{key}: {header}"))
    });
}

/// Writes `a: function() {}` or `a: () => {}` as `a() {}`.
fn report_short_method<'a>(
    property: &Property<'_, 'a>,
    value: &Expression<'a>,
    ctx: &LintContext<'a>,
) {
    let diagnostic = OxcDiagnostic::warn("Expected method shorthand.").with_label(property.span);
    let source_code = ctx.source_code();
    let span = value.span();
    let Some((first, last)) = key_tokens(property, span.start, ctx) else {
        ctx.diagnostic(diagnostic);
        return;
    };
    if source_code.comments_exist_between(last.end(), span.start) {
        ctx.diagnostic(diagnostic);
        return;
    }
    let mut start = ctx.source_range(Span::new(first.start(), last.end())).to_string();
    let range = Span::new(first.start(), property.span.end);
    let rest = match value {
        Expression::FunctionExpression(function) => {
            if function.generator {
                start.insert(0, '*');
            }
            if function.r#async {
                start.insert_str(0, "async ");
            }
            let keyword = source_code
                .tokens_in(span)
                .iter()
                .find(|token| source_code.value(token) == "function");
            keyword.and_then(|keyword| {
                let before_parameters = if function.generator {
                    source_code.token_after(keyword.end())?
                } else {
                    keyword
                };
                Some(ctx.source_range(Span::new(before_parameters.end(), span.end)).to_string())
            })
        }
        Expression::ArrowFunctionExpression(arrow) => {
            if arrow.r#async {
                start.insert_str(0, "async ");
            }
            let arrow_token = source_code.token_before_of(arrow.body.span().start, Kind::Arrow);
            let value_token = source_code.tokens_in(span).get(usize::from(arrow.r#async));
            arrow_token.zip(value_token).and_then(|(arrow_token, value_token)| {
                let end = source_code.token_before(arrow_token.start())?.end();
                let parameters = ctx.source_range(Span::new(value_token.start(), end));
                let body = ctx.source_range(Span::new(arrow_token.end(), span.end));
                let first_start = arrow
                    .params
                    .items
                    .first()
                    .map(|parameter| parameter.span.start)
                    .or_else(|| arrow.params.rest.as_ref().map(|rest| rest.span.start));
                // A single parameter may come without parentheses
                let is_bare = arrow.params.parameters_count() == 1
                    && first_start == Some(value_token.start());
                Some(if is_bare {
                    format!("({parameters}){body}")
                } else {
                    format!("{parameters}{body}")
                })
            })
        }
        _ => None,
    };
    match rest {
        Some(rest) => ctx.diagnostic_with_fix(diagnostic, |fixer| {
            fixer.replace(range, format!("{start}{rest}"))
        }),
        None => ctx.diagnostic(diagnostic),
    }
}

/// Whether a `/** @type {…} */` comment sits in the property. It would go away with the fix.
fn has_type_comment(span: Span, allows_space: bool, ctx: &LintContext) -> bool {
    ctx.comments_range(span.start..span.end).any(|comment| {
        let value = ctx.source_range(comment.content_span());
        let start = if allows_space { value.trim_start() } else { value };
        comment.is_block() && start.starts_with('*') && value.contains("@type")
    })
}

/// Writes `a: a` as `a`.
fn report_short_property(property: &Property, name: &str, ctx: &LintContext) {
    let diagnostic = OxcDiagnostic::warn("Expected property shorthand.").with_label(property.span);
    if ctx.comments_range(property.span.start..property.span.end).next().is_some() {
        ctx.diagnostic(diagnostic);
        return;
    }
    ctx.diagnostic_with_fix(diagnostic, |fixer: RuleFixer| {
        fixer.replace(property.span, name.to_string())
    });
}

impl ObjectShorthand {
    /// The `consistent` options, which look at all properties of an object.
    fn check_object<'a>(&self, object: &ObjectExpression<'a>, ctx: &LintContext<'a>) {
        let properties = object.properties.iter().filter_map(Property::of).collect::<Vec<_>>();
        let is_short = |property: &Property| {
            property.is_shorthand || matches!(property.value, Value::Method(_))
        };
        let short = properties.iter().filter(|property| is_short(property)).count();
        if short == properties.len() {
            return;
        }
        let message = if short > 0 {
            "Unexpected mix of shorthand and non-shorthand properties."
        } else if self.0.apply == Apply::ConsistentAsNeeded
            && properties.iter().all(Property::is_redundant)
        {
            "Expected shorthand for all properties."
        } else {
            return;
        };
        ctx.diagnostic(OxcDiagnostic::warn(message).with_label(object.span));
    }

    fn check_property<'a>(&self, property: &Property<'_, 'a>, ctx: &LintContext<'a>) {
        let Options { apply, params, ignore_pattern } = &*self.0;
        let apply = *apply;
        if property.is_proto_key() {
            return;
        }
        let is_function = match property.value {
            Value::Method(_) => true,
            Value::Expression(value) => matches!(
                value,
                Expression::FunctionExpression(_) | Expression::ArrowFunctionExpression(_)
            ),
        };
        if property.key.is_computed() && !is_function {
            return;
        }
        let is_never = apply == Apply::Never;
        match property.value {
            Value::Method(function) => {
                let is_quoted = params.avoid_quotes && property.string_key().is_some();
                if !(is_never || is_quoted) {
                    return;
                }
                // Only a method can use `super`
                let mut finder = SuperFinder { found: false };
                finder.visit_formal_parameters(&function.params);
                if let Some(body) = &function.body {
                    finder.visit_function_body(body);
                }
                if finder.found {
                    return;
                }
                let message = if is_never {
                    "Expected longform method syntax."
                } else {
                    "Expected longform method syntax for string literal keys."
                };
                report_long_method(property, function, message, ctx);
            }
            Value::Expression(value) if property.is_shorthand => {
                let Expression::Identifier(id) = value else { return };
                if is_never {
                    ctx.diagnostic_with_fix(
                        OxcDiagnostic::warn("Expected longform property syntax.")
                            .with_label(property.span),
                        |fixer| {
                            fixer.insert_text_after_range(
                                property.key.span(),
                                format!(": {}", id.name),
                            )
                        },
                    );
                }
            }
            Value::Expression(value) => {
                let is_anonymous = match value {
                    Expression::FunctionExpression(function) => function.id.is_none(),
                    Expression::ArrowFunctionExpression(_) => true,
                    _ => false,
                };
                if matches!(apply, Apply::Always | Apply::Methods) && is_anonymous {
                    if let Some(name) = get_static_property_name(property.key)
                        && ((params.ignore_constructors && is_constructor(&name))
                            || ignore_pattern
                                .as_ref()
                                .is_some_and(|pattern| pattern.is_match(&name)))
                    {
                        return;
                    }
                    if params.avoid_quotes && property.string_key().is_some() {
                        return;
                    }
                    let is_reported = match value {
                        Expression::ArrowFunctionExpression(arrow) => {
                            params.avoid_explicit_return_arrows && !arrow.is_expression() && {
                                let mut finder = LexicalFinder { ctx, found: false };
                                finder.visit_formal_parameters(&arrow.params);
                                finder.visit_arrow_function_body(&arrow.body);
                                !finder.found
                            }
                        }
                        _ => true,
                    };
                    if is_reported {
                        report_short_method(property, value, ctx);
                    }
                    return;
                }
                let Expression::Identifier(id) = value else { return };
                if !matches!(apply, Apply::Always | Apply::Properties) {
                    return;
                }
                let name = id.name.as_str();
                match property.key {
                    PropertyKey::StaticIdentifier(key)
                        if key.name == name && !has_type_comment(property.span, true, ctx) =>
                    {
                        report_short_property(property, name, ctx);
                    }
                    PropertyKey::StaticStringLiteral(key)
                        if key.value.as_str() == Some(name)
                            && !params.avoid_quotes
                            && !has_type_comment(property.span, false, ctx) =>
                    {
                        report_short_property(property, name, ctx);
                    }
                    _ => {}
                }
            }
        }
    }
}

impl Rule for ObjectShorthand {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        let Config(apply, params) =
            serde_json::from_value::<TupleRuleConfig<Config>>(value)?.into_inner();
        let ignore_pattern = if params.methods_ignore_pattern.is_empty() {
            None
        } else {
            let pattern = EcmaRegex::new(&params.methods_ignore_pattern, "u")
                .map_err(serde::de::Error::custom)?;
            Some(pattern)
        };
        Ok(Self(Box::new(Options { apply, params, ignore_pattern })))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            AstKind::ObjectExpression(object)
                if matches!(self.0.apply, Apply::Consistent | Apply::ConsistentAsNeeded) =>
            {
                self.check_object(object, ctx);
            }
            AstKind::ObjectProperty(property) => {
                self.check_property(&Property::from(property), ctx);
            }
            AstKind::ObjectMethodProperty(method) => {
                if let Some(property) = Property::from_method(method) {
                    self.check_property(&property, ctx);
                }
            }
            _ => {}
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<ObjectShorthand>();
}
