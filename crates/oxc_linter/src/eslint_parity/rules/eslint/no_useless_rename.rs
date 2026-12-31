use std::borrow::Cow;

use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{
        AssignmentTarget, AssignmentTargetMaybeDefault, AssignmentTargetProperty, BindingPattern,
        ModuleExportName, PropertyKey,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        eslint_tokens::is_parenthesised, identifier_names::key_span, js_text::js_text,
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct NoUselessRename(Config);

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct Config {
    /// Whether to leave destructuring alone.
    ignore_destructuring: bool,
    /// Whether to leave `import` alone.
    ignore_import: bool,
    /// Whether to leave `export` alone.
    ignore_export: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `import`, `export` and destructuring that rename something to the name it has.
    ///
    /// ### Why is this bad?
    ///
    /// `{ a as a }` and `{ a: a }` say the same as `{ a }`.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// import { read as read } from "node:fs";
    /// const { name: name } = user;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// import { read as readFile } from "node:fs";
    /// const { name } = user;
    /// ```
    NoUselessRename,
    eslint,
    correctness,
    tokens,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description =
        "Disallow renaming import, export, and destructured assignments to the same name.",
);

/// One renamed thing.
struct Renaming {
    span: Span,
    /// The old name.
    initial: Span,
    /// What stays after the fix.
    replacement: Span,
    /// The new name if it has a default value, because it cannot keep parentheses then.
    name_before_default: Option<Span>,
}

fn report(kind: &str, name: &str, renaming: &Renaming, ctx: &LintContext) {
    let diagnostic = OxcDiagnostic::warn(format!("{kind} {name} unnecessarily renamed."))
        .with_label(renaming.span);
    let source_code = ctx.source_code();
    let loses_a_comment = source_code.comments_in(renaming.span).len()
        > source_code.comments_in(renaming.replacement).len();
    if loses_a_comment
        || renaming.name_before_default.is_some_and(|name| is_parenthesised(&source_code, name))
    {
        ctx.diagnostic(diagnostic);
        return;
    }
    ctx.diagnostic_with_fix(diagnostic, |fixer| {
        fixer.replace(
            Span::new(renaming.initial.start, renaming.span.end),
            ctx.source_range(renaming.replacement).to_string(),
        )
    });
}

/// Name of a key that has no brackets around it.
fn key_name<'a>(key: &PropertyKey<'a>) -> Option<Cow<'a, str>> {
    match key {
        PropertyKey::StaticIdentifier(id) => Some(Cow::Borrowed(id.name.as_str())),
        PropertyKey::StaticStringLiteral(literal) => Some(js_text(literal.value)),
        _ => None,
    }
}

fn check_property(
    span: Span,
    key: &PropertyKey,
    (name, name_span): (&str, Span),
    value: Span,
    ctx: &LintContext,
) {
    if key_name(key).is_some_and(|key| key == name) {
        let renaming = Renaming {
            span,
            initial: key_span(key),
            replacement: value,
            name_before_default: (value != name_span).then_some(name_span),
        };
        report("Destructuring assignment", name, &renaming, ctx);
    }
}

fn module_name<'a>(name: &ModuleExportName<'a>) -> Cow<'a, str> {
    match name {
        ModuleExportName::IdentifierName(id) => Cow::Borrowed(id.name.as_str()),
        ModuleExportName::IdentifierReference(id) => Cow::Borrowed(id.name.as_str()),
        ModuleExportName::StringLiteral(literal) => js_text(literal.value),
    }
}

impl Rule for NoUselessRename {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(config.into_inner()))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            AstKind::ObjectPattern(pattern) if !self.0.ignore_destructuring => {
                for property in pattern.properties.iter().filter(|property| !property.shorthand) {
                    let id = match &property.value {
                        BindingPattern::BindingIdentifier(id) => id,
                        BindingPattern::AssignmentPattern(value) => match &value.left {
                            BindingPattern::BindingIdentifier(id) => id,
                            _ => continue,
                        },
                        _ => continue,
                    };
                    check_property(
                        property.span,
                        &property.key,
                        (&id.name, id.span),
                        property.value.span(),
                        ctx,
                    );
                }
            }
            AstKind::ObjectAssignmentTarget(pattern) if !self.0.ignore_destructuring => {
                for property in &pattern.properties {
                    let AssignmentTargetProperty::AssignmentTargetPropertyProperty(property) =
                        property
                    else {
                        continue;
                    };
                    let target = match &property.binding {
                        AssignmentTargetMaybeDefault::AssignmentTargetWithDefault(target) => {
                            Some(&target.binding)
                        }
                        binding => binding.as_assignment_target(),
                    };
                    let Some(AssignmentTarget::AssignmentTargetIdentifier(id)) = target else {
                        continue;
                    };
                    check_property(
                        property.span,
                        &property.name,
                        (&id.name, id.span),
                        property.binding.span(),
                        ctx,
                    );
                }
            }
            AstKind::ImportSpecifier(specifier) if !self.0.ignore_import => {
                let imported = specifier.imported.span();
                let local = &specifier.local;
                if imported.start != local.span.start
                    && module_name(&specifier.imported) == local.name.as_str()
                {
                    let renaming = Renaming {
                        span: specifier.span,
                        initial: imported,
                        replacement: local.span,
                        name_before_default: None,
                    };
                    report("Import", &local.name, &renaming, ctx);
                }
            }
            AstKind::ExportSpecifier(specifier) if !self.0.ignore_export => {
                let (local, exported) = (specifier.local.span(), specifier.exported.span());
                let name = module_name(&specifier.local);
                if local.start != exported.start && name == module_name(&specifier.exported) {
                    let renaming = Renaming {
                        span: specifier.span,
                        initial: local,
                        replacement: local,
                        name_before_default: None,
                    };
                    report("Export", &name, &renaming, ctx);
                }
            }
            _ => {}
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUselessRename>();
}
