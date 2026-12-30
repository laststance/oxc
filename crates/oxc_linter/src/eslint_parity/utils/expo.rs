//! Helpers that the `expo` rules share.

use oxc_ast::ast::Expression;

/// Whether `expression` reads `process.env`, also written as `process[env]`.
///
/// `expo/no-dynamic-env-var` and `expo/no-env-var-destructuring` call it. An optional chain is a
/// `ChainExpression` around the member, so it does not count.
pub fn is_process_env(expression: &Expression<'_>) -> bool {
    let (object, property) = match expression.without_parentheses() {
        Expression::StaticMemberExpression(member) => (&member.object, &member.property.name),
        Expression::ComputedMemberExpression(member) => {
            let Expression::Identifier(property) = member.expression.without_parentheses() else {
                return false;
            };
            (&member.object, &property.name)
        }
        _ => return false,
    };
    *property == "env"
        && matches!(object.without_parentheses(), Expression::Identifier(object) if object.name == "process")
}
