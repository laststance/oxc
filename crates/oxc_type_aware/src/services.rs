use std::{
    cell::{OnceCell, RefCell, RefMut},
    ptr::NonNull,
};

use oxc_ast::{AstKind, ast::Expression};
use oxc_span::{GetSpan, Span};
use tsrs_ast::{Kind, Node, SourceFile, Symbol};
use tsrs_checker::{Checker, Type};
use tsrs_compiler::Program;
use tsrs_core::P;

use crate::node_map::{NodeMap, start_of, unwrap};

/// Types of one file, as typescript-eslint's `ParserServices` gives them to a rule.
///
/// `LintContext::types` returns it. Only rules declared with `types` can call that.
pub struct TypeServices {
    pub program: &'static Program,
    pub file: P<SourceFile>,
    checker: RefCell<NonNull<Checker>>,
    nodes: OnceCell<NodeMap>,
}

impl TypeServices {
    /// A lifetime for the checker would tie it to the arena of the file's syntax tree, which is
    /// shorter. So the engine lends the services instead, and only for one visit.
    ///
    /// # Safety
    /// The value must not outlive `program` or the borrow of `checker`.
    pub(crate) unsafe fn new(
        program: &'static Program,
        checker: &mut Checker,
        file: P<SourceFile>,
    ) -> Self {
        let checker = RefCell::new(NonNull::from(checker));
        Self { program, file, checker, nodes: OnceCell::new() }
    }

    /// `services.program.getTypeChecker()`. Hold the result only for one group of questions,
    /// because a second call panics while the first is alive.
    pub fn checker(&self) -> RefMut<'_, Checker> {
        // SAFETY: `new` requires that the checker is still borrowed for this value alone
        RefMut::map(self.checker.borrow_mut(), |checker| unsafe { checker.as_mut() })
    }

    /// The TypeScript node, or `None` where TypeScript reads the code in another way.
    pub fn find_ts_node(&self, node: AstKind<'_>) -> Option<P<Node>> {
        self.nodes.get_or_init(|| NodeMap::new(self.file)).get(node)
    }

    /// The TypeScript node of this kind at a place, for a visitor that has no `AstKind`.
    pub fn ts_node_of_span(&self, span: Span, kind: Kind) -> Option<P<Node>> {
        self.nodes.get_or_init(|| NodeMap::new(self.file)).get_of_kind(span, kind)
    }

    /// `services.esTreeNodeToTSNodeMap.get(node)`.
    ///
    /// # Panics
    /// Panics in debug builds if `node_map.rs` lacks the kind of this node. A release build
    /// answers with the whole file, which has no useful type.
    pub fn ts_node(&self, node: AstKind<'_>) -> P<Node> {
        let found = self.find_ts_node(node);
        debug_assert!(found.is_some(), "no TypeScript node for {:?} {:?}", node.ty(), node.span());
        found.unwrap_or_else(|| self.file.as_node())
    }

    /// [`Self::ts_node`] of an expression, without its parentheses.
    pub fn ts_expression<'a>(&self, expression: &'a Expression<'a>) -> P<Node> {
        self.ts_node(unwrap(expression))
    }

    /// `services.getTypeAtLocation(node)`.
    pub fn type_at(&self, node: AstKind<'_>) -> P<Type> {
        let node = self.ts_node(node);
        self.checker().get_type_at_location(node)
    }

    /// [`Self::type_at`] of an expression, without its parentheses.
    pub fn type_of<'a>(&self, expression: &'a Expression<'a>) -> P<Type> {
        self.type_at(unwrap(expression))
    }

    /// `services.getSymbolAtLocation(node)`.
    pub fn symbol_at(&self, node: AstKind<'_>) -> Option<P<Symbol>> {
        let node = self.ts_node(node);
        self.checker().get_symbol_at_location_exported(node)
    }

    /// `node.getStart()`.
    pub fn start_of(&self, node: P<Node>) -> u32 {
        start_of(self.file, node)
    }
}
