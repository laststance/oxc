use rustc_hash::FxHashMap;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{AstKind, ast::*};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        estree_nodes::{identifier_name, parent},
        js_text::js_trim,
        scope_manager::{
            DefinitionKind, Identifier, Reference, ScopeIndex, ScopeManager, VariableIndex,
        },
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct PreferConst(Config);

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Config {
    /// Which variables of one destructuring have to be constant for a report.
    destructuring: Destructuring,
    /// Leave variables alone that are read before their only assignment.
    ignore_read_before_assign: bool,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Destructuring {
    /// Report each constant one.
    #[default]
    Any,
    /// Report only if all are constant.
    All,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires `const` for variables that are never assigned again.
    ///
    /// ### Why is this bad?
    ///
    /// `const` tells the reader that the name keeps its value.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// let flag = true;
    /// use(flag);
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const flag = true;
    /// use(flag);
    /// ```
    PreferConst,
    eslint,
    style,
    tokens,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Require `const` declarations for variables that are never reassigned.",
);

/// Whether a node is part of a destructuring pattern.
fn is_pattern(kind: AstKind) -> bool {
    matches!(
        kind,
        AstKind::ObjectPattern(_)
            | AstKind::ArrayPattern(_)
            | AstKind::AssignmentPattern(_)
            | AstKind::BindingProperty(_)
            | AstKind::BindingRestElement(_)
            | AstKind::ArrayAssignmentTarget(_)
            | AstKind::ObjectAssignmentTarget(_)
            | AstKind::AssignmentTargetPropertyIdentifier(_)
            | AstKind::AssignmentTargetPropertyProperty(_)
            | AstKind::AssignmentTargetWithDefault(_)
            | AstKind::AssignmentTargetRest(_)
    )
}

/// The declarator or assignment that an identifier sits in, behind its patterns.
fn host_of(node: NodeId, ctx: &LintContext) -> Option<NodeId> {
    let mut around = parent(node, ctx);
    while is_pattern(around.kind()) {
        around = parent(around.id(), ctx);
    }
    matches!(around.kind(), AstKind::VariableDeclarator(_) | AstKind::AssignmentExpression(_))
        .then(|| around.id())
}

/// Whether a declaration could stand where this identifier gets its value.
fn can_become_declaration(node: NodeId, ctx: &LintContext) -> bool {
    let Some(host) = host_of(node, ctx) else { return false };
    if matches!(ctx.nodes().kind(host), AstKind::VariableDeclarator(_)) {
        return true;
    }
    let statement = parent(host, ctx);
    matches!(statement.kind(), AstKind::ExpressionStatement(_))
        && matches!(
            ctx.nodes().parent_kind(statement.id()),
            AstKind::Program(_)
                | AstKind::BlockStatement(_)
                | AstKind::FunctionBody(_)
                | AstKind::StaticBlock(_)
                | AstKind::SwitchCase(_)
        )
}

/// Whether the pattern writes to a property, which a declaration cannot do.
fn writes_to_member(target: &AssignmentTarget) -> bool {
    let in_default = |target: &AssignmentTargetMaybeDefault| match target {
        AssignmentTargetMaybeDefault::AssignmentTargetWithDefault(target) => {
            writes_to_member(&target.binding)
        }
        target => target.as_assignment_target().is_some_and(writes_to_member),
    };
    match target {
        AssignmentTarget::ObjectAssignmentTarget(object) => {
            object.properties.iter().any(|property| match property {
                AssignmentTargetProperty::AssignmentTargetPropertyProperty(property) => {
                    in_default(&property.binding)
                }
                AssignmentTargetProperty::AssignmentTargetPropertyIdentifier(_) => false,
            }) || object.rest.as_ref().is_some_and(|rest| writes_to_member(&rest.target))
        }
        AssignmentTarget::ArrayAssignmentTarget(array) => {
            array
                .elements
                .iter()
                .filter_map(ArrayAssignmentTargetElement::as_assignment_target_maybe_default)
                .any(in_default)
                || array.rest.as_ref().is_some_and(|rest| writes_to_member(&rest.target))
        }
        target => target.as_member_expression().is_some(),
    }
}

/// The plain names that a pattern assigns right away, without a default or a pattern around them.
fn direct_names<'c, 'a>(target: &'c AssignmentTarget<'a>) -> Vec<&'c str> {
    let name = |target: &'c AssignmentTargetMaybeDefault<'a>| match target {
        AssignmentTargetMaybeDefault::AssignmentTargetIdentifier(id) => Some(id.name.as_str()),
        _ => None,
    };
    match target {
        AssignmentTarget::ObjectAssignmentTarget(object) => object
            .properties
            .iter()
            .filter_map(|property| match property {
                AssignmentTargetProperty::AssignmentTargetPropertyIdentifier(property) => {
                    property.init.is_none().then(|| property.binding.name.as_str())
                }
                AssignmentTargetProperty::AssignmentTargetPropertyProperty(property) => {
                    name(&property.binding)
                }
            })
            .collect(),
        AssignmentTarget::ArrayAssignmentTarget(array) => array
            .elements
            .iter()
            .filter_map(ArrayAssignmentTargetElement::as_assignment_target_maybe_default)
            .filter_map(name)
            .collect(),
        _ => Vec::new(),
    }
}

/// Whether a `/* exported name */` comment says that other files use the name.
fn is_exported(name: &str, ctx: &LintContext) -> bool {
    ctx.comments().iter().filter(|comment| comment.is_block()).any(|comment| {
        let text = js_trim(ctx.source_range(comment.content_span()));
        let Some(list) =
            text.strip_prefix("exported").filter(|list| list.starts_with(char::is_whitespace))
        else {
            return false;
        };
        // Text after ` -- ` explains the comment
        let list = list.split_once(" --").map_or(list, |(list, _)| list);
        list.split(',').any(|item| js_trim(item).trim_matches(['"', '\'']) == name)
    })
}

/// The `VariableDeclaration` that an identifier belongs to, unless a statement comes first.
fn declaration_around<'c, 'a>(
    node: NodeId,
    ctx: &'c LintContext<'a>,
) -> Option<(NodeId, &'c VariableDeclaration<'a>)> {
    let mut around = parent(node, ctx);
    loop {
        match around.kind() {
            AstKind::VariableDeclaration(declaration) => {
                return Some((around.id(), declaration));
            }
            AstKind::VariableDeclarator(_) | AstKind::AssignmentExpression(_) => {}
            kind if is_pattern(kind) => {}
            _ => return None,
        }
        around = parent(around.id(), ctx);
    }
}

/// What the reports of one destructuring host share with the next ones.
struct Count<'c> {
    reported: usize,
    /// `None` is the `undefined` that the original reads from a pattern.
    name: Option<&'c str>,
    id: Option<Span>,
}

struct Checker<'c, 'a> {
    config: Config,
    ctx: &'c LintContext<'a>,
    scopes: &'c ScopeManager<'a>,
}

impl<'c, 'a> Checker<'c, 'a> {
    /// Whether a name in a pattern comes from outside, so a declaration would hide it.
    fn is_outer(&self, name: &str, scope: ScopeIndex) -> bool {
        let scopes = self.scopes;
        scopes.scopes[scope].through.iter().any(|reference| {
            scopes.references[*reference]
                .resolved
                .is_some_and(|variable| scopes.variables[variable].name == name)
        }) || scopes.variable_by_name(scope, name).is_some_and(|variable| {
            scopes.variables[variable].defs.iter().any(|def| def.kind == DefinitionKind::Parameter)
        })
    }

    /// Whether the destructuring assignment of a write rules out a declaration.
    fn blocks_const(&self, reference: &Reference<'a>, scope: ScopeIndex) -> bool {
        let Some(host) = host_of(reference.identifier.node, self.ctx) else { return false };
        let AstKind::AssignmentExpression(assignment) = self.ctx.nodes().kind(host) else {
            return false;
        };
        let is_pattern = matches!(
            assignment.left,
            AssignmentTarget::ObjectAssignmentTarget(_)
                | AssignmentTarget::ArrayAssignmentTarget(_)
        );
        is_pattern
            && (direct_names(&assignment.left).into_iter().any(|name| self.is_outer(name, scope))
                || writes_to_member(&assignment.left))
    }

    /// The identifier to report, if the variable should be `const`.
    fn constant(&self, index: VariableIndex) -> Option<Identifier<'a>> {
        let variable = &self.scopes.variables[index];
        if variable.scope == ScopeManager::GLOBAL && is_exported(variable.name, self.ctx) {
            return None;
        }
        let mut writer: Option<&Reference<'a>> = None;
        let mut is_read_first = false;
        for reference in &variable.references {
            let reference = &self.scopes.references[*reference];
            if reference.is_write {
                if writer.is_some_and(|writer| writer.identifier.node != reference.identifier.node)
                    || self.blocks_const(reference, variable.scope)
                {
                    return None;
                }
                writer = Some(reference);
            } else if reference.is_read && writer.is_none() {
                if self.config.ignore_read_before_assign {
                    return None;
                }
                is_read_first = true;
            }
        }
        let writer = writer.filter(|writer| {
            writer.from == variable.scope
                && can_become_declaration(writer.identifier.node, self.ctx)
        })?;
        if is_read_first { variable.identifiers.first().copied() } else { Some(writer.identifier) }
    }

    /// Reports the variables that one declarator or assignment writes.
    fn check_group(&self, group: &[Option<Identifier<'a>>], count: &mut Count<'c>) {
        let ctx = self.ctx;
        let constants = group.iter().flatten().collect::<Vec<_>>();
        if self.config.destructuring == Destructuring::All && constants.len() != group.len() {
            return;
        }
        let declaration =
            group.first().copied().flatten().and_then(|first| declaration_around(first.node, ctx));
        if let Some((_, declaration)) = declaration
            && let Some(first) = declaration.declarations.first()
            && let Some(init) = &first.init
        {
            let name = first.id.get_binding_identifier().map(|id| id.name.as_str());
            if count.name != name {
                count.name = name;
                count.reported = 0;
            }
            if matches!(first.id, BindingPattern::ObjectPattern(_)) {
                let name = identifier_name(init);
                if count.name != name {
                    count.name = name;
                    count.reported = 0;
                }
            }
            if count.id != Some(first.id.span()) {
                count.id = Some(first.id.span());
                count.reported = 0;
            }
        }

        let mut can_fix = declaration.is_some_and(|(node, declaration)| {
            matches!(
                ctx.nodes().parent_kind(node),
                AstKind::ForInStatement(_) | AstKind::ForOfStatement(_)
            ) || declaration.declarations.iter().all(|declarator| declarator.init.is_some())
        }) && constants.len() == group.len();
        // With several declarators, all of their names have to be constant
        if let Some((_, declaration)) = declaration
            && declaration.declarations.len() != 1
        {
            count.reported += constants.len();
            let names = declaration
                .declarations
                .iter()
                .map(|declarator| match &declarator.id {
                    BindingPattern::ObjectPattern(object) => {
                        object.properties.len() + usize::from(object.rest.is_some())
                    }
                    BindingPattern::ArrayPattern(array) => {
                        array.elements.len() + usize::from(array.rest.is_some())
                    }
                    _ => 1,
                })
                .sum::<usize>();
            can_fix &= count.reported == names;
        }

        for constant in constants {
            let diagnostic = OxcDiagnostic::warn(format!(
                "'{}' is never reassigned. Use 'const' instead.",
                constant.name
            ))
            .with_label(constant.span);
            let keyword = declaration.filter(|_| can_fix).and_then(|(_, declaration)| {
                let source_code = ctx.source_code();
                let keyword = source_code
                    .tokens_in(declaration.span)
                    .iter()
                    .find(|token| source_code.value(token) == declaration.kind.as_str())?;
                Some((declaration.span, keyword.span()))
            });
            let Some((all, keyword)) = keyword else {
                ctx.diagnostic(diagnostic);
                continue;
            };
            // The whole declaration is replaced, so that no other fix gets in at the same time
            ctx.diagnostic_with_fix(diagnostic, |fixer| {
                let before = ctx.source_range(Span::new(all.start, keyword.start));
                let after = ctx.source_range(Span::new(keyword.end, all.end));
                fixer.replace(all, format!("{before}const{after}"))
            });
        }
    }
}

impl Rule for PreferConst {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn run_once(&self, ctx: &LintContext) {
        let lets = ctx
            .nodes()
            .iter()
            .filter(|node| {
                let AstKind::VariableDeclaration(declaration) = node.kind() else { return false };
                declaration.kind == VariableDeclarationKind::Let
                    && !matches!(
                        ctx.nodes().parent_kind(node.id()),
                        AstKind::ForStatement(statement)
                            if statement.init.as_ref().is_some_and(|init| init.span() == declaration.span)
                    )
            })
            .collect::<Vec<_>>();
        if lets.is_empty() {
            return;
        }
        let checker = Checker { config: self.0, ctx, scopes: ctx.scope_manager() };
        let scopes = checker.scopes;

        // The identifiers to report, by the declarator or assignment that writes them
        let mut groups: Vec<Vec<Option<Identifier>>> = Vec::new();
        let mut group_of: FxHashMap<NodeId, usize> = FxHashMap::default();
        for node in lets {
            for &variable in scopes.declared_variables(node.id()) {
                let constant = checker.constant(variable);
                let mut previous = None;
                for reference in &scopes.variables[variable].references {
                    let reference = &scopes.references[*reference];
                    // A default value writes the same identifier a second time
                    if previous.replace(reference.identifier.node)
                        == Some(reference.identifier.node)
                        || !reference.is_write
                    {
                        continue;
                    }
                    let Some(host) = host_of(reference.identifier.node, ctx) else { continue };
                    let group = *group_of.entry(host).or_insert_with(|| {
                        groups.push(Vec::new());
                        groups.len() - 1
                    });
                    groups[group].push(constant);
                }
            }
        }

        let mut count = Count { reported: 0, name: Some(""), id: None };
        for group in &groups {
            checker.check_group(group, &mut count);
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<PreferConst>();
}
