//! ESLint core logic behind the `@typescript-eslint` rules of this half that extend a core rule.
//!
//! The core versions in `rules/eslint/` can call the same functions. What the TypeScript rule
//! adds on top stays in its own file.

use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{
        Argument, BindingPattern, Class, ClassBody, ClassElement, Expression, ExpressionStatement,
        MethodDefinition, MethodDefinitionKind, MethodDefinitionType, PropertyDefinitionType,
        Statement, TSAccessibility, VariableDeclarationKind,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_parser::Kind;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};
use oxc_syntax::operator::UnaryOperator;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        ast_utils::get_static_property_name,
        ecma_regex::EcmaRegex,
        estree::nodes_at,
        node_ignore::NodeIgnore,
        scope_manager::{DefinitionKind, ReferenceIndex, ScopeManager},
        typescript_b::estree_parent,
    },
    fixer::{FixKind, RuleFixer},
};

/// `no-dupe-class-members`: reports a name that the class body already has.
///
/// @param `skip` - Members that the rule never looks at.
pub fn check_duplicate_members(
    body: &ClassBody,
    ctx: &LintContext,
    skip: impl Fn(&ClassElement) -> bool,
) {
    // Per name and `static`: whether a field or method, a getter, and a setter have it
    let mut names: FxHashMap<(String, bool), [bool; 3]> = FxHashMap::default();
    for element in &body.body {
        let (key, is_static, kind) = match element {
            ClassElement::MethodDefinition(method)
                if method.r#type == MethodDefinitionType::MethodDefinition
                    && method.value.body.is_some() =>
            {
                let kind = match method.kind {
                    MethodDefinitionKind::Constructor => continue,
                    MethodDefinitionKind::Method => 0,
                    MethodDefinitionKind::Get => 1,
                    MethodDefinitionKind::Set => 2,
                };
                (&method.key, method.r#static, kind)
            }
            ClassElement::PropertyDefinition(property)
                if property.r#type == PropertyDefinitionType::PropertyDefinition =>
            {
                (&property.key, property.r#static, 0)
            }
            _ => continue,
        };
        if skip(element) {
            continue;
        }
        let Some(name) = get_static_property_name(key) else { continue };
        let state = names.entry((name.clone(), is_static)).or_default();
        // A getter and a setter of one name belong together
        let is_duplicate = match kind {
            1 => state[0] || state[1],
            2 => state[0] || state[2],
            _ => state.contains(&true),
        };
        state[kind] = true;
        if is_duplicate {
            ctx.diagnostic(
                OxcDiagnostic::warn(format!("Duplicate name '{name}'.")).with_label(key.span()),
            );
        }
    }
}

/// `no-useless-constructor`: reports a constructor that does what the class does without it.
///
/// @param `class` - The class that holds the method.
pub fn check_useless_constructor<'a>(
    method: &MethodDefinition<'a>,
    class: &Class<'a>,
    ctx: &LintContext<'a>,
) {
    let has_super_class = class.heritage.is_some();
    if method.kind != MethodDefinitionKind::Constructor
        || method.r#type != MethodDefinitionType::MethodDefinition
        || match method.accessibility {
            Some(TSAccessibility::Protected | TSAccessibility::Private) => true,
            Some(TSAccessibility::Public) => has_super_class,
            None => false,
        }
    {
        return;
    }
    let params = &method.value.params;
    if params.items.iter().any(|param| !param.decorators.is_empty() || param.has_modifier())
        || params.rest.as_ref().is_some_and(|rest| !rest.decorators.is_empty())
    {
        return;
    }
    let Some(body) = &method.value.body else { return };
    let is_useless = if has_super_class {
        body.directives.is_empty() && is_redundant_super_call(method, &body.statements)
    } else {
        body.directives.is_empty() && body.statements.is_empty()
    };
    if !is_useless {
        return;
    }
    let source_code = ctx.source_code();
    let span = method.span;
    let paren = source_code.tokens_in(span).iter().find(|token| token.kind() == Kind::LParen);
    let Some(end) = paren.and_then(|paren| source_code.token_before(paren.start())) else { return };
    let needs_semicolon = source_code.token_after(span.end).is_some_and(|next| {
        matches!(next.kind(), Kind::LBrack | Kind::Star)
            || matches!(source_code.value(next), "in" | "instanceof")
    }) && needs_semicolon_in_class_body(span.start, ctx);
    let fixer = RuleFixer::new(FixKind::Suggestion, ctx);
    ctx.diagnostic_with_suggestions(
        OxcDiagnostic::warn("Useless constructor.").with_label(Span::new(span.start, end.end())),
        [fixer
            .replace(span, if needs_semicolon { ";" } else { "" })
            .with_message("Remove the constructor.")],
    );
}

/// ESTree parameters of the constructor, `this` first.
fn is_redundant_super_call(method: &MethodDefinition, body: &[Statement]) -> bool {
    let [Statement::ExpressionStatement(statement)] = body else { return false };
    let Expression::CallExpression(call) = statement.expression.without_parentheses() else {
        return false;
    };
    if !matches!(call.callee.without_parentheses(), Expression::Super(_)) {
        return false;
    }
    let params = &method.value.params;
    // Each parameter is a plain name, or `...` in front of anything
    let mut names: Vec<(Option<&str>, bool)> =
        method.value.this_param.iter().map(|_| (Some("this"), false)).collect();
    for param in &params.items {
        match &param.pattern {
            BindingPattern::BindingIdentifier(id) if param.initializer.is_none() => {
                names.push((Some(id.name.as_str()), false));
            }
            _ => return false,
        }
    }
    if let Some(rest) = &params.rest {
        let name = match &rest.rest.argument {
            BindingPattern::BindingIdentifier(id) => Some(id.name.as_str()),
            _ => None,
        };
        names.push((name, true));
    }
    let identifier = |expression: &Expression| match expression.without_parentheses() {
        Expression::Identifier(id) => Some(id.name.to_string()),
        _ => None,
    };
    // `super(...arguments)` passes everything on
    if let [Argument::SpreadElement(spread)] = call.arguments.as_slice()
        && identifier(&spread.argument).as_deref() == Some("arguments")
    {
        return true;
    }
    names.len() == call.arguments.len()
        && names.iter().zip(&call.arguments).all(|((name, is_rest), argument)| {
            let argument = match argument {
                Argument::SpreadElement(spread) if *is_rest => Some(&spread.argument),
                Argument::SpreadElement(_) => None,
                _ if *is_rest => None,
                argument => argument.as_expression(),
            };
            name.is_some() && argument.and_then(identifier).as_deref() == *name
        })
}

/// `astUtils.needsPrecedingSemicolon` for a member that gives way to the next one.
fn needs_semicolon_in_class_body(start: u32, ctx: &LintContext) -> bool {
    let source_code = ctx.source_code();
    let Some(previous) = source_code.token_before(start) else { return false };
    if matches!(
        previous.kind(),
        Kind::Colon | Kind::Semicolon | Kind::LCurly | Kind::Arrow | Kind::Plus2 | Kind::Minus2
    ) {
        return false;
    }
    let offset = previous.start();
    let Some(node) = nodes_at(ctx, &[offset]).pop().flatten() else { return true };
    let kinds = || std::iter::once(node.kind()).chain(ctx.nodes().ancestor_kinds(node.id()));
    // A type ends here, or a member without a body
    if kinds().any(|kind| {
        matches!(
            kind,
            AstKind::TSTypeAnnotation(_)
                | AstKind::TSAsExpression(_)
                | AstKind::TSSatisfiesExpression(_)
        )
    }) {
        return false;
    }
    // The name of a field without a value, also as `[name]`
    let is_bare_key = kinds().find_map(|kind| match kind {
        AstKind::PropertyDefinition(property) => Some(
            property.value.is_none()
                && (property.key.span().contains_inclusive(previous.span())
                    || previous.kind() == Kind::RBrack),
        ),
        AstKind::AccessorProperty(property) => Some(
            property.value.is_none()
                && (property.key.span().contains_inclusive(previous.span())
                    || previous.kind() == Kind::RBrack),
        ),
        _ => None,
    });
    if is_bare_key == Some(true) {
        return false;
    }
    match previous.kind() {
        Kind::RCurly => match node.kind() {
            AstKind::ObjectExpression(_) => true,
            AstKind::ClassBody(_) => matches!(
                ctx.nodes().parent_kind(node.id()),
                AstKind::Class(class) if class.is_expression()
            ),
            AstKind::FunctionBody(_) => {
                let function = ctx.nodes().parent_node(node.id());
                matches!(function.kind(), AstKind::Function(it) if it.is_expression())
                    && !matches!(
                        ctx.nodes().parent_kind(function.id()),
                        AstKind::MethodDefinition(_)
                    )
            }
            _ => false,
        },
        _ => true,
    }
}

/// Options of the core `no-unused-expressions`.
#[derive(Debug, Default, Clone, Copy)]
pub struct UnusedExpressionOptions {
    pub allow_short_circuit: bool,
    pub allow_ternary: bool,
    pub allow_tagged_templates: bool,
    pub enforce_for_jsx: bool,
    pub ignore_directives: bool,
}

impl UnusedExpressionOptions {
    /// Whether the value of the expression has no use as a statement. The core rule's `Checker`.
    pub fn is_disallowed(self, expression: &Expression) -> bool {
        match expression.without_parentheses() {
            Expression::ArrayExpression(_)
            | Expression::ArrowFunctionExpression(_)
            | Expression::BinaryExpression(_)
            | Expression::PrivateInExpression(_)
            | Expression::ClassExpression(_)
            | Expression::FunctionExpression(_)
            | Expression::Identifier(_)
            | Expression::BooleanLiteral(_)
            | Expression::NullLiteral(_)
            | Expression::NumericLiteral(_)
            | Expression::BigIntLiteral(_)
            | Expression::RegExpLiteral(_)
            | Expression::StringLiteral(_)
            | Expression::ComputedMemberExpression(_)
            | Expression::StaticMemberExpression(_)
            | Expression::PrivateFieldExpression(_)
            | Expression::ImportMeta(_)
            | Expression::NewTarget(_)
            | Expression::ObjectExpression(_)
            | Expression::SequenceExpression(_)
            | Expression::TemplateLiteral(_)
            | Expression::ThisExpression(_) => true,
            Expression::ChainExpression(chain) => {
                chain.expression.as_member_expression().is_some()
                    || matches!(&chain.expression, oxc_ast::ast::ChainElement::TSNonNullExpression(it)
                        if self.is_disallowed(&it.expression))
            }
            Expression::ConditionalExpression(conditional) => {
                !self.allow_ternary
                    || self.is_disallowed(&conditional.consequent)
                    || self.is_disallowed(&conditional.alternate)
            }
            Expression::LogicalExpression(logical) => {
                !self.allow_short_circuit || self.is_disallowed(&logical.right)
            }
            Expression::JSXElement(_) | Expression::JSXFragment(_) => self.enforce_for_jsx,
            Expression::TaggedTemplateExpression(_) => !self.allow_tagged_templates,
            Expression::UnaryExpression(unary) => {
                !matches!(unary.operator, UnaryOperator::Void | UnaryOperator::Delete)
            }
            Expression::TSAsExpression(it) => self.is_disallowed(&it.expression),
            Expression::TSTypeAssertion(it) => self.is_disallowed(&it.expression),
            Expression::TSNonNullExpression(it) => self.is_disallowed(&it.expression),
            Expression::TSInstantiationExpression(it) => self.is_disallowed(&it.expression),
            _ => false,
        }
    }

    /// Reports the statement if `expression` is of no use there.
    ///
    /// @param `expression` - What stands for the statement's expression, which the TypeScript rule
    /// unwraps first.
    pub fn check(
        self,
        node: &AstNode,
        statement: &ExpressionStatement,
        expression: &Expression,
        ctx: &LintContext,
    ) {
        if !self.is_disallowed(expression)
            || (self.ignore_directives && is_in_directive_prologue(node, ctx))
        {
            return;
        }
        ctx.diagnostic(
            OxcDiagnostic::warn(
                "Expected an assignment or function call and instead saw an expression.",
            )
            .with_label(statement.span),
        );
    }
}

/// Whether only string statements stand in front of this one in a file or a function body, and it
/// is one itself.
fn is_in_directive_prologue(node: &AstNode, ctx: &LintContext) -> bool {
    let statements = match estree_parent(node.id(), ctx).kind() {
        AstKind::Program(program) => &program.body,
        AstKind::FunctionBody(body) => &body.statements,
        _ => return false,
    };
    statements
        .iter()
        .take_while(|statement| {
            matches!(statement, Statement::ExpressionStatement(it)
                if matches!(it.expression.without_parentheses(), Expression::StringLiteral(_)))
        })
        .any(|statement| statement.span() == node.span())
}

/// Options of the core `no-magic-numbers`.
#[derive(Debug, Default, Clone)]
pub struct MagicNumberOptions {
    pub detect_objects: bool,
    pub enforce_const: bool,
    pub ignore: Vec<MagicNumber>,
    pub ignore_array_indexes: bool,
    pub ignore_default_values: bool,
    pub ignore_class_field_initial_values: bool,
    pub ignore_enums: bool,
    pub ignore_numeric_literal_types: bool,
    pub ignore_readonly_class_properties: bool,
    pub ignore_type_indexes: bool,
}

/// The value of a number or bigint literal, with the sign that stands in front of it.
#[derive(Debug, Clone, PartialEq)]
pub enum MagicNumber {
    Number(f64),
    /// Whether it is below zero, and its digits in base 10.
    BigInt(bool, String),
}

impl MagicNumber {
    /// Reads an entry of the `ignore` option, such as `1` or `"-1n"`.
    pub fn from_option(value: &serde_json::Value) -> Option<Self> {
        if let Some(number) = value.as_f64() {
            return Some(Self::Number(number));
        }
        let digits = value.as_str()?.strip_suffix('n')?;
        let (is_negative, digits) = match digits.strip_prefix('-') {
            Some(digits) => (true, digits),
            None => (false, digits.strip_prefix('+').unwrap_or(digits)),
        };
        if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        Some(Self::bigint(is_negative, digits))
    }

    fn bigint(is_negative: bool, digits: &str) -> Self {
        // `-0n` is `0n`
        Self::BigInt(is_negative && digits != "0", digits.to_string())
    }

    /// The literal, negated if asked.
    pub fn of_literal(literal: AstKind, negate: bool) -> Option<Self> {
        match literal {
            AstKind::NumericLiteral(literal) => {
                Some(Self::Number(if negate { -literal.value } else { literal.value }))
            }
            AstKind::BigIntLiteral(literal) => Some(Self::bigint(negate, &literal.value)),
            _ => None,
        }
    }

    /// Whether the value can be the index of an array.
    fn is_array_index(&self) -> bool {
        const MAX_ARRAY_LENGTH: u64 = 4_294_967_295;
        match self {
            #[expect(clippy::cast_precision_loss, reason = "the constant is exact")]
            Self::Number(value) => {
                value.fract() == 0.0 && *value >= 0.0 && *value < MAX_ARRAY_LENGTH as f64
            }
            Self::BigInt(is_negative, digits) => {
                !is_negative && digits.parse::<u64>().is_ok_and(|value| value < MAX_ARRAY_LENGTH)
            }
        }
    }
}

/// Closest node around that is no union or intersection type.
pub fn outside_unions<'c, 'a>(node: NodeId, ctx: &'c LintContext<'a>) -> &'c AstNode<'a> {
    let mut parent = estree_parent(node, ctx);
    while matches!(parent.kind(), AstKind::TSUnionType(_) | AstKind::TSIntersectionType(_)) {
        parent = estree_parent(parent.id(), ctx);
    }
    parent
}

/// `no-magic-numbers`: reports a number that has no name.
///
/// @param `node` - A `NumericLiteral` or `BigIntLiteral`.
pub fn check_magic_number(node: &AstNode, options: &MagicNumberOptions, ctx: &LintContext) {
    let mut full = node;
    let mut parent = estree_parent(node.id(), ctx);
    let mut sign = "";
    if let AstKind::UnaryExpression(unary) = parent.kind()
        && matches!(unary.operator, UnaryOperator::UnaryNegation | UnaryOperator::UnaryPlus)
    {
        sign = unary.operator.as_str();
        full = parent;
        parent = estree_parent(full.id(), ctx);
    }
    let Some(value) = MagicNumber::of_literal(node.kind(), sign == "-") else { return };
    if options.ignore.contains(&value) {
        return;
    }
    let span = full.span();
    let is_full = |expression: &Expression| expression.without_parentheses().span() == span;
    let is_ignored = match parent.kind() {
        AstKind::FormalParameter(param) => {
            options.ignore_default_values && param.initializer.as_deref().is_some_and(is_full)
        }
        AstKind::AssignmentPattern(pattern) => {
            options.ignore_default_values && is_full(&pattern.right)
        }
        AstKind::AssignmentTargetWithDefault(target) => {
            options.ignore_default_values && is_full(&target.init)
        }
        AstKind::AssignmentTargetPropertyIdentifier(property) => {
            options.ignore_default_values && property.init.as_ref().is_some_and(is_full)
        }
        AstKind::PropertyDefinition(property)
            if property.r#type == PropertyDefinitionType::PropertyDefinition =>
        {
            (options.ignore_class_field_initial_values
                && property.value.as_ref().is_some_and(is_full))
                || (options.ignore_readonly_class_properties && property.readonly)
        }
        AstKind::TSEnumMember(_) => options.ignore_enums,
        AstKind::CallExpression(call) => {
            call.arguments.get(1).and_then(Argument::as_expression).is_some_and(is_full)
                && is_parse_int(&call.callee)
        }
        AstKind::JSXExpressionContainer(_)
        | AstKind::JSXSpreadChild(_)
        | AstKind::JSXSpreadAttribute(_) => true,
        AstKind::ComputedMemberExpression(member) => {
            options.ignore_array_indexes && is_full(&member.expression) && value.is_array_index()
        }
        _ => false,
    };
    if is_ignored
        || (options.ignore_numeric_literal_types && is_in_type_alias(parent, ctx))
        || (options.ignore_type_indexes
            && matches!(outside_unions(parent.id(), ctx).kind(), AstKind::TSIndexedAccessType(_)))
    {
        return;
    }
    let report = |message: String| {
        ctx.diagnostic(OxcDiagnostic::warn(message).with_label(span));
    };
    if matches!(parent.kind(), AstKind::VariableDeclarator(_)) {
        let is_const = matches!(
            ctx.nodes().parent_kind(parent.id()),
            AstKind::VariableDeclaration(declaration)
                if declaration.kind == VariableDeclarationKind::Const
        );
        if options.enforce_const && !is_const {
            report("Number constants declarations must use 'const'.".to_string());
        }
        return;
    }
    let is_allowed_parent = !options.detect_objects
        && match parent.kind() {
            AstKind::ObjectExpression(_)
            | AstKind::ObjectProperty(_)
            | AstKind::ObjectMethodProperty(_)
            | AstKind::BindingProperty(_)
            | AstKind::AssignmentTargetPropertyProperty(_) => true,
            AstKind::AssignmentExpression(assignment) => !matches!(
                assignment.left,
                oxc_ast::ast::AssignmentTarget::AssignmentTargetIdentifier(_)
            ),
            _ => false,
        };
    if !is_allowed_parent {
        report(format!("No magic number: {sign}{}.", ctx.source_range(node.span())));
    }
}

/// Whether the parent of a number is a member of a type alias, also inside unions.
fn is_in_type_alias(parent: &AstNode, ctx: &LintContext) -> bool {
    let mut above = estree_parent(parent.id(), ctx);
    while matches!(above.kind(), AstKind::TSUnionType(_)) {
        above = estree_parent(above.id(), ctx);
    }
    matches!(above.kind(), AstKind::TSTypeAliasDeclaration(_))
}

/// Whether this is `parseInt` or `Number.parseInt`, whose second argument is a radix.
fn is_parse_int(callee: &Expression) -> bool {
    let callee = callee.without_parentheses();
    if let Expression::Identifier(id) = callee {
        return id.name == "parseInt";
    }
    let member = match callee {
        Expression::ChainExpression(chain) => chain.expression.as_member_expression(),
        _ => callee.as_member_expression(),
    };
    member.is_some_and(|member| {
        matches!(member.object().without_parentheses(), Expression::Identifier(id) if id.name == "Number")
            && member.static_property_name().is_some_and(|name| name == "parseInt")
    })
}

/// What a `no-loop-func` rule does beyond finding unsafe references.
#[derive(Debug, Clone, Copy)]
pub struct LoopFunctionOptions {
    /// The TypeScript rule lets a reference from a type pass.
    pub allows_type_references: bool,
    /// The core rule names each variable once.
    pub names_once: bool,
}

/// `no-loop-func`: reports functions in loops that read a variable which the loop may change.
///
/// Both versions of the rule call it once per file.
pub fn check_loop_functions(options: LoopFunctionOptions, ctx: &LintContext) {
    let mut skipped = FxHashSet::default();
    // Source order, so an immediately invoked function is skipped before its inner ones
    for node in ctx.nodes() {
        match node.kind() {
            AstKind::Function(function) if function.body.is_some() => {}
            AstKind::ArrowFunctionExpression(_) => {}
            _ => continue,
        }
        check_loop_function(node, options, &mut skipped, ctx);
    }
}

/// Closest loop around a node, within its function.
fn containing_loop<'c, 'a>(
    node: NodeId,
    skipped: &FxHashSet<NodeId>,
    ctx: &'c LintContext<'a>,
) -> Option<&'c AstNode<'a>> {
    let mut current = ctx.nodes().get_node(node);
    while !matches!(current.kind(), AstKind::Program(_)) {
        let parent = ctx.nodes().parent_node(current.id());
        let span = current.span();
        match parent.kind() {
            AstKind::WhileStatement(_) | AstKind::DoWhileStatement(_) => return Some(parent),
            AstKind::ForStatement(it) => {
                if it.init.as_ref().is_none_or(|init| init.span() != span) {
                    return Some(parent);
                }
            }
            AstKind::ForInStatement(it) => {
                if it.right.span() != span {
                    return Some(parent);
                }
            }
            AstKind::ForOfStatement(it) => {
                if it.right.span() != span {
                    return Some(parent);
                }
            }
            AstKind::ArrowFunctionExpression(_) if !skipped.contains(&parent.id()) => {
                return None;
            }
            AstKind::Function(function)
                if function.body.is_some() && !skipped.contains(&parent.id()) =>
            {
                return None;
            }
            _ => {}
        }
        current = parent;
    }
    None
}

fn check_loop_function<'a>(
    node: &AstNode<'a>,
    options: LoopFunctionOptions,
    skipped: &mut FxHashSet<NodeId>,
    ctx: &LintContext<'a>,
) {
    let Some(loop_node) = containing_loop(node.id(), skipped, ctx) else { return };
    let manager = ctx.scope_manager();
    let through = &manager.scopes[manager.scope_of(node.id(), ctx)].through;
    let (is_plain, id) = match node.kind() {
        AstKind::Function(function) => (
            !function.r#async && !function.generator,
            function.is_expression().then_some(function.id.as_ref()).flatten(),
        ),
        AstKind::ArrowFunctionExpression(arrow) => (!arrow.r#async, None),
        _ => return,
    };
    let is_iife = matches!(estree_parent(node.id(), ctx).kind(), AstKind::CallExpression(call)
        if call.callee.without_parentheses().span() == node.span());
    if is_plain && is_iife {
        let calls_itself = id.is_some_and(|id| {
            through
                .iter()
                .any(|reference| manager.references[*reference].identifier.name == id.name)
        });
        if !calls_itself {
            skipped.insert(node.id());
            return;
        }
    }
    let mut names: Vec<&str> = through
        .iter()
        .copied()
        .filter(|reference| {
            manager.references[*reference].resolved.is_some()
                && !is_safe(loop_node, *reference, options, skipped, manager, ctx)
        })
        .map(|reference| manager.references[reference].identifier.name)
        .collect();
    if options.names_once {
        let mut seen = FxHashSet::default();
        names.retain(|name| seen.insert(*name));
    }
    if names.is_empty() {
        return;
    }
    ctx.diagnostic(
        OxcDiagnostic::warn(format!(
            "Function declared in a loop contains unsafe references to variable(s) '{}'.",
            names.join("', '")
        ))
        .with_label(node.span()),
    );
}

/// Whether the variable keeps its value while the function can run.
fn is_safe(
    loop_node: &AstNode,
    reference: ReferenceIndex,
    options: LoopFunctionOptions,
    skipped: &FxHashSet<NodeId>,
    manager: &ScopeManager,
    ctx: &LintContext,
) -> bool {
    let reference = &manager.references[reference];
    if options.allows_type_references && reference.is_type_reference() {
        return true;
    }
    let Some(variable) = reference.resolved else { return false };
    let variable = &manager.variables[variable];
    let declaration =
        variable.defs.first().filter(|def| def.kind == DefinitionKind::Variable).and_then(|def| {
            match ctx.nodes().parent_kind(def.node) {
                AstKind::VariableDeclaration(declaration) => Some(declaration),
                _ => None,
            }
        });
    let mut block_declaration = None;
    if let Some(declaration) = declaration {
        match declaration.kind {
            VariableDeclarationKind::Const
            | VariableDeclarationKind::Using
            | VariableDeclarationKind::AwaitUsing => return true,
            VariableDeclarationKind::Let => {
                let span = loop_node.span();
                if declaration.span.start > span.start && declaration.span.end < span.end {
                    return true;
                }
                block_declaration = Some(declaration.span);
            }
            VariableDeclarationKind::Var => {}
        }
    }
    // Start of the outermost loop that does not hold the `let`
    let border = block_declaration.map_or(0, |span| span.end);
    let mut top = loop_node;
    let mut current = Some(loop_node);
    while let Some(node) = current
        && node.span().start >= border
    {
        top = node;
        current = containing_loop(node.id(), skipped, ctx);
    }
    let border = top.span().start;
    let variable_scope = manager.scopes[variable.scope].variable_scope;
    variable.references.iter().all(|reference| {
        let reference = &manager.references[*reference];
        !reference.is_write
            || (variable_scope == manager.scopes[reference.from].variable_scope
                && reference.identifier.span.start < border)
    })
}

/// The restrictions of the core `no-restricted-imports`, read from its options.
#[derive(Debug, Default, Clone)]
pub struct RestrictedImports {
    paths: FxHashMap<String, Vec<RestrictedPath>>,
    patterns: Vec<RestrictedPattern>,
}

/// One entry of `paths`.
#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
pub struct RestrictedPath {
    /// The module.
    name: String,
    /// What to add to the report.
    message: Option<String>,
    /// The only names that may not be imported.
    import_names: Option<Vec<String>>,
    /// The only names that may be imported.
    allow_import_names: Option<Vec<String>>,
    /// Whether an import of types only is allowed.
    allow_type_imports: bool,
}

/// An entry of `paths`, which can be the name alone.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum PathOption {
    Name(String),
    Path(RestrictedPath),
}

/// One entry of `patterns`, as the config writes it.
#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
pub struct PatternOption {
    /// Lines in the style of `.gitignore`.
    group: Option<Vec<String>>,
    /// A regular expression for the module, instead of `group`.
    regex: Option<String>,
    /// What to add to the report.
    message: Option<String>,
    case_sensitive: bool,
    /// The only names that may not be imported.
    import_names: Option<Vec<String>>,
    /// The names that may not be imported.
    import_name_pattern: Option<String>,
    /// The only names that may be imported.
    allow_import_names: Option<Vec<String>>,
    /// The names that may be imported.
    allow_import_name_pattern: Option<String>,
    /// Whether an import of types only is allowed.
    allow_type_imports: bool,
}

impl PatternOption {
    /// What the TypeScript rule asks before it lets types pass: `group` and `regex` on their own.
    pub fn matchers(&self) -> Result<Vec<ModuleMatcher>, String> {
        let mut matchers = vec![];
        if let Some(group) = &self.group {
            let lines = NodeIgnore::with_case(group, !self.case_sensitive)?;
            matchers.push(ModuleMatcher::Lines(lines));
        }
        if let Some(regex) = self.regex.as_ref().filter(|regex| !regex.is_empty()) {
            let flags = if self.case_sensitive { "u" } else { "iu" };
            matchers.push(ModuleMatcher::Regex(EcmaRegex::new(regex, flags)?));
        }
        Ok(matchers)
    }
}

/// The `patterns` option, which can be plain lines of `.gitignore`.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum PatternsOption {
    Lines(Vec<String>),
    Patterns(Vec<PatternOption>),
}

/// The options written as one object.
#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default)]
pub struct PathsAndPatterns {
    paths: Option<Vec<PathOption>>,
    patterns: Option<PatternsOption>,
}

/// All option shapes: a list of paths, or one object.
#[expect(dead_code, reason = "only the config schema reads this type")]
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum RestrictedImportsOptions {
    Paths(Vec<PathOption>),
    Object((PathsAndPatterns,)),
}

#[derive(Debug, Clone)]
struct RestrictedPattern {
    modules: ModuleMatcher,
    message: Option<String>,
    import_names: Option<Vec<String>>,
    import_name_pattern: Option<NamePattern>,
    allow_import_names: Option<Vec<String>>,
    allow_import_name_pattern: Option<NamePattern>,
    allow_type_imports: bool,
}

/// Which modules an entry of `patterns` is about.
#[derive(Debug, Clone)]
pub enum ModuleMatcher {
    Lines(NodeIgnore),
    Regex(EcmaRegex),
}

impl ModuleMatcher {
    pub fn is_match(&self, module: &str) -> bool {
        match self {
            Self::Lines(lines) => lines.ignores(module),
            Self::Regex(regex) => regex.is_match(module),
        }
    }
}

/// A regular expression of an option, with the text it has in a message.
#[derive(Debug, Clone)]
struct NamePattern {
    regex: EcmaRegex,
    text: String,
}

impl NamePattern {
    /// An empty pattern counts as missing, as the original tests for a truthy value.
    fn new(pattern: Option<&String>) -> Result<Option<Self>, String> {
        let Some(pattern) = pattern.filter(|pattern| !pattern.is_empty()) else { return Ok(None) };
        Ok(Some(Self { regex: EcmaRegex::new(pattern, "u")?, text: regex_text(pattern) }))
    }
}

/// `String(new RegExp(pattern, "u"))`, which escapes a slash outside of a class.
fn regex_text(pattern: &str) -> String {
    let mut text = String::from("/");
    let (mut escaped, mut in_class) = (false, false);
    for char in pattern.chars() {
        match char {
            '\n' => text.push_str(if escaped { "n" } else { "\\n" }),
            '\r' => text.push_str(if escaped { "r" } else { "\\r" }),
            '/' if !escaped && !in_class => text.push_str("\\/"),
            char => text.push(char),
        }
        if !escaped {
            in_class = (in_class || char == '[') && char != ']';
        }
        escaped = !escaped && char == '\\';
    }
    text.push_str("/u");
    text
}

/// A name that a declaration takes from the module.
pub struct ImportedName {
    pub name: String,
    pub span: Span,
    pub is_type_only: bool,
}

/// What a declaration takes from a module.
pub struct ModuleUse {
    /// The module as written, without spaces around it.
    pub module: String,
    pub span: Span,
    pub names: Vec<ImportedName>,
    /// Whether the whole declaration only takes types.
    pub is_type_only: bool,
}

impl RestrictedImports {
    /// @param `options` - The rule's options from the config.
    ///
    /// # Errors
    /// Returns the reason if an option has a wrong shape or an invalid pattern.
    pub fn from_options(options: &[serde_json::Value]) -> Result<Self, String> {
        let is_object = options
            .first()
            .is_some_and(|first| first.get("paths").is_some() || first.get("patterns").is_some());
        let (paths, patterns) = if is_object {
            let object: PathsAndPatterns =
                serde_json::from_value(options[0].clone()).map_err(|error| error.to_string())?;
            (object.paths.unwrap_or_default(), object.patterns)
        } else {
            let paths = options
                .iter()
                // An object without `paths` and `patterns` and without `name` restricts nothing
                .filter(|option| !option.as_object().is_some_and(serde_json::Map::is_empty))
                .map(|option| serde_json::from_value(option.clone()))
                .collect::<Result<_, _>>()
                .map_err(|error| error.to_string())?;
            (paths, None)
        };
        let mut restricted = Self::default();
        for path in paths {
            let path = match path {
                PathOption::Name(name) => RestrictedPath { name, ..RestrictedPath::default() },
                PathOption::Path(path) => path,
            };
            restricted.paths.entry(path.name.clone()).or_default().push(path);
        }
        let patterns = match patterns {
            Some(PatternsOption::Lines(lines)) if !lines.is_empty() => {
                vec![PatternOption { group: Some(lines), ..PatternOption::default() }]
            }
            Some(PatternsOption::Patterns(patterns)) => patterns,
            _ => vec![],
        };
        for pattern in patterns {
            let modules = match &pattern.regex {
                Some(regex) => ModuleMatcher::Regex(EcmaRegex::new(
                    regex,
                    if pattern.case_sensitive { "u" } else { "iu" },
                )?),
                None => ModuleMatcher::Lines(NodeIgnore::with_case(
                    pattern.group.as_deref().unwrap_or_default(),
                    !pattern.case_sensitive,
                )?),
            };
            restricted.patterns.push(RestrictedPattern {
                modules,
                message: pattern.message,
                import_names: pattern.import_names,
                import_name_pattern: NamePattern::new(pattern.import_name_pattern.as_ref())?,
                allow_import_names: pattern.allow_import_names,
                allow_import_name_pattern: NamePattern::new(
                    pattern.allow_import_name_pattern.as_ref(),
                )?,
                allow_type_imports: pattern.allow_type_imports,
            });
        }
        Ok(restricted)
    }

    pub fn is_empty(&self) -> bool {
        self.paths.is_empty() && self.patterns.is_empty()
    }

    /// Reports everything that the options restrict about one declaration.
    pub fn check(&self, used: &ModuleUse, ctx: &LintContext) {
        // Every place that takes a name, in the order the names first appear
        let mut names: Vec<(&str, Vec<&ImportedName>)> = vec![];
        for imported in &used.names {
            match names.iter_mut().find(|(name, _)| *name == imported.name) {
                Some((_, places)) => places.push(imported),
                None => names.push((&imported.name, vec![imported])),
            }
        }
        for path in self.paths.get(&used.module).into_iter().flatten() {
            check_path(path, used, &names, ctx);
        }
        for pattern in &self.patterns {
            if pattern.modules.is_match(&used.module) {
                check_pattern(pattern, used, &names, ctx);
            }
        }
    }
}

/// `'a', 'b', and 'c'`, as `Intl.ListFormat` writes a list.
fn list_of_names(names: &[String]) -> String {
    let names: Vec<String> = names.iter().map(|name| format!("'{name}'")).collect();
    match names.as_slice() {
        [] => String::new(),
        [only] => only.clone(),
        [first, second] => format!("{first} and {second}"),
        [others @ .., last] => format!("{}, and {last}", others.join(", ")),
    }
}

fn is_or_are(names: &[String]) -> &'static str {
    if names.len() == 1 { "is" } else { "are" }
}

fn report_import(ctx: &LintContext, mut message: String, custom: Option<&str>, span: Span) {
    if let Some(custom) = custom.filter(|custom| !custom.is_empty()) {
        message.push(' ');
        message.push_str(custom);
    }
    ctx.diagnostic(OxcDiagnostic::warn(message).with_label(span));
}

fn check_path(
    path: &RestrictedPath,
    used: &ModuleUse,
    names: &[(&str, Vec<&ImportedName>)],
    ctx: &LintContext,
) {
    if path.allow_type_imports && used.is_type_only {
        return;
    }
    let module = &used.module;
    let custom = path.message.as_deref();
    let (restricted, allowed) = (&path.import_names, &path.allow_import_names);
    if restricted.is_none() && allowed.is_none() {
        let message = format!("'{module}' import is restricted from being used.");
        return report_import(ctx, message, custom, used.span);
    }
    for (name, places) in names {
        if *name == "*" {
            let span = places[0].span;
            if let Some(restricted) = restricted {
                let message = format!(
                    "* import is invalid because {} from '{module}' {} restricted.",
                    list_of_names(restricted),
                    is_or_are(restricted)
                );
                report_import(ctx, message, custom, span);
            } else if let Some(allowed) = allowed {
                let message = format!(
                    "* import is invalid because only {} from '{module}' {} allowed.",
                    list_of_names(allowed),
                    is_or_are(allowed)
                );
                report_import(ctx, message, custom, span);
            }
            continue;
        }
        let wanted = places.iter().filter(|place| !(path.allow_type_imports && place.is_type_only));
        if restricted.as_ref().is_some_and(|list| list.iter().any(|it| it == name)) {
            for place in wanted.clone() {
                let message = format!("'{name}' import from '{module}' is restricted.");
                report_import(ctx, message, custom, place.span);
            }
        }
        if let Some(allowed) = allowed
            && !allowed.iter().any(|it| it == name)
        {
            for place in wanted {
                let message = format!(
                    "'{name}' import from '{module}' is restricted because only {} {} allowed.",
                    list_of_names(allowed),
                    is_or_are(allowed)
                );
                report_import(ctx, message, custom, place.span);
            }
        }
    }
}

fn check_pattern(
    pattern: &RestrictedPattern,
    used: &ModuleUse,
    names: &[(&str, Vec<&ImportedName>)],
    ctx: &LintContext,
) {
    if pattern.allow_type_imports && used.is_type_only {
        return;
    }
    let module = &used.module;
    let custom = pattern.message.as_deref();
    let restricted = &pattern.import_names;
    let restricted_pattern = &pattern.import_name_pattern;
    let allowed = &pattern.allow_import_names;
    let allowed_pattern = &pattern.allow_import_name_pattern;
    if restricted.is_none()
        && allowed.is_none()
        && restricted_pattern.is_none()
        && allowed_pattern.is_none()
    {
        let message = format!("'{module}' import is restricted from being used by a pattern.");
        return report_import(ctx, message, custom, used.span);
    }
    for (name, places) in names {
        if *name == "*" {
            let message = if let Some(restricted) = restricted {
                format!(
                    "* import is invalid because {} from '{module}' {} restricted from being used by a pattern.",
                    list_of_names(restricted),
                    is_or_are(restricted)
                )
            } else if let Some(allowed) = allowed {
                format!(
                    "* import is invalid because only {} from '{module}' {} allowed.",
                    list_of_names(allowed),
                    is_or_are(allowed)
                )
            } else if let Some(allowed_pattern) = allowed_pattern {
                format!(
                    "* import is invalid because only imports that match the pattern '{}' from '{module}' are allowed.",
                    allowed_pattern.text
                )
            } else {
                let text = restricted_pattern.as_ref().map_or("", |it| &it.text);
                format!(
                    "* import is invalid because import name matching '{text}' pattern from '{module}' is restricted from being used."
                )
            };
            report_import(ctx, message, custom, places[0].span);
            continue;
        }
        let wanted =
            places.iter().filter(|place| !(pattern.allow_type_imports && place.is_type_only));
        if restricted.as_ref().is_some_and(|list| list.iter().any(|it| it == name))
            || restricted_pattern.as_ref().is_some_and(|it| it.regex.is_match(name))
        {
            for place in wanted.clone() {
                let message = format!(
                    "'{name}' import from '{module}' is restricted from being used by a pattern."
                );
                report_import(ctx, message, custom, place.span);
            }
        }
        if let Some(allowed) = allowed
            && !allowed.iter().any(|it| it == name)
        {
            for place in wanted {
                let message = format!(
                    "'{name}' import from '{module}' is restricted because only {} {} allowed.",
                    list_of_names(allowed),
                    is_or_are(allowed)
                );
                report_import(ctx, message, custom, place.span);
            }
        } else if let Some(allowed_pattern) = allowed_pattern
            && !allowed_pattern.regex.is_match(name)
        {
            for place in wanted {
                let message = format!(
                    "'{name}' import from '{module}' is restricted because only imports that match the pattern '{}' are allowed from '{module}'.",
                    allowed_pattern.text
                );
                report_import(ctx, message, custom, place.span);
            }
        }
    }
}
