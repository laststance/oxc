use rustc_hash::FxHashSet;

use oxc_ast::{
    AstKind,
    ast::{
        AssignmentTarget, BindingPattern, Expression, ForStatement, ForStatementInit,
        SimpleAssignmentTarget, Super, ThisExpression, VariableDeclarationKind,
    },
};
use oxc_ast_visit::Visit;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};
use oxc_syntax::operator::{AssignmentOperator, BinaryOperator, UpdateOperator};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        ast_utils::static_string_value,
        estree_nodes,
        scope_manager::{ReferenceIndex, ScopeIndex, ScopeManager, VariableIndex},
        typescript::is_assignee,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct PreferForOf;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires `for-of` for a `for` loop that only reads the elements of an array.
    ///
    /// ### Why is this bad?
    ///
    /// The index is noise, and `for-of` cannot run past the end.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// for (let i = 0; i < arr.length; i++) {
    ///   console.log(arr[i]);
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// for (const value of arr) {
    ///   console.log(value);
    /// }
    /// ```
    PreferForOf,
    typescript,
    style,
    tokens,
    suggestion,
    version = "1.100.0",
    short_description =
        "Enforce the use of `for-of` loop over a standard `for` loop where possible.",
);

impl Rule for PreferForOf {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::ForStatement(statement) = node.kind() else { return };
        let Some(ForStatementInit::VariableDeclaration(declaration)) = &statement.init else {
            return;
        };
        let [declarator] = declaration.declarations.as_slice() else { return };
        if declaration.kind == VariableDeclarationKind::Const
            || !declarator.init.as_ref().is_some_and(|init| is_number(init, 0.0))
        {
            return;
        }
        let BindingPattern::BindingIdentifier(index) = &declarator.id else { return };
        let index = index.name.as_str();
        let Some(array) = array_of_length_test(statement, index) else { return };
        if !is_increment(statement, index) {
            return;
        }

        let manager = ctx.scope_manager();
        let Some(&variable) = manager.declared_variables(declaration.node_id.get()).first() else {
            return;
        };
        let search = Search {
            statement,
            body: statement.body.span(),
            array: array.without_parentheses(),
            variable,
            manager,
            ctx,
        };
        if !search.is_index_only_used_with_array() {
            return;
        }
        let diagnostic = OxcDiagnostic::warn(
            "Expected a `for-of` loop instead of a `for` loop with this simple iteration.",
        )
        .with_label(statement.span);
        let loop_scope = manager.scope_of(node.id(), ctx);
        if !search.can_suggest(loop_scope, declaration.kind) {
            ctx.diagnostic(diagnostic);
            return;
        }
        let name = search.element_name(loop_scope);
        let source_code = ctx.source_code();
        let Some(paren) = source_code.token_before(search.body.start) else {
            ctx.diagnostic(diagnostic);
            return;
        };
        // One pair of parentheses around the array stays
        let mut array_text = array;
        while let Expression::ParenthesizedExpression(outer) = array_text
            && matches!(outer.expression, Expression::ParenthesizedExpression(_))
        {
            array_text = &outer.expression;
        }
        let header = Span::new(statement.span.start, paren.end());
        ctx.diagnostic_with_suggestion(diagnostic, |fixer| {
            let mut fix = fixer.new_fix_with_capacity(2);
            fix.push(fixer.replace(
                header,
                format!("for (const {name} of {})", ctx.source_range(array_text.span())),
            ));
            for reference in &manager.variables[variable].references {
                let identifier = manager.references[*reference].identifier;
                if search.body.contains_inclusive(identifier.span) {
                    let member = estree_nodes::parent(identifier.node, ctx).span();
                    fix.push(fixer.replace(member, name.clone()));
                }
            }
            fix.with_message("Replace with a `for-of` loop.")
        });
    }
}

fn is_number(expression: &Expression, value: f64) -> bool {
    matches!(expression.without_parentheses(), Expression::NumericLiteral(literal)
        if (literal.value - value).abs() < f64::EPSILON)
}

fn is_name(expression: &Expression, name: &str) -> bool {
    matches!(expression.without_parentheses(), Expression::Identifier(id) if id.name == name)
}

/// `array` in `index < array.length`.
fn array_of_length_test<'b, 'a>(
    statement: &'b ForStatement<'a>,
    index: &str,
) -> Option<&'b Expression<'a>> {
    let Some(Expression::BinaryExpression(test)) =
        statement.test.as_ref().map(Expression::without_parentheses)
    else {
        return None;
    };
    if test.operator != BinaryOperator::LessThan || !is_name(&test.left, index) {
        return None;
    }
    match test.right.without_parentheses() {
        Expression::StaticMemberExpression(member) if member.property.name == "length" => {
            Some(&member.object)
        }
        // The original takes `a[length]` for `a.length`
        Expression::ComputedMemberExpression(member) if is_name(&member.expression, "length") => {
            Some(&member.object)
        }
        _ => None,
    }
}

fn is_increment(statement: &ForStatement, index: &str) -> bool {
    match statement.update.as_ref().map(Expression::without_parentheses) {
        Some(Expression::UpdateExpression(update)) => {
            update.operator == UpdateOperator::Increment
                && matches!(&update.argument, SimpleAssignmentTarget::AssignmentTargetIdentifier(id)
                    if id.name == index)
        }
        Some(Expression::AssignmentExpression(assignment)) => {
            if !matches!(&assignment.left, AssignmentTarget::AssignmentTargetIdentifier(id)
                if id.name == index)
            {
                return false;
            }
            match assignment.operator {
                AssignmentOperator::Addition => is_number(&assignment.right, 1.0),
                AssignmentOperator::Assign => {
                    matches!(assignment.right.without_parentheses(), Expression::BinaryExpression(sum)
                        if sum.operator == BinaryOperator::Addition
                            && ((is_name(&sum.left, index) && is_number(&sum.right, 1.0))
                                || (is_number(&sum.left, 1.0) && is_name(&sum.right, index))))
                }
                _ => false,
            }
        }
        _ => false,
    }
}

/// What one loop is checked against.
struct Search<'b, 'a> {
    statement: &'b ForStatement<'a>,
    body: Span,
    /// The array without parentheses around it.
    array: &'b Expression<'a>,
    /// The index.
    variable: VariableIndex,
    manager: &'b ScopeManager<'a>,
    ctx: &'b LintContext<'a>,
}

impl<'a> Search<'_, 'a> {
    fn is_index_only_used_with_array(&self) -> bool {
        let array_text = self.ctx.source_range(self.array.span());
        self.manager.variables[self.variable].references.iter().all(|reference| {
            let identifier = self.manager.references[*reference].identifier;
            if !self.body.contains_inclusive(identifier.span) {
                return true;
            }
            let parent = estree_nodes::parent(identifier.node, self.ctx);
            let AstKind::ComputedMemberExpression(member) = parent.kind() else { return false };
            let object = member.object.without_parentheses();
            !matches!(object, Expression::ThisExpression(_))
                && member.expression.without_parentheses().span() == identifier.span
                && self.ctx.source_range(object.span()) == array_text
                && !is_assignee(parent.id(), self.ctx)
        })
    }

    /// References of the scope and of all scopes in it, which lie inside `span`.
    fn references_inside(&self, scope: ScopeIndex, span: Span) -> Vec<ReferenceIndex> {
        let mut found = vec![];
        let mut scopes = vec![scope];
        while let Some(scope) = scopes.pop() {
            let scope = &self.manager.scopes[scope];
            found.extend(scope.references.iter().copied().filter(|reference| {
                span.contains_inclusive(self.manager.references[*reference].identifier.span)
            }));
            scopes.extend(scope.child_scopes.iter().copied());
        }
        found
    }

    fn can_suggest(&self, loop_scope: ScopeIndex, kind: VariableDeclarationKind) -> bool {
        let Some(chain) = array_chain(self.array) else { return false };
        let has_header_comment = self
            .ctx
            .source_code()
            .comments_in(self.statement.span)
            .iter()
            .any(|comment| comment.span.end <= self.body.start);
        if has_header_comment {
            return false;
        }
        let array_references = self.references_inside(loop_scope, self.array.span());
        if self.is_array_assigned_in_body(loop_scope, &chain, &array_references) {
            return false;
        }
        self.manager.variables[self.variable].references.iter().all(|reference| {
            let identifier = self.manager.references[*reference].identifier;
            self.statement.span.contains_inclusive(identifier.span)
                && !self.array.span().contains_inclusive(identifier.span)
                && (!self.body.contains_inclusive(identifier.span)
                    || self.can_replace_element(
                        loop_scope,
                        kind,
                        estree_nodes::parent(identifier.node, self.ctx),
                        &chain,
                        &array_references,
                    ))
        })
    }

    fn can_replace_element(
        &self,
        loop_scope: ScopeIndex,
        kind: VariableDeclarationKind,
        member: &AstNode<'a>,
        chain: &Chain,
        array_references: &[ReferenceIndex],
    ) -> bool {
        let member_scope = self.manager.scope_of(member.id(), self.ctx);
        self.ctx.source_code().comments_in(member.span()).is_empty()
            && !is_called(member.id(), self.ctx)
            && array_references.iter().all(|reference| {
                let reference = &self.manager.references[*reference];
                self.manager.variable_by_name(member_scope, reference.identifier.name)
                    == reference.resolved
            })
            && (chain.has_named_root
                || this_scope(member.id(), self.ctx)
                    == this_scope(self.statement.node_id.get(), self.ctx))
            && (kind != VariableDeclarationKind::Var
                || self.manager.scopes[member_scope].variable_scope
                    == self.manager.scopes[loop_scope].variable_scope)
    }

    /// Whether the body writes the array, or something that holds it.
    fn is_array_assigned_in_body(
        &self,
        loop_scope: ScopeIndex,
        chain: &Chain<'a>,
        array_references: &[ReferenceIndex],
    ) -> bool {
        let body_references = self.references_inside(loop_scope, self.body);
        let is_written = body_references.iter().any(|reference| {
            let reference = &self.manager.references[*reference];
            reference.is_write
                && array_references.iter().any(|array| {
                    let array = &self.manager.references[*array];
                    array.identifier.name == reference.identifier.name
                        && array.resolved == reference.resolved
                })
        });
        if is_written {
            return true;
        }
        let roots: Vec<NodeId> = if let Some(name) = chain.root_name {
            body_references
                .iter()
                .map(|reference| self.manager.references[*reference].identifier)
                .filter(|identifier| identifier.name == name)
                .map(|identifier| identifier.node)
                .collect()
        } else {
            let mut keywords = Keywords { is_super: chain.is_super, found: vec![] };
            keywords.visit_statement(&self.statement.body);
            keywords.found
        };
        let array_key = link_key(self.array);
        roots.iter().any(|root| {
            let mut current = *root;
            loop {
                let parent = estree_nodes::parent(current, self.ctx);
                if !is_chain_parent(parent.kind(), self.ctx.nodes().get_node(current).span()) {
                    return false;
                }
                if is_assignee(parent.id(), self.ctx)
                    && (node_link_key(parent.kind()).is_some_and(|key| chain.links.contains(&key))
                        || node_link_key(self.ctx.nodes().kind(current)) == array_key)
                {
                    return true;
                }
                current = parent.id();
            }
        })
    }

    /// `value`, `value1`, and so on: the first name that nothing around or inside the loop has.
    fn element_name(&self, loop_scope: ScopeIndex) -> String {
        let mut names = FxHashSet::default();
        let mut scope = Some(loop_scope);
        while let Some(current) = scope {
            let current = &self.manager.scopes[current];
            names.extend(
                current.variables.iter().map(|variable| self.manager.variables[*variable].name),
            );
            scope = current.upper;
        }
        let span = self.statement.span;
        let mut inner = self.manager.scopes[loop_scope].child_scopes.clone();
        while let Some(current) = inner.pop() {
            let current = &self.manager.scopes[current];
            // Only scopes of the loop declare something inside of it
            names.extend(
                current
                    .variables
                    .iter()
                    .map(|variable| &self.manager.variables[*variable])
                    .filter(|variable| {
                        variable.defs.iter().any(|def| span.contains_inclusive(def.name))
                    })
                    .map(|variable| variable.name),
            );
            inner.extend(current.child_scopes.iter().copied());
        }
        names.extend(
            self.references_inside(loop_scope, span)
                .into_iter()
                .map(|reference| self.manager.references[reference].identifier.name),
        );
        let mut name = "value".to_string();
        let mut suffix = 1;
        while names.contains(name.as_str())
            || self.manager.configured_global(&name, self.ctx).is_some()
        {
            name = format!("value{suffix}");
            suffix += 1;
        }
        name
    }
}

/// `this` or `super` keywords of the body.
struct Keywords {
    is_super: bool,
    found: Vec<NodeId>,
}

impl Visit<'_> for Keywords {
    fn visit_this_expression(&mut self, this: &ThisExpression) {
        if !self.is_super {
            self.found.push(this.node_id.get());
        }
    }

    fn visit_super(&mut self, keyword: &Super) {
        if self.is_super {
            self.found.push(keyword.node_id.get());
        }
    }
}

/// The path to the array, such as `this` and `this["items"]` for `this.items`.
struct Chain<'a> {
    links: FxHashSet<String>,
    /// Name of the identifier that the path starts with.
    root_name: Option<&'a str>,
    has_named_root: bool,
    is_super: bool,
}

fn without_assertions<'b, 'a>(expression: &'b Expression<'a>) -> &'b Expression<'a> {
    match expression.without_parentheses() {
        Expression::TSAsExpression(cast) => without_assertions(&cast.expression),
        Expression::TSNonNullExpression(assertion) => without_assertions(&assertion.expression),
        Expression::TSSatisfiesExpression(cast) => without_assertions(&cast.expression),
        Expression::TSTypeAssertion(cast) => without_assertions(&cast.expression),
        expression => expression,
    }
}

fn array_chain<'a>(array: &Expression<'a>) -> Option<Chain<'a>> {
    let mut links = FxHashSet::default();
    let mut current = array;
    let mut is_member = false;
    loop {
        current = without_assertions(current);
        let (root_name, is_super) = match current {
            Expression::StaticMemberExpression(member) => {
                links.insert(link_key(current)?);
                current = &member.object;
                is_member = true;
                continue;
            }
            Expression::ComputedMemberExpression(member) => {
                links.insert(link_key(current)?);
                current = &member.object;
                is_member = true;
                continue;
            }
            Expression::PrivateFieldExpression(member) => {
                links.insert(link_key(current)?);
                current = &member.object;
                is_member = true;
                continue;
            }
            // `super` alone is no array
            Expression::Super(_) if is_member => (None, true),
            Expression::Identifier(id) => {
                links.insert(id.name.to_string());
                (Some(id.name.as_str()), false)
            }
            Expression::ThisExpression(_) => {
                links.insert("this".to_string());
                (None, false)
            }
            _ => return None,
        };
        return Some(Chain { links, root_name, has_named_root: root_name.is_some(), is_super });
    }
}

/// `object["name"]`, with the name written like `JSON.stringify` does.
fn link(object: &Expression, name: &str) -> Option<String> {
    Some(format!("{}[{}]", link_key(object)?, serde_json::Value::from(name)))
}

fn link_key(expression: &Expression) -> Option<String> {
    match without_assertions(expression) {
        Expression::Identifier(id) => Some(id.name.to_string()),
        Expression::Super(_) => Some("super".to_string()),
        Expression::ThisExpression(_) => Some("this".to_string()),
        Expression::StaticMemberExpression(member) => {
            link(&member.object, member.property.name.as_str())
        }
        Expression::PrivateFieldExpression(member) => {
            Some(format!("{}.#{}", link_key(&member.object)?, member.field.name))
        }
        Expression::ComputedMemberExpression(member) => {
            computed_link_key(&member.object, &member.expression)
        }
        _ => None,
    }
}

fn computed_link_key(object: &Expression, property: &Expression) -> Option<String> {
    match property.without_parentheses() {
        Expression::Identifier(id) => Some(format!("{}[{}]", link_key(object)?, id.name)),
        Expression::TemplateLiteral(template) => {
            link(object, &template.single_quasi()?.display().to_string())
        }
        property @ (Expression::StringLiteral(_)
        | Expression::NumericLiteral(_)
        | Expression::BigIntLiteral(_)
        | Expression::BooleanLiteral(_)
        | Expression::NullLiteral(_)
        | Expression::RegExpLiteral(_)) => link(object, &static_string_value(property)?),
        _ => None,
    }
}

/// [`link_key`] of a node that is already known to be a part of a path.
fn node_link_key(node: AstKind) -> Option<String> {
    match node {
        AstKind::IdentifierReference(id) => Some(id.name.to_string()),
        AstKind::Super(_) => Some("super".to_string()),
        AstKind::ThisExpression(_) => Some("this".to_string()),
        AstKind::StaticMemberExpression(member) => {
            link(&member.object, member.property.name.as_str())
        }
        AstKind::PrivateFieldExpression(member) => {
            Some(format!("{}.#{}", link_key(&member.object)?, member.field.name))
        }
        AstKind::ComputedMemberExpression(member) => {
            computed_link_key(&member.object, &member.expression)
        }
        AstKind::TSAsExpression(cast) => link_key(&cast.expression),
        AstKind::TSNonNullExpression(assertion) => link_key(&assertion.expression),
        AstKind::TSSatisfiesExpression(cast) => link_key(&cast.expression),
        AstKind::TSTypeAssertion(cast) => link_key(&cast.expression),
        _ => None,
    }
}

/// Whether the parent continues the path that ends at `child`.
fn is_chain_parent(parent: AstKind, child: Span) -> bool {
    let expression = match parent {
        AstKind::StaticMemberExpression(member) => &member.object,
        AstKind::PrivateFieldExpression(member) => &member.object,
        AstKind::ComputedMemberExpression(member) => &member.object,
        AstKind::TSAsExpression(cast) => &cast.expression,
        AstKind::TSNonNullExpression(assertion) => &assertion.expression,
        AstKind::TSSatisfiesExpression(cast) => &cast.expression,
        AstKind::TSTypeAssertion(cast) => &cast.expression,
        _ => return false,
    };
    expression.without_parentheses().span() == child
}

/// Whether the member is called, also through assertions and `?.`.
fn is_called(node: NodeId, ctx: &LintContext) -> bool {
    let span = ctx.nodes().get_node(node).span();
    let parent = estree_nodes::parent(node, ctx);
    match parent.kind() {
        AstKind::ChainExpression(_)
        | AstKind::TSAsExpression(_)
        | AstKind::TSInstantiationExpression(_)
        | AstKind::TSNonNullExpression(_)
        | AstKind::TSSatisfiesExpression(_)
        | AstKind::TSTypeAssertion(_) => is_called(parent.id(), ctx),
        AstKind::CallExpression(call) => call.callee.without_parentheses().span() == span,
        AstKind::TaggedTemplateExpression(tagged) => {
            tagged.tag.without_parentheses().span() == span
        }
        _ => false,
    }
}

/// Closest node around that gives `this` its meaning.
fn this_scope(node: NodeId, ctx: &LintContext) -> Option<NodeId> {
    ctx.nodes()
        .ancestors(node)
        .find(|ancestor| {
            matches!(
                ancestor.kind(),
                AstKind::AccessorProperty(_)
                    | AstKind::Function(_)
                    | AstKind::PropertyDefinition(_)
                    | AstKind::StaticBlock(_)
            )
        })
        .map(AstNode::id)
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<PreferForOf>();
}
