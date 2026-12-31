use rustc_hash::FxHashMap;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{
        Expression, Statement, VariableDeclaration, VariableDeclarationKind, VariableDeclarator,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::{Kind, Token};
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::estree_nodes::{identifier_name, parent},
    fixer::RuleFix,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct OneVar(Box<Config>);

/// One word for all declarations, or a word for each kind of them.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum Config {
    All(Mode),
    Each(Modes),
}

impl Default for Config {
    fn default() -> Self {
        Self::All(Mode::Always)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// One declaration for each scope.
    Always,
    /// One variable for each declaration.
    Never,
    /// One declaration for variables that are declared next to each other.
    Consecutive,
}

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Modes {
    /// Keep `require` calls apart from other declarations.
    separate_requires: bool,
    var: Option<Mode>,
    r#let: Option<Mode>,
    r#const: Option<Mode>,
    using: Option<Mode>,
    await_using: Option<Mode>,
    /// For declarations with a value, of every kind.
    initialized: Option<Mode>,
    /// For declarations without a value, of every kind.
    uninitialized: Option<Mode>,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires one declaration for all variables of a scope, or one for each variable.
    ///
    /// ### Why is this bad?
    ///
    /// Mixed styles make it harder to see which variables a scope has.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule with the default `"always"` option:
    /// ```js
    /// var bar;
    /// var baz;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// var bar, baz;
    /// ```
    OneVar,
    eslint,
    style,
    tokens,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Enforce variables to be declared either together or separately.",
);

/// The modes for one kind of declaration.
#[derive(Clone, Copy)]
struct Wanted {
    initialized: Option<Mode>,
    uninitialized: Option<Mode>,
    separate_requires: bool,
}

/// What the declarations of one kind in one scope have declared so far.
#[derive(Default, Clone, Copy)]
struct Seen {
    initialized: bool,
    uninitialized: bool,
    required: bool,
}

impl Config {
    fn wanted(&self, kind: VariableDeclarationKind) -> Wanted {
        match self {
            Self::All(mode) => Wanted {
                initialized: Some(*mode),
                uninitialized: Some(*mode),
                separate_requires: false,
            },
            Self::Each(modes) => {
                let mode = match kind {
                    VariableDeclarationKind::Var => modes.var,
                    VariableDeclarationKind::Let => modes.r#let,
                    VariableDeclarationKind::Const => modes.r#const,
                    VariableDeclarationKind::Using => modes.using,
                    VariableDeclarationKind::AwaitUsing => modes.await_using,
                };
                Wanted {
                    initialized: modes.initialized.or(mode),
                    uninitialized: modes.uninitialized.or(mode),
                    separate_requires: modes.separate_requires,
                }
            }
        }
    }
}

/// Matches `name = require(…)`.
fn is_require(declarator: &VariableDeclarator) -> bool {
    matches!(
        declarator.init.as_ref().map(Expression::without_parentheses),
        Some(Expression::CallExpression(call)) if identifier_name(&call.callee) == Some("require")
    )
}

/// Matches declarations where only some values are `require` calls.
fn mixes_requires(declarators: &[&VariableDeclarator]) -> bool {
    declarators.iter().any(|declarator| is_require(declarator))
        && !declarators.iter().all(|declarator| is_require(declarator))
}

/// The function for `var`, and else the block, that a declaration counts for.
fn scope_of(node: &AstNode, kind: VariableDeclarationKind, ctx: &LintContext) -> NodeId {
    let is_var = kind == VariableDeclarationKind::Var;
    ctx.nodes()
        .ancestors(node.id())
        .find(|around| match around.kind() {
            AstKind::Program(_)
            | AstKind::Function(_)
            | AstKind::ArrowFunctionExpression(_)
            | AstKind::StaticBlock(_) => true,
            AstKind::BlockStatement(_)
            | AstKind::FunctionBody(_)
            | AstKind::ForStatement(_)
            | AstKind::ForInStatement(_)
            | AstKind::ForOfStatement(_)
            | AstKind::SwitchStatement(_) => !is_var,
            _ => false,
        })
        .map_or_else(|| ctx.nodes().program().node_id(), AstNode::id)
}

/// The statements of the list that a node is in, for nodes whose ESTree `body` is a list.
fn body_of(around: AstKind<'_>) -> &[Statement<'_>] {
    match around {
        AstKind::Program(program) => &program.body,
        AstKind::BlockStatement(block) => &block.body,
        AstKind::FunctionBody(body) => &body.statements,
        AstKind::StaticBlock(block) => &block.body,
        AstKind::TSModuleBlock(block) => &block.body,
        _ => &[],
    }
}

/// The declaration right before this one in the same list of statements.
struct Previous<'c, 'a> {
    declaration: &'c VariableDeclaration<'a>,
}

fn previous_of<'c, 'a>(node: &AstNode<'a>, ctx: &'c LintContext<'a>) -> Option<Previous<'c, 'a>> {
    let body = body_of(ctx.nodes().parent_kind(node.id()));
    let start = node.span().start;
    let index = body.binary_search_by_key(&start, |statement| statement.span().start).ok()?;
    let Statement::VariableDeclaration(declaration) = body.get(index.checked_sub(1)?)? else {
        return None;
    };
    Some(Previous { declaration })
}

/// Turns the `;` before a declaration into a `,` and takes its keywords away.
fn join<'a>(
    node: &AstNode<'a>,
    declaration: &VariableDeclaration,
    ctx: &LintContext<'a>,
) -> Option<RuleFix> {
    let previous = previous_of(node, ctx)?;
    if previous.declaration.kind != declaration.kind
        || previous.declaration.declare != declaration.declare
    {
        return None;
    }
    let source_code = ctx.source_code();
    let keyword = source_code.first_token(declaration.span)?;
    let before = source_code.token_before(keyword.start())?;
    let fixer = crate::fixer::RuleFixer::new(crate::fixer::FixKind::SafeFix, ctx);
    let mut fix = fixer.new_fix_with_capacity(3);
    if source_code.value(before) == ";" {
        fix.push(fixer.replace(before.span(), ","));
    } else {
        fix.push(fixer.insert_text_after_range(before.span(), ","));
    }
    // `await using` and `declare` come with a second keyword
    if (declaration.kind == VariableDeclarationKind::AwaitUsing || declaration.declare)
        && let Some(second) = source_code.token_after(keyword.end())
    {
        fix.push(fixer.delete_range(second.span()));
    }
    fix.push(fixer.delete_range(keyword.span()));
    Some(fix.with_message("Combine the declarations."))
}

/// Ends each declarator with `;` and starts the next one with the keyword.
fn split(node: &AstNode, declaration: &VariableDeclaration, ctx: &LintContext) -> Option<RuleFix> {
    let around = ctx.nodes().parent_node(node.id());
    let is_exported = matches!(around.kind(), AstKind::ExportDeclaration(_));
    let statement = if is_exported { around.id() } else { node.id() };
    // Not in code such as `if (foo) var x, y;`
    if !matches!(
        ctx.nodes().parent_kind(statement),
        AstKind::Program(_)
            | AstKind::BlockStatement(_)
            | AstKind::FunctionBody(_)
            | AstKind::StaticBlock(_)
            | AstKind::SwitchCase(_)
    ) {
        return None;
    }
    let export = if is_exported { "export " } else { "" };
    let declare = if declaration.declare { "declare " } else { "" };
    let kind = declaration.kind.as_str();
    let source_code = ctx.source_code();
    let fixer = crate::fixer::RuleFixer::new(crate::fixer::FixKind::SafeFix, ctx);
    let mut fix = fixer.new_fix_with_capacity(declaration.declarations.len());
    let mut is_empty = true;
    for declarator in &declaration.declarations {
        let Some(comma) = source_code.token_after(declarator.span.end) else { continue };
        if comma.kind() != Kind::Comma {
            continue;
        }
        let Some(next) = source_code.token_or_comment_after(comma.end()) else { continue };
        let is_comment = source_code.token_after(comma.end()).map(Token::start) != Some(next.start);
        let edit = if next.start == comma.end() {
            fixer.replace(comma.span(), format!("; {export}{declare}{kind} "))
        } else if source_code.line_of(next.start) > source_code.line_of(comma.end()) || is_comment {
            // The keyword goes behind the comments
            let Some(token) = source_code.token_after(comma.end()) else { continue };
            let between = ctx.source_range(Span::new(comma.end(), token.start()));
            fixer.replace(
                Span::new(comma.start(), token.start()),
                format!(";{between}{export}{declare}{kind} "),
            )
        } else {
            fixer.replace(comma.span(), format!("; {export}{declare}{kind}"))
        };
        fix.push(edit);
        is_empty = false;
    }
    (!is_empty).then(|| fix.with_message("Split the declaration."))
}

fn report(ctx: &LintContext, span: Span, message: String, fix: Option<RuleFix>) {
    let diagnostic = OxcDiagnostic::warn(message).with_label(span);
    match fix {
        Some(fix) => ctx.diagnostic_with_fix(diagnostic, |_| fix),
        None => ctx.diagnostic(diagnostic),
    }
}

impl OneVar {
    /// Whether this is the only declaration of its scope that the modes allow. If so, notes what it
    /// declares.
    fn is_only_one(wanted: Wanted, declarators: &[&VariableDeclarator], seen: &mut Seen) -> bool {
        let initialized = declarators.iter().filter(|declarator| declarator.init.is_some()).count();
        let has_requires = declarators.iter().any(|declarator| is_require(declarator));
        let is_always_initialized = wanted.initialized == Some(Mode::Always);
        let is_always_uninitialized = wanted.uninitialized == Some(Mode::Always);

        if is_always_uninitialized
            && is_always_initialized
            && (seen.uninitialized || seen.initialized)
            && !has_requires
        {
            return false;
        }
        if declarators.len() > initialized && is_always_uninitialized && seen.uninitialized {
            return false;
        }
        if initialized > 0 && is_always_initialized && seen.initialized && !has_requires {
            return false;
        }
        if seen.required && has_requires {
            return false;
        }
        for declarator in declarators {
            if declarator.init.is_none() {
                seen.uninitialized |= is_always_uninitialized;
            } else if is_always_initialized {
                if wanted.separate_requires && is_require(declarator) {
                    seen.required = true;
                } else {
                    seen.initialized = true;
                }
            }
        }
        true
    }

    fn check<'a>(
        &self,
        node: &AstNode<'a>,
        declaration: &VariableDeclaration<'a>,
        seen: &mut Seen,
        ctx: &LintContext<'a>,
    ) {
        let wanted = self.0.wanted(declaration.kind);
        let kind = declaration.kind.as_str();
        let span = declaration.span;
        let declarators = declaration.declarations.iter().collect::<Vec<_>>();
        let initialized = declarators.iter().filter(|declarator| declarator.init.is_some()).count();
        let uninitialized = declarators.len() - initialized;

        if wanted.initialized == Some(Mode::Always)
            && wanted.separate_requires
            && mixes_requires(&declarators)
        {
            report(ctx, span, "Split requires to be separated into a single block.".into(), None);
        }

        // Declarations next to each other
        if let Some(previous) = previous_of(node, ctx) {
            let previous = previous.declaration;
            let both = declarators.iter().copied().chain(&previous.declarations);
            if previous.kind == declaration.kind
                && previous.declare == declaration.declare
                && !mixes_requires(&both.collect::<Vec<_>>())
            {
                let has_initialized =
                    previous.declarations.iter().any(|declarator| declarator.init.is_some());
                let has_uninitialized =
                    previous.declarations.iter().any(|declarator| declarator.init.is_none());
                let consecutive_initialized = wanted.initialized == Some(Mode::Consecutive);
                let consecutive_uninitialized = wanted.uninitialized == Some(Mode::Consecutive);
                let message = if consecutive_initialized && consecutive_uninitialized {
                    Some(format!("Combine this with the previous '{kind}' statement."))
                } else if consecutive_initialized && initialized > 0 && has_initialized {
                    Some(format!(
                        "Combine this with the previous '{kind}' statement with initialized variables."
                    ))
                } else if consecutive_uninitialized && uninitialized > 0 && has_uninitialized {
                    Some(format!(
                        "Combine this with the previous '{kind}' statement with uninitialized variables."
                    ))
                } else {
                    None
                };
                if let Some(message) = message {
                    report(ctx, span, message, join(node, declaration, ctx));
                }
            }
        }

        let around = parent(node.id(), ctx).kind();
        if !Self::is_only_one(wanted, &declarators, seen) {
            if wanted.initialized == Some(Mode::Always)
                && wanted.uninitialized == Some(Mode::Always)
            {
                let message = format!("Combine this with the previous '{kind}' statement.");
                report(ctx, span, message, join(node, declaration, ctx));
            } else {
                if wanted.initialized == Some(Mode::Always) && initialized > 0 {
                    let message = format!(
                        "Combine this with the previous '{kind}' statement with initialized variables."
                    );
                    report(ctx, span, message, join(node, declaration, ctx));
                }
                if wanted.uninitialized == Some(Mode::Always) && uninitialized > 0 {
                    // The left side of `for…in` cannot be combined, and nothing else is checked
                    let is_left = match around {
                        AstKind::ForInStatement(statement) => statement.left.span() == span,
                        AstKind::ForOfStatement(statement) => statement.left.span() == span,
                        _ => false,
                    };
                    if is_left {
                        return;
                    }
                    let message = format!(
                        "Combine this with the previous '{kind}' statement with uninitialized variables."
                    );
                    report(ctx, span, message, join(node, declaration, ctx));
                }
            }
        }

        let is_for_init = matches!(
            around,
            AstKind::ForStatement(statement)
                if statement.init.as_ref().is_some_and(|init| init.span() == span)
        );
        if is_for_init || declarators.len() < 2 {
            return;
        }
        let never_initialized = wanted.initialized == Some(Mode::Never);
        let never_uninitialized = wanted.uninitialized == Some(Mode::Never);
        let message = if never_initialized && never_uninitialized {
            format!("Split '{kind}' declarations into multiple statements.")
        } else if never_initialized && initialized > 0 {
            format!("Split initialized '{kind}' declarations into multiple statements.")
        } else if never_uninitialized && uninitialized > 0 {
            format!("Split uninitialized '{kind}' declarations into multiple statements.")
        } else {
            return;
        };
        report(ctx, span, message, split(node, declaration, ctx));
    }
}

impl Rule for OneVar {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn run_once(&self, ctx: &LintContext) {
        // Keyed by the scope and the kind, filled in the order of the source
        let mut scopes: FxHashMap<(NodeId, u8), Seen> = FxHashMap::default();
        for node in ctx.nodes() {
            let AstKind::VariableDeclaration(declaration) = node.kind() else { continue };
            let scope = scope_of(node, declaration.kind, ctx);
            let seen = scopes.entry((scope, declaration.kind as u8)).or_default();
            self.check(node, declaration, seen, ctx);
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<OneVar>();
}
