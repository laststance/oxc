use rustc_hash::FxHashMap;

use oxc_ast::{
    AstKind,
    ast::{
        BindingPattern, Class, ClassElement, Expression, FormalParameter, MethodDefinitionKind,
        MethodDefinitionType, PropertyDefinitionType, PropertyKey, TSType, TSTypeName,
        TSTypeQueryExprName,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        ast_utils::{get_static_property_name, static_string_value},
        estree_nodes::{self, estree_span, is_expression},
        scope_manager::DefinitionKind,
        typescript::property_key_node,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoUnusedPrivateClassMembers;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows private members of a class that nothing reads.
    ///
    /// ### Why is this bad?
    ///
    /// Nothing outside of the class can reach them, so they are dead code.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// class A {
    ///   private count = 0;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// class A {
    ///   private count = 0;
    ///   next() {
    ///     return this.count++;
    ///   }
    /// }
    /// ```
    NoUnusedPrivateClassMembers,
    typescript,
    correctness,
    version = "1.100.0",
    short_description = "Disallow unused private class members.",
);

/// One member of a class, under the key that uses find it by.
struct Member {
    name: String,
    name_span: Span,
    is_private: bool,
    is_accessor: bool,
    reads: u32,
    writes: u32,
}

#[derive(Default)]
struct Members {
    /// In the order the keys first appear.
    list: Vec<Member>,
    instance: FxHashMap<String, usize>,
    of_class: FxHashMap<String, usize>,
}

impl Members {
    fn add(&mut self, key: String, is_static: bool, member: Member) {
        let map = if is_static { &mut self.of_class } else { &mut self.instance };
        // A later member of one key takes the place of the earlier one
        if let Some(&at) = map.get(&key) {
            self.list[at] = member;
        } else {
            map.insert(key, self.list.len());
            self.list.push(member);
        }
    }
}

/// What `this` means at a place.
#[derive(Clone, Copy)]
struct ThisContext {
    class: NodeId,
    is_static: bool,
}

struct Analysis<'b, 'a> {
    ctx: &'b LintContext<'a>,
    classes: FxHashMap<NodeId, Members>,
}

impl Rule for NoUnusedPrivateClassMembers {
    fn run_once(&self, ctx: &LintContext<'_>) {
        let mut analysis = Analysis { ctx, classes: FxHashMap::default() };
        for node in ctx.nodes() {
            if let AstKind::Class(class) = node.kind() {
                analysis.classes.insert(node.id(), members_of(class, ctx));
            }
        }
        // Only a private member can be reported
        if !analysis.classes.values().any(|members| members.list.iter().any(|it| it.is_private)) {
            return;
        }
        analysis.count_references();
        for members in analysis.classes.values() {
            for member in &members.list {
                let is_used = member.reads > 0 || (member.writes > 0 && member.is_accessor);
                if member.is_private && !is_used {
                    ctx.diagnostic(
                        OxcDiagnostic::warn(format!(
                            "Private class member '{}' is defined but never used.",
                            member.name
                        ))
                        .with_label(member.name_span),
                    );
                }
            }
        }
    }
}

/// Key and name of a member. `None` if the name is not known from the code.
fn member_name(key: &PropertyKey) -> Option<(String, String, Span)> {
    let (lookup, name) = if let PropertyKey::PrivateIdentifier(id) = key {
        (format!("#private@@{}", id.name), format!("#{}", id.name))
    } else {
        let text = match key.as_expression() {
            Some(expression) => literal_name(expression)?,
            None => get_static_property_name(key)?,
        };
        (text.clone(), text)
    };
    Some((lookup, name, property_key_node(key).span()))
}

/// Name that a literal stands for. A template gives its source, as the original reads `raw`.
fn literal_name(expression: &Expression) -> Option<String> {
    match expression.without_parentheses() {
        Expression::TemplateLiteral(template) => match template.quasis.as_slice() {
            [quasi] => Some(quasi.value.raw.to_string()),
            _ => None,
        },
        expression => static_string_value(expression),
    }
}

fn members_of(class: &Class, ctx: &LintContext) -> Members {
    let mut members = Members::default();
    for element in &class.body.body {
        let (key, is_static, is_private, is_accessor) = match element {
            ClassElement::MethodDefinition(method)
                if method.kind == MethodDefinitionKind::Constructor =>
            {
                for param in &method.value.params.items {
                    if param.has_modifier() {
                        add_parameter_property(&mut members, param, ctx);
                    }
                }
                continue;
            }
            ClassElement::MethodDefinition(method) => (
                &method.key,
                method.r#static,
                method.accessibility,
                matches!(method.kind, MethodDefinitionKind::Get | MethodDefinitionKind::Set),
            ),
            ClassElement::PropertyDefinition(property) => {
                (&property.key, property.r#static, property.accessibility, false)
            }
            ClassElement::AccessorProperty(accessor) => {
                (&accessor.key, accessor.r#static, accessor.accessibility, true)
            }
            _ => continue,
        };
        let Some((lookup, name, name_span)) = member_name(key) else { continue };
        let is_private = is_private == Some(oxc_ast::ast::TSAccessibility::Private)
            || matches!(key, PropertyKey::PrivateIdentifier(_));
        members.add(
            lookup,
            is_static,
            Member { name, name_span, is_private, is_accessor, reads: 0, writes: 0 },
        );
    }
    members
}

fn add_parameter_property(members: &mut Members, param: &FormalParameter, ctx: &LintContext) {
    let BindingPattern::BindingIdentifier(id) = &param.pattern else { return };
    let name = id.name.to_string();
    members.add(
        name.clone(),
        false,
        Member {
            name,
            name_span: estree_span(ctx, ctx.nodes().get_node(id.node_id.get())),
            is_private: param.accessibility == Some(oxc_ast::ast::TSAccessibility::Private),
            is_accessor: false,
            reads: 0,
            writes: 0,
        },
    );
}

impl<'a> Analysis<'_, 'a> {
    fn count_references(&mut self) {
        let ctx = self.ctx;
        for node in ctx.nodes() {
            match node.kind() {
                AstKind::StaticMemberExpression(member) => {
                    self.count_member(node.id(), &member.object, member.property.name.as_str());
                }
                AstKind::ComputedMemberExpression(member) => {
                    if let Some(name) = literal_name(&member.expression) {
                        self.count_member(node.id(), &member.object, &name);
                    }
                }
                AstKind::PrivateIdentifier(identifier) => {
                    // The key of a field or a method declares the name, one of an accessor or of
                    // an abstract member counts
                    let declares = match ctx.nodes().parent_kind(node.id()) {
                        AstKind::MethodDefinition(method) => {
                            method.r#type == MethodDefinitionType::MethodDefinition
                        }
                        AstKind::PropertyDefinition(property) => {
                            property.r#type == PropertyDefinitionType::PropertyDefinition
                        }
                        _ => false,
                    };
                    if !declares {
                        let key = format!("#private@@{}", identifier.name);
                        self.count_private(node.id(), &key);
                    }
                }
                AstKind::VariableDeclarator(declarator) => {
                    if let (BindingPattern::ObjectPattern(pattern), Some(init)) =
                        (&declarator.id, &declarator.init)
                        && is_this(init)
                    {
                        let keys = pattern.properties.iter();
                        self.count_destructured(node.id(), keys.map(|it| &it.key));
                    }
                }
                _ => self.count_destructuring_assignment(node.id()),
            }
        }
    }

    /// `({ a } = this)`, also with `this` as a default value.
    fn count_destructuring_assignment(&mut self, node: NodeId) {
        let ctx = self.ctx;
        let (target, value) = match ctx.nodes().kind(node) {
            AstKind::AssignmentExpression(assignment) => (&assignment.left, &assignment.right),
            // `[{ a } = this] = b`
            AstKind::AssignmentTargetWithDefault(target) => (&target.binding, &target.init),
            AstKind::FormalParameter(parameter) => {
                if let (BindingPattern::ObjectPattern(pattern), Some(init)) =
                    (&parameter.pattern, &parameter.initializer)
                    && is_this(init)
                {
                    let keys = pattern.properties.iter();
                    self.count_destructured(node, keys.map(|it| &it.key));
                }
                return;
            }
            AstKind::AssignmentPattern(pattern) => {
                if let BindingPattern::ObjectPattern(object) = &pattern.left
                    && is_this(&pattern.right)
                {
                    let keys = object.properties.iter();
                    self.count_destructured(node, keys.map(|it| &it.key));
                }
                return;
            }
            _ => return,
        };
        let oxc_ast::ast::AssignmentTarget::ObjectAssignmentTarget(object) = target else { return };
        if !is_this(value) {
            return;
        }
        for property in &object.properties {
            match property {
                oxc_ast::ast::AssignmentTargetProperty::AssignmentTargetPropertyIdentifier(it) => {
                    self.count_key(node, it.binding.name.as_str());
                }
                oxc_ast::ast::AssignmentTargetProperty::AssignmentTargetPropertyProperty(it) => {
                    if let PropertyKey::StaticIdentifier(key) = &it.name {
                        self.count_key(node, key.name.as_str());
                    }
                }
            }
        }
    }

    fn count_destructured<'k>(
        &mut self,
        node: NodeId,
        keys: impl Iterator<Item = &'k PropertyKey<'a>>,
    ) where
        'a: 'k,
    {
        for key in keys {
            if let PropertyKey::StaticIdentifier(key) = key {
                self.count_key(node, key.name.as_str());
            }
        }
    }

    /// A name taken out of `this` is a read.
    fn count_key(&mut self, node: NodeId, name: &str) {
        let Some(context) = self.this_context(node) else { return };
        if let Some(members) = self.classes.get_mut(&context.class) {
            let map = if context.is_static { &members.of_class } else { &members.instance };
            if let Some(&at) = map.get(name) {
                members.list[at].reads += 1;
            }
        }
    }

    fn count_member(&mut self, node: NodeId, object: &Expression<'a>, name: &str) {
        let context = match object.without_parentheses() {
            Expression::ThisExpression(_) => self.this_context(node),
            Expression::Identifier(id) => {
                let id_name = id.name.as_str();
                match self.class_named(node, id_name) {
                    Some(class) => Some(ThisContext { class, is_static: true }),
                    None => self.context_of_variable(node, id_name),
                }
            }
            _ => None,
        };
        let Some(context) = context else { return };
        let write_only = is_write(node, self.ctx);
        if let Some(members) = self.classes.get_mut(&context.class) {
            let map = if context.is_static { &members.of_class } else { &members.instance };
            if let Some(&at) = map.get(name) {
                count(&mut members.list[at], write_only);
            }
        }
    }

    /// `#name` belongs to the closest class around that has it.
    fn count_private(&mut self, node: NodeId, key: &str) {
        let parent = estree_nodes::parent(node, self.ctx).id();
        let write_only = is_write(parent, self.ctx);
        let mut inside = node;
        while let Some((scope, context)) = self.scope_around(inside) {
            if let Some(context) = context
                && let Some(members) = self.classes.get_mut(&context.class)
                && let Some(&at) = members.instance.get(key).or_else(|| members.of_class.get(key))
            {
                count(&mut members.list[at], write_only);
                return;
            }
            inside = scope;
        }
    }

    /// The closest node around that the original makes a scope for, and what `this` means there.
    fn scope_around(&self, node: NodeId) -> Option<(NodeId, Option<ThisContext>)> {
        let nodes = self.ctx.nodes();
        for ancestor in nodes.ancestors(node) {
            let id = ancestor.id();
            match ancestor.kind() {
                AstKind::Class(_) => {
                    return Some((id, Some(ThisContext { class: id, is_static: false })));
                }
                AstKind::StaticBlock(_) => {
                    let class = self.class_around(id)?;
                    return Some((id, Some(ThisContext { class, is_static: true })));
                }
                AstKind::Function(function) if function.body.is_some() => {
                    // A function in a computed key is no part of the class
                    let is_static = match estree_nodes::parent(id, self.ctx).kind() {
                        AstKind::MethodDefinition(method) if method.value.node_id() == id => {
                            Some(method.r#static)
                        }
                        AstKind::PropertyDefinition(property)
                            if property.value.as_ref().is_some_and(|it| is_expression(it, id)) =>
                        {
                            Some(property.r#static)
                        }
                        _ => None,
                    };
                    let context = match is_static {
                        Some(is_static) => {
                            self.class_around(id).map(|class| ThisContext { class, is_static })
                        }
                        // `this: ClassName` says what `this` is
                        None => function
                            .this_param
                            .as_ref()
                            .and_then(|this| this.type_annotation.as_ref())
                            .and_then(|annotation| type_name(&annotation.type_annotation))
                            .and_then(|name| self.class_named(id, name))
                            .map(|class| ThisContext { class, is_static: false }),
                    };
                    return Some((id, context));
                }
                AstKind::Program(_) => return Some((id, None)),
                _ => {}
            }
        }
        None
    }

    fn this_context(&self, node: NodeId) -> Option<ThisContext> {
        self.scope_around(node)?.1
    }

    fn class_around(&self, node: NodeId) -> Option<NodeId> {
        self.ctx
            .nodes()
            .ancestors(node)
            .find(|ancestor| matches!(ancestor.kind(), AstKind::Class(_)))
            .map(crate::AstNode::id)
    }

    /// Closest class around a node, itself included, that has this name.
    fn class_named(&self, node: NodeId, name: &str) -> Option<NodeId> {
        std::iter::once(node).chain(self.ctx.nodes().ancestor_ids(node)).find(|id| {
            matches!(self.ctx.nodes().kind(*id), AstKind::Class(class)
                    if class.id.as_ref().is_some_and(|it| it.name == name))
        })
    }

    /// What `name.member` refers to, when `name` is a variable that holds `this` or a class.
    fn context_of_variable(&self, node: NodeId, name: &str) -> Option<ThisContext> {
        let ctx = self.ctx;
        let manager = ctx.scope_manager();
        // The original takes the outermost scope of the closest node that has one
        let mut scope = manager.scope_of(node, ctx);
        while let Some(upper) = manager.scopes[scope].upper
            && manager.scopes[upper].block == manager.scopes[scope].block
        {
            scope = upper;
        }
        let variable = &manager.variables[manager.variable_by_name(scope, name)?];
        let def = variable.defs.first()?;
        if let AstKind::VariableDeclarator(declarator) = ctx.nodes().kind(def.node) {
            if !declarator.init.as_ref().is_some_and(is_this)
                || variable.references.iter().any(|reference| {
                    let reference = &manager.references[*reference];
                    reference.is_write && !reference.is_init
                })
            {
                return None;
            }
            return self.this_context(node);
        }
        if def.kind == DefinitionKind::TsEnumMember {
            return None;
        }
        let identifier = variable.identifiers.first()?.node;
        let annotation = match ctx.nodes().parent_kind(identifier) {
            AstKind::FormalParameter(parameter) => parameter.type_annotation.as_deref(),
            AstKind::CatchParameter(parameter) => parameter.type_annotation.as_deref(),
            _ => None,
        }?;
        match annotation.type_annotation.without_parenthesized() {
            TSType::TSTypeQuery(query) => {
                let TSTypeQueryExprName::IdentifierReference(expression) = &query.expr_name else {
                    return None;
                };
                let class = self.class_named(node, expression.name.as_str())?;
                Some(ThisContext { class, is_static: true })
            }
            annotation => {
                let class = self.class_named(node, type_name(annotation)?)?;
                Some(ThisContext { class, is_static: false })
            }
        }
    }
}

fn is_this(expression: &Expression) -> bool {
    matches!(expression.without_parentheses(), Expression::ThisExpression(_))
}

/// `A` in the type `A`.
fn type_name<'b>(annotation: &'b TSType) -> Option<&'b str> {
    match annotation.without_parenthesized() {
        TSType::TSTypeReference(reference) => match &reference.type_name {
            TSTypeName::IdentifierReference(name) => Some(name.name.as_str()),
            _ => None,
        },
        _ => None,
    }
}

fn count(member: &mut Member, write_only: bool) {
    if write_only {
        member.writes += 1;
    } else {
        member.reads += 1;
    }
}

/// Whether the expression only gets a value here, as `countReference` of the original decides.
fn is_write(node: NodeId, ctx: &LintContext) -> bool {
    let span = ctx.nodes().get_node(node).span();
    let parent = estree_nodes::parent(node, ctx);
    let is_statement = |node: NodeId| {
        matches!(estree_nodes::parent(node, ctx).kind(), AstKind::ExpressionStatement(_))
    };
    match parent.kind() {
        AstKind::AssignmentExpression(assignment) => {
            assignment.left.span() == span
                && (assignment.operator.is_assign() || is_statement(parent.id()))
        }
        AstKind::ForInStatement(statement) => statement.left.span() == span,
        AstKind::ForOfStatement(statement) => statement.left.span() == span,
        AstKind::AssignmentTargetWithDefault(target) => target.binding.span() == span,
        AstKind::UpdateExpression(_) => is_statement(parent.id()),
        AstKind::AssignmentTargetPropertyProperty(property) => property.binding.span() == span,
        AstKind::AssignmentTargetRest(_) | AstKind::ArrayAssignmentTarget(_) => true,
        _ => false,
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUnusedPrivateClassMembers>();
}
