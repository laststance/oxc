use std::cell::OnceCell;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use oxc_ast::{
    AstKind,
    ast::{BindingPattern, TSType},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};
use oxc_type_aware::{
    ast::Node,
    checker::{Type, TypeFlags},
    core::P,
};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        estree_tree::{EstreeTree, Value},
        ts_api_utils::{is_intrinsic_error_type, is_type_flag_set},
        typescript::{type_constituent_tokens, without_type_parentheses},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct NoDuplicateTypeConstituents(Config);

#[derive(Debug, Default, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Config {
    /// Whether to leave types with `&` alone.
    ignore_intersections: bool,
    /// Whether to leave types with `|` alone.
    ignore_unions: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows the same type twice in a union or an intersection.
    ///
    /// ### Why is this bad?
    ///
    /// The second one does nothing, and a reader wonders which type the author meant.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// type Value = string | number | string;
    ///
    /// function greet(name?: string | undefined) {}
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// type Value = string | number;
    ///
    /// function greet(name?: string) {}
    /// ```
    NoDuplicateTypeConstituents,
    typescript,
    correctness,
    fix,
    tokens,
    types,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow duplicate constituents of union or intersection types.",
);

impl Rule for NoDuplicateTypeConstituents {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::error::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn to_configuration(&self) -> Option<Result<serde_json::Value, serde_json::Error>> {
        Some(serde_json::to_value(&self.0))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let (is_union, is_ignored) = match node.kind() {
            AstKind::TSUnionType(_) => (true, self.0.ignore_unions),
            AstKind::TSIntersectionType(_) => (false, self.0.ignore_intersections),
            _ => return,
        };
        // The outer type also checks the parts of an inner one
        let is_nested = match type_parent(node.id(), ctx) {
            AstKind::TSUnionType(_) => is_union,
            AstKind::TSIntersectionType(_) => !is_union,
            _ => false,
        };
        if is_ignored || is_nested {
            return;
        }
        let mut check = Check {
            ctx,
            is_union,
            is_optional_parameter: is_union && is_optional_parameter(node.id(), ctx),
            unique: vec![],
            tree: OnceCell::new(),
        };
        check.check_parts(node.kind(), ctx.types().ts_node(node.kind()));
    }
}

/// The closest node around a type that is not a pair of parentheses.
fn type_parent<'a>(node: NodeId, ctx: &LintContext<'a>) -> AstKind<'a> {
    ctx.nodes()
        .ancestor_kinds(node)
        .find(|ancestor| !matches!(ancestor, AstKind::TSParenthesizedType(_)))
        .unwrap_or_else(|| AstKind::Program(ctx.nodes().program()))
}

/// Whether the type is the one of `a?: …` in a list of parameters.
fn is_optional_parameter(node: NodeId, ctx: &LintContext<'_>) -> bool {
    let mut ancestors = ctx
        .nodes()
        .ancestor_kinds(node)
        .skip_while(|ancestor| matches!(ancestor, AstKind::TSParenthesizedType(_)));
    matches!(ancestors.next(), Some(AstKind::TSTypeAnnotation(_)))
        && matches!(ancestors.next(), Some(AstKind::FormalParameter(it))
            if it.optional
                && matches!(it.pattern, BindingPattern::BindingIdentifier(_))
                // Such a parameter is also a property of the class
                && it.accessibility.is_none()
                && !it.readonly
                && !it.r#override)
}

/// A type that stands for the first time in the union or intersection.
struct Unique<'a> {
    node: &'a TSType<'a>,
    ty: P<Type>,
}

struct Check<'c, 'a> {
    ctx: &'c LintContext<'a>,
    is_union: bool,
    is_optional_parameter: bool,
    unique: Vec<Unique<'a>>,
    /// Only made if two types look the same but are not the same for TypeScript.
    tree: OnceCell<EstreeTree>,
}

impl<'a> Check<'_, 'a> {
    /// @param `parent` - The union or intersection.
    /// @param `parent_node` - The same for TypeScript.
    fn check_parts(&mut self, parent: AstKind<'a>, parent_node: P<Node>) {
        let (parts, nodes) = match parent {
            AstKind::TSUnionType(it) => (&it.types, parent_node.as_union_type_node().types()),
            AstKind::TSIntersectionType(it) => {
                (&it.types, parent_node.as_intersection_type_node().types())
            }
            _ => return,
        };
        for (part, node) in parts.iter().zip(nodes.nodes()) {
            let part = part.without_parenthesized();
            let node = without_type_parentheses(*node);
            self.check_part(part, node, parent.span());
        }
    }

    fn check_part(&mut self, part: &'a TSType<'a>, node: P<Node>, parent: Span) {
        let ty = self.ctx.types().checker().get_type_at_location(node);
        let previous = self
            .unique
            .iter()
            .find(|unique| self.is_same_code(unique.node, part))
            // A name that TypeScript does not find has the same type as any other such name
            .or_else(|| {
                self.unique.iter().find(|unique| unique.ty == ty && !is_intrinsic_error_type(ty))
            });
        if let Some(previous) = previous {
            let kind = if self.is_union { "Union" } else { "Intersection" };
            let previous = self.ctx.source_range(previous.node.span());
            let message = format!("{kind} type constituent is duplicated with {previous}.");
            self.report(part.span(), parent, message);
            return;
        }
        if is_intrinsic_error_type(ty) {
            return;
        }
        if self.is_optional_parameter && is_type_flag_set(ty, TypeFlags::Undefined) {
            let message = "Explicit undefined is unnecessary on an optional parameter.";
            self.report(part.span(), parent, message.to_string());
        }
        self.unique.push(Unique { node: part, ty });
        match part {
            TSType::TSUnionType(it) if self.is_union => {
                self.check_parts(AstKind::TSUnionType(it), node);
            }
            TSType::TSIntersectionType(it) if !self.is_union => {
                self.check_parts(AstKind::TSIntersectionType(it), node);
            }
            _ => {}
        }
    }

    /// Whether both types have the same tree. Spaces, comments and parentheses do not matter.
    fn is_same_code(&self, a: &TSType<'a>, b: &TSType<'a>) -> bool {
        let source = self.ctx.source_code();
        // Tokens that the tree does not have
        let texts = |span: Span| {
            source
                .tokens_in(span)
                .iter()
                .map(|token| source.value(token))
                .filter(|text| !matches!(*text, "(" | ")" | ";" | ","))
        };
        if !texts(a.span()).eq(texts(b.span())) {
            return false;
        }
        if source.text_of(a.span()) == source.text_of(b.span()) {
            return true;
        }
        let tree = self.tree.get_or_init(|| EstreeTree::new(self.ctx.nodes().program()));
        let find = |ty: &TSType<'a>| tree.find_outermost(ty.span()).map(Value::Node);
        matches!((find(a), find(b)), (Some(a), Some(b)) if tree.is_same(a, b))
    }

    fn report(&self, part: Span, parent: Span, message: String) {
        let source = self.ctx.source_code();
        let Some(tokens) = type_constituent_tokens(&source, part, parent) else { return };
        let end = tokens.brackets_after.last().map_or(part.end, |token| token.end());
        let diagnostic = OxcDiagnostic::warn(message).with_label(Span::new(part.start, end));
        self.ctx.diagnostic_with_fix(diagnostic, |fixer| {
            let fixer = fixer.for_multifix();
            let removed = tokens
                .operator_before
                .into_iter()
                .chain(tokens.brackets_before)
                .chain(tokens.brackets_after)
                .chain(tokens.operator_after)
                .map(|token| Span::new(token.start(), token.end()));
            let mut fix = fixer.new_fix_with_capacity(2);
            fix.push(fixer.delete_range(part));
            for span in removed {
                fix.push(fixer.delete_range(span));
            }
            fix.with_message("Remove the type.")
        });
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoDuplicateTypeConstituents>();
}
