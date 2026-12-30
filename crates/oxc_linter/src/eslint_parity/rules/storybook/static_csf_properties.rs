use rustc_hash::FxHashMap;

use oxc_ast::{
    AstKind,
    ast::{
        AssignmentExpression, BindingPattern, CallExpression, Declaration, ExportSpecifier,
        Expression, MemberExpression, ModuleExportName, ObjectExpression, ObjectPropertyKind,
        PropertyKey,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Kind;
use oxc_span::{GetSpan, Span};
use oxc_syntax::number::ToJsString;

use crate::{
    context::LintContext,
    eslint_parity::utils::storybook::{
        FactoryMeta, NonStoryExports, Property, factory_meta, factory_story_call, meta_object,
        top_level_init, unwrap_csf_wrappers, unwrap_expression,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct StaticCsfProperties;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires the properties that Storybook reads without running the file to be written
    /// out: `title`, `id`, `tags`, `includeStories` and `excludeStories`.
    ///
    /// ### Why is this bad?
    ///
    /// Storybook indexes story files by reading their source. A computed value breaks that.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// export default { title: `${prefix}/Button` };
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// export default { title: 'Components/Button' };
    /// ```
    StaticCsfProperties,
    storybook,
    correctness,
    tokens,
    suggestion,
    version = "1.100.0",
    short_description = "Require CSF properties to be statically analyzable.",
);

/// A property that Storybook reads from the source.
#[derive(Clone, Copy)]
enum Check {
    Title,
    Id,
    Tags,
    StoryFilter,
}

impl Check {
    /// The properties checked in meta. Stories only have `tags` checked.
    fn of_meta(name: &str) -> Option<Self> {
        match name {
            "title" => Some(Self::Title),
            "id" => Some(Self::Id),
            "tags" => Some(Self::Tags),
            "includeStories" | "excludeStories" => Some(Self::StoryFilter),
            _ => None,
        }
    }

    fn of_story(name: &str) -> Option<Self> {
        (name == "tags").then_some(Self::Tags)
    }

    fn expected(self) -> &'static str {
        match self {
            Self::Title => "a string literal (or a top-level `const` in this file holding one)",
            Self::Id => "a string literal",
            Self::Tags => {
                "an inline array of string literals (or a top-level `const` in this file holding one)"
            }
            Self::StoryFilter => {
                "a string literal, regular expression literal, or inline array of string literals"
            }
        }
    }

    /// Whether Storybook can read `value`. `None` is a method.
    fn is_valid<'a>(self, value: Option<&Expression<'a>>, ctx: &LintContext<'a>) -> bool {
        let Some(mut value) = value.map(Expression::without_parentheses) else { return false };
        // `title` and `tags` may name a top-level variable
        if matches!(self, Self::Title | Self::Tags)
            && let Expression::Identifier(identifier) = value
            && let Some(init) = top_level_init(&identifier.name, ctx.nodes().program())
        {
            value = init.without_parentheses();
        }
        let is_string =
            |value: &Expression<'_>| matches!(value.without_parentheses(), Expression::StringLiteral(_));
        let is_string_array = |value: &Expression<'_>| {
            matches!(value, Expression::ArrayExpression(array)
                if array.elements.iter().all(|element| element.as_expression().is_some_and(is_string)))
        };
        match self {
            Self::Title => {
                is_string(value)
                    || matches!(value, Expression::TSSatisfiesExpression(wrapper)
                        if is_string(&wrapper.expression))
            }
            Self::Id => is_string(value),
            Self::Tags => is_string_array(value),
            Self::StoryFilter => {
                is_string(value)
                    || matches!(value, Expression::RegExpLiteral(_))
                    || is_string_array(value)
            }
        }
    }
}

/// A story object found while reading the file, checked at the end.
struct Story<'a> {
    name: &'a str,
    object: &'a ObjectExpression<'a>,
    of_factory: bool,
}

/// `Story.tags = …`.
struct TagsAssignment<'a> {
    name: &'a str,
    value: &'a Expression<'a>,
    span: Span,
    /// Whether the export came before the assignment.
    declared: bool,
}

#[derive(Default)]
struct File<'a> {
    meta: Option<&'a ObjectExpression<'a>>,
    is_factory: bool,
    stories: Vec<Story<'a>>,
    /// Exports seen so far, and whether each is a factory story.
    exported: FxHashMap<&'a str, bool>,
    tags: Vec<TagsAssignment<'a>>,
}

impl<'a> File<'a> {
    fn add_story(&mut self, name: &'a str, init: &'a Expression<'a>) {
        let mut story = Some(unwrap_csf_wrappers(init));
        let call = story.and_then(factory_story_call);
        if let Some(call) = call {
            story = call.arguments.first().and_then(|argument| argument.as_expression());
        }
        if let Some(Expression::ObjectExpression(object)) =
            story.map(Expression::without_parentheses)
        {
            self.stories.push(Story { name, object, of_factory: call.is_some() });
        }
    }

    fn add_call(
        &mut self,
        call: &'a CallExpression<'a>,
        meta: FactoryMeta<'a>,
        ctx: &LintContext<'a>,
    ) {
        match meta {
            FactoryMeta::InvalidPreviewImport => ctx.diagnostic(
                OxcDiagnostic::warn("The `preview` factory must be imported from your `.storybook/preview` file; Storybook cannot index this file otherwise.")
                    .with_label(call.span),
            ),
            FactoryMeta::Meta(object) => {
                self.is_factory = true;
                if let Some(object) = object {
                    self.meta = Some(object);
                    check_object(object, Check::of_meta, ctx);
                } else {
                    let span = call.arguments.first().map_or(call.span, |argument| {
                        argument.as_expression().map_or_else(
                            || argument.span(),
                            |argument| argument.without_parentheses().span(),
                        )
                    });
                    ctx.diagnostic(
                        OxcDiagnostic::warn("`.meta()` must be given an inline object literal (or a `const` in this file holding one); otherwise Storybook indexes this file as if the meta were empty.")
                            .with_label(span),
                    );
                }
            }
        }
    }

    /// `export { a, b as default }`.
    fn add_specifiers(&mut self, specifiers: &'a [ExportSpecifier<'a>], ctx: &LintContext<'a>) {
        for specifier in specifiers {
            if specifier.export_kind.is_type() {
                continue;
            }
            let local = match &specifier.local {
                ModuleExportName::IdentifierName(identifier) => identifier.name.as_str(),
                ModuleExportName::IdentifierReference(identifier) => identifier.name.as_str(),
                ModuleExportName::StringLiteral(_) => continue,
            };
            let name = match &specifier.exported {
                ModuleExportName::IdentifierName(identifier) => identifier.name.as_str(),
                ModuleExportName::IdentifierReference(identifier) => identifier.name.as_str(),
                ModuleExportName::StringLiteral(literal) => {
                    literal.value.as_str().unwrap_or_default()
                }
            };
            let Some(init) = top_level_init(local, ctx.nodes().program()) else { continue };
            if name == "default" {
                if let Expression::ObjectExpression(object) = unwrap_csf_wrappers(init) {
                    self.meta = Some(object);
                    check_object(object, Check::of_meta, ctx);
                }
            } else {
                self.add_story(name, unwrap_expression(init));
            }
        }
    }

    fn add_assignment(&mut self, assignment: &'a AssignmentExpression<'a>) {
        let Some(member) = assignment
            .left
            .as_simple_assignment_target()
            .and_then(|left| left.as_member_expression())
        else {
            return;
        };
        // `Story[tags]` counts too
        let property = match member {
            MemberExpression::StaticMemberExpression(member) => member.property.name.as_str(),
            MemberExpression::ComputedMemberExpression(member) => {
                match member.expression.without_parentheses() {
                    Expression::Identifier(property) => property.name.as_str(),
                    _ => return,
                }
            }
            MemberExpression::PrivateFieldExpression(_) => return,
        };
        let Expression::Identifier(object) = member.object().without_parentheses() else { return };
        if property == "tags" {
            let name = object.name.as_str();
            self.tags.push(TagsAssignment {
                name,
                value: &assignment.right,
                span: assignment.span,
                declared: self.exported.contains_key(name),
            });
        }
    }

    /// Checks the stories, once the filters of meta are known.
    fn check_stories(&self, ctx: &LintContext<'a>) {
        if self.meta.is_none() && !self.is_factory {
            return;
        }
        let filters = self.meta.map(NonStoryExports::from_meta).unwrap_or_default();
        let is_story =
            |name: &str| name != "__namedExportsOrder" && filters.is_story(name);
        for story in &self.stories {
            if is_story(story.name) && self.is_factory == story.of_factory {
                check_object(story.object, Check::of_story, ctx);
            }
        }
        for tags in &self.tags {
            if tags.declared
                && is_story(tags.name)
                && self.exported.get(tags.name) == Some(&self.is_factory)
                && !Check::Tags.is_valid(Some(tags.value), ctx)
            {
                ctx.diagnostic(dynamic_property("tags", Check::Tags).with_label(tags.span));
            }
        }
    }
}

impl Rule for StaticCsfProperties {
    fn run_once<'a>(&self, ctx: &LintContext<'a>) {
        let mut file = File::default();
        for node in ctx.nodes() {
            match node.kind() {
                AstKind::ExportDefaultDeclaration(export) => {
                    if let Some(meta) = meta_object(export, node.scope_id(), ctx) {
                        file.meta = Some(meta);
                        check_object(meta, Check::of_meta, ctx);
                    }
                }
                AstKind::CallExpression(call) => {
                    if let Some(meta) = factory_meta(call, node.scope_id(), ctx) {
                        file.add_call(call, meta, ctx);
                    }
                }
                AstKind::ExportDeclaration(export) => match &export.declaration {
                    Declaration::VariableDeclaration(declaration) => {
                        for declarator in &declaration.declarations {
                            if let BindingPattern::BindingIdentifier(id) = &declarator.id
                                && let Some(init) = &declarator.init
                            {
                                let name = id.name.as_str();
                                let of_factory =
                                    factory_story_call(unwrap_csf_wrappers(init)).is_some();
                                file.exported.insert(name, of_factory);
                                file.add_story(name, init);
                            }
                        }
                    }
                    Declaration::FunctionDeclaration(function) if function.body.is_some() => {
                        if let Some(id) = &function.id {
                            file.exported.insert(id.name.as_str(), false);
                        }
                    }
                    _ => {}
                },
                AstKind::ExportNamedDeclaration(export) => {
                    file.add_specifiers(&export.specifiers, ctx);
                }
                AstKind::ExportFromDeclaration(export) => {
                    file.add_specifiers(&export.specifiers, ctx);
                }
                // Only a statement right in the file
                AstKind::ExpressionStatement(statement)
                    if matches!(ctx.nodes().parent_kind(node.id()), AstKind::Program(_)) =>
                {
                    if let Expression::AssignmentExpression(assignment) =
                        statement.expression.without_parentheses()
                    {
                        file.add_assignment(assignment);
                    }
                }
                _ => {}
            }
        }
        file.check_stories(ctx);
    }
}

fn dynamic_property(name: &str, check: Check) -> OxcDiagnostic {
    OxcDiagnostic::warn(format!(
        "Storybook indexes stories without running them, so `{name}` must be {}. A dynamic value breaks indexing for this file.",
        check.expected()
    ))
}

/// The name of a key, when the source of the key shows it. `staticKey`.
fn static_key(key: &PropertyKey<'_>) -> Option<String> {
    let Some(expression) = key.as_expression() else {
        return match key {
            PropertyKey::StaticIdentifier(identifier) => Some(identifier.name.to_string()),
            PropertyKey::StaticStringLiteral(literal) => {
                Some(literal.value.display().to_string())
            }
            PropertyKey::StaticNumericLiteral(literal) => Some(literal.value.to_js_string()),
            _ => None,
        };
    };
    match expression.without_parentheses() {
        Expression::StringLiteral(literal) => Some(literal.value.display().to_string()),
        Expression::NumericLiteral(literal) => Some(literal.value.to_js_string()),
        Expression::TemplateLiteral(template) => {
            template.single_quasi().map(|quasi| quasi.display().to_string())
        }
        _ => None,
    }
}

/// Reports the checked properties of `object` that Storybook cannot read, and those that a
/// later spread can replace.
fn check_object<'a>(
    object: &'a ObjectExpression<'a>,
    check_of: fn(&str) -> Option<Check>,
    ctx: &LintContext<'a>,
) {
    let last_spread = object
        .properties
        .iter()
        .enumerate()
        .rev()
        .find(|(_, property)| matches!(property, ObjectPropertyKind::SpreadProperty(_)));
    for (index, kind) in object.properties.iter().enumerate() {
        let Some(property) = Property::from_kind(kind) else { continue };
        let Some(name) = static_key(property.key) else { continue };
        let Some(check) = check_of(&name) else { continue };
        if !check.is_valid(property.value, ctx) {
            ctx.diagnostic(dynamic_property(&name, check).with_label(property.span));
            continue;
        }
        let Some((spread_index, spread)) = last_spread else { continue };
        if index >= spread_index {
            continue;
        }
        let diagnostic = OxcDiagnostic::warn(format!(
            "Storybook reads `{name}` statically, but a later spread can override it at runtime. Move it after the spread so the index matches what renders."
        ))
        .with_label(property.span);
        ctx.diagnostic_with_suggestion(diagnostic, |fixer| {
            let end = ctx
                .source_code()
                .token_after(property.span.end)
                .filter(|token| token.kind() == Kind::Comma)
                .map_or(property.span.end, |token| token.end());
            let mut fix = fixer.new_fix_with_capacity(2);
            fix.push(fixer.delete_range(Span::new(property.span.start, end)));
            fix.push(fixer.insert_text_after(
                &spread.span(),
                format!(", {}", ctx.source_range(property.span)),
            ));
            fix.with_message(format!("Move `{name}` after the spread"))
        });
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<StaticCsfProperties>();
}
