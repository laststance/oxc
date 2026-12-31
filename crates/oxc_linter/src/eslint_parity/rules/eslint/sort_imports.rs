use std::cmp::Ordering;

use schemars::JsonSchema;
use serde::Deserialize;

use cow_utils::CowUtils;
use oxc_ast::{AstKind, ast::*};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{
    context::LintContext,
    eslint_parity::utils::array_sort::sort_like_v8,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct SortImports(Box<Config>);

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Config {
    /// Compare names without their case.
    ignore_case: bool,
    /// The order of the four kinds of `import`.
    member_syntax_sort_order: [Syntax; 4],
    /// Leave the order of the declarations alone.
    ignore_declaration_sort: bool,
    /// Leave the order of the names inside `{}` alone.
    ignore_member_sort: bool,
    /// A blank line starts a new group.
    allow_separated_groups: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Syntax {
    /// `import 'module'`
    None,
    /// `import * as name from 'module'`
    All,
    /// `import { a, b } from 'module'`
    Multiple,
    /// `import a from 'module'`
    Single,
}

impl Syntax {
    fn name(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::All => "all",
            Self::Multiple => "multiple",
            Self::Single => "single",
        }
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            ignore_case: false,
            member_syntax_sort_order: [Syntax::None, Syntax::All, Syntax::Multiple, Syntax::Single],
            ignore_declaration_sort: false,
            ignore_member_sort: false,
            allow_separated_groups: false,
        }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires `import` declarations, and the names inside their braces, to be sorted.
    ///
    /// ### Why is this bad?
    ///
    /// A sorted list takes less time to search, and two people who add to it conflict less.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// import { c, b } from 'x';
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// import { b, c } from 'x';
    /// ```
    SortImports,
    eslint,
    style,
    tokens,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Enforce sorted `import` declarations within modules.",
);

fn syntax_of(declaration: &ImportDeclaration) -> Syntax {
    match declaration.specifiers.as_ref().map(|specifiers| specifiers.as_slice()) {
        None | Some([]) => Syntax::None,
        Some([ImportDeclarationSpecifier::ImportNamespaceSpecifier(_), ..]) => Syntax::All,
        Some([_]) => Syntax::Single,
        Some(_) => Syntax::Multiple,
    }
}

impl SortImports {
    /// The UTF-16 units that a local name is compared by.
    fn sortable(&self, name: &str) -> Vec<u16> {
        if self.0.ignore_case {
            name.cow_to_lowercase().encode_utf16().collect()
        } else {
            name.encode_utf16().collect()
        }
    }

    /// Reports a declaration that should come before the one above it.
    fn check_order<'a>(
        &self,
        previous: &ImportDeclaration<'a>,
        current: &ImportDeclaration<'a>,
        ctx: &LintContext<'a>,
    ) {
        let rank =
            |syntax| self.0.member_syntax_sort_order.iter().position(|other| *other == syntax);
        let (syntax, previous_syntax) = (syntax_of(current), syntax_of(previous));
        match rank(syntax).cmp(&rank(previous_syntax)) {
            Ordering::Less => {
                ctx.diagnostic(
                    OxcDiagnostic::warn(format!(
                        "Expected '{}' syntax before '{}' syntax.",
                        syntax.name(),
                        previous_syntax.name()
                    ))
                    .with_label(current.span),
                );
                return;
            }
            Ordering::Greater => return,
            Ordering::Equal => {}
        }
        let first_name = |declaration: &ImportDeclaration<'a>| {
            let first = declaration.specifiers.as_ref()?.first()?;
            Some(self.sortable(&first.local().name))
        };
        if let (Some(previous_name), Some(name)) = (first_name(previous), first_name(current))
            && name < previous_name
        {
            ctx.diagnostic(
                OxcDiagnostic::warn("Imports should be sorted alphabetically.")
                    .with_label(current.span),
            );
        }
    }

    /// Reports the first name inside `{}` that should come before its neighbor.
    fn check_members<'a>(&self, declaration: &ImportDeclaration<'a>, ctx: &LintContext<'a>) {
        let specifiers = declaration
            .specifiers
            .iter()
            .flatten()
            .filter_map(|specifier| match specifier {
                ImportDeclarationSpecifier::ImportSpecifier(specifier) => Some(specifier),
                _ => None,
            })
            .collect::<Vec<_>>();
        if specifiers.len() < 2 {
            return;
        }
        let names = specifiers
            .iter()
            .map(|specifier| self.sortable(&specifier.local.name))
            .collect::<Vec<_>>();
        let Some(index) = (1..names.len()).find(|index| names[index - 1] > names[*index]) else {
            return;
        };
        let diagnostic = OxcDiagnostic::warn(format!(
            "Member '{}' of the import declaration should be sorted alphabetically.",
            specifiers[index].local.name
        ))
        .with_label(specifiers[index].span);
        let source_code = ctx.source_code();
        // Comments would lose their names
        let has_comments = specifiers.iter().any(|specifier| {
            let span = specifier.span();
            !source_code.comments_before(span.start).is_empty()
                || !source_code.comments_after(span.end).is_empty()
        });
        if has_comments {
            ctx.diagnostic(diagnostic);
            return;
        }
        ctx.diagnostic_with_fix(diagnostic, |fixer| {
            let mut order = (0..specifiers.len()).collect::<Vec<_>>();
            // `aName > bName ? 1 : -1`
            sort_like_v8(&mut order, |a, b| names[*a] <= names[*b]);
            let mut text = String::new();
            for (place, from) in order.into_iter().enumerate() {
                text.push_str(ctx.source_range(specifiers[from].span));
                if let Some(next) = specifiers.get(place + 1) {
                    let between = Span::new(specifiers[place].span.end, next.span.start);
                    text.push_str(ctx.source_range(between));
                }
            }
            let all =
                Span::new(specifiers[0].span.start, specifiers[specifiers.len() - 1].span.end);
            fixer.replace(all, text)
        });
    }
}

impl Rule for SortImports {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn run_once(&self, ctx: &LintContext) {
        let mut previous: Option<&ImportDeclaration> = None;
        for node in ctx.nodes() {
            let AstKind::ImportDeclaration(declaration) = node.kind() else { continue };
            if !self.0.ignore_declaration_sort {
                if let Some(above) = previous {
                    // A blank line, or a line with anything else, ends a group
                    let is_apart = self.0.allow_separated_groups && {
                        let source_code = ctx.source_code();
                        source_code.line_of(declaration.span.start)
                            > source_code.line_of(above.span.end) + 1
                    };
                    if !is_apart {
                        self.check_order(above, declaration, ctx);
                    }
                }
                previous = Some(declaration);
            }
            if !self.0.ignore_member_sort {
                self.check_members(declaration, ctx);
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<SortImports>();
}
