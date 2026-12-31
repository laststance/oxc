//! A quick look for code that nothing can reach.
//!
//! The code paths of a file tell this exactly, but they take a walk through all of it. Most files have
//! no such code, and then `no-unreachable` has nothing to report. An answer of `true` means nothing:
//! only the code paths know. An answer of `false` is certain.

use oxc_ast::{
    AstKind,
    ast::{Expression, Statement},
};

use crate::context::LintContext;

/// Whether something in the file can stand where no path of the code leads.
///
/// `FileCache` keeps the answer.
pub fn find_may_have_dead_code(ctx: &LintContext) -> bool {
    ctx.nodes().iter().any(|node| match node.kind() {
        AstKind::Program(program) => is_cut(&program.body),
        AstKind::FunctionBody(body) => is_cut(&body.statements),
        AstKind::BlockStatement(block) => is_cut(&block.body),
        AstKind::StaticBlock(block) => is_cut(&block.body),
        AstKind::TSModuleBlock(block) => is_cut(&block.body),
        AstKind::SwitchCase(case) => is_cut(&case.consequent),
        // A `return` in the block leads to no `catch`, unless an error can happen before it
        AstKind::TryStatement(statement) => statement.block.body.iter().any(can_end),
        // The test and the update run after the body
        AstKind::DoWhileStatement(statement) => can_end(&statement.body),
        AstKind::ForStatement(statement) => can_end(&statement.body),
        // Without a call of `super`, the fields of the class never get a value
        AstKind::Class(class) => class.heritage.is_some(),
        _ => false,
    })
}

/// Whether a statement in front of the last one can be the end of all paths.
fn is_cut(statements: &[Statement]) -> bool {
    statements.split_last().is_some_and(|(_, before)| before.iter().any(can_end))
}

/// Whether the code behind the statement can be out of reach.
fn can_end(statement: &Statement) -> bool {
    match statement {
        Statement::ReturnStatement(_)
        | Statement::ThrowStatement(_)
        | Statement::BreakStatement(_)
        | Statement::ContinueStatement(_) => true,
        Statement::BlockStatement(block) => block.body.iter().any(can_end),
        // Both ways have to end
        Statement::IfStatement(statement) => {
            can_end(&statement.consequent) && statement.alternate.as_ref().is_some_and(can_end)
        }
        Statement::LabeledStatement(statement) => can_end(&statement.body),
        Statement::WithStatement(statement) => can_end(&statement.body),
        // Without a `default`, a value can match no case
        Statement::SwitchStatement(statement) => {
            statement.cases.iter().any(|case| case.test.is_none())
                && statement.cases.iter().any(|case| case.consequent.iter().any(can_end))
        }
        Statement::TryStatement(statement) => {
            statement.block.body.iter().any(can_end)
                || statement.finalizer.as_ref().is_some_and(|it| it.body.iter().any(can_end))
        }
        Statement::WhileStatement(statement) => is_literal(&statement.test),
        Statement::DoWhileStatement(statement) => {
            can_end(&statement.body) || is_literal(&statement.test)
        }
        Statement::ForStatement(statement) => statement.test.as_ref().is_none_or(is_literal),
        _ => false,
    }
}

/// Whether a loop with this test can run forever.
fn is_literal(test: &Expression) -> bool {
    test.without_parentheses().is_literal()
}
