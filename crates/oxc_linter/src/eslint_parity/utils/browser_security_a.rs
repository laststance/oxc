//! Helpers that one half of the `browser_security` parity rules shares.
//!
//! The originals walk an ESTree tree. Oxc's tree differs in places, and these helpers close
//! that gap: parentheses are nodes in Oxc, and a member access is three node types.

use std::borrow::Cow;

use oxc_ast::ast::*;
use oxc_str::JSStr;

/// The text of a JavaScript string. A lone surrogate, which UTF-8 cannot hold, is replaced.
pub fn js_text(value: JSStr<'_>) -> Cow<'_, str> {
    value.as_str().map_or_else(|| Cow::Owned(value.display().to_string()), Cow::Borrowed)
}

/// What stands after the object of a member access.
#[derive(Clone, Copy)]
pub enum MemberKey<'a> {
    /// `object.name`
    Identifier(&'a str),
    /// `object.#name`
    Private,
    /// `object[expression]`, without parentheses.
    Computed(&'a Expression<'a>),
}

/// An ESTree `MemberExpression`, whichever Oxc node holds it.
#[derive(Clone, Copy)]
pub struct Member<'a> {
    /// The object, without parentheses.
    pub object: &'a Expression<'a>,
    pub key: MemberKey<'a>,
}

impl<'a> Member<'a> {
    fn of_static(member: &'a StaticMemberExpression<'a>) -> Self {
        Self {
            object: member.object.without_parentheses(),
            key: MemberKey::Identifier(member.property.name.as_str()),
        }
    }

    fn of_computed(member: &'a ComputedMemberExpression<'a>) -> Self {
        Self {
            object: member.object.without_parentheses(),
            key: MemberKey::Computed(member.expression.without_parentheses()),
        }
    }

    fn of_private(member: &'a PrivateFieldExpression<'a>) -> Self {
        Self { object: member.object.without_parentheses(), key: MemberKey::Private }
    }

    /// Reads a member access out of an expression. A `ChainExpression` around it is not one.
    pub fn of(expression: &'a Expression<'a>) -> Option<Self> {
        match expression.without_parentheses() {
            Expression::StaticMemberExpression(member) => Some(Self::of_static(member)),
            Expression::ComputedMemberExpression(member) => Some(Self::of_computed(member)),
            Expression::PrivateFieldExpression(member) => Some(Self::of_private(member)),
            _ => None,
        }
    }

    /// Reads a member access on the left of an assignment.
    pub fn of_target(target: &'a AssignmentTarget<'a>) -> Option<Self> {
        match target {
            AssignmentTarget::StaticMemberExpression(member) => Some(Self::of_static(member)),
            AssignmentTarget::ComputedMemberExpression(member) => Some(Self::of_computed(member)),
            AssignmentTarget::PrivateFieldExpression(member) => Some(Self::of_private(member)),
            _ => None,
        }
    }

    /// `propertyName` of `@interlace/eslint-devkit`: the name, or a key that is a written string.
    pub fn property_name(&self) -> Option<Cow<'a, str>> {
        match self.key {
            MemberKey::Identifier(name) => Some(Cow::Borrowed(name)),
            MemberKey::Private => None,
            MemberKey::Computed(key) => static_string(key),
        }
    }

    /// Whether [`Self::property_name`] is one of `names`.
    pub fn is_named_one_of(&self, names: &[&str]) -> bool {
        self.property_name().is_some_and(|name| names.contains(&name.as_ref()))
    }
}

/// `staticString` of `@interlace/eslint-devkit`: a string literal, or a template without `${}`.
pub fn static_string<'a>(expression: &'a Expression<'a>) -> Option<Cow<'a, str>> {
    match expression.without_parentheses() {
        Expression::StringLiteral(literal) => Some(js_text(literal.value)),
        Expression::TemplateLiteral(template) => static_template(template),
        _ => None,
    }
}

/// The text of a template that has no `${}`.
pub fn static_template<'a>(template: &'a TemplateLiteral<'a>) -> Option<Cow<'a, str>> {
    if !template.expressions.is_empty() {
        return None;
    }
    let value = &template.quasis.first()?.value;
    Some(value.cooked.map_or(Cow::Borrowed(value.raw.as_str()), js_text))
}

/// Whether the expression is this identifier.
pub fn identifier_name<'a>(expression: &'a Expression<'a>) -> Option<&'a str> {
    match expression.without_parentheses() {
        Expression::Identifier(identifier) => Some(identifier.name.as_str()),
        _ => None,
    }
}

/// `resolveGlobalObject` of the plugin: `name`, or `window.name` and its other spellings.
pub fn is_global_object<'a>(expression: &'a Expression<'a>, names: &[&str]) -> bool {
    if let Some(name) = identifier_name(expression) {
        return names.contains(&name);
    }
    Member::of(expression).is_some_and(|member| {
        member.is_named_one_of(names)
            && identifier_name(member.object)
                .is_some_and(|name| matches!(name, "window" | "self" | "globalThis"))
    })
}
