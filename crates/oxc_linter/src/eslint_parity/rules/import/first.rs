use std::borrow::Cow;

use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::ast::{Declaration, Expression, ImportDeclaration, Statement, TSModuleReference};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};

use crate::eslint_parity::utils::js_text::js_text;
use crate::{
    context::LintContext,
    eslint_parity::utils::{
        import::{Original, is_space, trim},
        import_comments::trailing_comments,
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct First(FirstRule);

/// The body of the rule. `rules/import_x/first.rs` runs it too.
#[derive(Debug, Default, Clone)]
pub struct FirstRule(Order);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Order {
    /// Also require imports of packages to stand in front of `./a`.
    AbsoluteFirst,
    #[default]
    DisableAbsoluteFirst,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires all imports to stand at the top of a file.
    ///
    /// ### Why is this bad?
    ///
    /// Imports run before all other code, wherever they stand. An import further down looks as if
    /// the code above it ran first.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// run();
    /// import a from "a";
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// import a from "a";
    /// run();
    /// ```
    First,
    import,
    style,
    tokens,
    fix,
    config = Order,
    alias = "imports-first",
    version = "1.100.0",
    short_description = "Require imports at the top of a file.",
);

impl Rule for First {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        FirstRule::new(value).map(Self)
    }

    fn run_once(&self, ctx: &LintContext) {
        self.0.run(ctx, Original::Import);
    }
}

/// An import below other code.
#[derive(Clone, Copy)]
struct Late {
    span: Span,
    /// From the end of the statement before it.
    range: Span,
}

/// What the original finds out about the statements of a file.
struct Imports {
    late: Vec<Late>,
    /// Index of the last late import that can move to the top.
    last_movable: usize,
    last_at_top: Option<Span>,
    last_directive: Option<Span>,
}

impl FirstRule {
    /// # Errors
    /// Returns an error for options of the wrong type.
    pub fn new(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Order>>(value)
            .map(|config| Self(config.into_inner()))
    }

    pub fn run(&self, ctx: &LintContext, original: Original) {
        let imports = self.read(ctx, original);
        if imports.late.is_empty() {
            return;
        }
        let movable = &imports.late[..=imports.last_movable];
        let can_move = original == Original::Import || !has_comments(&imports, movable, ctx);
        let source_code = ctx.source_code();
        for (index, late) in imports.late.iter().enumerate() {
            let diagnostic = OxcDiagnostic::warn("Import in body of module; reorder to top.")
                .with_label(late.span);
            if !can_move || index > imports.last_movable {
                ctx.diagnostic(diagnostic);
            } else if index < imports.last_movable {
                // The last report moves them all. This empty fix marks the others as fixable.
                ctx.diagnostic_with_fix(diagnostic, |fixer| {
                    fixer.insert_text_after_range(late.span, "")
                });
            } else {
                let last_end = movable.last().map_or(0, |last| last.range.end);
                let range = Span::new(source_code.line_starts()[0], last_end);
                let text = move_to_top(&imports, movable, range, ctx, original);
                ctx.diagnostic_with_fix(diagnostic, |fixer| fixer.replace(range, text));
            }
        }
    }

    fn read(&self, ctx: &LintContext, original: Original) -> Imports {
        let program = ctx.nodes().program();
        let mut imports = Imports {
            late: vec![],
            last_movable: 0,
            last_at_top: None,
            last_directive: program.directives.last().map(|directive| directive.span),
        };
        let mut has_other_code = false;
        let mut has_relative = false;
        let mut is_after_directives = false;
        let mut can_move = true;
        let mut before = imports.last_directive.map_or(0, |span| span.end);
        for statement in &program.body {
            let range = Span::new(before, statement.span().end);
            before = range.end;
            // `("use strict")` is no directive, but the original takes it for one
            if !is_after_directives && is_text(statement) {
                imports.last_directive = Some(statement.span());
                continue;
            }
            is_after_directives = true;
            let (node, source, place) = match statement {
                Statement::ImportDeclaration(import) => import_parts(import),
                Statement::TSImportEqualsDeclaration(import) => match &import.module_reference {
                    TSModuleReference::ExternalModuleReference(reference) => (
                        import.node_id(),
                        Some(js_text(reference.expression.value)),
                        reference.span,
                    ),
                    // `import a = b.c`
                    _ if original == Original::ImportX => continue,
                    reference => (import.node_id(), None, reference.span()),
                },
                _ => {
                    has_other_code = true;
                    continue;
                }
            };
            if self.0 == Order::AbsoluteFirst {
                if source.is_some_and(|source| source.starts_with('.')) {
                    has_relative = true;
                } else if has_relative {
                    ctx.diagnostic(
                        OxcDiagnostic::warn(
                            "Absolute imports should come before relative imports.",
                        )
                        .with_label(place),
                    );
                }
            }
            if !has_other_code {
                imports.last_at_top = Some(statement.span());
                continue;
            }
            // Code in front of the import may use it, and may change what the import does
            can_move &= !is_used_before(node, statement.span().end, ctx);
            if can_move {
                imports.last_movable = imports.late.len();
            }
            imports.late.push(Late { span: statement.span(), range });
        }
        imports
    }
}

fn import_parts<'n>(import: &'n ImportDeclaration<'_>) -> (NodeId, Option<Cow<'n, str>>, Span) {
    (import.node_id(), Some(js_text(import.source.value)), import.source.span)
}

/// Whether the statement is only a text, as in `"use strict"`.
fn is_text(statement: &Statement) -> bool {
    matches!(statement, Statement::ExpressionStatement(statement)
        if matches!(statement.expression.without_parentheses(), Expression::StringLiteral(_)))
}

fn is_used_before(import: NodeId, end: u32, ctx: &LintContext) -> bool {
    let manager = ctx.scope_manager();
    manager
        .declared_variables(import)
        .iter()
        .flat_map(|variable| &manager.variables[*variable].references)
        .any(|reference| manager.references[*reference].identifier.span.start < end)
}

/// Whether a comment touches one of the statements, which would not move with it.
fn has_comments(imports: &Imports, movable: &[Late], ctx: &LintContext) -> bool {
    let source_code = ctx.source_code();
    let has_trailing = |span: Span| !trailing_comments(&source_code, span).is_empty();
    imports.last_at_top.or(imports.last_directive).is_some_and(has_trailing)
        || movable.iter().any(|late| {
            !source_code.comments_before(late.span.start).is_empty() || has_trailing(late.span)
        })
}

/// Text of the file from its start to the last import that moves.
fn move_to_top(
    imports: &Imports,
    movable: &[Late],
    range: Span,
    ctx: &LintContext,
    original: Original,
) -> String {
    let source_code = ctx.source_code();
    let (at, moved) = match original {
        Original::Import => moved_by_import(imports, movable, ctx),
        Original::ImportX => moved_by_import_x(imports, movable, ctx),
    };
    let mut text = source_code.text_of(Span::new(range.start, at)).to_string();
    text.push_str(&moved);
    let mut end = at;
    for late in movable {
        text.push_str(source_code.text_of(Span::new(end, late.range.start.max(end))));
        end = late.range.end;
    }
    text
}

fn moved_by_import(imports: &Imports, movable: &[Late], ctx: &LintContext) -> (u32, String) {
    let source_code = ctx.source_code();
    let mut moved = String::new();
    for late in movable {
        let text = source_code.text_of(late.range);
        if !text.starts_with(is_space) {
            moved.push('\n');
        }
        moved.push_str(text);
    }
    if let Some(last) = imports.last_at_top {
        return (last.end, moved);
    }
    // In front of all other code, the space goes to the end
    let moved = format!("{}{}", trim(&moved), leading_space(&moved));
    let program = ctx.nodes().program();
    let first = program.directives.first().map(|directive| directive.span.start);
    (first.or_else(|| program.body.first().map(|it| it.span().start)).unwrap_or(0), moved)
}

fn moved_by_import_x(imports: &Imports, movable: &[Late], ctx: &LintContext) -> (u32, String) {
    let source_code = ctx.source_code();
    let target = imports.last_at_top.or(imports.last_directive);
    let mut moved = String::new();
    for late in movable {
        let text = source_code.text_of(late.range);
        let previous = match target {
            _ if !moved.is_empty() => moved.as_str(),
            Some(target) => source_code.text_of(target),
            None => ";",
        };
        // Without a semicolon in front, the import needs a line of its own
        let has_line = leading_space(text).contains('\n');
        if has_line || (text.starts_with(is_space) && previous.ends_with(';')) {
            moved.push_str(text);
        } else {
            moved.push('\n');
            moved.push_str(text.trim_start_matches(is_space));
        }
    }
    let Some(target) = target else {
        let space = leading_space(&moved);
        let mut text = trim(&moved).to_string();
        text.push_str(if space.contains('\n') || text.ends_with(';') { space } else { "\n" });
        return (start_of_code(ctx), text);
    };
    let is_after_directive = imports.last_at_top.is_none();
    if is_after_directive {
        moved = format!("\n{}", moved.trim_start_matches(is_space));
    }
    let rest = &source_code.text()[target.end as usize..];
    let line = rest.split('\n').next().unwrap_or_default();
    let ends_line = line.chars().all(is_space);
    if (is_after_directive || !moved.ends_with(';')) && !ends_line {
        moved.push('\n');
    }
    (target.end, moved)
}

fn leading_space(text: &str) -> &str {
    &text[..text.len() - text.trim_start_matches(is_space).len()]
}

/// Where the first statement starts, or the first decorator in front of its `export`.
fn start_of_code(ctx: &LintContext) -> u32 {
    let Some(first) = ctx.nodes().program().body.first() else { return 0 };
    let class = match first {
        Statement::ExportDeclaration(export) => match &export.declaration {
            Declaration::ClassDeclaration(class) => Some(class),
            _ => None,
        },
        Statement::ExportDefaultDeclaration(export) => match &export.declaration {
            oxc_ast::ast::ExportDefaultDeclarationKind::ClassDeclaration(class) => Some(class),
            _ => None,
        },
        _ => None,
    };
    let start = first.span().start;
    class
        .and_then(|class| class.decorators.first())
        .map_or(start, |decorator| decorator.span.start.min(start))
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<First>();
}
