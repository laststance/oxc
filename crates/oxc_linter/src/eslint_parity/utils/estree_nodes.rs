//! Looks at the tree the way ESTree shapes it.
//!
//! Oxc keeps nodes that ESTree does not have. Parentheses are the common one: a rule that asks for
//! the parent of `b` in `a = (b)` expects the assignment.

use std::borrow::Cow;

use oxc_ast::{
    AstKind,
    ast::{
        AccessorProperty, Argument, BindingPattern, ChainElement, Expression, FormalParameters,
        FunctionType, ImportDeclaration, ImportDeclarationSpecifier, JSXAttributeName,
        MemberExpression, PropertyKey, Statement, TSTypeAnnotation,
    },
};
use oxc_parser::Kind;
use oxc_semantic::{AstNode, NodeId};
use oxc_span::{GetSpan, Span};

use crate::{context::LintContext, eslint_parity::source_code::is_whitespace};

/// Closest node around `node` that ESTree also has, so not a pair of parentheses around a value or a
/// type.
pub fn parent<'c, 'a>(node: NodeId, ctx: &'c LintContext<'a>) -> &'c AstNode<'a> {
    let mut parent = ctx.nodes().parent_node(node);
    while matches!(
        parent.kind(),
        AstKind::ParenthesizedExpression(_) | AstKind::TSParenthesizedType(_)
    ) {
        parent = ctx.nodes().parent_node(parent.id());
    }
    parent
}

/// Name of an identifier, which ESLint reads as `node.name`. Other expressions have none.
pub fn identifier_name<'a>(expression: &Expression<'a>) -> Option<&'a str> {
    match expression.without_parentheses() {
        Expression::Identifier(id) => Some(id.name.as_str()),
        _ => None,
    }
}

/// Name of the property that a member expression reads, which ESLint reads as `node.property.name`.
///
/// Like there, `a[b]` gives `b`, because rules that skip the check for `computed` see that name.
pub fn property_name<'a>(member: &MemberExpression<'a>) -> Option<&'a str> {
    match member {
        MemberExpression::ComputedMemberExpression(member) => identifier_name(&member.expression),
        MemberExpression::StaticMemberExpression(member) => Some(member.property.name.as_str()),
        MemberExpression::PrivateFieldExpression(member) => Some(member.field.name.as_str()),
    }
}

/// Matches the `:function` selector. Declarations without a body are other nodes in ESTree.
pub fn is_function(kind: AstKind) -> bool {
    match kind {
        AstKind::ArrowFunctionExpression(_) => true,
        AstKind::Function(function) => matches!(
            function.r#type,
            FunctionType::FunctionDeclaration | FunctionType::FunctionExpression
        ),
        _ => false,
    }
}

/// Whether a field of a node holds the given child. Parentheses around it do not matter.
pub fn is_expression(expression: &Expression, node: NodeId) -> bool {
    expression.without_parentheses().node_id() == node
}

/// Like [`is_expression`], for one argument of a call.
pub fn is_argument(argument: &Argument, node: NodeId) -> bool {
    match argument {
        Argument::SpreadElement(spread) => spread.node_id() == node,
        argument => is_expression(argument.to_expression(), node),
    }
}

/// `b` in every node that ESTree shapes as the `AssignmentPattern` `a = b`.
pub fn default_value(node: AstKind<'_>) -> Option<&Expression<'_>> {
    match node {
        AstKind::AssignmentPattern(pattern) => Some(&pattern.right),
        AstKind::AssignmentTargetWithDefault(target) => Some(&target.init),
        AstKind::AssignmentTargetPropertyIdentifier(property) => property.init.as_ref(),
        AstKind::FormalParameter(parameter) => parameter.initializer.as_deref(),
        _ => None,
    }
}

/// Whether ESLint treats the file as an ES module.
///
/// Its config makes every `.ts`, `.tsx` and `.cts` file a module by default. Oxc calls one without
/// `import` and `export` a script, and `.cts` CommonJS.
pub fn is_module(ctx: &LintContext) -> bool {
    let is_ts_file =
        || ctx.file_extension().is_some_and(|ext| ext == "ts" || ext == "tsx" || ext == "cts");
    ctx.source_type().is_module() || is_ts_file()
}

/// Whether an assignment or a destructuring pattern writes to a member expression.
pub fn is_assigned_member(member: NodeId, ctx: &LintContext) -> bool {
    match parent(member, ctx).kind() {
        AstKind::AssignmentExpression(assignment) => {
            assignment.left.span() == ctx.nodes().get_node(member).span()
        }
        AstKind::ArrayAssignmentTarget(_) | AstKind::AssignmentTargetRest(_) => true,
        // The member can also be the key or the default value
        AstKind::AssignmentTargetPropertyProperty(property) => {
            property.binding.span() == ctx.nodes().get_node(member).span()
        }
        AstKind::AssignmentTargetWithDefault(target) => {
            target.binding.span() == ctx.nodes().get_node(member).span()
        }
        _ => false,
    }
}

/// Whether the TypeScript parser reads the statement as a directive of a `static` block.
///
/// ESLint's own parser and Oxc only know directives of files and functions. Rules that treat
/// directives in their own way call it next to a check for `AstKind::Directive`.
pub fn is_static_block_directive(statement: NodeId, ctx: &LintContext) -> bool {
    ctx.source_type().is_typescript()
        && matches!(
            ctx.nodes().parent_kind(statement),
            AstKind::StaticBlock(block) if block
                .body
                .iter()
                .take_while(|statement| matches!(
                    statement,
                    Statement::ExpressionStatement(it)
                        if matches!(it.expression, Expression::StringLiteral(_))
                ))
                .any(|other| other.node_id() == statement)
        )
}

/// Finds the deepest ESTree node around each offset, like ESLint's `getNodeByRangeIndex`.
///
/// Rules call it for comments, which belong to no AST node. One pass over the AST answers all
/// offsets, so a file with many comments stays fast.
///
/// @param `offsets` - Offsets in ascending order.
pub fn nodes_at<'a, 'c>(ctx: &'c LintContext<'a>, offsets: &[u32]) -> Vec<Option<&'c AstNode<'a>>> {
    let mut found = vec![None; offsets.len()];
    if offsets.is_empty() {
        return found;
    }
    for node in ctx.nodes().iter() {
        let span = node.span();
        let from = offsets.partition_point(|offset| *offset < span.start);
        // A child comes after its parent, so the last match is the deepest
        for (offset, found) in offsets[from..].iter().zip(&mut found[from..]) {
            if *offset >= span.end {
                break;
            }
            *found = Some(node);
        }
    }
    let decorators = decorators_before_export(ctx);
    offsets
        .iter()
        .zip(found)
        .map(|(offset, node)| {
            let outside = decorators
                .iter()
                .find(|(span, _)| span.start <= *offset && *offset < span.end)
                .map(|(_, around)| *around);
            outside.or_else(|| node.map(|node| to_estree_node(ctx, node, *offset)))
        })
        .collect()
}

/// Climbs out of nodes that ESTree does not have.
fn to_estree_node<'a, 'c>(
    ctx: &'c LintContext<'a>,
    node: &'c AstNode<'a>,
    offset: u32,
) -> &'c AstNode<'a> {
    let mut node = node;
    while matches!(
        node.kind(),
        AstKind::ParenthesizedExpression(_) | AstKind::FormalParameters(_) | AstKind::WithClause(_)
    ) {
        node = ctx.nodes().parent_node(node.id());
    }
    // Between a pattern and its type annotation, ESTree is still inside the pattern
    if let Some((pattern, annotation)) = annotated_pattern(node.kind())
        && (pattern.span().start..annotation.end).contains(&offset)
    {
        return ctx.nodes().get_node(pattern.node_id());
    }
    node
}

/// Pattern and type annotation, which Oxc keeps side by side and ESTree keeps in one node.
fn annotated_pattern(kind: AstKind<'_>) -> Option<(&BindingPattern<'_>, Span)> {
    let (pattern, annotation) = match kind {
        AstKind::VariableDeclarator(declarator) => (&declarator.id, &declarator.type_annotation),
        AstKind::FormalParameter(parameter) => (&parameter.pattern, &parameter.type_annotation),
        AstKind::CatchParameter(parameter) => (&parameter.pattern, &parameter.type_annotation),
        _ => return None,
    };
    annotation.as_ref().map(|annotation| (pattern, annotation.span))
}

/// Span of a declared name or pattern together with its type annotation, for code that has the parent.
pub fn annotated_span(
    pattern: &BindingPattern<'_>,
    annotation: Option<&TSTypeAnnotation<'_>>,
) -> Span {
    let span = pattern.span();
    annotation.map_or(span, |annotation| span.merge(annotation.span))
}

/// Span of a node in ESTree, where a name or pattern reaches to the end of its type annotation.
///
/// `a?: string` is one `Identifier` in ESTree. Use this for every report on a declared name or a
/// parameter. The spans that `ctx.scope_manager()` gives already count that way.
pub fn estree_span<'a>(ctx: &LintContext<'a>, node: &AstNode<'a>) -> Span {
    let span = node.span();
    if !matches!(
        node.kind(),
        AstKind::ObjectPattern(_) | AstKind::ArrayPattern(_) | AstKind::BindingIdentifier(_)
    ) {
        return span;
    }
    let parent = ctx.nodes().parent_kind(node.id());
    let end = match (annotated_pattern(parent), parent) {
        (Some((_, annotation)), _) => annotation.end,
        // The `?` belongs to the name too, but not the value in `a? = 1`
        (None, AstKind::FormalParameter(parameter)) if parameter.optional => {
            match parameter.initializer {
                Some(_) => ctx
                    .find_next_token_within(span.end, parameter.span.end, "?")
                    .map_or(span.end, |distance| span.end + distance + 1),
                None => parameter.span.end,
            }
        }
        _ => span.end,
    };
    Span::new(span.start, end)
}

/// A node of the ESTree that ESLint walks: its `type` and `range`.
pub type EstreeNode = (Cow<'static, str>, Span);

/// Adds the ESTree nodes that an Oxc node stands for, under ESLint's type names and ranges.
///
/// Rules that call `sourceCode.getNodeByRangeIndex` need it. Oxc names and nests some nodes
/// differently, and ESTree has no node for parentheses or parameter lists.
pub fn push_estree_nodes<'a>(
    node: &AstNode<'a>,
    ctx: &LintContext<'a>,
    nodes: &mut Vec<EstreeNode>,
) {
    let span = node.kind().span();
    let name: &'static str = match node.kind() {
        AstKind::TSQualifiedName(_) if is_heritage_member(node, ctx) => "MemberExpression",
        AstKind::ParenthesizedExpression(_)
        | AstKind::Elision(_)
        | AstKind::Hashbang(_)
        | AstKind::CatchParameter(_)
        | AstKind::FormalParameters(_)
        | AstKind::WithClause(_) => {
            // A typed name ends after its type annotation in ESTree
            if let AstKind::CatchParameter(parameter) = node.kind()
                && parameter.type_annotation.is_some()
            {
                push_pattern(&parameter.pattern, span, nodes);
            }
            return;
        }
        AstKind::IdentifierName(_)
        | AstKind::IdentifierReference(_)
        | AstKind::BindingIdentifier(_)
        | AstKind::LabelIdentifier(_)
        | AstKind::TSIndexSignatureName(_)
        | AstKind::TSThisParameter(_) => "Identifier",
        AstKind::BooleanLiteral(_)
        | AstKind::NullLiteral(_)
        | AstKind::NumericLiteral(_)
        | AstKind::StringLiteral(_)
        | AstKind::BigIntLiteral(_)
        | AstKind::RegExpLiteral(_) => "Literal",
        AstKind::ObjectProperty(_)
        | AstKind::ObjectMethodProperty(_)
        | AstKind::BindingProperty(_)
        | AstKind::AssignmentTargetPropertyIdentifier(_)
        | AstKind::AssignmentTargetPropertyProperty(_) => "Property",
        AstKind::ComputedMemberExpression(_)
        | AstKind::StaticMemberExpression(_)
        | AstKind::PrivateFieldExpression(_) => "MemberExpression",
        AstKind::ImportMeta(_) | AstKind::NewTarget(_) => "MetaProperty",
        AstKind::PrivateInExpression(_) => "BinaryExpression",
        AstKind::ArrayAssignmentTarget(_) => "ArrayPattern",
        AstKind::ObjectAssignmentTarget(_) => "ObjectPattern",
        AstKind::AssignmentTargetRest(_)
        | AstKind::BindingRestElement(_)
        | AstKind::FormalParameterRest(_) => "RestElement",
        AstKind::AssignmentTargetWithDefault(_) => "AssignmentPattern",
        AstKind::Directive(_) => "ExpressionStatement",
        AstKind::FunctionBody(_) => "BlockStatement",
        AstKind::ExportDeclaration(_) | AstKind::ExportFromDeclaration(_) => {
            "ExportNamedDeclaration"
        }
        AstKind::TSExternalModuleDeclaration(_)
        | AstKind::TSNamespaceDeclaration(_)
        | AstKind::TSGlobalDeclaration(_) => "TSModuleDeclaration",
        AstKind::TSImportTypeQualifiedName(_) => "TSQualifiedName",
        AstKind::Function(function) => match function.r#type {
            FunctionType::FunctionDeclaration => "FunctionDeclaration",
            FunctionType::FunctionExpression => "FunctionExpression",
            FunctionType::TSDeclareFunction => "TSDeclareFunction",
            FunctionType::TSEmptyBodyFunctionExpression => "TSEmptyBodyFunctionExpression",
        },
        AstKind::Class(class) if class.is_expression() => "ClassExpression",
        AstKind::Class(_) => "ClassDeclaration",
        AstKind::MethodDefinition(method) if method.r#type.is_abstract() => {
            "TSAbstractMethodDefinition"
        }
        AstKind::PropertyDefinition(property) if property.r#type.is_abstract() => {
            "TSAbstractPropertyDefinition"
        }
        AstKind::AccessorProperty(property) if property.r#type.is_abstract() => {
            "TSAbstractAccessorProperty"
        }
        // ESTree includes the backtick, `}` or `${` around the text
        AstKind::TemplateElement(element) => {
            let end = span.end + if element.tail { 1 } else { 2 };
            nodes.push(("TemplateElement".into(), Span::new(span.start - 1, end)));
            return;
        }
        AstKind::VariableDeclarator(declarator) => {
            nodes.push(("VariableDeclarator".into(), span));
            if let Some(annotation) = &declarator.type_annotation {
                let typed = Span::new(declarator.id.span().start, annotation.span.end);
                push_pattern(&declarator.id, typed, nodes);
            }
            return;
        }
        // Only a default value or a modifier makes a parameter a node of its own
        AstKind::FormalParameter(parameter) => {
            if parameter.accessibility.is_some() || parameter.readonly || parameter.r#override {
                nodes.push(("TSParameterProperty".into(), span));
            }
            if parameter.initializer.is_some() {
                let pattern = Span::new(parameter.pattern.span().start, span.end);
                nodes.push(("AssignmentPattern".into(), pattern));
            } else if parameter.type_annotation.is_some() {
                push_pattern(&parameter.pattern, span, nodes);
            }
            return;
        }
        // The rest have the same name in both trees
        kind => {
            nodes.push((format!("{:?}", kind.ty()).into(), span));
            return;
        }
    };
    nodes.push((name.into(), span));
}

/// Adds a destructuring pattern or a name under a range that includes its type annotation.
fn push_pattern(pattern: &BindingPattern<'_>, span: Span, nodes: &mut Vec<EstreeNode>) {
    let name = match pattern {
        BindingPattern::BindingIdentifier(_) => "Identifier",
        BindingPattern::ObjectPattern(_) => "ObjectPattern",
        BindingPattern::ArrayPattern(_) => "ArrayPattern",
        BindingPattern::AssignmentPattern(_) => "AssignmentPattern",
    };
    nodes.push((name.into(), span));
}

/// Whether ESTree has a `MemberExpression` where Oxc has a qualified name: `implements A.B`.
///
/// `typescript-estree` reads the names after `implements` and an interface's `extends` as
/// expressions.
pub fn is_heritage_member<'a>(node: &AstNode<'a>, ctx: &LintContext<'a>) -> bool {
    matches!(node.kind(), AstKind::TSQualifiedName(_))
        && ctx
            .nodes()
            .ancestor_kinds(node.id())
            .find(|kind| !matches!(kind, AstKind::TSQualifiedName(_)))
            .is_some_and(|kind| {
                matches!(kind, AstKind::TSClassImplements(_) | AstKind::TSInterfaceHeritage(_))
            })
}

/// The parts of an ESTree `MemberExpression`.
pub struct Member<'n, 'a> {
    /// The whole expression.
    pub span: Span,
    /// The object, without the parentheses that ESTree does not count.
    pub object: Span,
    /// The object as an expression. A qualified name has none.
    pub object_expression: Option<&'n Expression<'a>>,
    /// The property, inside the brackets if computed.
    pub property: Span,
    pub computed: bool,
    pub optional: bool,
}

/// Reads a node as an ESTree `MemberExpression`, whichever of Oxc's four node kinds holds it.
///
/// Rules with a `MemberExpression` listener call it for every node.
pub fn member_expression<'a>(node: &AstNode<'a>, ctx: &LintContext<'a>) -> Option<Member<'a, 'a>> {
    let member = |span, object: &'a Expression<'a>, property, computed, optional| {
        let inner = object.without_parentheses();
        Member {
            span,
            object: inner.span(),
            object_expression: Some(inner),
            property,
            computed,
            optional,
        }
    };
    Some(match node.kind() {
        AstKind::StaticMemberExpression(expression) => member(
            expression.span,
            &expression.object,
            expression.property.span,
            false,
            expression.optional,
        ),
        AstKind::PrivateFieldExpression(expression) => member(
            expression.span,
            &expression.object,
            expression.field.span,
            false,
            expression.optional,
        ),
        AstKind::ComputedMemberExpression(expression) => member(
            expression.span,
            &expression.object,
            expression.expression.without_parentheses().span(),
            true,
            expression.optional,
        ),
        AstKind::TSQualifiedName(name) if is_heritage_member(node, ctx) => Member {
            span: name.span,
            object: name.left.span(),
            object_expression: None,
            property: name.right.span,
            computed: false,
            optional: false,
        },
        _ => return None,
    })
}

/// Span of an argument without the parentheses around it, which ESTree does not count.
pub fn argument_span(argument: &Argument<'_>) -> Span {
    argument
        .as_expression()
        .map_or_else(|| argument.span(), |expression| expression.without_parentheses().span())
}

/// Spans of the parameters that ESTree lists, where `this: T` is one too.
pub fn parameter_spans(
    params: &FormalParameters<'_>,
    this: Option<Span>,
) -> impl Iterator<Item = Span> {
    this.into_iter()
        .chain(params.items.iter().map(|param| param.span))
        .chain(params.rest.iter().map(|rest| rest.span))
}

/// The name of a JSX attribute, with its namespace, such as `xlink:href`.
pub fn attribute_name<'a>(name: &JSXAttributeName<'a>) -> Cow<'a, str> {
    match name {
        JSXAttributeName::Identifier(name) => Cow::Borrowed(name.name.as_str()),
        JSXAttributeName::NamespacedName(name) => {
            Cow::Owned(format!("{}:{}", name.namespace.name, name.name.name))
        }
    }
}

/// Decorators in front of an export, as in `@decorator() export class A {}`, with the node around the
/// export.
///
/// In ESTree both the export and the class start behind such a decorator, so nothing inside of it is
/// found by its place in the text. The rule has to be declared with `tokens`.
pub fn decorators_before_export<'a, 'c>(ctx: &'c LintContext<'a>) -> Vec<(Span, &'c AstNode<'a>)> {
    let nodes = ctx.nodes();
    let mut found = vec![];
    for node in nodes {
        let AstKind::Decorator(decorator) = node.kind() else { continue };
        let export = nodes.parent_node(nodes.parent_id(node.id()));
        if !matches!(
            export.kind(),
            AstKind::ExportDeclaration(_) | AstKind::ExportDefaultDeclaration(_)
        ) {
            continue;
        }
        // `export @decorator() class A {}` has the keyword in front
        let is_before = ctx
            .source_code()
            .tokens_in(export.span())
            .iter()
            .find(|token| token.kind() == Kind::Export)
            .is_some_and(|keyword| decorator.span.end <= keyword.start());
        if is_before {
            found.push((decorator.span, nodes.parent_node(export.id())));
        }
    }
    found
}

/// Whether the key is in brackets, which ESTree marks with `computed`.
pub fn is_computed_key(key: &PropertyKey) -> bool {
    !matches!(
        key,
        PropertyKey::StaticIdentifier(_)
            | PropertyKey::StaticStringLiteral(_)
            | PropertyKey::StaticNumericLiteral(_)
            | PropertyKey::StaticBigIntLiteral(_)
            | PropertyKey::PrivateIdentifier(_)
    )
}

/// Statements of a node that ESTree gives a `body` list.
pub fn statements_of<'a>(kind: AstKind<'a>) -> Option<&'a [Statement<'a>]> {
    Some(match kind {
        AstKind::Program(program) => &program.body,
        AstKind::BlockStatement(block) => &block.body,
        AstKind::FunctionBody(body) => &body.statements,
        AstKind::TSModuleBlock(block) => &block.body,
        AstKind::StaticBlock(block) => &block.body,
        _ => return None,
    })
}

/// The test of a statement or a `?:`, which converts its value to a boolean.
pub fn test_of<'a>(kind: AstKind<'a>) -> Option<&'a Expression<'a>> {
    match kind {
        AstKind::IfStatement(statement) => Some(&statement.test),
        AstKind::WhileStatement(statement) => Some(&statement.test),
        AstKind::DoWhileStatement(statement) => Some(&statement.test),
        AstKind::ForStatement(statement) => statement.test.as_ref(),
        AstKind::ConditionalExpression(expression) => Some(&expression.test),
        _ => None,
    }
}

/// Whether an `accessor` member is written with `?`, which Oxc's node does not keep.
///
/// ESTree has `optional` on it, so `member-ordering` and `consistent-generic-constructors` call it.
pub fn is_optional_accessor(property: &AccessorProperty, ctx: &LintContext) -> bool {
    let range = property.key.span().end as usize..property.span.end as usize;
    let mut rest = &ctx.source_text()[range];
    loop {
        // The `)` and `]` around a computed key stand in front of the `?`
        rest = rest.trim_start_matches(|c| is_whitespace(c) || c == ']' || c == ')');
        if let Some(comment) = rest.strip_prefix("/*") {
            rest = comment.split_once("*/").map_or("", |(_, after)| after);
        } else if let Some(comment) = rest.strip_prefix("//") {
            let end_of_line = ['\n', '\r', '\u{2028}', '\u{2029}'];
            rest = comment.split_once(end_of_line).map_or("", |(_, after)| after);
        } else {
            return rest.starts_with('?');
        }
    }
}

/// The node inside of a `ChainExpression`.
pub fn chain_element_kind<'a>(element: &'a ChainElement<'a>) -> AstKind<'a> {
    match element {
        ChainElement::CallExpression(it) => AstKind::CallExpression(it),
        ChainElement::TSNonNullExpression(it) => AstKind::TSNonNullExpression(it),
        ChainElement::ComputedMemberExpression(it) => AstKind::ComputedMemberExpression(it),
        ChainElement::StaticMemberExpression(it) => AstKind::StaticMemberExpression(it),
        ChainElement::PrivateFieldExpression(it) => AstKind::PrivateFieldExpression(it),
    }
}

/// Specifiers of an import, which are none in `import "a"`.
pub fn specifiers_of<'n, 'a>(
    import: &'n ImportDeclaration<'a>,
) -> &'n [ImportDeclarationSpecifier<'a>] {
    import.specifiers.as_ref().map_or(&[], |specifiers| specifiers.as_slice())
}

/// Whether the node is a statement that does something, wherever it stands.
///
/// Rules that list the statements they look at add the rest: blocks, `break`, `return`, imports, and
/// declarations of variables and functions. An `export` counts, and a directive is an
/// `ExpressionStatement` in ESTree.
pub fn is_active_statement(kind: AstKind) -> bool {
    match kind {
        AstKind::ContinueStatement(_)
        | AstKind::DebuggerStatement(_)
        | AstKind::DoWhileStatement(_)
        | AstKind::ExpressionStatement(_)
        | AstKind::Directive(_)
        | AstKind::ForInStatement(_)
        | AstKind::ForOfStatement(_)
        | AstKind::ForStatement(_)
        | AstKind::IfStatement(_)
        | AstKind::LabeledStatement(_)
        | AstKind::SwitchStatement(_)
        | AstKind::ThrowStatement(_)
        | AstKind::TryStatement(_)
        | AstKind::WhileStatement(_)
        | AstKind::WithStatement(_)
        | AstKind::ExportNamedDeclaration(_)
        | AstKind::ExportFromDeclaration(_)
        | AstKind::ExportDeclaration(_)
        | AstKind::ExportDefaultDeclaration(_)
        | AstKind::ExportAllDeclaration(_) => true,
        AstKind::Class(class) => class.is_declaration(),
        _ => false,
    }
}
