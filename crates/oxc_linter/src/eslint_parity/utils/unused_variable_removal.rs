//! The code that goes away together with an unused variable, `handleFixes` of ESLint's
//! `no-unused-vars`.
//!
//! The original looks at the ESTree nodes around the name. A [`Step`] is one of them.

use oxc_ast::{
    AstKind,
    ast::{BindingPattern, ImportDeclaration, ImportDeclarationSpecifier, VariableDeclaration},
};
use oxc_parser::{Kind, Token};
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};

use crate::{
    context::LintContext,
    eslint_parity::{
        SourceCode,
        utils::estree_nodes::{estree_span, is_function, nodes_at},
    },
};

/// Source that a suggestion replaces, and the new text.
pub type Replacement = (Span, String);

#[derive(Clone, Copy)]
enum StepKind<'a> {
    Name,
    Declarator,
    Declaration(&'a VariableDeclaration<'a>),
    /// `a: b` in a pattern.
    Property,
    ObjectPattern {
        properties: usize,
    },
    /// Holes do not count.
    ArrayPattern {
        elements: usize,
    },
    Rest,
    /// `a = 1` in a pattern or a parameter list.
    Default,
    Function {
        parameters: usize,
        is_arrow: bool,
        is_declaration: bool,
    },
    Loop {
        body: Span,
    },
    If,
    With {
        body: Span,
    },
    ClassDeclaration,
    ImportDefault,
    ImportSpecifier,
    ImportNamespace,
    Import(&'a ImportDeclaration<'a>),
    Catch,
    Other,
}

#[derive(Clone, Copy)]
struct Step<'a> {
    kind: StepKind<'a>,
    span: Span,
}

/// Finds what to remove for one variable.
struct Remover<'c, 'a> {
    ctx: &'c LintContext<'a>,
    source_code: SourceCode<'c>,
    /// The name, then each node around it.
    steps: Vec<Step<'a>>,
}

/// What to replace to get rid of a variable. `None` if that could change what the code does.
///
/// `no-unused-vars` calls it for its suggestion.
///
/// @param `name` - The identifier of the first declaration.
pub fn removal_of_variable(name: NodeId, ctx: &LintContext) -> Option<Replacement> {
    let steps = steps_around(name, ctx);
    Remover { ctx, source_code: ctx.source_code(), steps }.remove_name()
}

/// Reads the nodes around a name as ESTree has them, up to the first that no fix asks about.
fn steps_around<'a>(name: NodeId, ctx: &LintContext<'a>) -> Vec<Step<'a>> {
    let nodes = ctx.nodes();
    let node = nodes.get_node(name);
    let mut steps = vec![Step { kind: StepKind::Name, span: estree_span(ctx, node) }];
    // The parts of a rest parameter, which are one node in ESTree
    let mut is_after_rest = false;
    for node in nodes.ancestors(name) {
        let kind = match node.kind() {
            // typescript-estree reads `f(...a = 1)` as a rest element without the default, and
            // `[...a = 1]` as the default without the rest element
            AstKind::AssignmentPattern(_)
                if matches!(nodes.parent_kind(node.id()), AstKind::BindingRestElement(_))
                    && matches!(
                        nodes.parent_kind(nodes.parent_id(node.id())),
                        AstKind::FormalParameterRest(_)
                    ) =>
            {
                continue;
            }
            AstKind::BindingRestElement(rest)
                if matches!(rest.argument, BindingPattern::AssignmentPattern(_))
                    && matches!(nodes.parent_kind(node.id()), AstKind::ArrayPattern(_)) =>
            {
                continue;
            }
            AstKind::VariableDeclarator(_) => StepKind::Declarator,
            AstKind::VariableDeclaration(declaration) => StepKind::Declaration(declaration),
            AstKind::BindingProperty(_) => StepKind::Property,
            AstKind::ObjectPattern(pattern) => StepKind::ObjectPattern {
                properties: pattern.properties.len() + usize::from(pattern.rest.is_some()),
            },
            AstKind::ArrayPattern(pattern) => StepKind::ArrayPattern {
                elements: pattern.elements.iter().filter(|element| !element.is_elision()).count()
                    + usize::from(pattern.rest.is_some()),
            },
            AstKind::BindingRestElement(_) => StepKind::Rest,
            AstKind::FormalParameterRest(rest) => {
                if let Some(last) = steps.last_mut().filter(|_| is_after_rest) {
                    last.span = rest.span;
                }
                continue;
            }
            AstKind::AssignmentPattern(_) => StepKind::Default,
            AstKind::FormalParameter(parameter) => {
                if parameter.initializer.is_some() {
                    let start = parameter.pattern.span().start;
                    let span = Span::new(start, parameter.span.end);
                    steps.push(Step { kind: StepKind::Default, span });
                }
                if parameter.has_modifier() { StepKind::Other } else { continue }
            }
            AstKind::FormalParameters(_) | AstKind::CatchParameter(_) => continue,
            AstKind::Function(function) if is_function(node.kind()) => StepKind::Function {
                parameters: function.params.items.len()
                    + usize::from(function.params.rest.is_some())
                    + usize::from(function.this_param.is_some()),
                is_arrow: false,
                is_declaration: function.is_declaration(),
            },
            AstKind::ArrowFunctionExpression(arrow) => StepKind::Function {
                parameters: arrow.params.items.len() + usize::from(arrow.params.rest.is_some()),
                is_arrow: true,
                is_declaration: false,
            },
            AstKind::ForStatement(it) => StepKind::Loop { body: it.body.span() },
            AstKind::ForInStatement(it) => StepKind::Loop { body: it.body.span() },
            AstKind::ForOfStatement(it) => StepKind::Loop { body: it.body.span() },
            AstKind::WhileStatement(it) => StepKind::Loop { body: it.body.span() },
            AstKind::DoWhileStatement(it) => StepKind::Loop { body: it.body.span() },
            AstKind::IfStatement(_) => StepKind::If,
            AstKind::WithStatement(it) => StepKind::With { body: it.body.span() },
            AstKind::Class(class) if class.is_declaration() => StepKind::ClassDeclaration,
            AstKind::ImportDefaultSpecifier(_) => StepKind::ImportDefault,
            AstKind::ImportSpecifier(_) => StepKind::ImportSpecifier,
            AstKind::ImportNamespaceSpecifier(_) => StepKind::ImportNamespace,
            AstKind::ImportDeclaration(import) => StepKind::Import(import),
            AstKind::CatchClause(_) => StepKind::Catch,
            _ => StepKind::Other,
        };
        is_after_rest = matches!(kind, StepKind::Rest);
        steps.push(Step { kind, span: estree_span(ctx, node) });
        // Only patterns, declarations and imports have more to tell further out
        if !matches!(
            kind,
            StepKind::Declarator
                | StepKind::Declaration(_)
                | StepKind::Property
                | StepKind::ObjectPattern { .. }
                | StepKind::ArrayPattern { .. }
                | StepKind::Rest
                | StepKind::Default
                | StepKind::ImportDefault
                | StepKind::ImportSpecifier
                | StepKind::ImportNamespace
        ) {
            break;
        }
    }
    steps
}

#[expect(clippy::unnecessary_wraps, reason = "every caller returns it as it is")]
fn remove(start: u32, end: u32) -> Option<Replacement> {
    Some((Span::new(start, end), String::new()))
}

impl<'c, 'a> Remover<'c, 'a> {
    fn kind(&self, at: usize) -> StepKind<'a> {
        self.steps.get(at).map_or(StepKind::Other, |step| step.kind)
    }

    fn span(&self, at: usize) -> Span {
        self.steps.get(at).map_or(Span::default(), |step| step.span)
    }

    fn token_before(&self, at: usize) -> Option<&'c Token> {
        self.source_code.token_before(self.span(at).start)
    }

    fn token_after(&self, at: usize) -> Option<&'c Token> {
        self.source_code.token_after(self.span(at).end)
    }

    fn is_before(&self, at: usize, kind: Kind) -> bool {
        self.token_before(at).is_some_and(|token| token.kind() == kind)
    }

    fn is_after(&self, at: usize, kind: Kind) -> bool {
        self.token_after(at).is_some_and(|token| token.kind() == kind)
    }

    fn is_array_pattern(&self, at: usize) -> bool {
        matches!(self.kind(at), StepKind::ArrayPattern { .. })
    }

    fn has_single_element(&self, at: usize) -> bool {
        matches!(self.kind(at), StepKind::ArrayPattern { elements: 1 })
    }

    /// Number of properties, if the node is an object pattern.
    fn properties(&self, at: usize) -> Option<usize> {
        match self.kind(at) {
            StepKind::ObjectPattern { properties } => Some(properties),
            _ => None,
        }
    }

    fn remove_node(&self, at: usize) -> Option<Replacement> {
        let span = self.span(at);
        remove(span.start, span.end)
    }

    fn remove_with_token_before(&self, at: usize) -> Option<Replacement> {
        remove(self.token_before(at)?.start(), self.span(at).end)
    }

    fn remove_with_token_after(&self, at: usize) -> Option<Replacement> {
        remove(self.span(at).start, self.token_after(at)?.end())
    }

    /// Removes neighbors, but keeps the comments between them.
    fn remove_around_comments(&self, parts: &[Span]) -> Option<Replacement> {
        let (first, last) = (parts.first()?, parts.last()?);
        let kept = parts
            .windows(2)
            .filter(|pair| self.source_code.comments_exist_between(pair[0].end, pair[1].start))
            .map(|pair| self.ctx.source_range(Span::new(pair[0].end, pair[1].start)))
            .collect();
        Some((Span::new(first.start, last.end), kept))
    }

    /// Whether the `}` ends a block or a class that no `;` has to follow.
    fn ends_a_block(&self, token: &Token) -> bool {
        if token.kind() != Kind::RCurly {
            return false;
        }
        let Some(node) = nodes_at(self.ctx, &[token.start()])[0] else { return false };
        match (node.kind(), self.ctx.nodes().parent_kind(node.id())) {
            (AstKind::BlockStatement(_) | AstKind::SwitchStatement(_), _) => true,
            (AstKind::FunctionBody(_), AstKind::Function(function)) => function.is_declaration(),
            (AstKind::ClassBody(_), AstKind::Class(class)) => class.is_declaration(),
            _ => false,
        }
    }

    /// Whether the code around would change its meaning if this part goes away.
    ///
    /// @param `before` - The last token that stays.
    fn is_unsafe_to_remove(&self, end: u32, before: Option<&Token>) -> bool {
        // Nothing can go wrong at the end of the file
        let Some(next) = self.source_code.token_after(end) else { return false };
        // A string can turn into a directive
        next.kind() == Kind::Str
            || before.is_some_and(|token| {
                !matches!(token.kind(), Kind::Semicolon | Kind::LCurly) && !self.ends_a_block(token)
            })
    }

    fn remove_statement(&self, at: usize) -> Option<Replacement> {
        if self.is_unsafe_to_remove(self.span(at).end, self.token_before(at)) {
            return None;
        }
        self.remove_node(at)
    }

    /// Removes one of several declarators, the one at `at`.
    fn remove_declarator(
        &self,
        at: usize,
        declaration: &VariableDeclaration,
    ) -> Option<Replacement> {
        let Some(comma) = self.token_before(at).filter(|token| token.kind() == Kind::Comma) else {
            return self.remove_with_token_after(at);
        };
        let is_last =
            declaration.declarations.last().is_some_and(|last| last.span == self.span(at));
        let ends_with_semicolon = || {
            let last = self.source_code.last_token(declaration.span);
            last.is_some_and(|token| token.kind() == Kind::Semicolon)
        };
        if is_last
            && !ends_with_semicolon()
            && self.is_unsafe_to_remove(
                declaration.span.end,
                self.source_code.token_before(comma.start()),
            )
        {
            return None;
        }
        remove(comma.start(), self.span(at).end)
    }

    fn remove_parameter(&self, at: usize) -> Option<Replacement> {
        let StepKind::Function { parameters, .. } = self.kind(at + 1) else { return None };
        let has_comma = self.is_after(at, Kind::Comma);
        if parameters == 1 && !has_comma {
            return self.remove_node(at);
        }
        if parameters == 1 || (has_comma && self.is_before(at, Kind::LParen)) {
            return self.remove_around_comments(&[self.span(at), self.token_after(at)?.span()]);
        }
        self.remove_with_token_before(at)
    }

    /// `fixVariables`: removes the whole pattern at `at`.
    fn remove_pattern(&self, at: usize) -> Option<Replacement> {
        if matches!(self.kind(at + 1), StepKind::Declarator) {
            let StepKind::Declaration(declaration) = self.kind(at + 2) else { return None };
            if matches!(self.kind(at + 3), StepKind::Loop { .. }) {
                return None;
            }
            if declaration.declarations.len() == 1 {
                return self.remove_statement(at + 2);
            }
            return self.remove_declarator(at + 1, declaration);
        }
        if self.is_before(at, Kind::Colon) && self.properties(at + 2).is_some() {
            return self.remove_property_value(at);
        }
        self.remove_parameter(at)
    }

    /// `fixNestedObjectVariable`: removes the property whose value is at `at`.
    fn remove_nested_property(&self, at: usize) -> Option<Replacement> {
        let properties = self.properties(at + 2)?;
        if properties == 1 {
            return if self.properties(at + 4).is_some() {
                self.remove_nested_property(at + 2)
            } else {
                self.remove_pattern(at + 2)
            };
        }
        if self.is_before(at + 1, Kind::LCurly) {
            return self.remove_with_token_after(at + 1);
        }
        self.remove_with_token_before(at + 1)
    }

    /// `fixNestedArrayVariable`: removes the element of an array pattern.
    fn remove_element(&self, at: usize) -> Option<Replacement> {
        if self.has_single_element(at + 1) {
            return if self.is_array_pattern(at + 2) {
                self.remove_element(at + 1)
            } else if matches!(self.kind(at + 2), StepKind::Rest)
                && !self.is_before(at + 1, Kind::Colon)
            {
                self.remove_rest(at + 2)
            } else {
                self.remove_pattern(at + 1)
            };
        }
        if self.is_before(at, Kind::Comma) && self.is_after(at, Kind::RBrack) {
            return self.remove_with_token_before(at);
        }
        self.remove_node(at)
    }

    /// `fixObjectWithValueSeparator`: removes `a: {b}` or `a: [b]`, with the value at `at`.
    fn remove_property_value(&self, at: usize) -> Option<Replacement> {
        if self.is_array_pattern(at + 3) && self.properties(at + 2) == Some(1) {
            return self.remove_element(at + 2);
        }
        self.remove_nested_property(at)
    }

    /// `fixRestInPattern`: removes `...[a]` or `...{a}`.
    fn remove_rest(&self, at: usize) -> Option<Replacement> {
        match self.kind(at + 1) {
            StepKind::Function { parameters: 1, .. } => self.remove_node(at),
            StepKind::ArrayPattern { elements: 1 } => {
                if self.is_array_pattern(at + 2) {
                    self.remove_element(at + 1)
                } else {
                    self.remove_pattern(at + 1)
                }
            }
            StepKind::Function { .. } | StepKind::ArrayPattern { .. } => {
                self.remove_with_token_before(at)
            }
            _ => None,
        }
    }

    /// Removes `...name` and the comma before it.
    fn remove_rest_name(&self) -> Option<Replacement> {
        let dots = self.token_before(0)?;
        remove(self.source_code.token_before(dots.start())?.start(), self.span(0).end)
    }

    fn remove_declared_name(&self) -> Option<Replacement> {
        let StepKind::Declaration(declaration) = self.kind(2) else { return None };
        if declaration.declarations.len() > 1 {
            return self.remove_declarator(1, declaration);
        }
        let needs_statement = match self.kind(3) {
            // The head of a `for` needs its variable
            StepKind::Loop { body } if body != declaration.span => return None,
            StepKind::Loop { .. } | StepKind::If => true,
            StepKind::With { body } => body == declaration.span,
            _ => false,
        };
        if needs_statement {
            return Some((declaration.span, ";".to_string()));
        }
        self.remove_statement(2)
    }

    fn remove_import(&self) -> Option<Replacement> {
        let StepKind::Import(import) = self.kind(2) else { return None };
        let specifiers = || import.specifiers.iter().flatten();
        let named = specifiers()
            .filter(|it| matches!(it, ImportDeclarationSpecifier::ImportSpecifier(_)))
            .count();
        let has_default = specifiers()
            .any(|it| matches!(it, ImportDeclarationSpecifier::ImportDefaultSpecifier(_)));
        let has_namespace = specifiers()
            .any(|it| matches!(it, ImportDeclarationSpecifier::ImportNamespaceSpecifier(_)));
        let until_source = || remove(self.span(1).start, import.source.span.start);
        match self.kind(1) {
            StepKind::ImportDefault if named > 0 || has_namespace => {
                self.remove_with_token_after(0)
            }
            StepKind::ImportNamespace if has_default => self.remove_with_token_before(1),
            StepKind::ImportDefault | StepKind::ImportNamespace => until_source(),
            _ if named > 1 => {
                if self.is_before(1, Kind::LCurly) {
                    self.remove_with_token_after(1)
                } else {
                    self.remove_with_token_before(1)
                }
            }
            _ if !has_default => remove(import.span.start, import.span.end),
            // `import a, { b } from "c"` keeps `a`
            _ => {
                let brace = self.token_before(1)?;
                let comma = self.source_code.token_before(brace.start())?;
                let next = self.token_after(1)?;
                let closing = self.source_code.token_after_of(self.span(1).end, Kind::RCurly)?;
                let mut parts = vec![comma.span(), brace.span(), self.span(1)];
                if next.kind() == Kind::Comma {
                    parts.push(next.span());
                }
                parts.push(closing.span());
                self.remove_around_comments(&parts)
            }
        }
    }

    fn remove_name(&self) -> Option<Replacement> {
        if matches!(self.kind(1), StepKind::Declarator) {
            return self.remove_declared_name();
        }
        match self.properties(2) {
            Some(1) => {
                return match self.kind(3) {
                    StepKind::Rest => self.remove_rest(3),
                    StepKind::ArrayPattern { .. } => self.remove_element(2),
                    _ => self.remove_pattern(2),
                };
            }
            // `a: b`
            Some(_) if self.is_before(0, Kind::Colon) => {
                if self.is_before(1, Kind::LCurly) && self.is_after(1, Kind::Comma) {
                    return self.remove_with_token_after(1);
                }
                return remove(self.token_before(1)?.start(), self.span(0).end);
            }
            _ => {}
        }
        match self.kind(1) {
            StepKind::ArrayPattern { elements: 1 } => {
                return match self.kind(2) {
                    StepKind::Rest => self.remove_rest(2),
                    StepKind::ArrayPattern { .. } => self.remove_element(1),
                    _ => self.remove_pattern(1),
                };
            }
            // `[a, b, c]` turns into `[a, , c]`
            StepKind::ArrayPattern { .. }
                if self.is_before(0, Kind::Comma) && self.is_after(0, Kind::Comma) =>
            {
                return self.remove_node(0);
            }
            StepKind::Rest => match self.kind(2) {
                StepKind::ArrayPattern { elements: 1 } if self.is_array_pattern(3) => {
                    return self.remove_element(2);
                }
                StepKind::ArrayPattern { elements: 1 }
                | StepKind::ObjectPattern { properties: 1 } => return self.remove_pattern(2),
                StepKind::ArrayPattern { .. } | StepKind::ObjectPattern { .. } => {
                    return self.remove_rest_name();
                }
                StepKind::Function { parameters: 1, .. } => return self.remove_node(1),
                StepKind::Function { .. } => return self.remove_with_token_before(1),
                _ => {}
            },
            StepKind::Default => {
                if self.is_array_pattern(2) {
                    return self.remove_element(1);
                }
                match self.properties(3) {
                    Some(1) if self.is_array_pattern(4) => return self.remove_element(3),
                    Some(1) => return self.remove_pattern(3),
                    Some(_) => {
                        return if self.is_before(2, Kind::LCurly) && self.is_after(2, Kind::Comma) {
                            self.remove_with_token_after(2)
                        } else {
                            self.remove_with_token_before(2)
                        };
                    }
                    None => {}
                }
                if matches!(self.kind(2), StepKind::Function { .. }) {
                    return self.remove_parameter(1);
                }
            }
            // Only the name stands before the parameters
            StepKind::Function { is_declaration: true, .. }
                if self
                    .token_before(0)
                    .is_some_and(|token| matches!(token.kind(), Kind::Function | Kind::Star)) =>
            {
                return self.remove_statement(1);
            }
            StepKind::ClassDeclaration => return self.remove_statement(1),
            StepKind::ImportDefault | StepKind::ImportSpecifier | StepKind::ImportNamespace => {
                return self.remove_import();
            }
            StepKind::Catch => return None,
            _ => {}
        }
        if self.is_before(0, Kind::Comma) && !self.is_after(0, Kind::Arrow) {
            return self.remove_with_token_before(0);
        }
        if self.is_after(0, Kind::Comma) {
            if self.is_before(0, Kind::LParen) {
                return self.remove_around_comments(&[self.span(0), self.token_after(0)?.span()]);
            }
            if self.is_before(0, Kind::LCurly) {
                return self.remove_with_token_after(0);
            }
        }
        if matches!(self.kind(1), StepKind::Function { parameters: 1, is_arrow: true, .. })
            && !self.is_after(0, Kind::RParen)
        {
            return Some((self.span(0), "()".to_string()));
        }
        self.remove_node(0)
    }
}
