//! Port of `esquery`, the selector language of `no-restricted-syntax`.
//!
//! A selector can name any ESTree type and any field of a node, so it runs on a real ESTree tree.
//! [`EsTree`] builds one from what Oxc serializes for JS plugins. That costs far more than a walk
//! over Oxc's own tree, so only a rule that takes selectors from a config should use it.

use std::{borrow::Cow, cell::OnceCell, cmp::Ordering};

use cow_utils::CowUtils;

use oxc_ast::ast::Program;
use oxc_ast_visit::utf8_to_utf16::Utf8ToUtf16;
use oxc_estree_tokens::{ESTreeTokenOptions, to_estree_tokens_json};
use oxc_span::Span;
use oxc_syntax::number::ToJsString;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        comments::skip_trivia,
        ecma_regex::EcmaRegex,
        estree_nodes::{is_commonjs, is_module},
        estree_tree::end_of_question_mark,
        js_text::{compare_text, decode_jsx, decode_jsx_attribute, from_units, units},
    },
};

/// Field names that hold child nodes, in the order that ESLint visits them.
///
/// This is `@typescript-eslint/visitor-keys`. Without the TypeScript fields it is the same as
/// `eslint-visitor-keys`.
fn visitor_keys(kind: &str) -> &'static [&'static str] {
    match kind {
        "AccessorProperty" | "PropertyDefinition" => {
            &["decorators", "key", "typeAnnotation", "value"]
        }
        "ArrayExpression" => &["elements"],
        "ArrayPattern" => &["decorators", "elements", "typeAnnotation"],
        "ArrowFunctionExpression" => &["typeParameters", "params", "returnType", "body"],
        "AssignmentExpression" | "BinaryExpression" | "LogicalExpression" | "TSQualifiedName" => {
            &["left", "right"]
        }
        "AssignmentPattern" => &["decorators", "left", "right", "typeAnnotation"],
        "AwaitExpression" | "ReturnStatement" | "SpreadElement" | "ThrowStatement"
        | "UnaryExpression" | "UpdateExpression" | "YieldExpression" | "JSXSpreadAttribute" => {
            &["argument"]
        }
        "BlockStatement" | "ClassBody" | "Program" | "StaticBlock" | "TSInterfaceBody"
        | "TSModuleBlock" => &["body"],
        "BreakStatement" | "ContinueStatement" => &["label"],
        "CallExpression" | "NewExpression" => &["callee", "typeArguments", "arguments"],
        "CatchClause" => &["param", "body"],
        "ChainExpression"
        | "Decorator"
        | "ExpressionStatement"
        | "JSXExpressionContainer"
        | "JSXSpreadChild"
        | "TSExportAssignment"
        | "TSExternalModuleReference"
        | "TSNonNullExpression" => &["expression"],
        "ClassDeclaration" | "ClassExpression" => &[
            "decorators",
            "id",
            "typeParameters",
            "superClass",
            "superTypeArguments",
            "implements",
            "body",
        ],
        "ConditionalExpression" | "IfStatement" => &["test", "consequent", "alternate"],
        "DoWhileStatement" => &["body", "test"],
        "ExportAllDeclaration" => &["exported", "source", "attributes"],
        "ExportDefaultDeclaration" => &["declaration"],
        "ExportNamedDeclaration" => &["declaration", "specifiers", "source", "attributes"],
        "ExportSpecifier" => &["local", "exported"],
        "ForInStatement" | "ForOfStatement" => &["left", "right", "body"],
        "ForStatement" => &["init", "test", "update", "body"],
        "FunctionDeclaration" | "FunctionExpression" | "TSDeclareFunction" => {
            &["id", "typeParameters", "params", "returnType", "body"]
        }
        "Identifier" => &["decorators", "typeAnnotation"],
        "ImportDeclaration" => &["specifiers", "source", "attributes"],
        "ImportDefaultSpecifier" | "ImportNamespaceSpecifier" => &["local"],
        "ImportExpression" => &["source", "options"],
        "ImportSpecifier" => &["imported", "local"],
        "JSXAttribute" => &["name", "value"],
        "JSXClosingElement" => &["name"],
        "JSXElement" => &["openingElement", "children", "closingElement"],
        "JSXFragment" => &["openingFragment", "children", "closingFragment"],
        "JSXNamespacedName" => &["namespace", "name"],
        "JSXOpeningElement" => &["name", "typeArguments", "attributes"],
        "LabeledStatement" => &["label", "body"],
        "JSXMemberExpression" | "MemberExpression" => &["object", "property"],
        "MetaProperty" => &["meta", "property"],
        "MethodDefinition" => &["decorators", "key", "value"],
        "ObjectExpression" => &["properties"],
        "ObjectPattern" => &["decorators", "properties", "typeAnnotation"],
        "ImportAttribute" | "Property" | "TSAbstractMethodDefinition" => &["key", "value"],
        "RestElement" => &["decorators", "argument", "typeAnnotation"],
        "SequenceExpression" => &["expressions"],
        "SwitchCase" => &["test", "consequent"],
        "SwitchStatement" => &["discriminant", "cases"],
        "TaggedTemplateExpression" => &["tag", "typeArguments", "quasi"],
        "TemplateLiteral" => &["quasis", "expressions"],
        "TryStatement" => &["block", "handler", "finalizer"],
        "VariableDeclaration" => &["declarations"],
        "VariableDeclarator" => &["id", "init"],
        "WhileStatement" => &["test", "body"],
        "WithStatement" => &["object", "body"],
        "TSAbstractAccessorProperty" | "TSAbstractPropertyDefinition" => {
            &["decorators", "key", "typeAnnotation"]
        }
        "TSArrayType" => &["elementType"],
        "TSAsExpression" | "TSSatisfiesExpression" => &["expression", "typeAnnotation"],
        "TSCallSignatureDeclaration"
        | "TSConstructSignatureDeclaration"
        | "TSConstructorType"
        | "TSFunctionType" => &["typeParameters", "params", "returnType"],
        "TSClassImplements" | "TSInstantiationExpression" | "TSInterfaceHeritage" => {
            &["expression", "typeArguments"]
        }
        "TSConditionalType" => &["checkType", "extendsType", "trueType", "falseType"],
        "TSEmptyBodyFunctionExpression" => &["id", "typeParameters", "params", "returnType"],
        "TSEnumBody" | "TSTypeLiteral" => &["members"],
        "TSEnumDeclaration" => &["id", "body"],
        "TSEnumMember" => &["id", "initializer"],
        "TSImportEqualsDeclaration" => &["id", "moduleReference"],
        "TSImportType" => &["source", "options", "qualifier", "typeArguments"],
        "TSIndexSignature" => &["parameters", "typeAnnotation"],
        "TSIndexedAccessType" => &["objectType", "indexType"],
        "TSInferType" => &["typeParameter"],
        "TSInterfaceDeclaration" => &["id", "typeParameters", "extends", "body"],
        "TSIntersectionType" | "TSUnionType" => &["types"],
        "TSLiteralType" => &["literal"],
        "TSMappedType" => &["key", "constraint", "nameType", "typeAnnotation"],
        "TSMethodSignature" => &["key", "typeParameters", "params", "returnType"],
        "TSModuleDeclaration" => &["id", "attributes", "body"],
        "TSNamedTupleMember" => &["label", "elementType"],
        "TSNamespaceExportDeclaration" => &["id"],
        "TSOptionalType" | "TSRestType" | "TSTypeAnnotation" | "TSTypeOperator" => {
            &["typeAnnotation"]
        }
        "TSParameterProperty" => &["decorators", "parameter"],
        "TSPropertySignature" => &["key", "typeAnnotation"],
        "TSTemplateLiteralType" => &["quasis", "types"],
        "TSTupleType" => &["elementTypes"],
        "TSTypeAliasDeclaration" => &["id", "typeParameters", "typeAnnotation"],
        "TSTypeAssertion" => &["typeAnnotation", "expression"],
        "TSTypeParameter" => &["name", "constraint", "default"],
        "TSTypeParameterDeclaration" | "TSTypeParameterInstantiation" => &["params"],
        "TSTypePredicate" => &["parameterName", "typeAnnotation"],
        "TSTypeQuery" => &["exprName", "typeArguments"],
        "TSTypeReference" => &["typeName", "typeArguments"],
        _ => &[],
    }
}

/// Index of a node in [`EsTree`].
pub type NodeIndex = usize;

/// A JavaScript value in a field of a node.
#[derive(Debug)]
enum Value<'j> {
    Null,
    Boolean(bool),
    Number(f64),
    String(Cow<'j, str>),
    Array(Vec<Value<'j>>),
    /// An object that is no node, for example `regex` of a literal.
    Object(Vec<(&'j str, Value<'j>)>),
    Node(NodeIndex),
    /// JSON has no form for these two.
    BigInt(String),
    RegExp(String),
}

impl Value<'_> {
    /// Copies what a second field can share: a child node, a list of them, or nothing.
    fn copy(&self) -> Self {
        match self {
            Self::Node(node) => Self::Node(*node),
            Self::Array(list) => Self::Array(list.iter().map(Self::copy).collect()),
            _ => Self::Null,
        }
    }
}

#[derive(Debug)]
pub struct Node<'j> {
    pub kind: Cow<'j, str>,
    pub span: Span,
    parent: Option<NodeIndex>,
    fields: Vec<(&'j str, Value<'j>)>,
}

/// The tree that an ESLint rule sees, from the JSON that Oxc gives to JS plugins.
#[derive(Debug)]
pub struct EsTree<'j> {
    pub nodes: Vec<Node<'j>>,
    root: NodeIndex,
    source_text: &'j str,
    is_typescript: bool,
    /// First class such as `:foo` that esquery does not know, with the node it was tested on.
    pub unknown_class: OnceCell<(NodeIndex, String)>,
}

/// Serializes a program for [`EsTree::new`].
pub fn serialize(program: &Program) -> String {
    program.to_estree_json(program.source_type.is_typescript(), false)
}

/// Serializes the tokens of a file for [`EsTree::new`], with the types that ESLint's parsers give them.
pub fn serialize_tokens(ctx: &LintContext) -> String {
    let program = ctx.nodes().program();
    // The tree counts in bytes, and the table of an empty text converts nothing
    let table = Utf8ToUtf16::new("");
    let options = ESTreeTokenOptions::new(program.source_type.is_typescript());
    let source_code = ctx.source_code();
    to_estree_tokens_json(source_code.tokens(), program, source_code.text(), &table, options)
}

impl<'j> EsTree<'j> {
    /// `no-restricted-syntax` and `indent` call it once per file. Declare such a rule with `tokens`.
    ///
    /// @param `selectors` - The selectors that run on the tree. It only gets `comments` and `tokens` if
    /// one of them can read these.
    pub fn new<'s>(
        ctx: &'j LintContext<'_>,
        mut selectors: impl Iterator<Item = &'s Selector>,
    ) -> Self {
        let program = ctx.nodes().program();
        let mut reader = JsonReader { json: ctx.estree_json(), position: 0, nodes: vec![] };
        let Value::Node(root) = reader.value() else { unreachable!("a program is a node") };
        let mut tree = Self {
            nodes: reader.nodes,
            root,
            source_text: program.source_text,
            is_typescript: program.source_type.is_typescript(),
            unknown_class: OnceCell::new(),
        };
        let source_type = if is_module(ctx) {
            "module"
        } else if is_commonjs(ctx) && !tree.is_typescript {
            // The parser of typescript-eslint has no word for it
            "commonjs"
        } else {
            "script"
        };
        tree.set_field(root, "sourceType", Value::String(Cow::Borrowed(source_type)));
        // ESLint's parsers have it in `comments`
        tree.nodes[root].fields.retain(|(name, _)| *name != "hashbang");
        for index in 0..tree.nodes.len() {
            match (tree.nodes[index].kind.as_ref(), tree.field(index, "value")) {
                ("JSXText", _) => tree.decode_jsx_text(index, true),
                ("JSXAttribute", Some(Value::Node(value))) => tree.decode_jsx_text(*value, false),
                _ => {}
            }
            if tree.is_typescript {
                tree.match_typescript_estree(index);
            } else {
                tree.match_espree(index);
            }
        }
        tree.set_parents();
        if selectors.any(Selector::reads_tokens) {
            tree.add_comments_and_tokens(ctx);
        }
        tree
    }

    /// Adds the two lists of `Program` that no visitor key names, so only a field path reaches them.
    fn add_comments_and_tokens(&mut self, ctx: &'j LintContext<'_>) {
        let source_code = ctx.source_code();
        let hashbang = source_code
            .hashbang()
            .map(|span| ("Shebang", span, Span::new(span.start + 2, span.end)));
        let found = source_code.comments().iter().map(|comment| {
            let kind = if comment.is_block() { "Block" } else { "Line" };
            (kind, comment.span, comment.content_span())
        });
        let mut comments = vec![];
        for (kind, span, content) in hashbang.into_iter().chain(found) {
            let value = Value::String(Cow::Borrowed(source_code.text_of(content)));
            comments.push(Value::Node(self.nodes.len()));
            self.nodes.push(Node {
                kind: Cow::Borrowed(kind),
                span,
                parent: None,
                fields: vec![("value", value)],
            });
        }
        self.set_field(self.root, "comments", Value::Array(comments));

        let nodes = std::mem::take(&mut self.nodes);
        let mut reader = JsonReader { json: ctx.estree_tokens_json(), position: 0, nodes };
        let first = reader.nodes.len();
        let tokens = reader.value();
        self.nodes = reader.nodes;
        self.set_field(self.root, "tokens", tokens);
        // espree decodes the text between two tags, but not the one of an attribute
        for token in first..self.nodes.len() {
            if !self.is_typescript
                && self.nodes[token].kind == "JSXText"
                && !matches!(self.field(token - 1, "value"), Some(Value::String(text)) if text == "=")
            {
                self.decode_jsx_text(token, true);
            }
        }
    }

    /// Repeats what espree does after acorn made the node.
    fn match_espree(&mut self, index: NodeIndex) {
        let node = &mut self.nodes[index];
        // Oxc writes both also for JavaScript, but espree has neither
        node.fields.retain(|(name, _)| !matches!(*name, "decorators" | "phase"));
        match node.kind.as_ref() {
            // The span includes the backtick, or `}` and `${`
            "TemplateElement" => {
                let end = node.span.end as usize;
                let length = if self.source_text[end..].starts_with("${") { 2 } else { 1 };
                node.span = Span::new(node.span.start - 1, node.span.end + length);
            }
            // `import { a }` holds one node twice, so both visits find it in both fields
            "ImportSpecifier" => self.share_fields(index, "imported", "local"),
            "ExportSpecifier" => self.share_fields(index, "local", "exported"),
            // acorn takes every literal that ends in `n` for a big integer, also a text
            "JSXText" => {
                if self.source_text[..node.span.end as usize].ends_with('n')
                    && let Some(Value::String(text)) = self.field(index, "value")
                {
                    let text = Value::String(text.clone());
                    self.set_field(index, "bigint", text);
                }
            }
            _ => {}
        }
    }

    /// Adds the old names that typescript-eslint keeps for some fields.
    fn match_typescript_estree(&mut self, index: NodeIndex) {
        let Node { kind, fields, .. } = &mut self.nodes[index];
        let kind = kind.clone();
        // Oxc writes `null` for these, typescript-estree leaves them `undefined`
        fields.retain(|(name, value)| {
            !matches!(value, Value::Null)
                || match *name {
                    "accessibility" | "constraint" | "default" | "directive" | "initializer"
                    | "readonly" | "returnType" | "superTypeArguments" | "typeParameters" => false,
                    "body" => kind != "TSDeclareFunction",
                    "typeAnnotation" => kind == "TSTypePredicate",
                    "typeArguments" => kind == "TSImportType",
                    "value" => kind != "RestElement",
                    _ => true,
                }
        });
        let mut alias = |from: &str, to: &'static str| {
            if let Some(value) = self.field(index, from).map(Value::copy) {
                self.set_field(index, to, value);
            }
        };
        match kind.as_ref() {
            "ImportDeclaration" | "ExportNamedDeclaration" | "ExportAllDeclaration" => {
                alias("attributes", "assertions");
            }
            "ImportExpression" => alias("options", "attributes"),
            "TSEnumDeclaration" => {
                if let Some(Value::Node(body)) = self.field(index, "body")
                    && let Some(members) = self.field(*body, "members").map(Value::copy)
                {
                    self.set_field(index, "members", members);
                }
            }
            "TSModuleDeclaration" => {
                if let Some(Value::Node(id)) = self.field(index, "id")
                    && self.nodes[*id].kind == "Literal"
                {
                    self.set_field(index, "attributes", Value::Array(vec![]));
                }
            }
            "AssignmentPattern" => {
                if let Some(&Value::Node(left)) = self.field(index, "left") {
                    // The span of `@A() b = c` starts at `b`, and the one of `[(a) = b] = c` at the `(`
                    if matches!(self.field(index, "decorators"), Some(Value::Array(list)) if !list.is_empty())
                    {
                        self.nodes[index].span.start = self.nodes[left].span.start;
                    }
                    // `(a? = 1) => a`: typescript-eslint gives the `?` to `a`. Oxc gives it to the whole
                    // parameter, and to nobody in `constructor(private a? = 1)`
                    let Span { start, end, .. } = self.nodes[left].span;
                    #[expect(clippy::cast_possible_truncation, reason = "files are under 4 GiB")]
                    let end_of_name = match self.field(left, "name") {
                        Some(Value::String(name)) => start + name.len() as u32,
                        _ => end,
                    };
                    if end_of_question_mark(self.source_text, end_of_name) > end_of_name {
                        self.nodes[left].span.end = end_of_question_mark(self.source_text, end);
                        self.set_field(left, "optional", Value::Boolean(true));
                        self.set_field(index, "optional", Value::Boolean(false));
                    }
                }
            }
            // The span of `@A() b?` starts at `b`, but Oxc starts it at the `@`
            "Identifier" | "ObjectPattern" | "ArrayPattern" => {
                if let Some(Value::Array(decorators)) = self.field(index, "decorators")
                    && let Some(&Value::Node(last)) = decorators.last()
                {
                    let end = self.nodes[last].span.end;
                    let name = skip_trivia(&self.source_text[end as usize..]);
                    #[expect(clippy::cast_possible_truncation, reason = "files are under 4 GiB")]
                    let start = (self.source_text.len() - name.len()) as u32;
                    self.nodes[index].span.start = start;
                }
            }
            "TSImportType" => {
                self.wrap(index, "TSLiteralType", &[("source", "literal")], "argument");
            }
            "TSMappedType" => {
                let fields = [("key", "name"), ("constraint", "constraint")];
                self.wrap(index, "TSTypeParameter", &fields, "typeParameter");
            }
            _ => {}
        }
    }

    /// Adds a node that only a field path can reach, because no visitor key names it.
    fn wrap(
        &mut self,
        index: NodeIndex,
        kind: &'static str,
        fields: &[(&str, &'static str)],
        name: &'static str,
    ) {
        let fields = fields
            .iter()
            .filter_map(|(from, to)| Some((*to, self.field(index, from)?.copy())))
            .collect();
        let span = self.nodes[index].span;
        self.nodes.push(Node { kind: Cow::Borrowed(kind), span, parent: None, fields });
        self.set_field(index, name, Value::Node(self.nodes.len() - 1));
    }

    /// Oxc keeps entities such as `&nbsp;` in the text and the attributes of JSX.
    fn decode_jsx_text(&mut self, index: NodeIndex, is_child: bool) {
        let Some(Value::String(text)) = self.field(index, "value") else { return };
        let span = self.nodes[index].span;
        let decoded = if is_child {
            decode_jsx(text, true, self.is_typescript)
        } else {
            decode_jsx_attribute(text, span, self.source_text, self.is_typescript)
        };
        if let Cow::Owned(text) = decoded {
            self.set_field(index, "value", Value::String(Cow::Owned(text)));
        }
    }

    fn set_field(&mut self, node: NodeIndex, name: &'static str, value: Value<'j>) {
        let fields = &mut self.nodes[node].fields;
        match fields.iter_mut().find(|(field, _)| *field == name) {
            Some(field) => field.1 = value,
            None => fields.push((name, value)),
        }
    }

    fn share_fields(&mut self, node: NodeIndex, first: &str, second: &str) {
        let find = |name| match self.field(node, name) {
            Some(Value::Node(child)) => Some(*child),
            _ => None,
        };
        if let (Some(first), Some(shared)) = (find(first), find(second))
            && self.nodes[first].span == self.nodes[shared].span
        {
            let field = self.nodes[node].fields.iter_mut().find(|(name, _)| *name == second);
            field.unwrap().1 = Value::Node(first);
        }
    }

    fn set_parents(&mut self) {
        let mut stack = vec![self.root];
        while let Some(node) = stack.pop() {
            for child in self.children(node) {
                self.nodes[child].parent = Some(node);
                stack.push(child);
            }
        }
    }

    fn field(&self, node: NodeIndex, name: &str) -> Option<&Value<'j>> {
        self.nodes[node].fields.iter().find(|(field, _)| *field == name).map(|(_, value)| value)
    }

    fn lists(&self, node: NodeIndex) -> impl Iterator<Item = &[Value<'j>]> {
        visitor_keys(&self.nodes[node].kind).iter().filter_map(move |key| {
            match self.field(node, key) {
                Some(Value::Array(list)) => Some(list.as_slice()),
                _ => None,
            }
        })
    }

    /// Child nodes in the order that ESLint visits them.
    fn children(&self, node: NodeIndex) -> Vec<NodeIndex> {
        let mut children = vec![];
        for key in visitor_keys(&self.nodes[node].kind) {
            match self.field(node, key) {
                Some(Value::Node(child)) => children.push(*child),
                Some(Value::Array(list)) => children.extend(list.iter().filter_map(as_node)),
                _ => {}
            }
        }
        children
    }

    /// Calls the function for every node, once on the way in and once on the way out.
    pub fn traverse(&self, visit: &mut impl FnMut(NodeIndex, bool)) {
        self.traverse_node(self.root, visit);
    }

    fn traverse_node(&self, node: NodeIndex, visit: &mut impl FnMut(NodeIndex, bool)) {
        visit(node, false);
        for child in self.children(node) {
            self.traverse_node(child, visit);
        }
        visit(node, true);
    }

    fn any_node(&self, node: NodeIndex, matches: &impl Fn(NodeIndex) -> bool) -> bool {
        matches(node) || self.children(node).into_iter().any(|child| self.any_node(child, matches))
    }

    /// Reads a field path such as `callee.property.name`.
    fn get_path(&self, node: NodeIndex, path: &[String]) -> Field<'_, 'j> {
        let mut current = Field::Node(node);
        for key in path {
            let index = key.parse::<usize>().ok();
            current = match current {
                // The original stops here and compares with what it has
                Field::Undefined | Field::Json(Value::Null) => return current,
                Field::Node(node) => self.get_node_field(node, key),
                Field::Json(Value::Array(list)) => match index {
                    Some(index) => list.get(index).map_or(Field::Undefined, Field::of_json),
                    #[expect(clippy::cast_precision_loss, reason = "a file has fewer nodes")]
                    None if key == "length" => Field::Number(list.len() as f64),
                    None => Field::Undefined,
                },
                Field::Json(Value::Object(fields)) => fields
                    .iter()
                    .find(|(name, _)| name == key)
                    .map_or(Field::Undefined, |(_, value)| Field::of_json(value)),
                #[expect(clippy::cast_precision_loss, reason = "a file is shorter")]
                Field::Json(Value::String(text)) if key == "length" => {
                    Field::Number(units(text).len() as f64)
                }
                Field::Json(Value::String(text)) => {
                    let unit = index.and_then(|index| units(text).get(index).copied());
                    unit.map_or(Field::Undefined, |unit| Field::Text(from_units([unit])))
                }
                Field::Range(span) => match index {
                    Some(0) => Field::Number(self.utf16_offset(span.start)),
                    Some(1) => Field::Number(self.utf16_offset(span.end)),
                    _ => Field::Undefined,
                },
                Field::Location(span) => match key.as_str() {
                    "start" => Field::Position(span.start),
                    "end" => Field::Position(span.end),
                    _ => Field::Undefined,
                },
                Field::Position(offset) => match key.as_str() {
                    "line" => Field::Number(self.line_and_column(offset).0),
                    "column" => Field::Number(self.line_and_column(offset).1),
                    _ => Field::Undefined,
                },
                Field::Json(_) | Field::Number(_) | Field::Kind(_) | Field::Text(_) => {
                    Field::Undefined
                }
            };
        }
        current
    }

    fn get_node_field(&self, node: NodeIndex, key: &str) -> Field<'_, 'j> {
        let Node { kind, span, parent, .. } = &self.nodes[node];
        match key {
            "type" => Field::Kind(kind),
            "parent" => parent.map_or(Field::Json(&Value::Null), Field::Node),
            // Nodes of typescript-eslint only have `range`
            "start" if !self.is_typescript => Field::Number(self.utf16_offset(span.start)),
            "end" if !self.is_typescript => Field::Number(self.utf16_offset(span.end)),
            "range" => Field::Range(*span),
            "loc" => Field::Location(*span),
            _ => self.field(node, key).map_or(Field::Undefined, Field::of_json),
        }
    }

    /// Text in front of an offset. ESLint counts from behind a byte order mark.
    fn text_before(&self, offset: u32) -> &'j str {
        let before = &self.source_text[..offset as usize];
        before.strip_prefix('\u{feff}').unwrap_or(before)
    }

    #[expect(clippy::cast_precision_loss, reason = "files are under 4 GiB")]
    fn utf16_offset(&self, offset: u32) -> f64 {
        self.text_before(offset).encode_utf16().count() as f64
    }

    /// Line from one and column from zero, like `node.loc`.
    #[expect(clippy::cast_precision_loss, reason = "files are under 4 GiB")]
    fn line_and_column(&self, offset: u32) -> (f64, f64) {
        let before = self.text_before(offset);
        let is_line_break = |char| matches!(char, '\n' | '\r' | '\u{2028}' | '\u{2029}');
        let pairs = before.matches("\r\n").count();
        let line = before.matches(is_line_break).count() - pairs + 1;
        let start = before
            .rfind(is_line_break)
            .map_or(0, |index| index + before[index..].chars().next().map_or(0, char::len_utf8));
        (line as f64, before[start..].encode_utf16().count() as f64)
    }

    /// Text that JavaScript makes of a value, for example in `"" + value`.
    fn to_text(&self, value: &Field<'_, 'j>) -> String {
        match value {
            Field::Undefined => "undefined".to_string(),
            Field::Number(number) => number.to_js_string(),
            Field::Kind(kind) => (*kind).to_string(),
            Field::Text(text) => text.clone(),
            Field::Range(span) => format!(
                "{},{}",
                self.utf16_offset(span.start).to_js_string(),
                self.utf16_offset(span.end).to_js_string()
            ),
            Field::Node(_) | Field::Location(_) | Field::Position(_) => {
                "[object Object]".to_string()
            }
            Field::Json(value) => match value {
                Value::Null => "null".to_string(),
                Value::Boolean(value) => value.to_string(),
                Value::Number(number) => number.to_js_string(),
                Value::String(text) => text.to_string(),
                Value::BigInt(text) | Value::RegExp(text) => text.clone(),
                Value::Object(_) | Value::Node(_) => "[object Object]".to_string(),
                Value::Array(list) => {
                    let items = list.iter().map(|item| match item {
                        Value::Null => String::new(),
                        item => self.to_text(&Field::of_json(item)),
                    });
                    items.collect::<Vec<_>>().join(",")
                }
            },
        }
    }

    /// Number that JavaScript makes of a value for `<` and `>`.
    fn to_number(&self, value: &Field<'_, 'j>) -> f64 {
        match value {
            Field::Undefined => f64::NAN,
            Field::Number(number) | Field::Json(Value::Number(number)) => *number,
            Field::Json(Value::Null) => 0.0,
            Field::Json(Value::Boolean(value)) => f64::from(u8::from(*value)),
            value => text_to_number(&self.to_text(value)),
        }
    }
}

/// What a field path leads to. Some fields are not in the JSON, because ESLint adds them later.
#[derive(Debug)]
enum Field<'t, 'j> {
    Undefined,
    Node(NodeIndex),
    Json(&'t Value<'j>),
    Kind(&'t str),
    /// One character of a string.
    Text(String),
    Number(f64),
    Range(Span),
    Location(Span),
    Position(u32),
}

impl<'t, 'j> Field<'t, 'j> {
    fn of_json(value: &'t Value<'j>) -> Self {
        match value {
            Value::Node(node) => Self::Node(*node),
            value => Self::Json(value),
        }
    }

    fn as_str(&self) -> Option<&str> {
        match self {
            Self::Text(text) => Some(text),
            Self::Kind(text) => Some(text),
            Self::Json(Value::String(text)) => Some(text),
            _ => None,
        }
    }

    fn type_of(&self) -> &'static str {
        match self {
            Self::Undefined => "undefined",
            Self::Kind(_) | Self::Text(_) | Self::Json(Value::String(_)) => "string",
            Self::Number(_) | Self::Json(Value::Number(_)) => "number",
            Self::Json(Value::Boolean(_)) => "boolean",
            Self::Json(Value::BigInt(_)) => "bigint",
            _ => "object",
        }
    }
}

fn as_node(value: &Value) -> Option<NodeIndex> {
    match value {
        Value::Node(node) => Some(*node),
        _ => None,
    }
}

fn text_to_number(text: &str) -> f64 {
    match text.trim() {
        "" => 0.0,
        "Infinity" | "+Infinity" => f64::INFINITY,
        "-Infinity" => f64::NEG_INFINITY,
        // Rust also reads words such as `inf` and `nan`
        text if text
            .contains(|char: char| char.is_ascii_alphabetic() && !matches!(char, 'e' | 'E')) =>
        {
            let parse = |digits: &str, radix| {
                #[expect(clippy::cast_precision_loss, reason = "JavaScript rounds it too")]
                u64::from_str_radix(digits, radix).map_or(f64::NAN, |number| number as f64)
            };
            match text.get(..2) {
                Some("0x" | "0X") => parse(&text[2..], 16),
                Some("0o" | "0O") => parse(&text[2..], 8),
                Some("0b" | "0B") => parse(&text[2..], 2),
                _ => f64::NAN,
            }
        }
        text => text.parse().unwrap_or(f64::NAN),
    }
}

/// Reads the JSON straight into the list of nodes.
///
/// `serde_json` refuses deep trees and strings with a lone surrogate.
struct JsonReader<'j> {
    json: &'j str,
    position: usize,
    nodes: Vec<Node<'j>>,
}

impl<'j> JsonReader<'j> {
    fn peek(&self) -> u8 {
        self.json.as_bytes()[self.position]
    }

    /// Reads one byte if it is the given one.
    fn eat(&mut self, byte: u8) -> bool {
        let is_next = self.peek() == byte;
        self.position += usize::from(is_next);
        is_next
    }

    fn value(&mut self) -> Value<'j> {
        match self.peek() {
            b'{' => self.object(),
            b'[' => {
                self.position += 1;
                let mut list = vec![];
                while !self.eat(b']') {
                    list.push(self.value());
                    self.eat(b',');
                }
                Value::Array(list)
            }
            b'"' => Value::String(self.string()),
            _ => {
                let rest = &self.json[self.position..];
                let length = rest.find([',', '}', ']']).unwrap_or(rest.len());
                self.position += length;
                match &rest[..length] {
                    "null" => Value::Null,
                    "true" => Value::Boolean(true),
                    "false" => Value::Boolean(false),
                    number => Value::Number(number.parse().unwrap_or(f64::NAN)),
                }
            }
        }
    }

    fn string(&mut self) -> Cow<'j, str> {
        self.position += 1;
        let rest = &self.json[self.position..];
        let end = rest.find(['"', '\\']).unwrap();
        if rest.as_bytes()[end] == b'"' {
            self.position += end + 1;
            return Cow::Borrowed(&rest[..end]);
        }
        let mut units: Vec<u16> = vec![];
        let mut chars = rest.char_indices();
        while let Some((index, char)) = chars.next() {
            let char = match char {
                '"' => {
                    self.position += index + 1;
                    break;
                }
                '\\' => match chars.next().unwrap().1 {
                    'b' => '\u{8}',
                    'f' => '\u{c}',
                    'n' => '\n',
                    'r' => '\r',
                    't' => '\t',
                    'u' => {
                        let digits: String = chars.by_ref().take(4).map(|(_, char)| char).collect();
                        units.push(u16::from_str_radix(&digits, 16).unwrap());
                        continue;
                    }
                    char => char,
                },
                char => char,
            };
            units.extend_from_slice(char.encode_utf16(&mut [0; 2]));
        }
        Cow::Owned(from_units(units))
    }

    fn object(&mut self) -> Value<'j> {
        self.position += 1;
        let mut fields = vec![];
        while !self.eat(b'}') {
            let Cow::Borrowed(name) = self.string() else { unreachable!("names need no escape") };
            self.eat(b':');
            fields.push((name, self.value()));
            self.eat(b',');
        }
        let mut take = |name: &str| {
            let index = fields.iter().position(|(field, _)| *field == name)?;
            Some(fields.remove(index).1)
        };
        // Only nodes have a type
        let Some(Value::String(kind)) = take("type") else { return Value::Object(fields) };
        // ESTree has no node for parentheses
        let inner = match kind.as_ref() {
            "ParenthesizedExpression" => take("expression"),
            "TSParenthesizedType" => take("typeAnnotation"),
            _ => None,
        };
        if let Some(inner) = inner {
            return inner;
        }
        let mut offset = |name| match take(name) {
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "it was a `u32` before it became JSON"
            )]
            Some(Value::Number(number)) => number as u32,
            _ => 0,
        };
        let span = Span::new(offset("start"), offset("end"));
        if kind == "Literal" {
            restore_literal(&mut fields);
        }
        self.nodes.push(Node { kind, span, parent: None, fields });
        Value::Node(self.nodes.len() - 1)
    }
}

/// Brings back the values that JSON cannot hold.
fn restore_literal(fields: &mut [(&str, Value)]) {
    let value = fields.iter().find_map(|(name, value)| match (*name, value) {
        ("bigint", Value::String(digits)) => Some(Value::BigInt(digits.to_string())),
        ("regex", Value::Object(regex)) => {
            let part = |name| match regex.iter().find(|(field, _)| *field == name) {
                Some((_, Value::String(text))) => text.as_ref(),
                _ => "",
            };
            Some(Value::RegExp(format!("/{}/{}", part("pattern"), part("flags"))))
        }
        _ => None,
    });
    if let Some(value) = value
        && let Some(field) = fields.iter_mut().find(|(name, _)| *name == "value")
    {
        field.1 = value;
    }
}

/// A parsed selector with what ESLint needs to order it.
#[derive(Debug, Clone)]
pub struct Selector {
    pub source: String,
    /// Whether it ends in `:exit`, which runs after the children of the node.
    pub is_exit: bool,
    root: Matcher,
    /// Lower-case types that ESLint calls the listener for. `None` means every type.
    node_types: Option<Vec<String>>,
    attribute_count: usize,
    identifier_count: usize,
}

#[derive(Debug, Clone)]
enum Matcher {
    Wildcard,
    /// Lower-case type of a node.
    Identifier(String),
    /// The node that `:has()` starts from.
    ExactNode,
    Field(Vec<String>),
    Matches(Vec<Matcher>),
    Compound(Vec<Matcher>),
    Not(Vec<Matcher>),
    Has(Vec<Matcher>),
    Relation(Box<Relation>),
    NthChild(usize),
    NthLastChild(usize),
    Attribute(Vec<String>, AttributeTest),
    Class(Class),
}

#[derive(Debug, Clone)]
struct Relation {
    kind: RelationKind,
    left: Matcher,
    right: Matcher,
    /// Whether `!` marks a side, which makes `~` and `+` look in both directions.
    looks_right: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RelationKind {
    Child,
    Descendant,
    Sibling,
    Adjacent,
}

#[derive(Debug, Clone)]
enum AttributeTest {
    Exists,
    Equals(bool, AttributeValue),
    Compare(&'static str, Literal),
}

#[derive(Debug, Clone)]
enum AttributeValue {
    Literal(Literal),
    RegExp(EcmaRegex),
    Type(String),
}

#[derive(Debug, Clone)]
enum Literal {
    Text(String),
    Number(f64),
}

#[derive(Debug, Clone)]
enum Class {
    Statement,
    Declaration,
    Pattern,
    Expression,
    Function,
    Unknown(String),
}

impl Selector {
    /// # Errors
    /// Returns the reason if ESLint would throw for this selector.
    pub fn parse(source: &str) -> Result<Self, String> {
        let (text, is_exit) =
            source.strip_suffix(":exit").map_or((source, false), |text| (text, true));
        let mut parser = Parser { rest: text };
        parser.spaces();
        let root = parser
            .selectors(Parser::selector)?
            .filter(|_| {
                parser.spaces();
                parser.rest.is_empty()
            })
            // The position in the message of the original is where its grammar got furthest
            .ok_or_else(|| format!("Syntax error in selector \"{text}\""))?;
        let root = one_of(root);
        let (mut attribute_count, mut identifier_count) = (0, 0);
        root.count(&mut attribute_count, &mut identifier_count);
        let node_types = root.node_types();
        let source = source.to_string();
        Ok(Self { source, is_exit, root, node_types, attribute_count, identifier_count })
    }

    /// Whether it can read `Program.comments` or `Program.tokens`, which hardly any selector does.
    fn reads_tokens(&self) -> bool {
        self.source.contains("comments") || self.source.contains("tokens")
    }

    /// Order in which ESLint calls the listeners of one node, the least specific first.
    pub fn compare(&self, other: &Self) -> Ordering {
        self.attribute_count
            .cmp(&other.attribute_count)
            .then_with(|| self.identifier_count.cmp(&other.identifier_count))
            .then_with(|| self.source.encode_utf16().cmp(other.source.encode_utf16()))
    }

    pub fn matches(&self, node: NodeIndex, tree: &EsTree) -> bool {
        let kind = &tree.nodes[node].kind;
        self.node_types
            .as_ref()
            .is_none_or(|types| types.iter().any(|other| other.eq_ignore_ascii_case(kind)))
            && self.root.matches(Place { node, top: None }, tree)
    }
}

fn one_of(mut selectors: Vec<Matcher>) -> Matcher {
    if selectors.len() == 1 { selectors.remove(0) } else { Matcher::Matches(selectors) }
}

/// A node, with the outermost ancestor that a selector can see.
#[derive(Clone, Copy)]
struct Place {
    node: NodeIndex,
    /// Set inside of `:has()`, which cannot look further out than its own node.
    top: Option<NodeIndex>,
}

impl Place {
    fn parent(self, tree: &EsTree) -> Option<Self> {
        if self.top == Some(self.node) {
            return None;
        }
        tree.nodes[self.node].parent.map(|node| Self { node, ..self })
    }
}

impl Matcher {
    /// Counts what makes a selector specific. The original does not look into `:has()`.
    fn count(&self, attributes: &mut usize, identifiers: &mut usize) {
        match self {
            Self::Identifier(_) => *identifiers += 1,
            Self::Field(_) | Self::NthChild(_) | Self::NthLastChild(_) | Self::Attribute(..) => {
                *attributes += 1;
            }
            Self::Matches(list) | Self::Compound(list) | Self::Not(list) => {
                for matcher in list {
                    matcher.count(attributes, identifiers);
                }
            }
            Self::Relation(relation) => {
                relation.left.count(attributes, identifiers);
                relation.right.count(attributes, identifiers);
            }
            Self::Wildcard | Self::ExactNode | Self::Has(_) | Self::Class(_) => {}
        }
    }

    /// Types of the nodes that ESLint tries the selector on.
    ///
    /// For `!A ~ B` that is only `B`, so the `!` changes nothing there.
    fn node_types(&self) -> Option<Vec<String>> {
        match self {
            Self::Identifier(kind) => Some(vec![kind.clone()]),
            Self::Matches(list) => {
                list.iter().map(Self::node_types).collect::<Option<Vec<_>>>().map(|it| it.concat())
            }
            Self::Compound(list) => {
                list.iter().filter_map(Self::node_types).reduce(|mut types, other| {
                    types.retain(|kind| other.contains(kind));
                    types
                })
            }
            Self::Relation(relation) => relation.right.node_types(),
            Self::Class(Class::Function) => Some(
                ["functiondeclaration", "functionexpression", "arrowfunctionexpression"]
                    .map(ToString::to_string)
                    .to_vec(),
            ),
            _ => None,
        }
    }

    fn matches(&self, place: Place, tree: &EsTree) -> bool {
        let node = place.node;
        match self {
            Self::Wildcard => true,
            Self::Identifier(kind) => tree.nodes[node].kind.eq_ignore_ascii_case(kind),
            Self::ExactNode => place.parent(tree).is_none(),
            Self::Field(path) => {
                // The path starts as many levels up as it has names
                let mut ancestor = Some(place);
                for _ in path {
                    ancestor = ancestor.and_then(|place| place.parent(tree));
                }
                ancestor.is_some_and(|ancestor| {
                    is_in_path(node, &Field::Node(ancestor.node), path, tree)
                })
            }
            Self::Matches(list) => list.iter().any(|matcher| matcher.matches(place, tree)),
            Self::Compound(list) => list.iter().all(|matcher| matcher.matches(place, tree)),
            Self::Not(list) => !list.iter().any(|matcher| matcher.matches(place, tree)),
            Self::Has(list) => tree.any_node(node, &|inner| {
                let place = Place { node: inner, top: Some(node) };
                list.iter().any(|matcher| matcher.matches(place, tree))
            }),
            Self::Relation(relation) => relation.matches(place, tree),
            Self::NthChild(nth) => is_nth_child(place, tree, |_| nth.checked_sub(1)),
            Self::NthLastChild(nth) => {
                is_nth_child(
                    place,
                    tree,
                    |length| {
                        if *nth == 0 { None } else { length.checked_sub(*nth) }
                    },
                )
            }
            Self::Attribute(path, test) => test.matches(&tree.get_path(node, path), tree),
            Self::Class(class) => class.matches(place, tree),
        }
    }
}

/// Whether a field path from an ancestor leads to the node. It can pass through lists.
fn is_in_path(node: NodeIndex, ancestor: &Field, path: &[String], tree: &EsTree) -> bool {
    let Some((name, rest)) = path.split_first() else {
        return matches!(ancestor, Field::Node(found) if *found == node);
    };
    if matches!(ancestor, Field::Undefined | Field::Json(Value::Null)) {
        return false;
    }
    let field = match ancestor {
        Field::Node(ancestor) => tree.get_node_field(*ancestor, name),
        _ => Field::Undefined,
    };
    match field {
        Field::Json(Value::Array(list)) => {
            list.iter().any(|item| is_in_path(node, &Field::of_json(item), rest, tree))
        }
        field => is_in_path(node, &field, rest, tree),
    }
}

/// @param `index` - Finds the position to look at from the length of a list.
fn is_nth_child(place: Place, tree: &EsTree, index: impl Fn(usize) -> Option<usize>) -> bool {
    place.parent(tree).is_some_and(|parent| {
        tree.lists(parent.node).any(|list| {
            let child = index(list.len()).and_then(|index| list.get(index));
            child.and_then(as_node) == Some(place.node)
        })
    })
}

impl Relation {
    fn matches(&self, place: Place, tree: &EsTree) -> bool {
        let Self { kind, left, right, looks_right } = self;
        match kind {
            RelationKind::Child => place
                .parent(tree)
                .is_some_and(|parent| right.matches(place, tree) && left.matches(parent, tree)),
            RelationKind::Descendant => {
                right.matches(place, tree)
                    && std::iter::successors(place.parent(tree), |place| place.parent(tree))
                        .any(|ancestor| left.matches(ancestor, tree))
            }
            RelationKind::Sibling | RelationKind::Adjacent => {
                (right.matches(place, tree) && self.any_neighbor(place, tree, left, false))
                    || (*looks_right
                        && left.matches(place, tree)
                        && self.any_neighbor(place, tree, right, true))
            }
        }
    }

    fn any_neighbor(
        &self,
        place: Place,
        tree: &EsTree,
        matcher: &Matcher,
        looks_right: bool,
    ) -> bool {
        let Some(parent) = place.parent(tree) else { return false };
        tree.lists(parent.node).any(|list| {
            let Some(index) = list.iter().position(|item| as_node(item) == Some(place.node)) else {
                return false;
            };
            let neighbors = match (self.kind, looks_right) {
                (RelationKind::Adjacent, false) => &list[index.saturating_sub(1)..index],
                (RelationKind::Adjacent, true) => &list[index + 1..list.len().min(index + 2)],
                (_, false) => &list[..index],
                (_, true) => &list[index + 1..],
            };
            neighbors
                .iter()
                .filter_map(as_node)
                .any(|node| matcher.matches(Place { node, ..place }, tree))
        })
    }
}

impl AttributeTest {
    fn matches(&self, value: &Field, tree: &EsTree) -> bool {
        match self {
            Self::Exists => !matches!(value, Field::Undefined | Field::Json(Value::Null)),
            // `=` with a pattern needs a string, `!=` turns every value into one
            Self::Equals(true, AttributeValue::RegExp(regex)) => {
                value.as_str().is_some_and(|text| regex.is_match(text))
            }
            Self::Equals(is_equal, expected) => {
                let matches = match expected {
                    AttributeValue::RegExp(regex) => regex.is_match(&tree.to_text(value)),
                    AttributeValue::Literal(literal) => literal.to_text() == tree.to_text(value),
                    AttributeValue::Type(name) => value.type_of() == name,
                };
                matches == *is_equal
            }
            Self::Compare(operator, literal) => {
                let order = match literal {
                    // Two strings compare by their text, everything else by its number
                    Literal::Text(text) if is_text(value) => {
                        Some(compare_text(&tree.to_text(value), text))
                    }
                    Literal::Text(text) => tree.to_number(value).partial_cmp(&text_to_number(text)),
                    Literal::Number(number) => tree.to_number(value).partial_cmp(number),
                };
                order.is_some_and(|order| match *operator {
                    "<" => order.is_lt(),
                    "<=" => order.is_le(),
                    ">" => order.is_gt(),
                    _ => order.is_ge(),
                })
            }
        }
    }
}

/// Whether JavaScript compares the value as text. It turns objects into text first.
fn is_text(value: &Field) -> bool {
    !matches!(
        value,
        Field::Undefined
            | Field::Number(_)
            | Field::Json(Value::Null | Value::Boolean(_) | Value::Number(_) | Value::BigInt(_))
    )
}

impl Literal {
    fn to_text(&self) -> Cow<'_, str> {
        match self {
            Self::Text(text) => Cow::Borrowed(text),
            Self::Number(number) => Cow::Owned(number.to_js_string()),
        }
    }
}

impl Class {
    fn matches(&self, place: Place, tree: &EsTree) -> bool {
        let kind = tree.nodes[place.node].kind.as_ref();
        let is_declaration = kind.ends_with("Declaration");
        let is_expression = || {
            kind.ends_with("Expression")
                || kind.ends_with("Literal")
                || kind == "MetaProperty"
                || (kind == "Identifier"
                    && place
                        .parent(tree)
                        .is_none_or(|parent| tree.nodes[parent.node].kind != "MetaProperty"))
        };
        match self {
            Self::Statement => kind.ends_with("Statement") || is_declaration,
            Self::Declaration => is_declaration,
            Self::Pattern => kind.ends_with("Pattern") || is_expression(),
            Self::Expression => is_expression(),
            Self::Function => matches!(
                kind,
                "FunctionDeclaration" | "FunctionExpression" | "ArrowFunctionExpression"
            ),
            // The original throws here, so a selector that never gets this far does no harm
            Self::Unknown(name) => {
                let _ = tree.unknown_class.set((place.node, name.clone()));
                false
            }
        }
    }
}

/// Result of one grammar rule: `Ok(None)` if the text does not fit, and then nothing is read.
type Parsed<T> = Result<Option<T>, String>;

/// Follows the grammar of esquery. Like there, the first choice that fits wins.
struct Parser<'s> {
    rest: &'s str,
}

impl<'s> Parser<'s> {
    fn eat(&mut self, text: &str) -> bool {
        let rest = self.rest.strip_prefix(text);
        self.rest = rest.unwrap_or(self.rest);
        rest.is_some()
    }

    fn take_while(&mut self, matches: impl Fn(char) -> bool) -> &'s str {
        let end = self.rest.find(|char| !matches(char)).unwrap_or(self.rest.len());
        let (taken, rest) = self.rest.split_at(end);
        self.rest = rest;
        taken
    }

    fn spaces(&mut self) {
        self.take_while(|char| char == ' ');
    }

    /// Runs a grammar rule, and goes back to the start if it does not fit.
    fn attempt<T>(&mut self, rule: impl FnOnce(&mut Self) -> Parsed<T>) -> Parsed<T> {
        let start = self.rest;
        let result = rule(self)?;
        if result.is_none() {
            self.rest = start;
        }
        Ok(result)
    }

    fn name(&mut self) -> Option<&'s str> {
        let name = self.take_while(|char| !" [],():#!=><~+.".contains(char));
        (!name.is_empty()).then_some(name)
    }

    /// `a.b.c`
    fn path(&mut self) -> Option<Vec<String>> {
        let mut path = vec![self.name()?.to_string()];
        loop {
            let start = self.rest;
            let Some(name) = self.eat(".").then(|| self.name()).flatten() else {
                self.rest = start;
                return Some(path);
            };
            path.push(name.to_string());
        }
    }

    /// Selectors with commas in between.
    fn selectors(&mut self, selector: fn(&mut Self) -> Parsed<Matcher>) -> Parsed<Vec<Matcher>> {
        let Some(first) = selector(self)? else { return Ok(None) };
        let mut list = vec![first];
        while let Some(next) = self.attempt(|parser| {
            parser.spaces();
            if !parser.eat(",") {
                return Ok(None);
            }
            parser.spaces();
            selector(parser)
        })? {
            list.push(next);
        }
        Ok(Some(list))
    }

    fn operator(&mut self) -> Option<RelationKind> {
        let start = self.rest;
        self.spaces();
        for (text, kind) in [
            (">", RelationKind::Child),
            ("~", RelationKind::Sibling),
            ("+", RelationKind::Adjacent),
        ] {
            if self.eat(text) {
                self.spaces();
                return Some(kind);
            }
        }
        // Only spaces mean a descendant
        (self.rest.len() < start.len()).then_some(RelationKind::Descendant)
    }

    fn selector(&mut self) -> Parsed<Matcher> {
        let Some((mut left, mut is_left_subject)) = self.sequence()? else { return Ok(None) };
        while let Some((kind, (right, is_right_subject))) = self.attempt(|parser| {
            let Some(kind) = parser.operator() else { return Ok(None) };
            Ok(parser.sequence()?.map(|sequence| (kind, sequence)))
        })? {
            // The original looks at a different side for each operator
            let looks_right = match kind {
                RelationKind::Adjacent => is_right_subject,
                _ => is_left_subject,
            };
            left = Matcher::Relation(Box::new(Relation { kind, left, right, looks_right }));
            is_left_subject = false;
        }
        Ok(Some(left))
    }

    /// Inside of `:has()`, a selector can start with an operator.
    fn has_selector(&mut self) -> Parsed<Matcher> {
        self.attempt(|parser| {
            let kind = parser.operator();
            let Some(right) = parser.selector()? else { return Ok(None) };
            let Some(kind) = kind else { return Ok(Some(right)) };
            let left = Matcher::ExactNode;
            let relation = Relation { kind, left, right, looks_right: false };
            Ok(Some(Matcher::Relation(Box::new(relation))))
        })
    }

    /// Conditions for one node, and whether `!` marks it as the subject.
    fn sequence(&mut self) -> Parsed<(Matcher, bool)> {
        self.attempt(|parser| {
            let is_subject = parser.eat("!");
            let mut atoms = vec![];
            while let Some(atom) = parser.atom()? {
                atoms.push(atom);
            }
            Ok((!atoms.is_empty()).then_some((Matcher::Compound(atoms), is_subject)))
        })
    }

    fn atom(&mut self) -> Parsed<Matcher> {
        if self.eat("*") {
            return Ok(Some(Matcher::Wildcard));
        }
        let identifier = self.attempt(|parser| {
            parser.eat("#");
            Ok(parser.name().map(|name| Matcher::Identifier(name.cow_to_lowercase().into_owned())))
        })?;
        if identifier.is_some() {
            return Ok(identifier);
        }
        if self.rest.starts_with('[') {
            return self.attribute();
        }
        if self.rest.starts_with('.') {
            return self.attempt(|parser| {
                parser.eat(".");
                Ok(parser.path().map(Matcher::Field))
            });
        }
        for (start, make) in [
            (":not(", Matcher::Not as fn(Vec<Matcher>) -> Matcher),
            (":matches(", Matcher::Matches),
            (":is(", Matcher::Matches),
            (":has(", Matcher::Has),
        ] {
            let selector = if start == ":has(" { Self::has_selector } else { Self::selector };
            let list = self.attempt(|parser| {
                if !parser.eat(start) {
                    return Ok(None);
                }
                parser.spaces();
                let list = parser.selectors(selector)?;
                parser.spaces();
                Ok(list.filter(|_| parser.eat(")")))
            })?;
            if let Some(list) = list {
                return Ok(Some(make(list)));
            }
        }
        if self.eat(":first-child") {
            return Ok(Some(Matcher::NthChild(1)));
        }
        if self.eat(":last-child") {
            return Ok(Some(Matcher::NthLastChild(1)));
        }
        for (start, make) in [
            (":nth-child(", Matcher::NthChild as fn(usize) -> Matcher),
            (":nth-last-child(", Matcher::NthLastChild),
        ] {
            let index = self.attempt(|parser| {
                if !parser.eat(start) {
                    return Ok(None);
                }
                parser.spaces();
                let digits = parser.take_while(|char| char.is_ascii_digit());
                parser.spaces();
                let is_complete = !digits.is_empty() && parser.eat(")");
                // No list is as long as a number that does not fit
                Ok(is_complete.then(|| digits.parse().unwrap_or(usize::MAX)))
            })?;
            if let Some(index) = index {
                return Ok(Some(make(index)));
            }
        }
        self.class()
    }

    fn class(&mut self) -> Parsed<Matcher> {
        let name = self.attempt(|parser| {
            let is_class = parser.eat(":");
            Ok(is_class.then(|| parser.name()).flatten())
        })?;
        let Some(name) = name else { return Ok(None) };
        let class = match name.cow_to_lowercase().as_ref() {
            "statement" => Class::Statement,
            "declaration" => Class::Declaration,
            "pattern" => Class::Pattern,
            "expression" => Class::Expression,
            "function" => Class::Function,
            _ => Class::Unknown(name.to_string()),
        };
        Ok(Some(Matcher::Class(class)))
    }

    /// `[name]`, `[name=value]`, `[name>1]` and the like.
    fn attribute(&mut self) -> Parsed<Matcher> {
        self.attempt(|parser| {
            parser.eat("[");
            parser.spaces();
            let Some(path) = parser.path() else { return Ok(None) };
            let test = match parser.attempt(Self::equals_pattern)? {
                Some(test) => test,
                None => parser.attempt(Self::compares_literal)?.unwrap_or(AttributeTest::Exists),
            };
            parser.spaces();
            Ok(parser.eat("]").then_some(Matcher::Attribute(path, test)))
        })
    }

    /// `=type(name)` and `=/pattern/`, also with `!=`.
    fn equals_pattern(&mut self) -> Parsed<AttributeTest> {
        self.spaces();
        let is_equal = !self.eat("!");
        if !self.eat("=") {
            return Ok(None);
        }
        self.spaces();
        let type_name = self.attempt(|parser| {
            if !parser.eat("type(") {
                return Ok(None);
            }
            parser.spaces();
            let name = parser.take_while(|char| !matches!(char, ' ' | ')'));
            parser.spaces();
            Ok((!name.is_empty() && parser.eat(")")).then(|| name.to_string()))
        })?;
        let value = match type_name {
            Some(name) => Some(AttributeValue::Type(name)),
            None => self.regex()?.map(AttributeValue::RegExp),
        };
        Ok(value.map(|value| AttributeTest::Equals(is_equal, value)))
    }

    fn compares_literal(&mut self) -> Parsed<AttributeTest> {
        self.spaces();
        let operators = [">=", "<=", "!=", "=", ">", "<"];
        let Some(operator) = operators.into_iter().find(|operator| self.eat(operator)) else {
            return Ok(None);
        };
        self.spaces();
        let literal = match self.string()? {
            Some(text) => Some(Literal::Text(text)),
            None => match self.number() {
                Some(number) => Some(Literal::Number(number)),
                None => self.name().map(|name| Literal::Text(name.to_string())),
            },
        };
        Ok(literal.map(|literal| match operator {
            "=" => AttributeTest::Equals(true, AttributeValue::Literal(literal)),
            "!=" => AttributeTest::Equals(false, AttributeValue::Literal(literal)),
            _ => AttributeTest::Compare(operator, literal),
        }))
    }

    fn string(&mut self) -> Parsed<String> {
        self.attempt(|parser| {
            let mut chars = parser.rest.chars();
            let Some(quote @ ('"' | '\'')) = chars.next() else { return Ok(None) };
            let mut text = String::new();
            while let Some(char) = chars.next() {
                match char {
                    '\\' => match chars.next() {
                        Some('b') => text.push('\u{8}'),
                        Some('f') => text.push('\u{c}'),
                        Some('n') => text.push('\n'),
                        Some('r') => text.push('\r'),
                        Some('t') => text.push('\t'),
                        Some('v') => text.push('\u{b}'),
                        // A dot in a regular expression does not match these, so they stay
                        Some(char @ ('\n' | '\r' | '\u{2028}' | '\u{2029}')) => {
                            text.extend(['\\', char]);
                        }
                        Some(char) => text.push(char),
                        None => return Ok(None),
                    },
                    _ if char == quote => {
                        parser.rest = chars.as_str();
                        return Ok(Some(text));
                    }
                    _ => text.push(char),
                }
            }
            Ok(None)
        })
    }

    fn number(&mut self) -> Option<f64> {
        let start = self.rest;
        let digits = self.take_while(|char| char.is_ascii_digit());
        let after_digits = self.rest;
        // `1.` without a digit after the dot leaves the dot unread
        if self.eat(".") {
            let decimals = self.take_while(|char| char.is_ascii_digit());
            if !decimals.is_empty() {
                let length = start.len() - self.rest.len();
                return start[..length].parse().ok();
            }
            self.rest = after_digits;
        }
        digits.parse().ok()
    }

    fn regex(&mut self) -> Parsed<EcmaRegex> {
        let parts = self.attempt(|parser| {
            if !parser.eat("/") {
                return Ok(None);
            }
            let start = parser.rest;
            let mut chars = start.char_indices();
            let mut in_class = false;
            let end = loop {
                match chars.next() {
                    Some((_, '\\')) => {
                        if chars.next().is_none() {
                            return Ok(None);
                        }
                    }
                    Some((_, '[')) => in_class = true,
                    Some((_, ']')) => in_class = false,
                    Some((index, '/')) if !in_class => break index,
                    Some(_) => {}
                    None => return Ok(None),
                }
            };
            parser.rest = &start[end + 1..];
            let flags = parser.take_while(|char| matches!(char, 'i' | 'm' | 's' | 'u'));
            Ok((end > 0).then_some((&start[..end], flags)))
        })?;
        let Some((pattern, flags)) = parts else { return Ok(None) };
        if flags.char_indices().any(|(index, flag)| flags[index + 1..].contains(flag)) {
            return Err(format!("Invalid flags supplied to RegExp constructor '{flags}'"));
        }
        EcmaRegex::new(pattern, flags).map(Some)
    }
}

#[test]
fn test() {
    crate::eslint_parity::port_cases::test("esquery");
}
