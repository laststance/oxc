//! Finds objects that count as refs because one of their properties is a ref.
//!
//! In the published compiler, `table.bodyRef` and `table` share one entry in the check for refs. As soon
//! as `ref={table.bodyRef}` tells it that the property is a ref, it reads all of `table` as one:
//! ```jsx
//! function App() {
//!   const table = useTable();
//!   // Reports both `table.bodyRef` and `table.rows`
//!   return <div ref={table.bodyRef}>{table.rows}</div>;
//! }
//! ```
//! The crate does not do that. So [`RefObjects::rewrites`] puts a real ref in the place of `table`, and the
//! crate then has the errors of the original.
//!
//! The original goes through the code once, and only starts again if it found no error. In that first
//! round, `table` is no ref before `ref={table.bodyRef}`. From there on it is a ref, and from the next read
//! of a property on, it is the value of a ref. Where a node ends stands for the time when it runs.

use oxc_ast::{
    AstKind,
    ast::{BindingPattern, Expression, IdentifierReference, JSXAttributeValue},
};
use oxc_react_compiler::{ErrorCategory, LintDiagnostic};
use oxc_semantic::{NodeId, SymbolId};
use oxc_span::{GetSpan, Span};

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        react_compiler_places::{argument_value, hook_name},
        react_compiler_rewrite::{RefState, Rewrites, function_around},
        react_compiler_runs::place_of,
    },
};

/// The objects of a file that count as refs.
#[derive(Default)]
pub struct RefObjects {
    objects: Vec<RefObject>,
    /// `ref={table.bodyRef}`.
    attributes: Vec<Span>,
}

struct RefObject {
    /// The compiled function that reads it.
    unit: Span,
    /// The object of `table.bodyRef`, if it comes from no variable of the function.
    lone: Option<Span>,
    /// The variable itself, and the variables that got a part of it.
    names: Vec<SymbolId>,
    /// End of the code that shows that a property is a ref.
    becomes_ref: u32,
    /// End of the next code that reads a property.
    becomes_value: u32,
}

/// Which round of the original to look at.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Round {
    First,
    /// Everything that the first round found is known from the start.
    Second,
}

impl RefObjects {
    /// Finds the objects in the functions that the crate compiled.
    pub fn find(ctx: &LintContext<'_>, units: &[Span]) -> Self {
        let mut found = Self::default();
        // Another function with this name would not give a ref
        if !has_use_ref_of_react(ctx) {
            return found;
        }
        for node in ctx.nodes().iter() {
            let (value, attribute) = match node.kind() {
                AstKind::JSXAttribute(it) if it.is_identifier("ref") => {
                    let Some(JSXAttributeValue::ExpressionContainer(it)) = &it.value else {
                        continue;
                    };
                    let Some(value) = it.expression.as_expression() else { continue };
                    (value, Some(node.kind().span()))
                }
                // The name alone tells that `inputRef.current` is a ref
                AstKind::StaticMemberExpression(it) if it.property.name == "current" => {
                    (&it.object, None)
                }
                _ => continue,
            };
            let Some(unit) = units.iter().find(|unit| unit.contains_inclusive(value.span())) else {
                continue;
            };
            let Some(member) = ref_member(value, attribute.is_some(), ctx) else { continue };
            // Another function only captures the object
            if ctx
                .nodes()
                .kind(function_around(member.node_id(), ctx).unwrap_or(NodeId::ROOT))
                .span()
                != *unit
            {
                continue;
            }
            found.attributes.extend(attribute);
            let Expression::StaticMemberExpression(it) = member else { continue };
            let object = root_of(&it.object, ctx)
                .filter(|&symbol| unit.contains_inclusive(ctx.scoping().symbol_span(symbol)));
            let Some(object) = object else {
                found.objects.push(RefObject {
                    unit: *unit,
                    lone: Some(without_marks(&it.object).span()),
                    names: vec![],
                    becomes_ref: u32::MAX,
                    becomes_value: u32::MAX,
                });
                continue;
            };
            let names = names_of(object, ctx);
            let becomes_ref = it.span.end;
            match found.objects.iter_mut().find(|known| known.names == names) {
                Some(known) => known.becomes_ref = known.becomes_ref.min(becomes_ref),
                None => found.objects.push(RefObject {
                    unit: *unit,
                    lone: None,
                    names,
                    becomes_ref,
                    becomes_value: u32::MAX,
                }),
            }
        }
        for object in &mut found.objects {
            let reads =
                object.reads(ctx).into_iter().filter(|read| !read.is_inside && read.is_member);
            object.becomes_value = reads
                .map(|read| read.end)
                .filter(|end| *end > object.becomes_ref)
                .min()
                .unwrap_or(u32::MAX);
        }
        found
    }

    pub fn is_empty(&self) -> bool {
        self.objects.is_empty()
    }

    /// The functions that have such an object.
    pub fn units(&self) -> impl Iterator<Item = Span> + '_ {
        self.objects.iter().map(|object| object.unit)
    }

    /// Puts refs in the place of the objects.
    ///
    /// @param `round` - The round to look at, for the function that holds the object.
    pub fn rewrites(
        &self,
        ctx: &LintContext<'_>,
        round: impl Fn(Span) -> Round,
        rewrites: &mut Rewrites,
    ) {
        rewrites.ref_attributes.extend(&self.attributes);
        for object in &self.objects {
            let round = round(object.unit);
            if let Some(lone) = object.lone
                && round == Round::Second
            {
                rewrites.refs.insert(lone, RefState::Value);
            }
            for read in object.reads(ctx) {
                let state = if round == Round::Second || read.used_at > object.becomes_value {
                    RefState::Value
                } else if read.used_at > object.becomes_ref {
                    RefState::Ref
                } else {
                    continue;
                };
                // Nothing stops a property of a ref in the function itself. In a function inside, it is a
                // property of the value of a ref that is like any other
                let has_no_error = match state {
                    RefState::Ref => !read.is_inside,
                    RefState::Value => read.is_inside,
                };
                if !(read.is_member && has_no_error) {
                    rewrites.refs.insert(read.span, state);
                }
            }
        }
    }
}

/// A place that reads one of the names of an object.
struct Read {
    span: Span,
    /// End of the whole `table.rows.length`.
    end: u32,
    /// End of the code that uses the value.
    used_at: u32,
    /// Whether it reads a property.
    is_member: bool,
    /// Whether a function inside of the compiled one reads it.
    is_inside: bool,
}

impl RefObject {
    fn reads(&self, ctx: &LintContext<'_>) -> Vec<Read> {
        let references =
            self.names.iter().flat_map(|&name| ctx.scoping().get_resolved_references(name));
        references
            .filter(|reference| reference.is_read() && !reference.is_type())
            .filter_map(|reference| self.read_at(reference.node_id(), ctx))
            .collect()
    }

    fn read_at(&self, name: NodeId, ctx: &LintContext<'_>) -> Option<Read> {
        let nodes = ctx.nodes();
        let AstKind::IdentifierReference(id) = nodes.kind(name) else { return None };
        // The function in the compiled one that reads it, if there is one
        let mut inside = None;
        let mut function = function_around(name, ctx)?;
        while nodes.kind(function).span() != self.unit {
            inside = Some(function);
            function = function_around(function, ctx)?;
        }
        let mut value = name;
        let mut is_member = false;
        loop {
            let parent = nodes.parent_id(value);
            match nodes.kind(parent) {
                AstKind::StaticMemberExpression(_) => is_member = true,
                AstKind::ComputedMemberExpression(it)
                    if it.object.span().contains_inclusive(id.span) =>
                {
                    // `table[name]` gives something else
                    if !matches!(it.expression.without_parentheses(), Expression::StringLiteral(_))
                    {
                        return None;
                    }
                    is_member = true;
                }
                AstKind::ParenthesizedExpression(_)
                | AstKind::TSNonNullExpression(_)
                | AstKind::ChainExpression(_) => {}
                _ => break,
            }
            value = parent;
        }
        let end = nodes.kind(value).span().end;
        let used_at = match inside {
            Some(function) => nodes.kind(function).span().end,
            None => user_of(value, ctx),
        };
        Some(Read { span: id.span, end, used_at, is_member, is_inside: inside.is_some() })
    }
}

/// End of the code that uses a value. An element in JSX uses all of its props and children at once.
fn user_of(value: NodeId, ctx: &LintContext<'_>) -> u32 {
    let nodes = ctx.nodes();
    let mut node = value;
    loop {
        let parent = nodes.parent_id(node);
        match nodes.kind(parent) {
            AstKind::JSXExpressionContainer(_)
            | AstKind::JSXAttribute(_)
            | AstKind::JSXSpreadAttribute(_)
            | AstKind::JSXSpreadChild(_)
            | AstKind::JSXOpeningElement(_)
            | AstKind::ParenthesizedExpression(_)
            | AstKind::TSAsExpression(_)
            | AstKind::TSSatisfiesExpression(_)
            | AstKind::TSNonNullExpression(_)
            | AstKind::ConditionalExpression(_)
            | AstKind::LogicalExpression(_)
            | AstKind::ObjectProperty(_)
            | AstKind::SpreadElement(_) => node = parent,
            AstKind::IfStatement(_)
            | AstKind::WhileStatement(_)
            | AstKind::SwitchStatement(_)
            | AstKind::VariableDeclarator(_) => return nodes.kind(node).span().end,
            kind => return kind.span().end,
        }
    }
}

/// Whether the compiler takes `name` for a ref, if the code reads `name.current`.
pub fn is_ref_name(name: &str) -> bool {
    name == "ref" || name.ends_with("Ref") && name != "Ref"
}

/// The `table.bodyRef` that a value comes from, if the value is a ref.
///
/// @param `is_ref` - Whether the place already tells that. Otherwise the name has to.
fn ref_member<'c, 'a>(
    value: &'c Expression<'a>,
    is_ref: bool,
    ctx: &'c LintContext<'a>,
) -> Option<&'c Expression<'a>> {
    match without_marks(value) {
        member @ Expression::StaticMemberExpression(_) => is_ref.then_some(member),
        Expression::Identifier(id) if is_ref || is_ref_name(&id.name) => {
            ref_member(value_of(id, ctx)?, true, ctx)
        }
        _ => None,
    }
}

/// The variable that the chain `table.parts.bodyRef` starts with. `const parts = table.parts` is one step.
fn root_of(value: &Expression<'_>, ctx: &LintContext<'_>) -> Option<SymbolId> {
    match without_marks(value) {
        Expression::StaticMemberExpression(member) if !member.optional => {
            root_of(&member.object, ctx)
        }
        Expression::Identifier(id) => {
            let symbol = ctx.scoping().get_reference(id.reference_id()).symbol_id()?;
            // The function of a variable that changes has more than one value in it
            if ctx.scoping().symbol_is_mutated(symbol) {
                return None;
            }
            value_of(id, ctx).and_then(|value| root_of(value, ctx)).or(Some(symbol))
        }
        _ => None,
    }
}

/// A variable and all others that got it or a part of it.
fn names_of(object: SymbolId, ctx: &LintContext<'_>) -> Vec<SymbolId> {
    let mut names = vec![object];
    let mut next = 0;
    while let Some(&name) = names.get(next) {
        next += 1;
        for reference in ctx.scoping().get_resolved_references(name) {
            let mut value = reference.node_id();
            while matches!(
                ctx.nodes().parent_kind(value),
                AstKind::StaticMemberExpression(_)
                    | AstKind::ParenthesizedExpression(_)
                    | AstKind::TSNonNullExpression(_)
            ) {
                value = ctx.nodes().parent_id(value);
            }
            if let AstKind::VariableDeclarator(it) = ctx.nodes().parent_kind(value)
                && let BindingPattern::BindingIdentifier(id) = &it.id
                && let Some(symbol) = id.symbol_id.get()
                && !ctx.scoping().symbol_is_mutated(symbol)
                && !names.contains(&symbol)
            {
                names.push(symbol);
            }
        }
    }
    names
}

/// The value of the variable that a name stands for, if the variable never changes.
///
/// It has to come first in the code. That also ends `const a = b; const b = a;`.
pub fn value_of<'c, 'a>(
    name: &IdentifierReference<'_>,
    ctx: &'c LintContext<'a>,
) -> Option<&'c Expression<'a>> {
    let symbol = ctx.scoping().get_reference(name.reference_id()).symbol_id()?;
    let declaration = ctx.nodes().kind(ctx.scoping().symbol_declaration(symbol)).span();
    (declaration.end <= name.span.start).then(|| constant_value(symbol, ctx))?
}

/// The value of a variable that never changes.
pub fn constant_value<'c, 'a>(
    symbol: SymbolId,
    ctx: &'c LintContext<'a>,
) -> Option<&'c Expression<'a>> {
    let declaration = ctx.scoping().symbol_declaration(symbol);
    match ctx.nodes().kind(declaration) {
        AstKind::VariableDeclarator(it)
            if it.id.is_binding_identifier() && !ctx.scoping().symbol_is_mutated(symbol) =>
        {
            it.init.as_ref()
        }
        _ => None,
    }
}

/// `table!` is `table` for the compiler.
fn without_marks<'e, 'a>(value: &'e Expression<'a>) -> &'e Expression<'a> {
    match value {
        Expression::ParenthesizedExpression(it) => without_marks(&it.expression),
        Expression::TSNonNullExpression(it) => without_marks(&it.expression),
        value => value,
    }
}

fn has_use_ref_of_react(ctx: &LintContext<'_>) -> bool {
    let Some(symbol) = ctx.scoping().get_root_binding("useRef".into()) else { return true };
    let declaration = ctx.scoping().symbol_declaration(symbol);
    matches!(ctx.nodes().parent_kind(declaration), AstKind::ImportDeclaration(it)
        if it.source.value == "react")
}

/// The texts of errors about the value of a ref. The original has one for each use of the value.
const USES: [&str; 2] = [
    "Cannot access ref value during render",
    "Passing a ref to a function may read its value during render",
];

/// Repeats errors as often as the original has them.
///
/// The original reports each use of `ref.current` at the place of `ref.current`. The crate leaves out
/// errors that are equal. So the copy has values there that the crate reports where they are used.
#[derive(Default)]
pub struct RepeatedUses {
    /// `ref.current` with an error.
    values: Vec<Span>,
}

impl RepeatedUses {
    pub fn find(errors: &[LintDiagnostic], ctx: &LintContext<'_>) -> Self {
        let places: Vec<Span> =
            errors.iter().filter(|error| use_text(error).is_some()).filter_map(place_of).collect();
        let values = ctx.nodes().iter().filter_map(|node| match node.kind() {
            AstKind::StaticMemberExpression(it) => {
                (it.property.name == "current" && !it.optional).then_some(it.span)
            }
            AstKind::ComputedMemberExpression(it) => matches!(
                it.expression.without_parentheses(),
                Expression::StringLiteral(name) if name.value == "current"
            )
            .then_some(it.span),
            _ => None,
        });
        Self { values: values.filter(|span| places.contains(span)).collect() }
    }

    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    pub fn rewrites(&self, rewrites: &mut Rewrites) {
        rewrites.refs.extend(self.values.iter().map(|value| (*value, RefState::Value)));
    }

    /// @param `uses` - The errors for the copy, one for each use.
    pub fn repeat(
        &self,
        uses: &[LintDiagnostic],
        errors: &mut Vec<LintDiagnostic>,
        ctx: &LintContext<'_>,
    ) {
        let is_same = |error: &LintDiagnostic, value: Span, text: &str| {
            use_text(error) == Some(text) && place_of(error) == Some(value)
        };
        for &value in &self.values {
            for text in USES {
                let found = uses.iter().filter(|error| use_text(error) == Some(text));
                let has_own_error = |place: Span| {
                    place != value && errors.iter().any(|error| place_of(error) == Some(place))
                };
                let count = found
                    .filter_map(place_of)
                    .filter(|place| self.source_of(*place, ctx) == Some(value))
                    .filter(|place| !is_checked(*place, ctx) && !has_own_error(*place))
                    .count();
                let known = errors.iter().filter(|error| is_same(error, value, text)).count();
                let Some(error) = errors.iter().find(|error| is_same(error, value, text)) else {
                    continue;
                };
                let copies: Vec<_> = (known..count).map(|_| copy(error)).collect();
                errors.extend(copies);
            }
        }
    }

    /// Goes from the use of a value to the `ref.current` that it comes from.
    fn source_of(&self, place: Span, ctx: &LintContext<'_>) -> Option<Span> {
        if self.values.contains(&place) {
            return Some(place);
        }
        ctx.nodes().iter().find_map(|node| {
            let kind = node.kind();
            if kind.span() != place {
                return None;
            }
            match kind {
                AstKind::IdentifierReference(id) => self.source_in(value_of(id, ctx)?, ctx),
                // The type of `a && ref.current` is not the one of a ref, so a property has no error of its own
                AstKind::StaticMemberExpression(it) if is_joined(&it.object, ctx) => {
                    self.source_in(&it.object, ctx)
                }
                // The code of the callback counts as code of the component
                AstKind::CallExpression(call) if hook_name(call) == Some("useMemo") => {
                    let callback = argument_value(call.arguments.first()?)?;
                    let Expression::ArrowFunctionExpression(callback) = callback else {
                        return None;
                    };
                    self.source_in(callback.get_expression()?, ctx)
                }
                AstKind::ArrayExpression(it) => it
                    .elements
                    .iter()
                    .filter_map(|element| element.as_expression())
                    .find_map(|element| self.source_in(element, ctx)),
                AstKind::ObjectExpression(it) => it
                    .properties
                    .iter()
                    .find_map(|property| self.source_in(&property.as_property()?.value, ctx)),
                AstKind::ConditionalExpression(it) => self
                    .source_in(&it.consequent, ctx)
                    .or_else(|| self.source_in(&it.alternate, ctx)),
                AstKind::LogicalExpression(it) => {
                    self.source_in(&it.left, ctx).or_else(|| self.source_in(&it.right, ctx))
                }
                _ => None,
            }
        })
    }

    fn source_in(&self, value: &Expression<'_>, ctx: &LintContext<'_>) -> Option<Span> {
        self.source_of(value.get_inner_expression().span(), ctx)
    }
}

/// Whether a value is the one of a branch, as in `const a = b ? c : d`.
fn is_joined(value: &Expression<'_>, ctx: &LintContext<'_>) -> bool {
    match value.get_inner_expression() {
        Expression::LogicalExpression(_) | Expression::ConditionalExpression(_) => true,
        Expression::StaticMemberExpression(it) => is_joined(&it.object, ctx),
        Expression::Identifier(id) => value_of(id, ctx).is_some_and(|value| is_joined(value, ctx)),
        _ => false,
    }
}

/// Repeats the errors for `ref.current === null` in front of `&&`, `||` and `??`.
///
/// The original looks at such a value three times: when it loads and stores it, and when it goes on.
pub fn repeat_checks(errors: &mut Vec<LintDiagnostic>, ctx: &LintContext<'_>) {
    let is_check_on_the_left = |place: Span| {
        ctx.nodes().iter().any(|node| match node.kind() {
            AstKind::LogicalExpression(it) => {
                let left = it.left.get_inner_expression();
                left.span() == place && is_check(left)
            }
            _ => false,
        })
    };
    let repeated: Vec<_> = errors
        .iter()
        .filter(|error| use_text(error) == Some(USES[0]))
        .filter(|error| place_of(error).is_some_and(is_check_on_the_left))
        .flat_map(|error| [copy(error), copy(error)])
        .collect();
    errors.extend(repeated);
}

/// `a === null` and `!a`, alone or with others.
fn is_check(value: &Expression<'_>) -> bool {
    match value.get_inner_expression() {
        Expression::BinaryExpression(it) => {
            it.operator.is_equality()
                && (it.left.is_null_or_undefined() || it.right.is_null_or_undefined())
        }
        Expression::UnaryExpression(it) => it.operator.is_not(),
        Expression::LogicalExpression(it) => is_check(&it.left) || is_check(&it.right),
        _ => false,
    }
}

/// Whether the code only asks if the value at a place is there, which the original allows or reports in
/// another way.
fn is_checked(place: Span, ctx: &LintContext<'_>) -> bool {
    let is_here = |value: &Expression<'_>| value.get_inner_expression().span() == place;
    ctx.nodes().iter().any(|node| match node.kind() {
        AstKind::BinaryExpression(it) => {
            it.operator.is_equality()
                && (is_here(&it.left) && it.right.is_null_or_undefined()
                    || is_here(&it.right) && it.left.is_null_or_undefined())
        }
        AstKind::UnaryExpression(it) => it.operator.is_not() && is_here(&it.argument),
        _ => false,
    })
}

fn copy(error: &LintDiagnostic) -> LintDiagnostic {
    LintDiagnostic { category: error.category, diagnostic: error.diagnostic.clone() }
}

/// What an error about a ref says at its place.
fn use_text(error: &LintDiagnostic) -> Option<&'static str> {
    let text = error.diagnostic.labels.first()?.label()?;
    (error.category == ErrorCategory::Refs)
        .then(|| USES.into_iter().find(|known| *known == text))
        .flatten()
}
