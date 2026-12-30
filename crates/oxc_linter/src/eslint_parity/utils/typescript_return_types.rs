//! Which functions need no written return type, `src/util/explicitReturnTypeUtils.ts` of
//! `@typescript-eslint/eslint-plugin`.

use oxc_ast::{
    AstKind,
    ast::{
        AssignmentTarget, Expression, MethodDefinitionKind, ObjectMethodKind,
        PropertyDefinitionType, Statement, TSType, TSTypeName,
    },
};
use oxc_semantic::{AstNode, NodeId};

use super::estree_nodes;
use crate::context::LintContext;

/// Arguments of all `return` statements of a body, which may hide in blocks and loops.
pub fn collect_returns<'a, 'b>(
    body: &'b [Statement<'a>],
    returns: &mut Vec<Option<&'b Expression<'a>>>,
) {
    for statement in body {
        collect_returns_of(statement, returns);
    }
}

/// Collects the returns inside one statement, for [`collect_returns`].
fn collect_returns_of<'a, 'b>(
    statement: &'b Statement<'a>,
    returns: &mut Vec<Option<&'b Expression<'a>>>,
) {
    match statement {
        Statement::ReturnStatement(statement) => returns.push(statement.argument.as_ref()),
        Statement::BlockStatement(block) => collect_returns(&block.body, returns),
        Statement::SwitchStatement(switch) => {
            for case in &switch.cases {
                collect_returns(&case.consequent, returns);
            }
        }
        Statement::IfStatement(statement) => {
            collect_returns_of(&statement.consequent, returns);
            if let Some(alternate) = &statement.alternate {
                collect_returns_of(alternate, returns);
            }
        }
        Statement::WhileStatement(statement) => collect_returns_of(&statement.body, returns),
        Statement::DoWhileStatement(statement) => collect_returns_of(&statement.body, returns),
        Statement::ForStatement(statement) => collect_returns_of(&statement.body, returns),
        Statement::ForInStatement(statement) => collect_returns_of(&statement.body, returns),
        Statement::ForOfStatement(statement) => collect_returns_of(&statement.body, returns),
        Statement::WithStatement(statement) => collect_returns_of(&statement.body, returns),
        Statement::LabeledStatement(statement) => collect_returns_of(&statement.body, returns),
        Statement::TryStatement(statement) => {
            collect_returns(&statement.block.body, returns);
            if let Some(handler) = &statement.handler {
                collect_returns(&handler.body.body, returns);
            }
            if let Some(finalizer) = &statement.finalizer {
                collect_returns(&finalizer.body, returns);
            }
        }
        _ => {}
    }
}

/// Whether an expression, without its parentheses, is a function.
pub fn is_function_expression(expression: &Expression) -> bool {
    matches!(
        expression.without_parentheses(),
        Expression::FunctionExpression(_) | Expression::ArrowFunctionExpression(_)
    )
}

/// typescript-eslint's `doesImmediatelyReturnFunctionExpression`: a function that only hands on
/// another function.
///
/// @param `node` - A function or an arrow function.
pub fn immediately_returns_function(node: &AstNode) -> bool {
    let mut returns = Vec::new();
    match node.kind() {
        AstKind::ArrowFunctionExpression(arrow) => {
            if arrow.body.as_expression().is_some_and(is_function_expression) {
                return true;
            }
            if let Some(body) = arrow.body.as_function_body() {
                collect_returns(&body.statements, &mut returns);
            }
        }
        AstKind::Function(function) => {
            if let Some(body) = &function.body {
                collect_returns(&body.statements, &mut returns);
            }
        }
        _ => {}
    }
    !returns.is_empty()
        && returns.iter().all(|argument| argument.is_some_and(is_function_expression))
}

/// Whether a type assertion is `as const` or `<const>`.
pub fn is_const_assertion(expression: &Expression) -> bool {
    let annotation = match expression.without_parentheses() {
        Expression::TSAsExpression(assertion) => &assertion.type_annotation,
        Expression::TSTypeAssertion(assertion) => &assertion.type_annotation,
        _ => return false,
    };
    matches!(
        annotation.without_parenthesized(),
        TSType::TSTypeReference(reference) if matches!(
            &reference.type_name,
            TSTypeName::IdentifierReference(name) if name.name == "const"
        )
    )
}

/// Whether the node around gives a function its type, typescript-eslint's `isTypedParent`.
///
/// @param `callee` - The function, which is not typed as the callee of its own call.
fn is_typed_parent(parent: &AstNode, callee: Option<NodeId>) -> bool {
    match parent.kind() {
        AstKind::TSAsExpression(_)
        | AstKind::TSTypeAssertion(_)
        | AstKind::JSXExpressionContainer(_)
        | AstKind::JSXSpreadAttribute(_) => true,
        AstKind::VariableDeclarator(declarator) => declarator.type_annotation.is_some(),
        AstKind::FormalParameter(parameter) => {
            parameter.type_annotation.is_some() && parameter.initializer.is_some()
        }
        AstKind::PropertyDefinition(property) => {
            property.r#type == PropertyDefinitionType::PropertyDefinition
                && property.type_annotation.is_some()
        }
        AstKind::CallExpression(call) => {
            callee != Some(call.callee.without_parentheses().node_id())
        }
        // `[(a as Fn) = () => 1] = []`: the original counts the type of the assertion as that of the
        // parameter
        AstKind::AssignmentTargetWithDefault(target) => matches!(
            target.binding,
            AssignmentTarget::TSAsExpression(_)
                | AssignmentTarget::TSTypeAssertion(_)
                | AssignmentTarget::TSSatisfiesExpression(_)
        ),
        _ => false,
    }
}

/// Whether a function sits in an object literal that has a type, at any depth.
fn is_property_of_typed_object(node: &AstNode, ctx: &LintContext) -> bool {
    if !matches!(node.kind(), AstKind::ObjectProperty(_) | AstKind::ObjectMethodProperty(_)) {
        return false;
    }
    let object = ctx.nodes().parent_node(node.id());
    if !matches!(object.kind(), AstKind::ObjectExpression(_)) {
        return false;
    }
    let around = estree_nodes::parent(object.id(), ctx);
    is_typed_parent(around, None) || is_property_of_typed_object(around, ctx)
}

/// typescript-eslint's `isTypedFunctionExpression`: the code around the function types it.
pub fn is_typed_function_expression(node: &AstNode, ctx: &LintContext) -> bool {
    let parent = estree_nodes::parent(node.id(), ctx);
    is_typed_parent(parent, Some(node.id()))
        || is_property_of_typed_object(parent, ctx)
        || matches!(parent.kind(), AstKind::NewExpression(_))
}

/// Whether an arrow function returns nothing but `… as const`, maybe with `satisfies`.
pub fn returns_const_assertion(node: &AstNode) -> bool {
    let AstKind::ArrowFunctionExpression(arrow) = node.kind() else { return false };
    let Some(mut body) = arrow.body.as_expression() else { return false };
    while let Expression::TSSatisfiesExpression(satisfies) = body.without_parentheses() {
        body = &satisfies.expression;
    }
    is_const_assertion(body)
}

/// The end of typescript-eslint's `checkFunctionReturnType`: whether a function needs no return
/// type.
pub fn is_valid_function_return_type(
    node: &AstNode,
    allow_higher_order: bool,
    ctx: &LintContext,
) -> bool {
    if allow_higher_order && immediately_returns_function(node) {
        return true;
    }
    let has_return_type = match node.kind() {
        AstKind::ArrowFunctionExpression(arrow) => arrow.return_type.is_some(),
        AstKind::Function(function) => function.return_type.is_some(),
        _ => false,
    };
    has_return_type
        || match estree_nodes::parent(node.id(), ctx).kind() {
            AstKind::MethodDefinition(method) => {
                matches!(method.kind, MethodDefinitionKind::Constructor | MethodDefinitionKind::Set)
            }
            AstKind::ObjectMethodProperty(method) => method.kind == ObjectMethodKind::Set,
            _ => false,
        }
}

/// typescript-eslint's `ancestorHasReturnType`: whether a returned function takes its type from a
/// function around it.
pub fn ancestor_has_return_type(node: &AstNode, ctx: &LintContext) -> bool {
    let parent = estree_nodes::parent(node.id(), ctx);
    // The original takes the value of a property, which is the function itself
    let mut ancestor = match parent.kind() {
        AstKind::ObjectProperty(property) => {
            ctx.nodes().get_node(property.value.without_parentheses().node_id())
        }
        AstKind::ObjectMethodProperty(method) => ctx.nodes().get_node(method.value.node_id.get()),
        _ => parent,
    };
    match ancestor.kind() {
        AstKind::ReturnStatement(_) => {}
        AstKind::ArrowFunctionExpression(arrow) if arrow.body.as_expression().is_some() => {}
        _ => return false,
    }
    loop {
        match ancestor.kind() {
            AstKind::ArrowFunctionExpression(arrow) => {
                if arrow.return_type.is_some() {
                    return true;
                }
            }
            AstKind::Function(function) => {
                // Only functions with a body are functions in ESTree
                if function.body.is_some() && function.return_type.is_some() {
                    return true;
                }
            }
            AstKind::VariableDeclarator(declarator) => return declarator.type_annotation.is_some(),
            AstKind::PropertyDefinition(property)
                if property.r#type == PropertyDefinitionType::PropertyDefinition =>
            {
                return property.type_annotation.is_some();
            }
            AstKind::ExpressionStatement(_) | AstKind::Program(_) => return false,
            _ => {}
        }
        ancestor = ctx.nodes().parent_node(ancestor.id());
    }
}
