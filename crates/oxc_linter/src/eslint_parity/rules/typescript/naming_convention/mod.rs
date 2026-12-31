use rustc_hash::FxHashSet;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize, de::Error as _};
use serde_json::json;

use oxc_ast::{
    AstKind,
    ast::{
        BindingPattern, Expression, FormalParameter, FormalParameters, MethodDefinitionKind,
        ModuleExportName, ObjectMethodKind, PropertyKey, TSAccessibility, TSEnumMemberName,
        TSThisParameter, TSType, VariableDeclarator,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::{AstNode, NodeId};
use oxc_span::{GetSpan, Span};
use oxc_syntax::number::ToJsString;
use oxc_type_aware::{
    checker::{Checker, Type},
    core::P,
};

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        estree_nodes::estree_span,
        member_names::requires_quoting,
        scope_manager::{ScopeIndex, ScopeKind, VariableIndex},
        ts_api_utils::{call_signatures, union_constituents},
        type_utils::TypeText,
        typescript::{FunctionNode, property_key_node},
    },
    rule::Rule as LintRule,
};

use options::{Convention, Modifier, Modifiers, Rule, Selector, TypeModifier, Underscore};

use super::no_unused_vars::unused_variables;

mod format;
mod options;

/// Conventions for different kinds of names.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(transparent)]
pub struct Config(Vec<Convention>);

impl Default for Config {
    /// Much like the rule `camelcase` of ESLint.
    fn default() -> Self {
        let config = json!([
            { "format": ["camelCase"], "leadingUnderscore": "allow", "selector": "default", "trailingUnderscore": "allow" },
            { "format": ["camelCase", "PascalCase"], "selector": "import" },
            { "format": ["camelCase", "UPPER_CASE"], "leadingUnderscore": "allow", "selector": "variable", "trailingUnderscore": "allow" },
            { "format": ["PascalCase"], "selector": "typeLike" },
        ]);
        serde_json::from_value(config).expect("the default options are valid")
    }
}

#[derive(Debug, Clone)]
pub struct NamingConvention(Box<Conventions>);

#[derive(Debug, Clone)]
pub struct Conventions {
    config: Config,
    /// Rules for each entry of [`Selector::SINGLE`].
    rules: Vec<Vec<Rule>>,
    /// Whether some options ask for the modifier `unused`, which takes a look at the whole file.
    needs_unused: bool,
}

impl Conventions {
    fn new(config: Config) -> Result<Self, String> {
        let mut rules = vec![];
        for convention in &config.0 {
            rules.extend(options::normalize(convention)?);
        }
        Ok(Self {
            config,
            needs_unused: rules.iter().any(Rule::needs_unused),
            rules: Selector::SINGLE
                .iter()
                .map(|(selector, _)| options::rules_for(*selector, &rules))
                .collect(),
        })
    }
}

impl NamingConvention {
    /// Whether some options ask for the type of a value.
    pub fn needs_types(&self) -> bool {
        self.0.rules.iter().flatten().any(|rule| rule.types.is_some())
    }
}

impl Default for NamingConvention {
    fn default() -> Self {
        let conventions = Conventions::new(Config::default());
        Self(Box::new(conventions.expect("the default options are valid")))
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Checks the format of names, for example that every type starts with a capital letter.
    ///
    /// ### Why is this bad?
    ///
    /// With one convention, a reader sees what a name stands for without a look at its declaration.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// const user_name = 'Ada';
    /// type user = { name: string };
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// const userName = 'Ada';
    /// type User = { name: string };
    /// ```
    NamingConvention,
    typescript,
    style,
    types,
    config = Config,
    version = "1.100.0",
    short_description = "Enforce naming conventions for everything across a codebase.",
);

impl LintRule for NamingConvention {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::error::Error> {
        // ESLint only takes the default options if there are none at all
        if value.as_array().is_none_or(Vec::is_empty) {
            return Ok(Self::default());
        }
        Conventions::new(serde_json::from_value(value)?)
            .map(|conventions| Self(Box::new(conventions)))
            .map_err(serde_json::Error::custom)
    }

    fn to_configuration(&self) -> Option<Result<serde_json::Value, serde_json::Error>> {
        Some(serde_json::to_value(&self.0.config))
    }

    fn run_once(&self, ctx: &LintContext) {
        let unused = if self.0.needs_unused { unused_variables(ctx) } else { FxHashSet::default() };
        let check = Check { rules: &self.0.rules, unused, ctx };
        for node in ctx.nodes() {
            check.enter(node);
        }
    }
}

struct Check<'c, 'a> {
    rules: &'c [Vec<Rule>],
    unused: FxHashSet<VariableIndex>,
    ctx: &'c LintContext<'a>,
}

/// A place where the original looks for the declaration of a name.
type Scope = Option<ScopeIndex>;

impl<'a> Check<'_, 'a> {
    fn enter(&self, node: &AstNode<'a>) {
        use Modifier as M;
        let id = node.id();
        let public = Modifiers::default().with(M::Public);
        match node.kind() {
            AstKind::Function(it) => {
                if let Some(name) = &it.id {
                    let scope = self.scope_around(id);
                    let mut modifiers = self.declared(id, name.name.as_str(), scope);
                    modifiers.add_if(self.is_global(scope), M::Global);
                    modifiers.add_if(it.r#async, M::Async);
                    let node = AstKind::BindingIdentifier(name);
                    self.check(Selector::Function, node, modifiers);
                }
                self.check_parameters(it.this_param.as_deref(), &it.params);
            }
            AstKind::ArrowFunctionExpression(it) => self.check_parameters(None, &it.params),
            AstKind::ImportDefaultSpecifier(it) => {
                let modifiers = Modifiers::default().with(M::Default);
                self.check(Selector::Import, AstKind::BindingIdentifier(&it.local), modifiers);
            }
            AstKind::ImportNamespaceSpecifier(it) => {
                let modifiers = Modifiers::default().with(M::Namespace);
                self.check(Selector::Import, AstKind::BindingIdentifier(&it.local), modifiers);
            }
            AstKind::ImportSpecifier(it) => {
                // Only `import { default as Name }` picks a name of its own
                let is_default = match &it.imported {
                    ModuleExportName::IdentifierName(name) => name.name == "default",
                    ModuleExportName::IdentifierReference(name) => name.name == "default",
                    ModuleExportName::StringLiteral(_) => true,
                };
                if is_default {
                    let modifiers = Modifiers::default().with(M::Default);
                    self.check(Selector::Import, AstKind::BindingIdentifier(&it.local), modifiers);
                }
            }
            AstKind::VariableDeclarator(it) => self.check_variable(id, it),
            AstKind::PropertyDefinition(it) => {
                if it.key.as_expression().is_some() {
                    return;
                }
                let mut modifiers = member_modifiers(&it.key, it.accessibility);
                modifiers.add_if(it.r#static, M::Static);
                modifiers.add_if(it.readonly, M::Readonly);
                modifiers.add_if(it.r#override, M::Override);
                modifiers.add_if(it.r#type.is_abstract(), M::Abstract);
                if let Some(function) = it.value.as_ref().and_then(function_of) {
                    modifiers.add_if(function.is_async(), M::Async);
                    self.check_key(Selector::ClassMethod, &it.key, modifiers);
                } else {
                    self.check_key(Selector::ClassProperty, &it.key, modifiers);
                }
            }
            AstKind::MethodDefinition(it) => {
                if it.key.as_expression().is_some() {
                    return;
                }
                let mut modifiers = member_modifiers(&it.key, it.accessibility);
                modifiers.add_if(it.r#static, M::Static);
                modifiers.add_if(it.r#override, M::Override);
                modifiers.add_if(it.r#type.is_abstract(), M::Abstract);
                match it.kind {
                    MethodDefinitionKind::Constructor => {}
                    MethodDefinitionKind::Get | MethodDefinitionKind::Set => {
                        self.check_key(Selector::ClassicAccessor, &it.key, modifiers);
                    }
                    MethodDefinitionKind::Method => {
                        modifiers.add_if(it.value.r#async, M::Async);
                        self.check_key(Selector::ClassMethod, &it.key, modifiers);
                    }
                }
            }
            AstKind::AccessorProperty(it) => {
                let mut modifiers = member_modifiers(&it.key, it.accessibility);
                modifiers.add_if(it.r#static, M::Static);
                modifiers.add_if(it.r#override, M::Override);
                modifiers.add_if(it.r#type.is_abstract(), M::Abstract);
                self.check_key(Selector::AutoAccessor, &it.key, modifiers);
            }
            AstKind::ObjectProperty(it) => {
                if it.key.as_expression().is_some() {
                    return;
                }
                if let Some(function) = function_of(&it.value) {
                    let mut modifiers = public;
                    modifiers.add_if(function.is_async(), M::Async);
                    self.check_key(Selector::ObjectLiteralMethod, &it.key, modifiers);
                } else {
                    self.check_key(Selector::ObjectLiteralProperty, &it.key, public);
                }
            }
            AstKind::ObjectMethodProperty(it) => {
                if it.key.as_expression().is_some() {
                    return;
                }
                if it.kind == ObjectMethodKind::Method {
                    let mut modifiers = public;
                    modifiers.add_if(it.value.r#async, M::Async);
                    self.check_key(Selector::ObjectLiteralMethod, &it.key, modifiers);
                } else {
                    self.check_key(Selector::ClassicAccessor, &it.key, public);
                }
            }
            AstKind::TSMethodSignature(it) => {
                if it.key.as_expression().is_none() {
                    self.check_key(Selector::TypeMethod, &it.key, public);
                }
            }
            AstKind::TSPropertySignature(it) => {
                if it.key.as_expression().is_some() {
                    return;
                }
                let is_method = it.type_annotation.as_ref().is_some_and(|annotation| {
                    matches!(
                        annotation.type_annotation.without_parenthesized(),
                        TSType::TSFunctionType(_)
                    )
                });
                if is_method {
                    self.check_key(Selector::TypeMethod, &it.key, public);
                } else {
                    let mut modifiers = public;
                    modifiers.add_if(it.readonly, M::Readonly);
                    self.check_key(Selector::TypeProperty, &it.key, modifiers);
                }
            }
            AstKind::Class(it) => {
                let Some(name) = &it.id else { return };
                let mut modifiers = self.declared(id, name.name.as_str(), self.scope_around(id));
                modifiers.add_if(it.r#abstract, M::Abstract);
                self.check(Selector::Class, AstKind::BindingIdentifier(name), modifiers);
            }
            AstKind::TSEnumDeclaration(it) => {
                let modifiers = self.declared(id, it.id.name.as_str(), self.scope_around(id));
                self.check(Selector::Enum, AstKind::BindingIdentifier(&it.id), modifiers);
            }
            AstKind::TSEnumMember(it) => {
                let name = match &it.id {
                    TSEnumMemberName::Identifier(name) => AstKind::IdentifierName(name),
                    TSEnumMemberName::String(text) | TSEnumMemberName::ComputedString(text) => {
                        AstKind::StringLiteral(text)
                    }
                    TSEnumMemberName::ComputedTemplateString(text) => {
                        AstKind::TemplateLiteral(text)
                    }
                };
                let mut modifiers = Modifiers::default();
                modifiers.add_if(requires_quoting(&name_of(name)), M::RequiresQuotes);
                self.check(Selector::EnumMember, name, modifiers);
            }
            AstKind::TSInterfaceDeclaration(it) => {
                let modifiers = self.declared(id, it.id.name.as_str(), self.scope_of(id));
                self.check(Selector::Interface, AstKind::BindingIdentifier(&it.id), modifiers);
            }
            AstKind::TSTypeAliasDeclaration(it) => {
                let modifiers = self.declared(id, it.id.name.as_str(), self.scope_of(id));
                self.check(Selector::TypeAlias, AstKind::BindingIdentifier(&it.id), modifiers);
            }
            AstKind::TSTypeParameter(it) => {
                // `infer T` and the key of a mapped type are in no list
                let parent = self.ctx.nodes().parent_kind(id);
                if !matches!(parent, AstKind::TSTypeParameterDeclaration(_)) {
                    return;
                }
                let mut modifiers = Modifiers::default();
                let is_unused = self.is_unused(it.name.name.as_str(), self.scope_of(id));
                modifiers.add_if(is_unused, M::Unused);
                self.check(
                    Selector::TypeParameter,
                    AstKind::BindingIdentifier(&it.name),
                    modifiers,
                );
            }
            _ => {}
        }
    }

    /// `context.sourceCode.getScope(node)`.
    #[expect(clippy::unnecessary_wraps, reason = "the scope around a node can be missing")]
    fn scope_of(&self, node: NodeId) -> Scope {
        Some(self.ctx.scope_manager().scope_of(node, self.ctx))
    }

    /// Scope around a node that has a scope of its own.
    fn scope_around(&self, node: NodeId) -> Scope {
        let scopes = self.ctx.scope_manager();
        scopes.scopes[scopes.scope_of(node, self.ctx)].upper
    }

    fn is_global(&self, scope: Scope) -> bool {
        scope.is_some_and(|scope| {
            matches!(
                self.ctx.scope_manager().scopes[scope].kind,
                ScopeKind::Global | ScopeKind::Module
            )
        })
    }

    /// The modifiers `exported` and `unused` of a declaration.
    fn declared(&self, node: NodeId, name: &str, scope: Scope) -> Modifiers {
        let mut modifiers = Modifiers::default();
        modifiers.add_if(self.is_exported(node, name, scope), Modifier::Exported);
        modifiers.add_if(self.is_unused(name, scope), Modifier::Unused);
        modifiers
    }

    /// Whether an `export` stands in front of the declaration or names it.
    fn is_exported(&self, declaration: NodeId, name: &str, scope: Scope) -> bool {
        let nodes = self.ctx.nodes();
        let parent_of = |node: NodeId| {
            nodes
                .ancestor_kinds(node)
                .find(|parent| !matches!(parent, AstKind::ParenthesizedExpression(_)))
        };
        if matches!(
            parent_of(declaration),
            Some(AstKind::ExportDefaultDeclaration(_) | AstKind::ExportDeclaration(_))
        ) {
            return true;
        }
        let scopes = self.ctx.scope_manager();
        let variable = scope.and_then(|scope| scopes.variable_in(scope, name));
        variable.is_some_and(|variable| {
            scopes.variables[variable].references.iter().any(|reference| {
                matches!(
                    parent_of(scopes.references[*reference].identifier.node),
                    Some(AstKind::ExportDefaultDeclaration(_) | AstKind::ExportSpecifier(_))
                )
            })
        })
    }

    fn is_unused(&self, name: &str, scope: Scope) -> bool {
        !self.unused.is_empty()
            && scope
                .and_then(|scope| self.ctx.scope_manager().variable_by_name(scope, name))
                .is_some_and(|variable| self.unused.contains(&variable))
    }

    fn check_variable(&self, node: NodeId, declarator: &'a VariableDeclarator<'a>) {
        let nodes = self.ctx.nodes();
        let declaration = nodes.parent_node(node);
        let mut all = Modifiers::default();
        let is_const =
            matches!(declaration.kind(), AstKind::VariableDeclaration(it) if it.kind.is_const());
        all.add_if(is_const, Modifier::Const);
        all.add_if(self.is_global(self.scope_of(node)), Modifier::Global);
        // The name of `const load = async () => {}`
        let is_async = matches!(&declarator.id, BindingPattern::BindingIdentifier(_))
            && declarator.init.as_ref().and_then(function_of).is_some_and(FunctionNode::is_async);
        all.add_if(is_async, Modifier::Async);
        for name in declarator.id.get_binding_identifiers() {
            let scope = self.scope_of(name.node_id.get());
            let mut modifiers = all;
            modifiers.add_if(self.is_destructured(name.node_id.get()), Modifier::Destructured);
            modifiers.add_if(
                self.is_exported(declaration.id(), name.name.as_str(), scope),
                Modifier::Exported,
            );
            modifiers.add_if(self.is_unused(name.name.as_str(), scope), Modifier::Unused);
            self.check(Selector::Variable, AstKind::BindingIdentifier(name), modifiers);
        }
    }

    /// Whether the name is also the name of the property, as in `{ x }` or `{ x = 1 }`.
    fn is_destructured(&self, name: NodeId) -> bool {
        let nodes = self.ctx.nodes();
        let mut parent = nodes.parent_node(name);
        if matches!(parent.kind(), AstKind::AssignmentPattern(_)) {
            parent = nodes.parent_node(parent.id());
        }
        matches!(parent.kind(), AstKind::BindingProperty(it) if it.shorthand)
    }

    fn check_parameters(
        &self,
        this: Option<&'a TSThisParameter<'a>>,
        parameters: &'a FormalParameters<'a>,
    ) {
        if let Some(this) = this {
            let mut modifiers = Modifiers::default();
            let is_unused = self.is_unused("this", self.scope_of(this.node_id.get()));
            modifiers.add_if(is_unused, Modifier::Unused);
            self.check(Selector::Parameter, AstKind::TSThisParameter(this), modifiers);
        }
        let rest = parameters.rest.as_ref().map(|rest| &rest.rest.argument);
        for parameter in &parameters.items {
            if parameter.has_modifier() {
                self.check_parameter_property(parameter);
            } else {
                self.check_pattern(&parameter.pattern);
            }
        }
        if let Some(rest) = rest {
            self.check_pattern(rest);
        }
    }

    fn check_pattern(&self, pattern: &'a BindingPattern<'a>) {
        for name in pattern.get_binding_identifiers() {
            let id = name.node_id.get();
            let mut modifiers = Modifiers::default();
            modifiers.add_if(self.is_destructured(id), Modifier::Destructured);
            let is_unused = self.is_unused(name.name.as_str(), self.scope_of(id));
            modifiers.add_if(is_unused, Modifier::Unused);
            self.check(Selector::Parameter, AstKind::BindingIdentifier(name), modifiers);
        }
    }

    fn check_parameter_property(&self, parameter: &'a FormalParameter<'a>) {
        let mut modifiers = Modifiers::default();
        modifiers.add(accessibility_modifier(parameter.accessibility));
        modifiers.add_if(parameter.readonly, Modifier::Readonly);
        modifiers.add_if(parameter.r#override, Modifier::Override);
        for name in parameter.pattern.get_binding_identifiers() {
            self.check(Selector::ParameterProperty, AstKind::BindingIdentifier(name), modifiers);
        }
    }

    /// `handleMember`.
    fn check_key(&self, selector: Selector, key: &'a PropertyKey<'a>, mut modifiers: Modifiers) {
        let key = property_key_node(key);
        modifiers.add_if(requires_quoting(&name_of(key)), Modifier::RequiresQuotes);
        self.check(selector, key, modifiers);
    }

    /// `createValidator`, checks a name with the first rule that fits.
    fn check(&self, selector: Selector, node: AstKind<'a>, modifiers: Modifiers) {
        let rules = &self.rules[selector as usize];
        let original = name_of(node);
        let rule = rules.iter().find(|rule| {
            rule.filter
                .as_ref()
                .is_none_or(|(regex, is_wanted)| regex.is_match(&original) == *is_wanted)
                && rule.fits(modifiers)
                && self.has_type(selector, node, rule)
        });
        let Some(rule) = rule else { return };
        let Err(problem) = check_name(rule, &original, modifiers) else { return };
        let (_, kind) = Selector::SINGLE[selector as usize];
        let message = format!("{kind} name `{original}` {problem}");
        self.ctx.diagnostic(OxcDiagnostic::warn(message).with_label(self.span_of(node)));
    }

    /// Range in ESTree, where a name with a type goes up to the end of the type.
    fn span_of(&self, node: AstKind<'a>) -> Span {
        if matches!(node, AstKind::BindingIdentifier(_)) {
            estree_span(self.ctx, self.ctx.nodes().get_node(node.node_id()))
        } else {
            node.span()
        }
    }

    /// `isCorrectType`.
    fn has_type(&self, selector: Selector, node: AstKind<'a>, rule: &Rule) -> bool {
        let Some(allowed) = rule.types.as_ref().filter(|_| selector.can_have_types()) else {
            return true;
        };
        let types = self.ctx.types();
        let ty = types.type_at(node);
        let mut checker = types.checker();
        let ty = checker.get_non_nullable_type(ty);
        allowed.iter().any(|allowed| is_of_type(&mut checker, ty, *allowed))
    }
}

fn is_of_type(checker: &mut Checker, ty: P<Type>, expected: TypeModifier) -> bool {
    let name = match expected {
        TypeModifier::Array => {
            return union_constituents(&ty)
                .iter()
                .all(|part| part.is_tuple_type() || checker.is_array_type(*part));
        }
        TypeModifier::Function => {
            return union_constituents(&ty)
                .iter()
                .all(|part| !call_signatures(checker, *part).is_empty());
        }
        TypeModifier::Boolean => "boolean",
        TypeModifier::Number => "number",
        TypeModifier::String => "string",
    };
    // `true` counts as a boolean, and `1` as a number
    let base = checker.get_base_type_of_literal_type_exported(ty);
    let widened = checker.get_widened_type_exported(base);
    checker.type_text(widened) == name
}

/// Takes one underscore off a name.
type Strip = fn(&str) -> Option<&str>;

/// Checks a name against the format options.
///
/// # Errors
/// Returns what is wrong, as the message says it.
fn check_name(rule: &Rule, original: &str, modifiers: Modifiers) -> Result<(), String> {
    let mut name = original;
    // Underscores and affixes only count for their own options
    let sides: [(_, _, Strip); 2] = [
        ("leading", rule.leading_underscore, |name| name.strip_prefix('_')),
        ("trailing", rule.trailing_underscore, |name| name.strip_suffix('_')),
    ];
    for (position, option, strip) in sides {
        let Some(option) = option else { continue };
        let single = strip(name);
        let double = single.and_then(strip);
        let missing = |count: &str| format!("must have {count} {position} underscore(s).");
        name = match option {
            Underscore::Forbid if single.is_some() => {
                return Err(format!("must not have a {position} underscore."));
            }
            Underscore::Forbid => name,
            Underscore::Allow => single.unwrap_or(name),
            Underscore::AllowDouble => double.unwrap_or(name),
            Underscore::AllowSingleOrDouble => double.or(single).unwrap_or(name),
            Underscore::Require => single.ok_or_else(|| missing("one"))?,
            Underscore::RequireDouble => double.ok_or_else(|| missing("two"))?,
        };
    }
    if !rule.prefix.is_empty() {
        name = rule
            .prefix
            .iter()
            .find_map(|prefix| name.strip_prefix(prefix.as_str()))
            .ok_or_else(|| missing_affix("prefix", &rule.prefix))?;
    }
    if !rule.suffix.is_empty() {
        name = rule
            .suffix
            .iter()
            .find_map(|suffix| name.strip_suffix(suffix.as_str()))
            .ok_or_else(|| missing_affix("suffix", &rule.suffix))?;
    }
    if let Some((text, regex, is_wanted)) = &rule.custom
        && regex.is_match(name) != *is_wanted
    {
        let verb = if *is_wanted { "match" } else { "not match" };
        return Err(format!("must {verb} the RegExp: {text}"));
    }
    // A name in quotes has no format
    if rule.format.is_empty()
        || !modifiers.has(Modifier::RequiresQuotes)
            && rule.format.iter().any(|format| format.is_match(name))
    {
        return Ok(());
    }
    let formats: Vec<&str> = rule.format.iter().map(|format| format.name()).collect();
    let trimmed = if name == original { String::new() } else { format!("trimmed as `{name}` ") };
    Err(format!("{trimmed}must match one of the following formats: {}", formats.join(", ")))
}

fn missing_affix(position: &str, affixes: &[String]) -> String {
    format!("must have one of the following {position}es: {}", affixes.join(", "))
}

/// `node.name`, or `` `${node.value}` `` of a literal.
fn name_of(node: AstKind<'_>) -> String {
    match node {
        AstKind::BindingIdentifier(it) => it.name.to_string(),
        AstKind::IdentifierName(it) => it.name.to_string(),
        AstKind::IdentifierReference(it) => it.name.to_string(),
        AstKind::PrivateIdentifier(it) => it.name.to_string(),
        AstKind::TSThisParameter(_) => "this".to_string(),
        AstKind::StringLiteral(it) => it.value.display().to_string(),
        AstKind::NumericLiteral(it) => it.value.to_js_string(),
        AstKind::BigIntLiteral(it) => it.value.to_string(),
        AstKind::BooleanLiteral(it) => it.value.to_string(),
        AstKind::NullLiteral(_) => "null".to_string(),
        // Other keys in brackets have no `value`
        _ => "undefined".to_string(),
    }
}

/// A function that is the value of a member, without the parentheses around it.
fn function_of<'a>(value: &'a Expression<'a>) -> Option<FunctionNode<'a>> {
    FunctionNode::from_expression(value.without_parentheses())
}

fn accessibility_modifier(accessibility: Option<TSAccessibility>) -> Modifier {
    match accessibility {
        None | Some(TSAccessibility::Public) => Modifier::Public,
        Some(TSAccessibility::Protected) => Modifier::Protected,
        Some(TSAccessibility::Private) => Modifier::Private,
    }
}

fn member_modifiers(key: &PropertyKey<'_>, accessibility: Option<TSAccessibility>) -> Modifiers {
    let modifier = if key.is_private_identifier() {
        Modifier::HashPrivate
    } else {
        accessibility_modifier(accessibility)
    };
    Modifiers::default().with(modifier)
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NamingConvention>();
}
