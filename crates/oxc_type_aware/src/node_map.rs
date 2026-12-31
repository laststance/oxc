use oxc_ast::{AstKind, AstType, ast::Expression};
use oxc_span::{GetSpan, Span};
use rustc_hash::FxHashMap;
use tsrs_ast::{Kind, Node, SourceFile};
use tsrs_core::P;

/// Finds the TypeScript node that typescript-eslint made an ESTree node from.
///
/// It stands in for `esTreeNodeToTSNodeMap`. Both parsers read the same text, so a node is found by
/// its kind and by where its text ends. The start can differ, because a TypeScript declaration
/// includes `export` and its decorators.
pub struct NodeMap {
    file: P<SourceFile>,
    /// Nodes by the end of their text, outer nodes first.
    by_end: FxHashMap<u32, Vec<P<Node>>>,
}

impl NodeMap {
    pub fn new(file: P<SourceFile>) -> Self {
        fn add(node: P<Node>, by_end: &mut FxHashMap<u32, Vec<P<Node>>>) {
            by_end.entry(node.end().expect_source("a parsed node")).or_default().push(node);
            node.for_each_child(&mut |child| {
                add(child, by_end);
                false
            });
        }
        let mut by_end = FxHashMap::default();
        add(file.as_node(), &mut by_end);
        Self { file, by_end }
    }

    /// The node of this kind that ends where the span ends.
    pub fn get_of_kind(&self, span: Span, kind: Kind) -> Option<P<Node>> {
        self.find(span, |found| found == kind)
    }

    pub fn get(&self, node: AstKind<'_>) -> Option<P<Node>> {
        // typescript-eslint has no node for parentheses, and maps a chain to its outermost link
        let node = match node {
            AstKind::ParenthesizedExpression(it) => unwrap(&it.expression),
            AstKind::ChainExpression(it) => {
                return self.find(it.span, |kind| {
                    matches!(
                        kind,
                        Kind::CallExpression
                            | Kind::PropertyAccessExpression
                            | Kind::ElementAccessExpression
                            | Kind::NonNullExpression
                    )
                });
            }
            // A file starts at its first token here, but `Program` can start with blank lines
            AstKind::Program(_) => return Some(self.file.as_node()),
            node => node,
        };
        let ty = node.ty();
        self.find(node.span(), |kind| is_made_from(ty, kind))
    }

    /// Picks the innermost match that starts at or before the span.
    fn find(&self, span: Span, matches: impl Fn(Kind) -> bool) -> Option<P<Node>> {
        self.by_end
            .get(&span.end)?
            .iter()
            .copied()
            .filter(|node| matches(node.kind()))
            .map(|node| (start_of(self.file, node), node))
            .filter(|(start, _)| *start <= span.start)
            // The first of several equal starts, which is the outer node
            .reduce(|best, next| if next.0 > best.0 { next } else { best })
            .map(|(_, node)| node)
    }
}

/// Removes any number of parentheses.
pub fn unwrap<'a>(mut expression: &'a Expression<'a>) -> AstKind<'a> {
    while let Expression::ParenthesizedExpression(it) = expression {
        expression = &it.expression;
    }
    AstKind::from_expression(expression)
}

/// Offset of the first character that is not a space or a comment, as `node.getStart()`.
pub fn start_of(file: P<SourceFile>, node: P<Node>) -> u32 {
    let start = node.pos().expect_source("a parsed node");
    // Spaces belong to the text of a JSX element
    if node.kind() == Kind::JsxText {
        return start;
    }
    tsrs_scanner::get_range_of_token_at_position(file, start).source_pos().unwrap_or(start)
}

/// Whether typescript-eslint's `convert.js` makes an ESTree node of type `ty` from this kind.
#[expect(clippy::match_same_arms, reason = "each line of the table names one Oxc node")]
fn is_made_from(ty: AstType, kind: Kind) -> bool {
    use Kind as K;
    match ty {
        AstType::Program => kind == K::SourceFile,
        // `convert.js` makes the name of a constructor from the whole constructor
        AstType::IdentifierName => {
            matches!(kind, K::Identifier | K::PrivateIdentifier | K::StringLiteral)
        }
        AstType::IdentifierReference | AstType::BindingIdentifier | AstType::LabelIdentifier => {
            kind == K::Identifier
        }
        AstType::PrivateIdentifier => kind == K::PrivateIdentifier,
        AstType::ThisExpression => matches!(kind, K::ThisKeyword | K::Identifier),
        AstType::Super => kind == K::SuperKeyword,
        AstType::ArrayExpression | AstType::ArrayAssignmentTarget => {
            kind == K::ArrayLiteralExpression
        }
        AstType::ObjectExpression | AstType::ObjectAssignmentTarget => {
            kind == K::ObjectLiteralExpression
        }
        AstType::ObjectProperty => {
            matches!(kind, K::PropertyAssignment | K::ShorthandPropertyAssignment)
        }
        AstType::ObjectMethodProperty | AstType::MethodDefinition => {
            matches!(kind, K::MethodDeclaration | K::GetAccessor | K::SetAccessor | K::Constructor)
        }
        AstType::TemplateLiteral => {
            matches!(kind, K::NoSubstitutionTemplateLiteral | K::TemplateExpression)
        }
        AstType::TaggedTemplateExpression => kind == K::TaggedTemplateExpression,
        AstType::ComputedMemberExpression => kind == K::ElementAccessExpression,
        AstType::StaticMemberExpression | AstType::PrivateFieldExpression => {
            kind == K::PropertyAccessExpression
        }
        AstType::CallExpression | AstType::ImportExpression => kind == K::CallExpression,
        AstType::NewExpression => kind == K::NewExpression,
        AstType::ImportMeta | AstType::NewTarget => kind == K::MetaProperty,
        AstType::SpreadElement | AstType::AssignmentTargetRest => {
            matches!(kind, K::SpreadElement | K::SpreadAssignment)
        }
        AstType::UpdateExpression => {
            matches!(kind, K::PrefixUnaryExpression | K::PostfixUnaryExpression)
        }
        AstType::UnaryExpression => matches!(
            kind,
            K::PrefixUnaryExpression
                | K::DeleteExpression
                | K::VoidExpression
                | K::TypeOfExpression
        ),
        AstType::BinaryExpression
        | AstType::PrivateInExpression
        | AstType::LogicalExpression
        | AstType::AssignmentExpression
        | AstType::SequenceExpression => kind == K::BinaryExpression,
        AstType::ConditionalExpression => kind == K::ConditionalExpression,
        AstType::AssignmentTargetWithDefault => {
            matches!(kind, K::BinaryExpression | K::ShorthandPropertyAssignment)
        }
        AstType::AssignmentTargetPropertyIdentifier => kind == K::ShorthandPropertyAssignment,
        AstType::AssignmentTargetPropertyProperty => kind == K::PropertyAssignment,
        AstType::AwaitExpression => kind == K::AwaitExpression,
        AstType::YieldExpression => kind == K::YieldExpression,
        AstType::BlockStatement | AstType::FunctionBody => kind == K::Block,
        AstType::VariableDeclaration => {
            matches!(kind, K::VariableStatement | K::VariableDeclarationList)
        }
        AstType::VariableDeclarator => kind == K::VariableDeclaration,
        AstType::EmptyStatement => kind == K::EmptyStatement,
        AstType::ExpressionStatement | AstType::Directive => kind == K::ExpressionStatement,
        AstType::IfStatement => kind == K::IfStatement,
        AstType::DoWhileStatement => kind == K::DoStatement,
        AstType::WhileStatement => kind == K::WhileStatement,
        AstType::ForStatement => kind == K::ForStatement,
        AstType::ForInStatement => kind == K::ForInStatement,
        AstType::ForOfStatement => kind == K::ForOfStatement,
        AstType::ContinueStatement => kind == K::ContinueStatement,
        AstType::BreakStatement => kind == K::BreakStatement,
        AstType::ReturnStatement => kind == K::ReturnStatement,
        AstType::WithStatement => kind == K::WithStatement,
        AstType::SwitchStatement => kind == K::SwitchStatement,
        AstType::SwitchCase => matches!(kind, K::CaseClause | K::DefaultClause),
        AstType::LabeledStatement => kind == K::LabeledStatement,
        AstType::ThrowStatement => kind == K::ThrowStatement,
        AstType::TryStatement => kind == K::TryStatement,
        AstType::CatchClause => kind == K::CatchClause,
        AstType::CatchParameter => kind == K::VariableDeclaration,
        AstType::DebuggerStatement => kind == K::DebuggerStatement,
        AstType::AssignmentPattern => matches!(kind, K::Parameter | K::BindingElement),
        AstType::ObjectPattern => kind == K::ObjectBindingPattern,
        AstType::ArrayPattern => kind == K::ArrayBindingPattern,
        AstType::BindingProperty | AstType::BindingRestElement => kind == K::BindingElement,
        AstType::Function => matches!(
            kind,
            K::FunctionDeclaration
                | K::FunctionExpression
                | K::MethodDeclaration
                | K::GetAccessor
                | K::SetAccessor
                | K::Constructor
        ),
        AstType::FormalParameter | AstType::FormalParameterRest | AstType::TSThisParameter => {
            kind == K::Parameter
        }
        AstType::ArrowFunctionExpression => kind == K::ArrowFunction,
        AstType::Class | AstType::ClassBody => {
            matches!(kind, K::ClassDeclaration | K::ClassExpression)
        }
        AstType::PropertyDefinition | AstType::AccessorProperty => kind == K::PropertyDeclaration,
        AstType::StaticBlock => kind == K::ClassStaticBlockDeclaration,
        AstType::ImportDeclaration => kind == K::ImportDeclaration,
        AstType::ImportSpecifier => kind == K::ImportSpecifier,
        AstType::ImportDefaultSpecifier => kind == K::ImportClause,
        AstType::ImportNamespaceSpecifier => kind == K::NamespaceImport,
        AstType::ImportAttribute => kind == K::ImportAttribute,
        AstType::ExportNamedDeclaration
        | AstType::ExportFromDeclaration
        | AstType::ExportAllDeclaration => kind == K::ExportDeclaration,
        AstType::ExportDefaultDeclaration | AstType::TSExportAssignment => {
            kind == K::ExportAssignment
        }
        AstType::ExportSpecifier => kind == K::ExportSpecifier,
        AstType::BooleanLiteral => matches!(kind, K::TrueKeyword | K::FalseKeyword),
        AstType::NullLiteral | AstType::TSNullKeyword => kind == K::NullKeyword,
        AstType::NumericLiteral => kind == K::NumericLiteral,
        AstType::StringLiteral => kind == K::StringLiteral,
        AstType::BigIntLiteral => kind == K::BigIntLiteral,
        AstType::RegExpLiteral => kind == K::RegularExpressionLiteral,
        AstType::JSXElement => matches!(kind, K::JsxElement | K::JsxSelfClosingElement),
        AstType::JSXOpeningElement => {
            matches!(kind, K::JsxOpeningElement | K::JsxSelfClosingElement)
        }
        AstType::JSXClosingElement => kind == K::JsxClosingElement,
        AstType::JSXFragment => kind == K::JsxFragment,
        AstType::JSXOpeningFragment => kind == K::JsxOpeningFragment,
        AstType::JSXClosingFragment => kind == K::JsxClosingFragment,
        AstType::JSXNamespacedName => kind == K::JsxNamespacedName,
        AstType::JSXMemberExpression => kind == K::PropertyAccessExpression,
        AstType::JSXExpressionContainer | AstType::JSXSpreadChild => kind == K::JsxExpression,
        AstType::JSXAttribute => kind == K::JsxAttribute,
        AstType::JSXSpreadAttribute => kind == K::JsxSpreadAttribute,
        AstType::JSXIdentifier => matches!(kind, K::Identifier | K::ThisKeyword),
        AstType::JSXText => matches!(kind, K::JsxText | K::JsxTextAllWhiteSpaces),
        AstType::TSEnumDeclaration | AstType::TSEnumBody => kind == K::EnumDeclaration,
        AstType::TSEnumMember => kind == K::EnumMember,
        AstType::TSLiteralType => kind == K::LiteralType,
        AstType::TSConditionalType => kind == K::ConditionalType,
        AstType::TSUnionType => kind == K::UnionType,
        AstType::TSIntersectionType => kind == K::IntersectionType,
        AstType::TSParenthesizedType => kind == K::ParenthesizedType,
        AstType::TSTypeOperator => kind == K::TypeOperator,
        AstType::TSArrayType => kind == K::ArrayType,
        AstType::TSIndexedAccessType => kind == K::IndexedAccessType,
        AstType::TSTupleType => kind == K::TupleType,
        AstType::TSNamedTupleMember => kind == K::NamedTupleMember,
        AstType::TSOptionalType => kind == K::OptionalType,
        AstType::TSRestType => matches!(kind, K::RestType | K::NamedTupleMember),
        AstType::TSAnyKeyword => kind == K::AnyKeyword,
        AstType::TSStringKeyword => kind == K::StringKeyword,
        AstType::TSBooleanKeyword => kind == K::BooleanKeyword,
        AstType::TSNumberKeyword => kind == K::NumberKeyword,
        AstType::TSNeverKeyword => kind == K::NeverKeyword,
        AstType::TSIntrinsicKeyword => kind == K::IntrinsicKeyword,
        AstType::TSUnknownKeyword => kind == K::UnknownKeyword,
        AstType::TSUndefinedKeyword => kind == K::UndefinedKeyword,
        AstType::TSVoidKeyword => kind == K::VoidKeyword,
        AstType::TSSymbolKeyword => kind == K::SymbolKeyword,
        AstType::TSObjectKeyword => kind == K::ObjectKeyword,
        AstType::TSBigIntKeyword => kind == K::BigIntKeyword,
        AstType::TSThisType => kind == K::ThisType,
        AstType::TSTypeReference => kind == K::TypeReference,
        AstType::TSQualifiedName | AstType::TSImportTypeQualifiedName => kind == K::QualifiedName,
        AstType::TSTypeParameter => kind == K::TypeParameter,
        AstType::TSTypeAliasDeclaration => kind == K::TypeAliasDeclaration,
        AstType::TSClassImplements | AstType::TSInterfaceHeritage => {
            // Version 7 of TypeScript reads the name as a type
            matches!(kind, K::TypeReference | K::ExpressionWithTypeArguments)
        }
        AstType::TSInstantiationExpression => kind == K::ExpressionWithTypeArguments,
        AstType::TSInterfaceDeclaration | AstType::TSInterfaceBody => {
            kind == K::InterfaceDeclaration
        }
        AstType::TSPropertySignature => kind == K::PropertySignature,
        AstType::TSIndexSignature => kind == K::IndexSignature,
        AstType::TSCallSignatureDeclaration => kind == K::CallSignature,
        AstType::TSMethodSignature => {
            matches!(kind, K::MethodSignature | K::GetAccessor | K::SetAccessor)
        }
        AstType::TSConstructSignatureDeclaration => kind == K::ConstructSignature,
        AstType::TSTypePredicate => kind == K::TypePredicate,
        AstType::TSExternalModuleDeclaration
        | AstType::TSNamespaceDeclaration
        | AstType::TSGlobalDeclaration => kind == K::ModuleDeclaration,
        AstType::TSModuleBlock => kind == K::ModuleBlock,
        AstType::TSTypeLiteral => kind == K::TypeLiteral,
        AstType::TSInferType => kind == K::InferType,
        AstType::TSTypeQuery => matches!(kind, K::TypeQuery | K::ImportType),
        AstType::TSImportType => kind == K::ImportType,
        AstType::TSFunctionType => kind == K::FunctionType,
        AstType::TSConstructorType => kind == K::ConstructorType,
        AstType::TSMappedType => kind == K::MappedType,
        AstType::TSTemplateLiteralType => kind == K::TemplateLiteralType,
        AstType::TSAsExpression => kind == K::AsExpression,
        AstType::TSSatisfiesExpression => kind == K::SatisfiesExpression,
        AstType::TSTypeAssertion => kind == K::TypeAssertionExpression,
        AstType::TSNonNullExpression => kind == K::NonNullExpression,
        AstType::TSImportEqualsDeclaration => kind == K::ImportEqualsDeclaration,
        AstType::TSExternalModuleReference => kind == K::ExternalModuleReference,
        AstType::TSNamespaceExportDeclaration => kind == K::NamespaceExportDeclaration,
        AstType::Decorator => kind == K::Decorator,
        // Nodes that only exist in Oxc's tree, or that no rule asks types for
        _ => false,
    }
}
