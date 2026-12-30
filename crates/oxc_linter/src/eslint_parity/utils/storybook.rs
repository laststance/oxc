//! Helpers that the `storybook` rules share. They rebuild `src/utils` of the original plugin,
//! which sees an ESTree tree. There parentheses do not exist and a method is a property.

use std::cell::Cell;

use oxc_ast::{
    AstKind,
    ast::{
        BindingPattern, CallExpression, Declaration, ExportDefaultDeclaration, Expression,
        ImportDeclaration, ImportDeclarationSpecifier, ModuleExportName, ObjectExpression,
        ObjectPropertyKind, Program, PropertyKey, Statement,
    },
};
use oxc_semantic::{NodeId, ScopeId, SymbolId};
use oxc_span::{GetSpan, Span};
use oxc_str::Ident;
use oxc_syntax::number::ToJsString;

use crate::{context::LintContext, eslint_parity::utils::ecma_regex::EcmaRegex};

/// An ESTree `Property`: a key-value pair, a shorthand or a method. Rules that search an object
/// by key walk these, since Oxc keeps methods apart.
pub struct Property<'a, 'b> {
    pub span: Span,
    pub key: &'b PropertyKey<'a>,
    /// `None` for a method, a getter and a setter, whose value is a function.
    pub value: Option<&'b Expression<'a>>,
}

impl<'a, 'b> Property<'a, 'b> {
    /// Returns `None` for a spread.
    pub fn from_kind(property: &'b ObjectPropertyKind<'a>) -> Option<Self> {
        match property {
            ObjectPropertyKind::ObjectProperty(property) => Some(Self {
                span: property.span,
                key: &property.key,
                value: Some(property.value.without_parentheses()),
            }),
            ObjectPropertyKind::MethodProperty(method) => {
                Some(Self { span: method.span, key: &method.key, value: None })
            }
            ObjectPropertyKind::SpreadProperty(_) => None,
        }
    }
}

/// What `'name' in property.key` reads: a key written as an identifier, computed or not.
/// [`find_property`] and the story rules call it.
pub fn identifier_key_name<'a>(key: &PropertyKey<'a>) -> Option<&'a str> {
    match key {
        PropertyKey::StaticIdentifier(identifier) => Some(identifier.name.as_str()),
        _ => match key.as_expression()?.without_parentheses() {
            Expression::Identifier(identifier) => Some(identifier.name.as_str()),
            _ => None,
        },
    }
}

/// The first property of `object` whose identifier key is `name`. Rules call it for `title`,
/// `component` and `addons`.
pub fn find_property<'a, 'b>(
    object: &'b ObjectExpression<'a>,
    name: &str,
) -> Option<Property<'a, 'b>> {
    object
        .properties
        .iter()
        .filter_map(Property::from_kind)
        .find(|property| identifier_key_name(property.key) == Some(name))
}

/// Whether ESTree calls this expression a `Literal`. `hierarchy-separator`,
/// `no-uninstalled-addons` and the story filters call it.
pub fn is_literal(expression: &Expression<'_>) -> bool {
    matches!(
        expression.without_parentheses(),
        Expression::StringLiteral(_)
            | Expression::NumericLiteral(_)
            | Expression::BooleanLiteral(_)
            | Expression::NullLiteral(_)
            | Expression::BigIntLiteral(_)
            | Expression::RegExpLiteral(_)
    )
}

/// `unwrapCsfTSWrappers`: removes `as`, `satisfies`, or `satisfies T as U`, once. Called on a
/// meta or story value before its shape is checked.
pub fn unwrap_csf_wrappers<'a, 'b>(expression: &'b Expression<'a>) -> &'b Expression<'a> {
    match expression.without_parentheses() {
        Expression::TSAsExpression(outer) => match outer.expression.without_parentheses() {
            Expression::TSSatisfiesExpression(inner) => inner.expression.without_parentheses(),
            inner => inner,
        },
        Expression::TSSatisfiesExpression(outer) => outer.expression.without_parentheses(),
        expression => expression,
    }
}

/// `unwrapExpression`: removes every TypeScript wrapper around a value. Called where the
/// original looks for a factory story or a `.meta()` argument.
pub fn unwrap_expression<'a, 'b>(mut expression: &'b Expression<'a>) -> &'b Expression<'a> {
    loop {
        expression = match expression.without_parentheses() {
            Expression::TSAsExpression(wrapper) => &wrapper.expression,
            Expression::TSSatisfiesExpression(wrapper) => &wrapper.expression,
            Expression::TSNonNullExpression(wrapper) => &wrapper.expression,
            Expression::TSTypeAssertion(wrapper) => &wrapper.expression,
            expression => return expression,
        };
    }
}

/// Every declaration of a symbol, which ESLint calls `variable.defs`. [`meta_object`] and
/// [`factory_meta`] call it to follow a name to its value or its `import`.
pub fn declarations<'c>(
    symbol: SymbolId,
    ctx: &'c LintContext<'_>,
) -> impl Iterator<Item = NodeId> + 'c {
    let redeclarations = ctx.scoping().symbol_redeclarations(symbol);
    let only = redeclarations.is_empty().then(|| ctx.scoping().symbol_declaration(symbol));
    only.into_iter().chain(redeclarations.iter().map(|redeclaration| redeclaration.declaration))
}

/// The object that `export default` gives as the CSF meta. Rules about meta call it.
///
/// An identifier is followed to its `const`, `let` or `var`, and then one `as` or `satisfies`
/// is removed.
pub fn meta_object<'a>(
    export: &'a ExportDefaultDeclaration<'a>,
    scope: ScopeId,
    ctx: &LintContext<'a>,
) -> Option<&'a ObjectExpression<'a>> {
    let mut meta = export.declaration.as_expression()?.without_parentheses();
    if let Expression::Identifier(identifier) = meta
        && let Some(symbol) = ctx.scoping().find_binding(scope, identifier.name)
    {
        let declarator = declarations(symbol, ctx).find_map(|id| match ctx.nodes().kind(id) {
            AstKind::VariableDeclarator(declarator) => Some(declarator),
            _ => None,
        });
        if let Some(declarator) = declarator {
            meta = declarator.init.as_ref()?;
        }
    }
    match unwrap_csf_wrappers(meta) {
        Expression::ObjectExpression(object) => Some(object),
        _ => None,
    }
}

/// What a `preview.meta()` call says about the meta of a CSF factory file.
pub enum FactoryMeta<'a> {
    /// `preview` comes from a module that is not the preview file.
    InvalidPreviewImport,
    /// The object passed to `.meta()`, if it can be read.
    Meta(Option<&'a ObjectExpression<'a>>),
}

/// `parseFactoryMetaCall`: reads `preview.meta(…)` or `preview.type<T>().meta(…)`.
///
/// Returns `None` for any other call, and for `preview` that no `import` declares.
pub fn factory_meta<'a>(
    call: &'a CallExpression<'a>,
    scope: ScopeId,
    ctx: &LintContext<'a>,
) -> Option<FactoryMeta<'a>> {
    let Expression::StaticMemberExpression(callee) = call.callee.without_parentheses() else {
        return None;
    };
    if callee.property.name != "meta" {
        return None;
    }
    let mut root = callee.object.without_parentheses();
    // One call before `.meta` is allowed, as in `preview.type<T>().meta()`
    if let Expression::CallExpression(inner) = root
        && let Some(member) = inner.callee.without_parentheses().as_member_expression()
    {
        root = member.object().without_parentheses();
    }
    let Expression::Identifier(root) = root else { return None };
    let symbol = ctx.scoping().find_binding(scope, root.name)?;
    let import = declarations(symbol, ctx).find_map(|id| match ctx.nodes().parent_kind(id) {
        AstKind::ImportDeclaration(import) => Some(import),
        _ => None,
    })?;
    if !import.source.value.as_str().is_some_and(is_preview_path) {
        return (root.name == "preview").then_some(FactoryMeta::InvalidPreviewImport);
    }
    let argument = call.arguments.first().and_then(|argument| argument.as_expression());
    let meta = argument.map(|argument| match argument.without_parentheses() {
        Expression::Identifier(identifier) => {
            constant_init(identifier.name, scope, ctx).unwrap_or(argument)
        }
        _ => argument,
    });
    Some(FactoryMeta::Meta(match meta.map(unwrap_expression) {
        Some(Expression::ObjectExpression(object)) => Some(object),
        _ => None,
    }))
}

/// `/\/preview(.(js|jsx|mjs|ts|tsx))?$/`, where `.` is any character.
fn is_preview_path(path: &str) -> bool {
    path.ends_with("/preview")
        || ["js", "jsx", "mjs", "ts", "tsx"].iter().any(|extension| {
            path.strip_suffix(extension).is_some_and(|rest| {
                let mut chars = rest.chars();
                chars
                    .next_back()
                    .is_some_and(|c| !matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}'))
                    && chars.as_str().ends_with("/preview")
            })
        })
}

/// `resolveConstantInit`: the value of a variable that is declared once and never written.
/// [`factory_meta`] calls it for `preview.meta(name)`.
fn constant_init<'a>(
    name: Ident<'a>,
    scope: ScopeId,
    ctx: &LintContext<'a>,
) -> Option<&'a Expression<'a>> {
    let symbol = ctx.scoping().find_binding(scope, name)?;
    let mut all = declarations(symbol, ctx);
    let (first, None) = (all.next()?, all.next()) else { return None };
    let AstKind::VariableDeclarator(declarator) = ctx.nodes().kind(first) else { return None };
    if ctx.scoping().get_resolved_references(symbol).any(|reference| reference.is_write()) {
        return None;
    }
    declarator.init.as_ref()
}

/// The call of a CSF factory story, such as `meta.story({})`. `isCsfFactoryStoryCall`. Rules
/// about story exports call it, since only these count in a factory file.
pub fn factory_story_call<'a, 'b>(
    expression: &'b Expression<'a>,
) -> Option<&'b CallExpression<'a>> {
    let Expression::CallExpression(call) = expression.without_parentheses() else { return None };
    let Expression::StaticMemberExpression(callee) = call.callee.without_parentheses() else {
        return None;
    };
    let mut object = callee.object.without_parentheses();
    // `meta.type<T>().story()` counts as `meta.story()`
    while let Expression::CallExpression(inner) = object
        && inner.arguments.is_empty()
        && let Expression::StaticMemberExpression(member) = inner.callee.without_parentheses()
        && member.property.name == "type"
    {
        object = member.object.without_parentheses();
    }
    (matches!(object, Expression::Identifier(_))
        && matches!(callee.property.name.as_str(), "story" | "extend"))
    .then_some(call)
}

/// The initial value of a top-level variable, found by name. `findVarInitialization`.
/// `static-csf-properties` calls it for a name in a checked property or an export list.
pub fn top_level_init<'a>(name: &str, program: &'a Program<'a>) -> Option<&'a Expression<'a>> {
    program
        .body
        .iter()
        .filter_map(|statement| match statement {
            Statement::VariableDeclaration(declaration) => Some(declaration),
            Statement::ExportDeclaration(export) => match &export.declaration {
                Declaration::VariableDeclaration(declaration) => Some(declaration),
                _ => None,
            },
            _ => None,
        })
        .flat_map(|declaration| &declaration.declarations)
        .find(|declarator| {
            matches!(&declarator.id, BindingPattern::BindingIdentifier(id) if id.name == name)
        })?
        .init
        .as_ref()
}

/// One of `includeStories` and `excludeStories`, when its value is truthy.
enum StoryFilter {
    /// An array. Only its strings can equal an export name.
    Names(Vec<String>),
    /// A string or a regular expression, which `String.prototype.match` searches with. `None`
    /// is a pattern that JavaScript would throw on.
    Pattern {
        regex: Option<EcmaRegex>,
        /// The flag `g` makes `match` start over each time.
        is_global: bool,
        last_index: Cell<usize>,
    },
}

impl StoryFilter {
    /// `getDescriptor`. Fails where the original throws.
    fn read(meta: &ObjectExpression<'_>, name: &str) -> Result<Option<Self>, ()> {
        let Some(property) = find_property(meta, name) else { return Ok(None) };
        let pattern = |source: &str, flags: &str| {
            Some(Self::Pattern {
                regex: EcmaRegex::new(source, flags).ok(),
                is_global: flags.contains('g'),
                last_index: Cell::new(0),
            })
        };
        Ok(match property.value.ok_or(())? {
            Expression::ArrayExpression(array) => {
                let mut names = Vec::new();
                for element in &array.elements {
                    let element = element.as_expression().ok_or(())?.without_parentheses();
                    if !is_literal(element) {
                        return Err(());
                    }
                    if let Expression::StringLiteral(literal) = element {
                        names.push(literal.value.display().to_string());
                    }
                }
                Some(Self::Names(names))
            }
            Expression::StringLiteral(literal) => {
                let value = literal.value.display().to_string();
                if value.is_empty() { None } else { pattern(&value, "") }
            }
            Expression::NumericLiteral(literal) => {
                if literal.value == 0.0 {
                    None
                } else {
                    pattern(&literal.value.to_js_string(), "")
                }
            }
            Expression::BigIntLiteral(literal) => {
                if literal.value == "0" {
                    None
                } else {
                    pattern(&literal.value, "")
                }
            }
            Expression::BooleanLiteral(literal) => {
                if literal.value {
                    pattern("true", "")
                } else {
                    None
                }
            }
            Expression::NullLiteral(_) => None,
            Expression::RegExpLiteral(literal) => {
                pattern(&literal.regex.pattern.text, &literal.regex.flags.to_string())
            }
            _ => return Err(()),
        })
    }

    fn matches(&self, name: &str) -> bool {
        match self {
            Self::Names(names) => names.iter().any(|other| other == name),
            Self::Pattern { regex, is_global, last_index } => {
                if *is_global {
                    last_index.set(0);
                }
                regex.as_ref().is_some_and(|regex| regex.test(name, last_index))
            }
        }
    }
}

/// Which named exports of a story file are stories. `getNonStoryExportsConfig`.
#[derive(Default)]
pub struct NonStoryExports {
    include: Option<StoryFilter>,
    exclude: Option<StoryFilter>,
}

impl NonStoryExports {
    /// Reads both filters from meta. One that cannot be read drops both.
    pub fn from_meta(meta: &ObjectExpression<'_>) -> Self {
        match (StoryFilter::read(meta, "includeStories"), StoryFilter::read(meta, "excludeStories"))
        {
            (Ok(include), Ok(exclude)) => Self { include, exclude },
            _ => Self::default(),
        }
    }

    pub fn has_filter(&self) -> bool {
        self.include.is_some() || self.exclude.is_some()
    }

    /// `isExportStory`.
    pub fn is_story(&self, name: &str) -> bool {
        name != "__esModule"
            && self.include.as_ref().is_none_or(|include| include.matches(name))
            && !self.exclude.as_ref().is_some_and(|exclude| exclude.matches(name))
    }
}

/// The statement that ESLint would name with
/// `program.body.find((n) => !isImportDeclaration(n)) || program.body[0] || program`.
/// `default-exports` and `story-exports` report on it.
pub fn first_statement_after_imports(program: &Program<'_>, source_length: u32) -> Span {
    // ESTree keeps directives in `body`
    program
        .directives
        .first()
        .map(GetSpan::span)
        .or_else(|| {
            program
                .body
                .iter()
                .find(|statement| !matches!(statement, Statement::ImportDeclaration(_)))
                .or_else(|| program.body.first())
                .map(GetSpan::span)
        })
        // ESLint puts the whole file in `Program`
        .unwrap_or_else(|| Span::new(0, source_length))
}

/// Whether `import` has a specifier `name`, as in `import { name as local }`. The interaction
/// rules call it to see whether `expect` comes from Storybook.
pub fn imports_name(import: &ImportDeclaration<'_>, name: &str) -> bool {
    import.specifiers.iter().flatten().any(|specifier| {
        matches!(specifier, ImportDeclarationSpecifier::ImportSpecifier(specifier)
            if is_identifier_name(&specifier.imported, name))
    })
}

/// Whether a module export name is the identifier `name`. A quoted name never is.
pub fn is_identifier_name(export_name: &ModuleExportName<'_>, name: &str) -> bool {
    !matches!(export_name, ModuleExportName::StringLiteral(_)) && export_name.name() == name
}
