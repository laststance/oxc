use std::cell::OnceCell;

use oxc_ast::ast::Program;
use oxc_data_structures::code_buffer::CodeBuffer;
use oxc_estree::{
    CompactFormatter, ConfigNoFixes, ESTree, ESTreeSpan, SequenceSerializer, Serializer,
    StructSerializer,
};
use oxc_span::Span;

/// Index of a node in an [`EstreeTree`].
pub type EstreeId = u32;

/// The AST in the exact shape that ESLint rules see, with the same node types, fields and ranges.
///
/// Few rules need it. `indent` sets offsets for every ESTree node, unknown TypeScript nodes
/// included.
///
/// Oxc's own ESTree serializer fills the tree, so the shape has the same conformance tests. It
/// never writes JSON, so it is cheaper than the tree in `utils/esquery.rs`. That one also restores
/// the fields that only selectors can ask for.
pub struct EstreeTree {
    nodes: Vec<Node>,
    fields: Vec<(&'static str, Value)>,
    items: Vec<Value>,
    /// JSON text of all strings, numbers and booleans.
    text: String,
    root: EstreeId,
    /// The order of `EstreeTree::events`, once a rule asked for it.
    events: OnceCell<Vec<Visit>>,
}

struct Node {
    /// Where the node type stands in `text`, empty for a plain object such as `regex`.
    r#type: Part,
    span: Span,
    parent: Option<EstreeId>,
    /// Range in `EstreeTree::fields`.
    fields: Part,
}

/// Where the parts of a node lie in one of the lists of the tree. The tree holds one for each field
/// of the file, so it is small.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Part {
    start: u32,
    end: u32,
}

impl Part {
    #[expect(clippy::cast_possible_truncation, reason = "files are under 4 GiB")]
    fn new(start: usize, end: usize) -> Self {
        Self { start: start as u32, end: end as u32 }
    }

    fn range(self) -> std::ops::Range<usize> {
        self.start as usize..self.end as usize
    }
}

/// Value of a node's field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Value {
    Node(EstreeId),
    /// Range in `EstreeTree::items`.
    List(Part),
    /// Range in `EstreeTree::text`.
    Primitive(Part),
}

impl EstreeTree {
    /// @param `node_count` - Nodes of the Oxc AST, which tells how much room the tree takes.
    pub fn new(program: &Program, node_count: usize) -> Self {
        let is_typescript = program.source_type.is_typescript();
        // ESTree has about as many nodes as Oxc. Growing the lists copies them again and again
        let mut builder = Builder {
            buffer: CodeBuffer::with_capacity(node_count * 24),
            formatter: CompactFormatter,
            is_typescript,
            result: None,
            nodes: Vec::with_capacity(node_count),
            fields: Vec::with_capacity(node_count * 5),
            items: Vec::with_capacity(node_count),
            open_fields: vec![],
            open_items: vec![],
        };
        program.serialize(&mut builder);
        let root = match builder.result {
            Some(Value::Node(root)) => root,
            _ => 0,
        };
        Self {
            nodes: builder.nodes,
            fields: builder.fields,
            items: builder.items,
            text: builder.buffer.into_string(),
            root,
            events: OnceCell::new(),
        }
    }

    /// Number of nodes. A parent has a lower index than its children.
    pub fn len(&self) -> EstreeId {
        EstreeId::try_from(self.nodes.len()).unwrap_or(EstreeId::MAX)
    }

    pub fn root(&self) -> EstreeId {
        self.root
    }

    /// Adds the child nodes in the order of the fields. Plain objects do not count.
    ///
    /// It needs no list of its own, for a walk through the whole file.
    ///
    /// @param `last` - Field that comes behind all others.
    pub fn push_children(&self, node: EstreeId, last: Option<&str>, children: &mut Vec<EstreeId>) {
        let mut push = |value: &Value| {
            let values = match value {
                Value::Node(_) => std::slice::from_ref(value),
                _ => self.items(*value),
            };
            for value in values {
                if let Value::Node(child) = value
                    && !self.r#type(*child).is_empty()
                {
                    children.push(*child);
                }
            }
        };
        for (key, value) in self.fields(node) {
            if last != Some(*key) {
                push(value);
            }
        }
        if let Some(value) = last.and_then(|last| self.field(node, last)) {
            push(&value);
        }
    }

    /// ESTree name of the node type, for example `Property`.
    pub fn r#type(&self, node: EstreeId) -> &str {
        &self.text[self.nodes[node as usize].r#type.range()]
    }

    pub fn span(&self, node: EstreeId) -> Span {
        self.nodes[node as usize].span
    }

    pub fn parent(&self, node: EstreeId) -> Option<EstreeId> {
        self.nodes[node as usize].parent
    }

    pub fn fields(&self, node: EstreeId) -> &[(&'static str, Value)] {
        &self.fields[self.nodes[node as usize].fields.range()]
    }

    pub fn field(&self, node: EstreeId, name: &str) -> Option<Value> {
        // Few names share the first letter, so this seldom compares the whole text
        let is_same = |key: &str| key.as_bytes().first() == name.as_bytes().first() && key == name;
        self.fields(node).iter().find(|(key, _)| is_same(key)).map(|(_, value)| *value)
    }

    pub fn items(&self, value: Value) -> &[Value] {
        match value {
            Value::List(part) => &self.items[part.range()],
            _ => &[],
        }
    }

    /// JSON text of a primitive, for example `"a"` or `1`.
    pub fn json(&self, value: Value) -> &str {
        match value {
            Value::Primitive(part) => &self.text[part.range()],
            _ => "",
        }
    }

    /// Node in a field that holds one, or `None` if the field is `null` or missing.
    pub fn node(&self, node: EstreeId, name: &str) -> Option<EstreeId> {
        match self.field(node, name) {
            Some(Value::Node(child)) => Some(child),
            _ => None,
        }
    }

    /// Entries of a list field. A hole in an array is `None`.
    pub fn list(&self, node: EstreeId, name: &str) -> impl Iterator<Item = Option<EstreeId>> + '_ {
        let list = self.field(node, name).map_or(&[][..], |value| self.items(value));
        list.iter().map(|item| match item {
            Value::Node(child) => Some(*child),
            _ => None,
        })
    }

    /// Nodes in a list field, without holes.
    pub fn nodes(&self, node: EstreeId, name: &str) -> impl Iterator<Item = EstreeId> + '_ {
        self.list(node, name).flatten()
    }

    pub fn is_true(&self, node: EstreeId, name: &str) -> bool {
        self.field(node, name).is_some_and(|value| self.json(value) == "true")
    }

    /// Text of a string field without its quotes. It fits names and operators, which need no escapes.
    pub fn string(&self, node: EstreeId, name: &str) -> &str {
        self.field(node, name).map_or("", |value| self.json(value)).trim_matches('"')
    }

    /// Child nodes in source order. Plain objects do not count.
    pub fn children(&self, node: EstreeId) -> Vec<EstreeId> {
        let mut children = vec![];
        self.sorted_children_into(node, &mut children);
        children
    }

    /// `children` in a list of the caller, which has to be empty.
    fn sorted_children_into(&self, node: EstreeId, children: &mut Vec<EstreeId>) {
        for (_, value) in self.fields(node) {
            let values = match value {
                Value::Node(_) => std::slice::from_ref(value),
                _ => self.items(*value),
            };
            children.extend(values.iter().filter_map(|value| match value {
                Value::Node(child) if !self.r#type(*child).is_empty() => Some(*child),
                _ => None,
            }));
        }
        children.sort_by_key(|child| self.span(*child).start);
    }

    /// The outermost node with this range.
    pub fn find_outermost(&self, span: Span) -> Option<EstreeId> {
        let mut node = self.root;
        while self.span(node) != span {
            let children = self.children(node);
            node = *children.iter().find(|child| self.span(**child).contains_inclusive(span))?;
        }
        Some(node)
    }

    /// Whether two values say the same, wherever they stand in the file.
    pub fn is_same(&self, a: Value, b: Value) -> bool {
        match (a, b) {
            (Value::Node(a), Value::Node(b)) => {
                let (a_fields, b_fields) = (self.fields(a), self.fields(b));
                self.r#type(a) == self.r#type(b)
                    && a_fields.len() == b_fields.len()
                    && a_fields
                        .iter()
                        .zip(b_fields)
                        .all(|((a_name, a), (b_name, b))| a_name == b_name && self.is_same(*a, *b))
            }
            (Value::List(..), Value::List(..)) => {
                let (a, b) = (self.items(a), self.items(b));
                a.len() == b.len() && a.iter().zip(b).all(|(a, b)| self.is_same(*a, *b))
            }
            (Value::Primitive(..), Value::Primitive(..)) => self.json(a) == self.json(b),
            _ => false,
        }
    }

    /// All nodes in depth-first order, with the children of each in source order.
    ///
    /// The `indent` rules go through the file this way, and more than one of them can be on.
    pub fn events(&self) -> &[Visit] {
        self.events.get_or_init(|| {
            let mut events = Vec::with_capacity(self.nodes.len() * 2);
            let mut stack = vec![Visit::Enter(self.root)];
            // One list for the children of every node, so that no node allocates its own
            let mut children = vec![];
            while let Some(event) = stack.pop() {
                events.push(event);
                if let Visit::Enter(node) = event {
                    stack.push(Visit::Exit(node));
                    children.clear();
                    self.sorted_children_into(node, &mut children);
                    stack.extend(children.iter().rev().map(|child| Visit::Enter(*child)));
                }
            }
            events
        })
    }
}

#[derive(Debug, Clone, Copy)]
pub enum Visit {
    Enter(EstreeId),
    Exit(EstreeId),
}

/// Collects nodes where the JSON serializer would write braces.
struct Builder {
    buffer: CodeBuffer,
    formatter: CompactFormatter,
    is_typescript: bool,
    /// The node or list that was serialized last. Primitives leave it empty.
    result: Option<Value>,
    nodes: Vec<Node>,
    fields: Vec<(&'static str, Value)>,
    items: Vec<Value>,
    /// Fields of nodes that are not finished yet.
    open_fields: Vec<(&'static str, Value)>,
    /// Items of lists that are not finished yet.
    open_items: Vec<Value>,
}

impl Builder {
    fn add<T: ESTree + ?Sized>(&mut self, value: &T) -> Value {
        let start = self.buffer.len();
        self.result = None;
        value.serialize(&mut *self);
        self.result.take().unwrap_or(Value::Primitive(Part::new(start, self.buffer.len())))
    }
}

impl<'s> Serializer for &'s mut Builder {
    type Formatter = CompactFormatter;
    type StructSerializer = NodeBuilder<'s>;
    type SequenceSerializer = ListBuilder<'s>;

    fn include_ts_fields(&self) -> bool {
        self.is_typescript
    }

    fn ranges(&self) -> bool {
        false
    }

    fn serialize_struct(self) -> NodeBuilder<'s> {
        let id = EstreeId::try_from(self.nodes.len()).unwrap_or(EstreeId::MAX);
        self.nodes.push(Node {
            r#type: Part::default(),
            span: Span::empty(0),
            parent: None,
            fields: Part::default(),
        });
        NodeBuilder { id, first_field: self.open_fields.len(), builder: self }
    }

    fn serialize_sequence(self) -> ListBuilder<'s> {
        ListBuilder { first_item: self.open_items.len(), builder: self }
    }

    fn record_fix_path(&mut self) {}

    fn buffer_mut(&mut self) -> &mut CodeBuffer {
        &mut self.buffer
    }

    fn buffer_and_formatter_mut(&mut self) -> (&mut CodeBuffer, &mut CompactFormatter) {
        (&mut self.buffer, &mut self.formatter)
    }
}

struct NodeBuilder<'s> {
    id: EstreeId,
    /// Where the fields of this node start in `Builder::open_fields`.
    first_field: usize,
    builder: &'s mut Builder,
}

impl StructSerializer for NodeBuilder<'_> {
    type Config = ConfigNoFixes;
    type Formatter = CompactFormatter;

    fn serialize_field<T: ESTree + ?Sized>(&mut self, key: &'static str, value: &T) {
        let value = self.builder.add(value);
        if let ("type", Value::Primitive(Part { start, end })) = (key, value) {
            // Leave out the quotes
            self.builder.nodes[self.id as usize].r#type = Part { start: start + 1, end: end - 1 };
        }
        self.builder.open_fields.push((key, value));
    }

    fn serialize_js_field<T: ESTree + ?Sized>(&mut self, key: &'static str, value: &T) {
        if !self.builder.is_typescript {
            self.serialize_field(key, value);
        }
    }

    fn serialize_ts_field<T: ESTree + ?Sized>(&mut self, key: &'static str, value: &T) {
        if self.builder.is_typescript {
            self.serialize_field(key, value);
        }
    }

    fn serialize_span<S: ESTreeSpan>(&mut self, span: S) {
        let [start, end] = span.range();
        self.builder.nodes[self.id as usize].span = Span::new(start, end);
    }

    fn end(self) {
        let Builder { nodes, fields, items, open_fields, buffer, is_typescript, result, .. } =
            self.builder;
        let own = &open_fields[self.first_field..];
        let node = &mut nodes[self.id as usize];
        let r#type = &buffer.as_str()[node.r#type.range()];
        // ESLint's parsers have no nodes for parentheses, so what they hold takes their place
        let inner = match r#type {
            "ParenthesizedExpression" => "expression",
            "TSParenthesizedType" => "typeAnnotation",
            _ => "",
        };
        if let Some((_, inner)) = own.iter().find(|(key, _)| *key == inner) {
            *result = Some(*inner);
            open_fields.truncate(self.first_field);
            return;
        }
        if r#type == "TemplateElement" && !*is_typescript {
            // espree widens the range over the delimiters, as typescript-eslint does
            let is_tail = own.iter().any(|(key, value)| {
                matches!((*key, value), ("tail", Value::Primitive(part))
                    if &buffer.as_str()[part.range()] == "true")
            });
            node.span.start -= 1;
            node.span.end += if is_tail { 1 } else { 2 };
        }
        if r#type == "AssignmentPattern" {
            // typescript-eslint starts `@A() b = c` at `b`
            if let Some((_, Value::Node(left))) = own.iter().find(|(key, _)| *key == "left") {
                let start = nodes[*left as usize].span.start;
                nodes[self.id as usize].span.start = start;
            }
        }
        let node = &mut nodes[self.id as usize];
        node.fields = Part::new(fields.len(), fields.len() + own.len());
        fields.extend(open_fields.drain(self.first_field..));
        for (_, value) in &fields[node.fields.range()] {
            let children = match value {
                Value::Node(_) => std::slice::from_ref(value),
                Value::List(part) => &items[part.range()],
                Value::Primitive(..) => &[],
            };
            for child in children {
                if let Value::Node(child) = child {
                    nodes[*child as usize].parent = Some(self.id);
                }
            }
        }
        *result = Some(Value::Node(self.id));
    }

    fn include_ts_fields(&self) -> bool {
        self.builder.is_typescript
    }

    fn ranges(&self) -> bool {
        false
    }
}

struct ListBuilder<'s> {
    /// Where the items of this list start in `Builder::open_items`.
    first_item: usize,
    builder: &'s mut Builder,
}

impl SequenceSerializer for ListBuilder<'_> {
    fn serialize_element<T: ESTree + ?Sized>(&mut self, value: &T) {
        let value = self.builder.add(value);
        self.builder.open_items.push(value);
    }

    fn end(self) {
        let Builder { items, open_items, result, .. } = self.builder;
        let start = items.len();
        items.extend(open_items.drain(self.first_item..));
        *result = Some(Value::List(Part::new(start, items.len())));
    }
}
