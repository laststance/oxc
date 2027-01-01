//! What `eslint-plugin-react` knows about props: the declared ones, the ones a component reads, and
//! the default values.
//!
//! [`Detector`] follows `propTypes.js`, `usedPropTypes.js` and `defaultProps.js` of the plugin.
//! `utils/react.rs` runs it in its walk through the file and stores the results in the components.
//! The plugin also reads Flow types. Oxc does not parse Flow, so that part is not here.

use std::{
    cell::{OnceCell, RefCell},
    ops::{Deref, DerefMut},
    rc::Rc,
};

use indexmap::IndexMap;
use rustc_hash::{FxBuildHasher, FxHashMap, FxHashSet};

use oxc_str::CompactStr;

use super::{
    super::source_code::is_line_break,
    estree_tree::EstreeId,
    react::{Component, JsValue, Kind, Node, PropWrapper, React, Time, is_object_method},
};

/// Declared props by name, in the order of the declaration.
#[derive(Debug, Clone, Default)]
pub struct PropTypes {
    props: IndexMap<CompactStr, PropType, FxBuildHasher>,
    /// The prop with the name `__proto__`. Setting that key of a JavaScript object adds no property,
    /// but changes the prototype, in which the object looks up every name that it lacks.
    prototype: Option<Box<PropType>>,
}

impl PropTypes {
    /// Whether the prop is required that `propTypes[name]` finds in the prop `__proto__`.
    ///
    /// That prop is an object of the plugin, whose own fields such as `fullName` count as props that
    /// nobody requires. `react/require-default-props` asks this for a name without a prop.
    ///
    /// # Returns
    /// `None` if there is nothing with the name.
    pub fn is_inherited_required(&self, name: &str) -> Option<bool> {
        let prototype = self.prototype.as_ref()?;
        match name {
            PROTOTYPE => Some(prototype.is_required),
            "fullName" | "name" | "node" => Some(false),
            "isRequired" => prototype.is_required.then_some(false),
            "type" | "children" => prototype.shape.as_ref().map(|_| false),
            _ => None,
        }
    }
}

impl Deref for PropTypes {
    type Target = IndexMap<CompactStr, PropType, FxBuildHasher>;

    fn deref(&self) -> &Self::Target {
        &self.props
    }
}

impl DerefMut for PropTypes {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.props
    }
}

impl<'p> IntoIterator for &'p PropTypes {
    type Item = (&'p CompactStr, &'p PropType);
    type IntoIter = indexmap::map::Iter<'p, CompactStr, PropType>;

    fn into_iter(self) -> Self::IntoIter {
        self.props.iter()
    }
}

impl FromIterator<(CompactStr, PropType)> for PropTypes {
    fn from_iter<T: IntoIterator<Item = (CompactStr, PropType)>>(props: T) -> Self {
        Self { props: props.into_iter().collect(), prototype: None }
    }
}

/// What the plugin knows about one declared prop.
#[derive(Debug, Clone)]
pub struct PropType {
    /// `None` if the prop accepts everything, so that no nested prop can be wrong.
    pub shape: Option<PropShape>,
    pub full_name: JsValue,
    pub name: JsValue,
    /// Missing for props that come with a React type, such as `children`.
    pub node: Option<EstreeId>,
    pub is_required: bool,
}

#[derive(Debug, Clone)]
pub enum PropShape {
    /// `shape` and `exact`.
    Shape(PropTypes),
    /// `arrayOf` and `objectOf`. The only entry has the name `__ANY_KEY__`.
    Object(PropTypes),
    Union(Vec<PropType>),
}

impl PropType {
    fn new(shape: Option<PropShape>) -> Self {
        Self {
            shape,
            full_name: JsValue::Undefined,
            name: JsValue::Undefined,
            node: None,
            is_required: false,
        }
    }

    /// Nested props by name. A union has none.
    pub fn children(&self) -> Option<&PropTypes> {
        match self.shape.as_ref()? {
            PropShape::Shape(children) | PropShape::Object(children) => Some(children),
            PropShape::Union(_) => None,
        }
    }

    fn children_mut(&mut self) -> Option<&mut PropTypes> {
        match self.shape.as_mut()? {
            PropShape::Shape(children) | PropShape::Object(children) => Some(children),
            PropShape::Union(_) => None,
        }
    }
}

/// Default values of a component.
#[derive(Debug, Clone)]
pub enum DefaultProps {
    /// They come from another file or a spread, so the plugin cannot list them.
    Unresolved,
    /// Nodes of the default values by name.
    Props(IndexMap<CompactStr, EstreeId, FxBuildHasher>),
}

/// A prop that a component reads.
#[derive(Debug, Clone)]
pub struct UsedProp {
    pub name: JsValue,
    /// `["a", "b"]` for `props.a.b`.
    pub all_names: Vec<JsValue>,
    /// `all_names.join("")`. Every new prop is compared with all others of the component, so a chain with
    /// hundreds of members would take minutes if each comparison joined the names again.
    joined_names: String,
    /// The name in a member expression, or the property in a pattern.
    pub node: EstreeId,
}

impl UsedProp {
    fn new(name: JsValue, all_names: Vec<JsValue>, node: EstreeId) -> Rc<Self> {
        let joined_names = all_names.iter().map(|name| name.to_joined().to_string()).collect();
        Rc::new(Self { name, all_names, joined_names, node })
    }

    /// `usedPropTypesAreEquivalent`.
    pub(super) fn is_same(&self, other: &Self) -> bool {
        self.name == other.name && self.joined_names == other.joined_names
    }
}

/// `[parent, key].join(".")`.
fn full_name(parent: &str, key: &JsValue) -> CompactStr {
    format!("{parent}.{}", key.to_joined()).into()
}

/// The key that stands for the prototype of a JavaScript object, see [`PropTypes::prototype`].
const PROTOTYPE: &str = "__proto__";

/// Adds a declared prop like `declaredPropTypes[name] = prop`.
fn add_prop(prop_types: &mut PropTypes, name: CompactStr, prop: PropType) {
    if name == PROTOTYPE {
        prop_types.prototype = Some(Box::new(prop));
    } else {
        prop_types.insert(name, prop);
    }
}

/// `propWrapperUtil.isPropWrapperFunction`.
pub fn is_prop_wrapper_function(react: React, name: Option<&str>) -> bool {
    is_in_prop_wrappers(react.prop_wrappers(), name)
}

/// Prop wrappers that forbid props without a declaration, which is a setting of its own.
pub fn exact_prop_wrappers<'c>(react: React<'c, '_>) -> Vec<&'c PropWrapper> {
    react.prop_wrappers().iter().filter(|wrapper| wrapper.exact).collect()
}

/// Whether one of the prop wrappers has this name. With the ones of [`exact_prop_wrappers`] it is
/// `propWrapperUtil.isExactPropWrapperFunction`.
pub fn is_in_prop_wrappers<'w>(
    wrappers: impl IntoIterator<Item = &'w PropWrapper>,
    name: Option<&str>,
) -> bool {
    let Some(name) = name else { return false };
    let parts = name.split_once('.').filter(|(_, rest)| !rest.contains('.'));
    wrappers.into_iter().any(|wrapper| {
        let has_both = parts.is_some_and(|(object, property)| {
            wrapper.object.as_deref() == Some(object)
                && wrapper.property.as_deref() == Some(property)
        });
        has_both
            || wrapper.name.as_deref() == Some(name)
            || wrapper.property.as_deref() == Some(name)
    })
}

/// `propsUtil.isRequiredPropType`.
pub fn is_required_prop_type(node: Node) -> bool {
    node.is(Kind::MemberExpression) && node.property_name() == Some("isRequired")
}

/// The original runs out of stack for a variable that stands for itself, and gives up.
#[derive(Debug)]
struct Endless;

/// Something that the original passes on without a check, where `null` and a missing field differ.
#[derive(Clone, Copy)]
enum Given<'c, 'a> {
    Missing,
    Null,
    Node(Node<'c, 'a>),
}

impl<'c, 'a> Given<'c, 'a> {
    fn of(node: Option<Node<'c, 'a>>) -> Self {
        node.map_or(Self::Missing, Self::Node)
    }

    fn field(node: Option<Node<'c, 'a>>, field: &str) -> Self {
        match node {
            Some(node) if node.has(field) => node.get(field).map_or(Self::Null, Self::Node),
            _ => Self::Missing,
        }
    }
}

const LIFECYCLE_METHODS: [&str; 4] = [
    "componentWillReceiveProps",
    "shouldComponentUpdate",
    "componentWillUpdate",
    "componentDidUpdate",
];
const ASYNC_SAFE_LIFECYCLE_METHODS: [&str; 4] = [
    "getDerivedStateFromProps",
    "getSnapshotBeforeUpdate",
    "UNSAFE_componentWillReceiveProps",
    "UNSAFE_componentWillUpdate",
];

/// Generic types of React, with the position of the props among their arguments.
const GENERIC_TYPES: [(&str, usize); 12] = [
    ("ComponentProps", 0),
    ("ComponentPropsWithRef", 0),
    ("ComponentPropsWithoutRef", 0),
    ("ForwardRefRenderFunction", 1),
    ("forwardRef", 1),
    ("VoidFunctionComponent", 0),
    ("VFC", 0),
    ("PropsWithChildren", 0),
    ("SFC", 0),
    ("StatelessComponent", 0),
    ("FunctionComponent", 0),
    ("FC", 0),
];

/// Names of the variables that hold props, with the path that they stand for.
type Variables = Rc<RefCell<FxHashMap<CompactStr, Vec<JsValue>>>>;

/// `createPropVariables` of the plugin, together with its bug: a function that follows another one
/// can write into the variables of the function around it.
#[derive(Default)]
struct PropVariables {
    current: Variables,
    has_been_written: bool,
    stack: Vec<(Variables, bool)>,
}

impl PropVariables {
    fn new() -> Self {
        let current = Variables::default();
        Self { stack: vec![(Rc::clone(&current), false)], current, has_been_written: false }
    }

    fn push_scope(&mut self) {
        self.stack.push((Rc::clone(&self.current), false));
    }

    fn pop_scope(&mut self) {
        self.stack.pop();
        if let Some((variables, has_been_written)) = self.stack.last() {
            self.current = Rc::clone(variables);
            self.has_been_written = *has_been_written;
        }
    }

    fn set(&mut self, name: &str, all_names: Vec<JsValue>) {
        if !self.has_been_written {
            let copy = self.current.borrow().clone();
            self.current = Rc::new(RefCell::new(copy));
            if let Some(top) = self.stack.last_mut() {
                *top = (Rc::clone(&self.current), true);
            }
        }
        self.current.borrow_mut().insert(name.into(), all_names);
    }

    fn get(&self, name: Option<&str>) -> Option<Vec<JsValue>> {
        self.current.borrow().get(name?).cloned()
    }
}

/// Finds the declared props, the used props and the default props of all components.
pub(super) struct Detector<'c, 'a, 'o> {
    react: React<'c, 'a>,
    custom_validators: &'o [String],
    checks_async_safe_methods: bool,
    /// Names that a type from `react` can start with, such as `React` or `FC`.
    react_types: FxHashSet<&'c str>,
    /// `FC` by `X` for `import { FC as X } from "react"`.
    imported_names: FxHashMap<&'c str, &'c str>,
    /// Top-level types by name. Filled when a component first needs one.
    top_level_types: OnceCell<FxHashMap<&'c str, Vec<Node<'c, 'a>>>>,
    class_expressions: Vec<Node<'c, 'a>>,
    variables: PropVariables,
    now: Time,
}

impl<'c, 'a, 'o> Detector<'c, 'a, 'o> {
    pub fn new(react: React<'c, 'a>, custom_validators: &'o [String]) -> Self {
        Self {
            react,
            custom_validators,
            checks_async_safe_methods: react.react_version() >= (16, 3, 0),
            react_types: FxHashSet::default(),
            imported_names: FxHashMap::default(),
            top_level_types: OnceCell::new(),
            class_expressions: vec![],
            variables: PropVariables::new(),
            now: 0,
        }
    }

    /// Runs the handlers for a node that the walk enters.
    pub fn enter(&mut self, node: Node<'c, 'a>) {
        self.now = node.enter();
        match node.kind() {
            Kind::ClassExpression => self.class_expressions.push(node),
            Kind::ClassDeclaration => self.declare_from_super_class(node),
            Kind::PropertyDefinition => {
                if node.get("typeAnnotation").is_some() && node.starts_with_props() {
                    self.declare(node, Self::type_annotation(node), Some(node));
                } else if node.is_prop_types_declaration() {
                    self.declare(node, Given::field(Some(node), "value"), Some(node));
                }
                self.find_default_props_in_field(node);
            }
            Kind::ObjectExpression => {
                for property in node.nodes("properties") {
                    if property.is_prop_types_declaration() {
                        self.declare(node, Given::field(Some(property), "value"), Some(node));
                    }
                }
                self.find_default_props_in_object(node);
            }
            Kind::FunctionExpression => {
                if !node.parent().is_some_and(|parent| parent.is(Kind::MethodDefinition)) {
                    self.declare_from_parameter(node, Some(node));
                }
                self.enter_function(node);
            }
            // The plugin passes no root node here, so it does not look up variables
            Kind::FunctionDeclaration | Kind::ArrowFunctionExpression => {
                self.declare_from_parameter(node, None);
                self.enter_function(node);
            }
            Kind::ImportDeclaration => self.find_react_types(node),
            Kind::MemberExpression => {
                self.declare_from_member(node);
                self.find_default_props_in_member(node);
                self.find_used_member(node);
            }
            Kind::MethodDefinition => {
                self.declare_from_getter(node);
                self.find_default_props_in_getter(node);
            }
            Kind::VariableDeclarator => self.find_used_in_declarator(node),
            Kind::JSXSpreadAttribute => {
                let is_object =
                    node.get("argument").is_some_and(|node| node.is(Kind::ObjectExpression));
                let component = self.parent_component(node);
                self.set(component.unwrap_or(node), |component| {
                    component.add_used(&Rc::default());
                    component.ignore_unused_prop_types_validation = !is_object;
                });
            }
            Kind::ObjectPattern => {
                let parent = node.parent();
                let is_in_lifecycle_method = parent
                    .and_then(Node::parent)
                    .is_some_and(|owner| self.is_lifecycle_method(owner));
                if is_in_lifecycle_method && let Some(parent) = parent {
                    self.mark_as_used(parent, &[]);
                }
            }
            _ => {}
        }
    }

    /// Runs the handlers for a node that the walk leaves.
    pub fn exit(&mut self, node: Node<'c, 'a>) {
        self.now = node.exit();
        match node.kind() {
            Kind::FunctionDeclaration
            | Kind::FunctionExpression
            | Kind::ArrowFunctionExpression => self.variables.pop_scope(),
            Kind::Program => {
                for class in std::mem::take(&mut self.class_expressions) {
                    self.declare_from_super_class(class);
                }
                self.find_used_in_custom_validators();
            }
            _ => {}
        }
    }

    /// `components.set(node, ...)`.
    fn set(&self, node: Node, update: impl FnOnce(&mut Component)) {
        let mut components = self.react.file.components.borrow_mut();
        if let Some(index) = components.closest(node, self.now) {
            update(&mut components.list[index]);
        }
    }

    /// `components.get(utils.getParentComponent(node))`.
    fn parent_component(&self, node: Node) -> Option<Node<'c, 'a>> {
        self.react.component(self.react.parent_component(node, self.now)?, self.now)
    }

    /// `utils.getRelatedComponent`.
    fn related_component(&self, node: Node<'c, 'a>) -> Option<Node<'c, 'a>> {
        let related = self.react.related_node(node)?;
        let mut components = self.react.file.components.borrow_mut();
        let index = components.add(related, 1, self.now);
        Some(self.react.node(components.list[index].node))
    }

    // `propTypes.js`

    /// `markPropTypesAsDeclared`.
    ///
    /// @param `node` - The component, or a node in it.
    /// @param `root` - Node whose scope holds the variables that a declaration can name.
    fn declare(&self, node: Node<'c, 'a>, types: Given<'c, 'a>, root: Option<Node<'c, 'a>>) {
        let Ok(types) = self.resolve_declaration(node, types) else { return };
        let mut declared = None;
        let mut is_ignored = false;
        self.set(node, |component| {
            declared = component.declared_prop_types.take();
            is_ignored = component.ignore_props_validation;
        });
        let had_declaration = declared.is_some();
        let mut declared = declared.unwrap_or_default();
        let result = self.read_declaration(types, root, &mut declared, &mut is_ignored);
        self.set(node, |component| {
            if result.is_ok() {
                component.add_used(&Rc::default());
                component.ignore_props_validation = is_ignored;
            }
            // The original changes a list that is already there before it runs out of stack
            if result.is_ok() || had_declaration {
                component.declared_prop_types = Some(declared);
            }
        });
    }

    /// Follows variables and prop wrappers to the declaration itself.
    fn resolve_declaration(
        &self,
        node: Node<'c, 'a>,
        types: Given<'c, 'a>,
    ) -> Result<Given<'c, 'a>, Endless> {
        let mut types = types;
        let mut path = vec![];
        loop {
            let Given::Node(given) = types else { return Ok(types) };
            if path.contains(&given.id()) {
                return Err(Endless);
            }
            path.push(given.id());
            types = match given.kind() {
                Kind::Identifier => {
                    let variable = given.name().and_then(|name| self.react.variable(node, name));
                    let Some(variable) = variable else { return Ok(types) };
                    let definition =
                        self.react.scopes.variables[variable].defs.last().ok_or(Endless)?;
                    Given::field(self.react.definition_node(definition), "init")
                }
                Kind::CallExpression
                    if is_prop_wrapper_function(
                        self.react,
                        given.get("callee").map(Node::text),
                    ) =>
                {
                    match given.list("arguments").next().flatten() {
                        Some(argument) => Given::Node(argument),
                        None => return Ok(types),
                    }
                }
                _ => return Ok(types),
            };
        }
    }

    fn read_declaration(
        &self,
        types: Given<'c, 'a>,
        root: Option<Node<'c, 'a>>,
        declared: &mut PropTypes,
        is_ignored: &mut bool,
    ) -> Result<(), Endless> {
        let types = match types {
            Given::Node(types) => types,
            Given::Null => return Ok(()),
            Given::Missing => {
                *is_ignored = true;
                return Ok(());
            }
        };
        match types.kind() {
            Kind::ObjectExpression => {
                for property in types.nodes("properties") {
                    let key = property.key_value();
                    let Some(value) = property.get("value") else {
                        *is_ignored = true;
                        continue;
                    };
                    let mut prop = self.read_prop_type(Some(value), &key.to_joined(), root, &[])?;
                    prop.full_name = key.clone();
                    prop.node = Some(property.id());
                    prop.is_required = is_required_prop_type(value);
                    let name = key.to_text();
                    prop.name = key;
                    add_prop(declared, name, prop);
                }
            }
            Kind::MemberExpression => {
                self.read_member_declaration(types, root, declared, is_ignored)?;
            }
            // A call of something that is no prop wrapper declares nothing
            Kind::CallExpression => {}
            Kind::TSTypeReference | Kind::TSTypeAnnotation => {
                *is_ignored = self.read_type(Some(types), root, declared)?;
            }
            _ => *is_ignored = true,
        }
        Ok(())
    }

    /// Reads `A.propTypes.b.c = PropTypes.string`, or another use of such a member expression.
    fn read_member_declaration(
        &self,
        types: Node<'c, 'a>,
        root: Option<Node<'c, 'a>>,
        declared: &mut PropTypes,
        is_ignored: &mut bool,
    ) -> Result<(), Endless> {
        let mut path = vec![];
        let mut current = Some(&*declared);
        let mut member = Some(types);
        // Walk up the properties until the assignment
        while let Some(node) = member
            && let Some(parent) = node.parent()
            && !parent.is(Kind::AssignmentExpression)
            && let Some(property) = node.get("property")
            && let Some(known) = current
        {
            let name = JsValue::of(property.name()).to_text();
            if let Some(prop) = known.get(&name) {
                current = prop.children();
                path.push(name);
                member = Some(parent);
            } else if is_object_method(&name) {
                current = None;
                member = Some(parent);
            } else {
                // This code throws, because nothing declared the key before
                member = None;
            }
        }
        if let Some(node) = member
            && let Some(parent) = node.parent()
            && let Some(property) = node.get("property")
        {
            let object = parent.get("left").filter(|left| *left == node);
            let Some(object) = object.and_then(|left| left.get("object")) else {
                *is_ignored = true;
                return Ok(());
            };
            let parent_name = strip_prop_types_prefix(object.text());
            let value = parent.get("right");
            let name = JsValue::of(property.name());
            let mut prop = self.read_prop_type(value, parent_name, root, &[])?;
            prop.full_name = JsValue::String(full_name(parent_name, &name));
            prop.node = Some(parent.id());
            prop.is_required = value.is_some_and(is_required_prop_type);
            let mut target = declared;
            for key in &path {
                target = target.get_mut(key).and_then(PropType::children_mut).ok_or(Endless)?;
            }
            let key = name.to_text();
            prop.name = name;
            add_prop(target, key, prop);
            return Ok(());
        }
        // Prop types inside of other prop types are no use of them
        let is_in_prop_types = member
            .into_iter()
            .chain(member.into_iter().flat_map(Node::ancestors))
            .any(|node| match node.kind() {
                Kind::AssignmentExpression => {
                    node.get("left").is_some_and(Node::is_prop_types_declaration)
                }
                Kind::PropertyDefinition | Kind::Property => node.is_prop_types_declaration(),
                _ => false,
            });
        if !is_in_prop_types {
            *is_ignored = true;
        }
        Ok(())
    }

    /// `resolveValueForIdentifierNode`.
    ///
    /// @returns `None` if the node names no variable, otherwise the first value of the variable.
    #[expect(clippy::option_option, reason = "a variable can have no value")]
    fn variable_value(
        &self,
        node: Option<Node<'c, 'a>>,
        root: Option<Node<'c, 'a>>,
    ) -> Result<Option<Option<Node<'c, 'a>>>, Endless> {
        let (Some(node), Some(root)) = (node, root) else { return Ok(None) };
        if !node.is(Kind::Identifier) {
            return Ok(None);
        }
        let scopes = self.react.scopes;
        let scope = scopes.scopes[self.react.scope_of(root)].variable_scope;
        let Some(variable) = node.name().and_then(|name| scopes.variable_in(scope, name)) else {
            return Ok(None);
        };
        let definition = scopes.variables[variable].defs.last().ok_or(Endless)?;
        Ok(Some(self.react.definition_node(definition).and_then(|node| node.get("init"))))
    }

    /// `buildReactDeclarationTypes`: reads a value such as `PropTypes.shape({ a: ... })`.
    ///
    /// @param `path` - Calls around the value. A variable can lead back to one of them.
    fn read_prop_type(
        &self,
        value: Option<Node<'c, 'a>>,
        parent_name: &str,
        root: Option<Node<'c, 'a>>,
        path: &[EstreeId],
    ) -> Result<PropType, Endless> {
        let anything = PropType::new(None);
        let validator = value.and_then(|value| value.get("callee")?.object_name());
        if validator.is_some_and(|name| self.custom_validators.iter().any(|it| it == name)) {
            return Ok(anything);
        }
        // `isRequired` can be in the value of the variable or behind its name, but not in both
        let resolved = self.variable_value(value, root)?;
        let mut value = resolved.unwrap_or(value);
        if let Some(node) = value
            && is_required_prop_type(node)
        {
            value = node.get("object");
        }
        if resolved.is_none() {
            value = self.variable_value(value, root)?.unwrap_or(value);
        }

        let Some(call) = value.filter(|value| value.is(Kind::CallExpression)) else {
            return Ok(anything);
        };
        if path.contains(&call.id()) {
            return Err(Endless);
        }
        let path = &[path, &[call.id()]].concat();
        let Some(argument) = call.list("arguments").next().flatten() else { return Ok(anything) };
        let name = call.get("callee").and_then(Node::property_name);
        let shape = match name {
            Some("shape" | "exact") => {
                if !argument.is(Kind::ObjectExpression) {
                    return Ok(anything);
                }
                let mut children = PropTypes::default();
                for property in argument.nodes("properties") {
                    let Some(value) = property.get("value") else { continue };
                    let key = property.key_value();
                    let full_name = full_name(parent_name, &key);
                    let mut child = self.read_prop_type(Some(value), &full_name, root, path)?;
                    child.full_name = JsValue::String(full_name);
                    child.node = Some(property.id());
                    let name = key.to_text();
                    child.name = key;
                    add_prop(&mut children, name, child);
                }
                PropShape::Shape(children)
            }
            Some("arrayOf" | "objectOf") => {
                let any_key = "__ANY_KEY__";
                let full_name = full_name(parent_name, &JsValue::of(Some("*")));
                let mut child = self.read_prop_type(Some(argument), &full_name, root, path)?;
                child.full_name = JsValue::String(full_name);
                child.name = JsValue::of(Some(any_key));
                child.node = Some(argument.id());
                PropShape::Object(PropTypes::from_iter([(any_key.into(), child)]))
            }
            Some("oneOfType") => {
                let types: Vec<PropType> = argument
                    .list("elements")
                    .map(|element| self.read_prop_type(element, parent_name, root, path))
                    .collect::<Result<_, _>>()?;
                if types.is_empty() {
                    return Ok(anything);
                }
                PropShape::Union(types)
            }
            _ => return Ok(anything),
        };
        Ok(PropType::new(Some(shape)))
    }

    /// `import React, { FC as X } from "react"`.
    fn find_react_types(&mut self, node: Node<'c, 'a>) {
        if node.get("source").is_none_or(|source| source.value().as_str() != Some("react")) {
            return;
        }
        for specifier in node.nodes("specifiers") {
            let Some(local) = specifier.get("local").and_then(Node::name) else { continue };
            if !specifier.is(Kind::ImportSpecifier) {
                self.react_types.insert(local);
                continue;
            }
            let imported = specifier.get("imported").and_then(Node::name);
            if let Some(imported) = imported
                && generic_type(imported).is_some()
            {
                self.react_types.insert(local);
                self.imported_names.insert(local, imported);
            }
        }
    }

    /// `class A extends Component<Props>`.
    fn declare_from_super_class(&self, node: Node<'c, 'a>) {
        let arguments = if node.has("superTypeArguments") {
            node.get("superTypeArguments")
        } else {
            node.get("superTypeParameters")
        };
        let Some(arguments) = arguments else { return };
        // Old versions of Flow had the props in the second place
        let is_first = match self.react.flow_version() {
            Some(version) => version >= (0, 53, 0),
            None => arguments.count("params") <= 2,
        };
        let types = arguments.nodes("params").nth(usize::from(!is_first));
        self.declare(node, Given::of(types), Some(node));
    }

    /// `resolveTypeAnnotation`.
    fn type_annotation(node: Node<'c, 'a>) -> Given<'c, 'a> {
        let of_left = node.get("left").and_then(|left| left.get("typeAnnotation"));
        Given::Node(of_left.or_else(|| node.get("typeAnnotation")).unwrap_or(node))
    }

    /// `markAnnotatedFunctionArgumentsAsDeclared`: types on a function component.
    fn declare_from_parameter(&self, node: Node<'c, 'a>, root: Option<Node<'c, 'a>>) {
        let Some(parameter) = node.list("params").next().flatten() else { return };
        let Some(parent) = node.parent() else { return };

        // `forwardRef<HTMLElement, Props>(...)`
        if let Some(callee) = parent.get("callee")
            && let Some(arguments) = parent.type_arguments()
            && (callee.name() == Some("forwardRef")
                || (callee.object_name() == Some("React")
                    && callee.property_name() == Some("forwardRef")))
        {
            let mut declared = PropTypes::default();
            let types = arguments.nodes("params").nth(1);
            if let Ok(is_ignored) = self.read_type(types, root, &mut declared) {
                self.set(node, |component| {
                    component.add_used(&Rc::default());
                    component.declared_prop_types = Some(declared);
                    component.ignore_props_validation = is_ignored;
                });
            }
            return;
        }

        let typed = if parameter.is(Kind::AssignmentPattern) {
            parameter.get("left").unwrap_or(parameter)
        } else {
            parameter
        };
        let is_annotated = typed.get("typeAnnotation").is_some()
            && (typed.is(Kind::ObjectPattern) || typed.starts_with_props());
        let sibling = parent.get("id").filter(|id| id.get("typeAnnotation").is_some());
        if !is_annotated && sibling.is_none() {
            return;
        }
        let is_in_class = || node.ancestors().any(|node| node.is(Kind::ClassBody));
        if node.is(Kind::ArrowFunctionExpression) && is_in_class() {
            return;
        }
        let has_small_name = parent.is(Kind::VariableDeclarator)
            && !super::react::is_first_letter_capitalized(parent.get("id").and_then(Node::name));
        if has_small_name || !self.react.is_returning_jsx_or_null(node) {
            return;
        }

        if is_annotated {
            self.declare(node, Self::type_annotation(parameter), root);
            return;
        }
        // `const A: FC<Props> = (props) => ...`
        let Some(sibling) = sibling else { return };
        let annotation = sibling.get("typeAnnotation").and_then(|it| it.get("typeAnnotation"));
        let Some(annotation) = annotation else { return };
        let is_readable =
            annotation.is(Kind::TSTypeReference) || annotation.type_arguments().is_some();
        if is_readable && self.is_react_generic(annotation) {
            self.declare(node, Self::type_annotation(sibling), root);
        }
    }

    /// `isValidReactGenericTypeAnnotation`.
    fn is_react_generic(&self, annotation: Node) -> bool {
        let Some(name) = annotation.get("typeName") else { return true };
        if let Some(name) = name.name() {
            return self.react_types.contains(name);
        }
        let side = |field: &str| name.get(field).and_then(Node::name);
        match side("right") {
            Some(right) => {
                side("left").is_some_and(|left| self.react_types.contains(left))
                    && generic_type(right).is_some()
            }
            None => true,
        }
    }

    /// `A.propTypes` anywhere in the code.
    fn declare_from_member(&self, node: Node<'c, 'a>) {
        if !node.is_prop_types_declaration() {
            return;
        }
        let Some(component) = self.related_component(node) else { return };
        let Some(parent) = node.parent() else { return };
        let types = parent.get("right").unwrap_or(parent);
        self.declare(component, Given::Node(types), Some(node));
    }

    /// `static get propTypes() { return ... }`.
    fn declare_from_getter(&self, node: Node<'c, 'a>) {
        if !node.is_true("static")
            || node.string("kind") != Some("get")
            || !node.is_prop_types_declaration()
        {
            return;
        }
        let body = node.get("value").and_then(|value| value.get("body"));
        let last = body
            .and_then(|body| body.nodes("body").rev().find(|node| node.is(Kind::ReturnStatement)));
        if let Some(last) = last {
            self.declare(node, Given::field(Some(last), "argument"), Some(node));
        }
    }

    /// Reads props out of a TypeScript type.
    ///
    /// @returns Whether the plugin cannot know all props of the type.
    fn read_type(
        &self,
        types: Option<Node<'c, 'a>>,
        root: Option<Node<'c, 'a>>,
        declared: &mut PropTypes,
    ) -> Result<bool, Endless> {
        let mut reader = TypeReader {
            detector: self,
            root,
            declared,
            members: vec![],
            seen: FxHashSet::default(),
            path: vec![],
            is_ignored: false,
            has_children: false,
            has_class_name: false,
        };
        reader.visit(types)?;
        Ok(reader.finish())
    }

    /// Interfaces and type aliases at the top of the file that have a name.
    fn top_level_types(&self, name: &str) -> &[Node<'c, 'a>] {
        let types = self.top_level_types.get_or_init(|| {
            let mut types: FxHashMap<&'c str, Vec<Node<'c, 'a>>> = FxHashMap::default();
            for item in self.react.program().nodes("body") {
                let declaration = if item.is(Kind::ExportNamedDeclaration) {
                    item.get("declaration")
                } else {
                    Some(item)
                };
                let Some(declaration) = declaration else { continue };
                let is_type = declaration.is(Kind::TSInterfaceDeclaration)
                    || (declaration.is(Kind::TSTypeAliasDeclaration)
                        && (declaration == item || item.string("exportKind") == Some("type")));
                if is_type && let Some(name) = declaration.get("id").and_then(Node::name) {
                    types.entry(name).or_default().push(declaration);
                }
            }
            types
        });
        types.get(name).map_or(&[], Vec::as_slice)
    }

    // `usedPropTypes.js`

    /// `isNodeALifeCycleMethod`.
    fn is_lifecycle_method(&self, node: Node) -> bool {
        let Some(key) = node.get("key") else { return false };
        node.string("kind") == Some("constructor") || self.is_lifecycle_name(key.name())
    }

    fn is_lifecycle_name(&self, name: Option<&str>) -> bool {
        name.is_some_and(|name| {
            LIFECYCLE_METHODS.contains(&name)
                || (self.checks_async_safe_methods && ASYNC_SAFE_LIFECYCLE_METHODS.contains(&name))
        })
    }

    /// `isPropTypesUsageByMemberExpression`: `this.props.a`, `props.a`, `prevProps.a` and the like.
    fn is_props_member(&self, node: Node<'c, 'a>) -> bool {
        let Some(object) = node.get("object").map(Node::unwrap_as) else { return false };
        let react = self.react;
        if react.parent_class_component(node).is_none() {
            return object.name() == Some("props") && !node.is_assignment_target();
        }
        if object.is_this_props() {
            return true;
        }
        let Some(name) = object.name() else { return false };
        let blocks_around =
            || react.scopes_around(node).filter_map(|scope| react.block(scope)?.parent());
        if is_common_name_for_props(name)
            && blocks_around().any(|owner| {
                owner.string("kind") == Some("constructor")
                    || self.is_lifecycle_name(owner.get("key").and_then(Node::name))
            })
        {
            return true;
        }
        // `this.setState((state, props) => props.a)`
        react
            .scopes_around(node)
            .filter_map(|scope| react.block(scope))
            .find_map(|block| {
                let call = block.parent().filter(|parent| is_set_state_call(*parent))?;
                let updater = call.list("arguments").next().flatten()?;
                let is_updater = updater.span().start == block.span().start;
                let props = updater.nodes("params").nth(1).filter(|_| is_updater)?;
                Some(props.name() == Some(name))
            })
            .unwrap_or(false)
    }

    /// `getPropertyName` of `usedPropTypes.js`.
    fn used_name(&self, node: Node<'c, 'a>) -> Option<CompactStr> {
        const COMPUTED: &str = "__COMPUTED_PROP__";
        let property = node.get("property")?;
        let is_computed = node.is_true("computed");
        match property.kind() {
            Kind::Identifier if !is_computed => return property.name().map(Into::into),
            Kind::MemberExpression => return None,
            Kind::Literal => match property.value() {
                JsValue::String(name) => return Some(name).filter(|name| !name.is_empty()),
                JsValue::Number(_) if self.is_props_member(node) => {
                    return Some(property.text().into());
                }
                _ => {}
            },
            _ => {}
        }
        is_computed.then(|| COMPUTED.into())
    }

    /// `markPropTypesAsUsed`.
    fn mark_as_used(&mut self, node: Node<'c, 'a>, parent_names: &[JsValue]) {
        let with = |name: JsValue| {
            let mut names = parent_names.to_vec();
            names.push(name);
            names
        };
        let mut used = None;
        // Object pattern whose properties are the used props
        let mut pattern = None;
        match node.kind() {
            Kind::MemberExpression => {
                if let Some(name) = self.used_name(node) {
                    let all_names = with(JsValue::String(name.clone()));
                    let parent = node.parent();
                    let declared = parent
                        .filter(|parent| parent.is(Kind::VariableDeclarator))
                        .and_then(|parent| parent.get("id"));
                    if let Some(parent) = parent
                        && parent.is(Kind::MemberExpression)
                        && parent.get("object") == Some(node)
                    {
                        self.mark_as_used(parent, &all_names);
                    }
                    match declared {
                        Some(id) if id.is(Kind::ObjectPattern) => {
                            self.mark_as_used(id, &all_names);
                        }
                        id => {
                            if let Some(name) = id.and_then(Node::name) {
                                self.variables.set(name, all_names.clone());
                            }
                        }
                    }
                    if name != "__COMPUTED_PROP__" && !is_object_method(&name) {
                        used = node.get("property").map(|property| {
                            UsedProp::new(JsValue::String(name), all_names, property.id())
                        });
                    }
                }
            }
            Kind::ArrowFunctionExpression
            | Kind::FunctionDeclaration
            | Kind::FunctionExpression => {
                let parameter = node.nodes("params").nth(usize::from(is_set_state_updater(node)));
                pattern = parameter.and_then(|parameter| {
                    if parameter.is(Kind::AssignmentPattern) {
                        parameter.get("left")
                    } else {
                        Some(parameter)
                    }
                });
            }
            Kind::ObjectPattern => pattern = Some(node),
            // The original throws for all others
            _ => return,
        }

        let component = self.parent_component(node);
        let (list, mut is_ignored) = {
            let components = self.react.file.components.borrow();
            let index = component.and_then(|component| components.get(component, self.now));
            let component = index.map(|index| &components.list[index]);
            (
                component.and_then(|component| component.used.clone()).unwrap_or_default(),
                component.is_some_and(|it| it.ignore_unused_prop_types_validation),
            )
        };
        list.borrow_mut().extend(used);
        for property in pattern.into_iter().flat_map(|pattern| pattern.nodes("properties")) {
            if property.text().starts_with("...") || property.is_true("computed") {
                is_ignored = true;
                break;
            }
            let name = property.key_value();
            if !name.is_truthy() || !property.is(Kind::Property) {
                break;
            }
            let all_names = with(name.clone());
            list.borrow_mut().push(UsedProp::new(name, all_names.clone(), property.id()));
            let Some(value) = property.get("value") else { continue };
            if value.is(Kind::ObjectPattern) {
                self.mark_as_used(value, &all_names);
            } else if value.is(Kind::Identifier)
                && let Some(name) = value.name()
            {
                self.variables.set(name, all_names);
            }
        }
        self.set(component.unwrap_or(node), |component| {
            component.add_used(&list);
            component.ignore_unused_prop_types_validation = is_ignored;
        });
    }

    fn enter_function(&mut self, node: Node<'c, 'a>) {
        self.variables.push_scope();
        let is_updater = is_set_state_updater(node);
        // `this.setState((state, { a }) => ...)`
        if is_updater && node.count("params") >= 2 {
            self.mark_as_used(node, &[]);
        }
        // `({ a }) => ...`
        let parameter = node.nodes("params").nth(usize::from(is_updater));
        let is_destructured = parameter.is_some_and(|parameter| {
            let target = if parameter.is(Kind::AssignmentPattern) {
                parameter.get("left")
            } else {
                Some(parameter)
            };
            target.is_some_and(|target| target.is(Kind::ObjectPattern))
        });
        let is_component = |node: Node| self.react.component(node, self.now).is_some();
        if is_destructured && (is_component(node) || node.parent().is_some_and(is_component)) {
            self.mark_as_used(node, &[]);
        }
    }

    fn find_used_member(&mut self, node: Node<'c, 'a>) {
        if self.is_props_member(node) {
            self.mark_as_used(node, &[]);
            return;
        }
        let object = node.get("object").map(Node::unwrap_as);
        if let Some(names) = self.variables.get(object.and_then(Node::name)) {
            self.mark_as_used(node, &names);
        }
    }

    fn find_used_in_declarator(&mut self, node: Node<'c, 'a>) {
        let Some(id) = node.get("id") else { return };
        let Some(init) = node.get("init").map(Node::unwrap_as) else { return };
        let react = self.react;
        let is_this_props = init.is_this_props() && react.parent_class_component(node).is_some();
        // `let props = this.props`
        if is_this_props
            && id.is(Kind::Identifier)
            && let Some(name) = id.name()
        {
            self.variables.set(name, vec![]);
        }
        if !id.is(Kind::ObjectPattern) {
            return;
        }
        if init.is(Kind::ThisExpression) {
            let props = id.nodes("properties").find(|property| {
                property.get("key").is_some_and(|key| {
                    key.name() == Some("props") || key.value().as_str() == Some("props")
                })
            });
            let value = props.and_then(|property| property.get("value"));
            if let Some(value) = value {
                // `let { props: { a } } = this`
                if value.is(Kind::ObjectPattern) {
                    self.mark_as_used(value, &[]);
                    return;
                }
                // `let { props } = this`
                if value.name() == Some("props") {
                    self.variables.set("props", vec![]);
                    return;
                }
            }
        }
        // `let { a } = props`
        let is_lifecycle_method = |owner: Node| {
            matches!(owner.kind(), Kind::MethodDefinition | Kind::Property)
                && self.is_lifecycle_method(owner)
        };
        if init.name().is_some_and(is_common_name_for_props)
            && (react.parent_stateless_component(node, self.now).is_some()
                || node.ancestors().any(is_lifecycle_method))
        {
            self.mark_as_used(id, &[]);
            return;
        }
        // `let { a } = this.props`
        if is_this_props {
            self.mark_as_used(id, &[]);
            return;
        }
        // `let { a } = thing`, where `thing` is `this.props.b`
        if let Some(names) = self.variables.get(init.name()) {
            self.mark_as_used(id, &names);
        }
    }

    /// Functions in `propTypes` get the props as their first parameter.
    fn find_used_in_custom_validators(&mut self) {
        self.react.merge_used_props(self.now);
        let mut validators = vec![];
        {
            let components = self.react.file.components.borrow();
            for component in &components.list {
                if !component.is_sure() || component.ignore_props_validation {
                    continue;
                }
                let declared =
                    component.declared_prop_types.iter().flat_map(|props| props.values());
                validators.extend(declared.filter_map(|prop| {
                    let value = self.react.node(prop.node?).get("value")?;
                    value.kind().is_function_like_expression().then_some(value)
                }));
            }
        }
        for validator in validators {
            self.mark_as_used(validator, &[]);
        }
    }

    // `defaultProps.js`

    /// `resolveNodeValue`: the object that a node stands for.
    fn default_props_object(&self, node: Node<'c, 'a>) -> Option<Node<'c, 'a>> {
        let mut node = node;
        while node.is(Kind::CallExpression)
            && is_prop_wrapper_function(self.react, node.get("callee").and_then(Node::name))
            && let Some(argument) = node.list("arguments").next().flatten()
        {
            node = argument;
        }
        if node.is(Kind::Identifier) {
            node = self.react.variable_value(node, node.name()?)?;
        }
        Some(node).filter(|node| node.is(Kind::ObjectExpression))
    }

    /// `getDefaultPropsFromObjectExpression`.
    fn read_default_props(object: Node<'c, 'a>) -> DefaultProps {
        if object.nodes("properties").any(|property| property.is(Kind::SpreadElement)) {
            return DefaultProps::Unresolved;
        }
        let props = object.nodes("properties").map(|property| {
            let key = property.get("key").map_or("", Node::text);
            let key = key.strip_prefix(['"', '\'']).unwrap_or(key);
            (key.strip_suffix(['"', '\'']).unwrap_or(key).into(), property.id())
        });
        DefaultProps::Props(props.filter(|(name, _)| *name != PROTOTYPE).collect())
    }

    /// `addDefaultPropsToComponent`.
    fn add_default_props(&self, component: Node<'c, 'a>, props: DefaultProps) {
        self.set(component, |component| {
            if matches!(component.default_props, Some(DefaultProps::Unresolved)) {
                return;
            }
            component.add_used(&Rc::default());
            match (&mut component.default_props, props) {
                (Some(DefaultProps::Props(known)), DefaultProps::Props(props)) => {
                    known.extend(props);
                }
                (known, props) => *known = Some(props),
            }
        });
    }

    /// `A.defaultProps = { ... }` and `A.defaultProps.b = ...`.
    fn find_default_props_in_member(&self, node: Node<'c, 'a>) {
        if !node.is_default_props_declaration() {
            return;
        }
        let Some(component) = self.related_component(node) else { return };
        let Some(parent) = node.parent() else { return };
        if parent.is(Kind::AssignmentExpression) {
            let object = parent.get("right").and_then(|right| self.default_props_object(right));
            let props = object.map_or(DefaultProps::Unresolved, Self::read_default_props);
            self.add_default_props(component, props);
            return;
        }
        if parent.is(Kind::MemberExpression)
            && let Some(assignment) = parent.parent()
            && assignment.is(Kind::AssignmentExpression)
        {
            let name = JsValue::of(parent.property_name()).to_text();
            let props = std::iter::once((name, assignment.id()));
            let props = props.filter(|(name, _)| *name != PROTOTYPE).collect();
            self.add_default_props(component, DefaultProps::Props(props));
        }
    }

    /// `static get defaultProps() { return ... }`.
    fn find_default_props_in_getter(&self, node: Node<'c, 'a>) {
        if !node.is_true("static")
            || node.string("kind") != Some("get")
            || !node.is_default_props_declaration()
        {
            return;
        }
        let returned = node.find_return_statement().and_then(|node| node.get("argument"));
        self.add_default_props_of_class(node, returned);
    }

    /// `static defaultProps = ...`.
    fn find_default_props_in_field(&self, node: Node<'c, 'a>) {
        if node.is_true("static") && node.is_default_props_declaration() {
            self.add_default_props_of_class(node, node.get("value"));
        }
    }

    fn add_default_props_of_class(&self, node: Node<'c, 'a>, value: Option<Node<'c, 'a>>) {
        let class = self.react.parent_es6_component(node);
        let Some(class) = class.and_then(|class| self.react.component(class, self.now)) else {
            return;
        };
        if let Some(object) = value.and_then(|value| self.default_props_object(value)) {
            self.add_default_props(class, Self::read_default_props(object));
        }
    }

    /// `getDefaultProps: function () { return ... }` of a `createReactClass` component.
    fn find_default_props_in_object(&self, node: Node<'c, 'a>) {
        if !self.react.is_es5_component(node) {
            return;
        }
        let Some(component) = self.react.component(node, self.now) else { return };
        for property in node.nodes("properties") {
            let is_function =
                property.get("value").is_some_and(|value| value.is(Kind::FunctionExpression));
            if !is_function || !property.is_default_props_declaration() {
                continue;
            }
            let returned = property.find_return_statement().and_then(|it| it.get("argument"));
            if let Some(object) = returned.filter(|it| it.is(Kind::ObjectExpression)) {
                self.add_default_props(component, Self::read_default_props(object));
            }
        }
    }
}

/// `text.replace(/^.*\.propTypes\./, "")`.
fn strip_prop_types_prefix(text: &str) -> &str {
    const PREFIX: &str = ".propTypes.";
    let line_end = text.find(is_line_break).unwrap_or(text.len());
    text[..line_end].rfind(PREFIX).map_or(text, |at| &text[at + PREFIX.len()..])
}

/// Position of the props among the arguments of a generic type from `react`.
fn generic_type(name: &str) -> Option<usize> {
    GENERIC_TYPES.iter().find(|(known, _)| *known == name).map(|(_, index)| *index)
}

fn is_common_name_for_props(name: &str) -> bool {
    matches!(name, "props" | "nextProps" | "prevProps")
}

/// Whether the node calls `setState` of any object.
fn is_set_state_call(node: Node) -> bool {
    node.is(Kind::CallExpression)
        && node.get("callee").is_some_and(|it| it.unwrap_as().property_name() == Some("setState"))
}

/// Whether a function is the first argument of `setState`.
fn is_set_state_updater(node: Node) -> bool {
    node.parent().is_some_and(|parent| {
        is_set_state_call(parent) && parent.list("arguments").next().flatten() == Some(node)
    })
}

/// `DeclarePropTypesForTSTypeAnnotation`: collects the props of a TypeScript type.
struct TypeReader<'d, 'c, 'a, 'o> {
    detector: &'d Detector<'c, 'a, 'o>,
    root: Option<Node<'c, 'a>>,
    declared: &'d mut PropTypes,
    members: Vec<Node<'c, 'a>>,
    /// Names that the reader looked up already, against types that contain themselves.
    seen: FxHashSet<&'c str>,
    /// Types around the current one. `ReturnType<typeof f>` can lead back to one of them.
    path: Vec<EstreeId>,
    is_ignored: bool,
    has_children: bool,
    has_class_name: bool,
}

impl<'c, 'a> TypeReader<'_, 'c, 'a, '_> {
    fn visit(&mut self, node: Option<Node<'c, 'a>>) -> Result<(), Endless> {
        let Some(node) = node else { return Ok(()) };
        if self.path.contains(&node.id()) {
            return Err(Endless);
        }
        self.path.push(node.id());
        match node.kind() {
            Kind::TSTypeAnnotation => self.visit(node.get("typeAnnotation"))?,
            Kind::TSTypeReference | Kind::TSInterfaceHeritage => self.visit_reference(node)?,
            Kind::TSTypeLiteral => self.members.extend(node.nodes("members")),
            Kind::TSIntersectionType => {
                for part in node.nodes("types") {
                    self.visit(Some(part))?;
                }
            }
            Kind::TSTypeParameterInstantiation => {
                for argument in node.nodes("params") {
                    self.visit(Some(argument))?;
                }
            }
            _ => self.is_ignored = true,
        }
        self.path.pop();
        Ok(())
    }

    /// `searchDeclarationByName`.
    fn visit_reference(&mut self, node: Node<'c, 'a>) -> Result<(), Endless> {
        let name = if node.is(Kind::TSTypeReference) {
            let name = node.get("typeName");
            let outermost = |field: &str| {
                std::iter::successors(name, |name| name.get(field)).find_map(Node::name)
            };
            let (left, right) = (outermost("left"), outermost("right"));
            let is_react_type = left.is_some_and(|left| self.detector.react_types.contains(left));
            if is_react_type && let Some(arguments) = node.type_arguments() {
                self.has_children = true;
                if left == Some("React")
                    && matches!(right, Some("HTMLAttributes" | "HTMLElement" | "HTMLProps"))
                {
                    self.has_class_name = true;
                }
                let generic = if left == right {
                    right.and_then(|right| self.detector.imported_names.get(right).copied())
                } else {
                    right
                };
                let index = generic.and_then(generic_type);
                return self.visit(index.and_then(|index| arguments.nodes("params").nth(index)));
            }
            name.and_then(Node::name)
        } else {
            node.get("expression").or_else(|| node.get("id")).and_then(Node::name)
        };
        let Some(name) = name else {
            self.is_ignored = true;
            return Ok(());
        };
        if name == "ReturnType" {
            return self.visit_return_type(node);
        }
        if !self.seen.insert(name) {
            self.is_ignored = true;
            return Ok(());
        }
        let declarations = self.detector.top_level_types(name).to_vec();
        if declarations.is_empty() {
            self.is_ignored = true;
        }
        for declaration in declarations {
            if declaration.is(Kind::TSInterfaceDeclaration) {
                self.members.extend(
                    declaration.get("body").into_iter().flat_map(|body| body.nodes("body")),
                );
            } else {
                self.visit(declaration.get("typeAnnotation"))?;
            }
            for parent in declaration.nodes("extends") {
                self.visit(Some(parent))?;
            }
        }
        Ok(())
    }

    /// `convertReturnTypeToPropTypes`: `ReturnType<typeof mapStateToProps>`.
    fn visit_return_type(&mut self, node: Node<'c, 'a>) -> Result<(), Endless> {
        let arguments = node.type_arguments().filter(|arguments| arguments.count("params") == 1);
        let types = arguments.and_then(|arguments| arguments.nodes("params").next());
        if let Some(query) = types.filter(|types| types.is(Kind::TSTypeQuery)) {
            let name = query.get("exprName").and_then(Node::name);
            let mut functions = vec![];
            for item in self.detector.react.program().nodes("body") {
                let is_wanted = item
                    .nodes("declarations")
                    .any(|declarator| declarator.get("id").and_then(Node::name) == name);
                // The original takes all variables of the statement
                if is_wanted {
                    functions.extend(item.nodes("declarations").map(|it| it.get("init")));
                }
            }
            if functions.is_empty() {
                self.is_ignored = true;
            }
            for function in functions.into_iter().flatten() {
                self.visit_returned_value(function)?;
            }
            return Ok(());
        }
        // `ReturnType<() => { a: string }>`
        if let Some(function) = types.filter(|types| types.is(Kind::TSFunctionType))
            && let Some(returned) = function.get("returnType")
        {
            return self.visit(Some(returned));
        }
        self.is_ignored = true;
        Ok(())
    }

    fn visit_returned_value(&mut self, function: Node<'c, 'a>) -> Result<(), Endless> {
        if !function.kind().is_function_like() {
            return Ok(());
        }
        let mut value = function.get("body");
        if value.is_some_and(|value| value.is(Kind::BlockStatement)) {
            value = function.find_return_statement().and_then(|it| it.get("argument"));
        }
        let Some(value) = value else { return Ok(()) };
        match value.kind() {
            Kind::ObjectExpression => {
                for property in value.nodes("properties") {
                    let call = property.get("argument").filter(|it| it.is(Kind::CallExpression));
                    if let Some(call) = call {
                        let Some(arguments) = call.type_arguments() else {
                            self.is_ignored = true;
                            continue;
                        };
                        self.visit(Some(arguments))?;
                    }
                    let Some(value) = property.get("value") else {
                        self.is_ignored = true;
                        continue;
                    };
                    let key = property.key_value();
                    let mut prop = self.detector.read_prop_type(
                        Some(value),
                        &key.to_joined(),
                        self.root,
                        &[],
                    )?;
                    prop.full_name = key.clone();
                    prop.node = Some(property.id());
                    prop.is_required = is_required_prop_type(value);
                    let name = key.to_text();
                    prop.name = key;
                    add_prop(self.declared, name, prop);
                }
            }
            Kind::CallExpression => match value.type_arguments() {
                Some(arguments) => self.visit(Some(arguments))?,
                None => self.is_ignored = true,
            },
            _ => {}
        }
        Ok(())
    }

    /// `endAndStructDeclaredPropTypes`.
    ///
    /// @returns Whether the type has props that the reader could not find.
    fn finish(self) -> bool {
        let mut add = |key: JsValue, node: Option<EstreeId>, is_required: bool| {
            let prop = PropType {
                full_name: key.clone(),
                name: key.clone(),
                node,
                is_required,
                shape: None,
            };
            add_prop(self.declared, key.to_text(), prop);
        };
        if self.has_children {
            add(JsValue::of(Some("children")), None, false);
        }
        if self.has_class_name {
            add(JsValue::of(Some("className")), None, false);
        }
        for member in self.members {
            if !matches!(member.kind(), Kind::TSPropertySignature | Kind::TSMethodSignature) {
                continue;
            }
            let Some(key) = member.get("key") else { continue };
            let name = match (key.kind(), key.value()) {
                (Kind::Literal, JsValue::Number(_)) => JsValue::of(Some(key.text())),
                (Kind::Literal, value) => value,
                _ => JsValue::of(key.name()),
            };
            add(name, Some(member.id()), !member.is_true("optional"));
        }
        self.is_ignored
    }
}
