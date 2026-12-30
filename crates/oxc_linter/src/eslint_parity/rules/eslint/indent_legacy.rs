use std::cell::RefCell;

use rustc_hash::FxHashMap;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::{Kind, Token};
use oxc_span::Span;

use crate::{
    context::LintContext,
    eslint_parity::{
        SourceCode,
        source_code::is_whitespace,
        utils::estree_tree::{EstreeId, EstreeTree, Visit},
    },
    rule::{Rule, TupleRuleConfig},
};

#[derive(Debug, Default, Clone)]
pub struct IndentLegacy(Box<Config>);

/// The size of one level, and options for single node types.
#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default)]
struct Config(Size, Options);

/// Number of spaces per level, or `"tab"`.
#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(untagged)]
enum Size {
    Spaces(u32),
    Tab(Tab),
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Tab {
    Tab,
}

impl Default for Size {
    fn default() -> Self {
        Self::Spaces(4)
    }
}

/// Levels, or `"first"` to align a list with its first element.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(untagged)]
enum LevelsOrFirst {
    Levels(u32),
    First(First),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum First {
    First,
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(untagged)]
enum VariableIndent {
    All(u32),
    ByKind(VariableKinds),
}

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(default)]
struct VariableKinds {
    var: Option<u32>,
    r#let: Option<u32>,
    r#const: Option<u32>,
}

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(default)]
struct FunctionIndent {
    /// Not checked by default.
    parameters: Option<LevelsOrFirst>,
    /// Defaults to 1.
    body: Option<u32>,
}

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(default)]
struct CallIndent {
    /// Not checked by default.
    arguments: Option<LevelsOrFirst>,
}

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "PascalCase", default, deny_unknown_fields)]
struct Options {
    /// Levels of `case` clauses in a `switch` statement. Defaults to 0.
    switch_case: u32,
    /// Levels of declarators after the first line. Defaults to 1.
    variable_declarator: Option<VariableIndent>,
    /// Levels of the body of a function that the whole file is wrapped in.
    #[serde(rename = "outerIIFEBody")]
    outer_iife_body: Option<u32>,
    /// Levels of the properties in a chain over several lines. Not checked by default.
    member_expression: Option<u32>,
    function_declaration: FunctionIndent,
    function_expression: FunctionIndent,
    call_expression: CallIndent,
    /// Levels of array elements. Defaults to 1.
    array_expression: Option<LevelsOrFirst>,
    /// Levels of object properties. Defaults to 1.
    object_expression: Option<LevelsOrFirst>,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Enforces a consistent indentation, the way the `indent` rule of ESLint 3 did.
    ///
    /// ### Why is this bad?
    ///
    /// Indentation shows which code belongs together. This rule exists for projects that moved to
    /// a newer ESLint and did not want to change their code. It checks less than `indent`.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule with the `2` option:
    /// <!-- oxfmt-ignore-start -->
    /// ```js
    /// if (a) {
    ///    b=c;
    /// function foo(d) {
    ///            e=f;
    ///  }
    /// }
    /// ```
    /// <!-- oxfmt-ignore-end -->
    ///
    /// Examples of **correct** code for this rule with the `2` option:
    /// ```js
    /// if (a) {
    ///   b = c;
    ///   function foo(d) {
    ///     e = f;
    ///   }
    /// }
    /// ```
    IndentLegacy,
    eslint,
    style,
    tokens,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Enforce consistent indentation.",
);

impl Rule for IndentLegacy {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<TupleRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run_once(&self, ctx: &LintContext) {
        let source_code = ctx.source_code();
        let tree = EstreeTree::new(ctx.nodes().program(), &source_code);
        let Config(size, options) = &*self.0;
        let checker = Checker {
            is_tab: matches!(size, Size::Tab(_)),
            indent_size: match size {
                Size::Spaces(size) => f64::from(*size),
                Size::Tab(_) => 1.0,
            },
            options,
            tree: &tree,
            source_code: &source_code,
            ctx,
            case_indents: RefCell::default(),
        };
        tree.walk(|event| {
            if let Visit::Enter(node) = event {
                let _ = checker.enter(node);
            }
        });
    }
}

/// A node or a single token. The original passes both to the same functions.
#[derive(Clone, Copy)]
struct Target {
    span: Span,
    node: Option<EstreeId>,
}

/// Spaces and tabs at the start of a line.
struct LineIndent {
    spaces: u32,
    tabs: u32,
    /// Count of the characters that the options ask for.
    good: f64,
    bad: u32,
}

struct Checker<'a, 'c> {
    is_tab: bool,
    /// Amounts are floats, because a missing option turns into `NaN` in the original.
    indent_size: f64,
    options: &'c Options,
    tree: &'c EstreeTree<'c>,
    source_code: &'c SourceCode<'c>,
    ctx: &'c LintContext<'a>,
    /// Indentation of the clauses of each `switch`, by the line it starts on.
    case_indents: RefCell<FxHashMap<usize, f64>>,
}

impl Checker<'_, '_> {
    /// Returns early where the original would throw, which no valid program reaches.
    fn enter(&self, node: EstreeId) -> Option<()> {
        match self.tree.r#type(node) {
            "Program" => {
                self.tree.nodes(node, "body").next()?;
                let indent = self.indent_of(self.node(node), false)?.good;
                self.check_list(node, "body", 0, indent)
            }
            "ClassBody" | "BlockStatement" => self.check_block(node),
            "WhileStatement" | "ForStatement" | "ForInStatement" | "ForOfStatement"
            | "DoWhileStatement" => {
                if self.child_type(node, "body") == "BlockStatement" {
                    return None;
                }
                self.check_block(node)
            }
            "IfStatement" => {
                let consequent = self.child(node, "consequent")?;
                if self.tree.r#type(consequent) != "BlockStatement"
                    && self.first_line(consequent) > self.first_line(node)
                {
                    self.check_block(node)?;
                }
                Some(())
            }
            "VariableDeclaration" => {
                let first = self.tree.nodes(node, "declarations").next()?;
                let last = self.tree.nodes(node, "declarations").last()?;
                if self.first_line(last) > self.first_line(first) {
                    self.check_variable_declaration(node)?;
                }
                Some(())
            }
            "ObjectExpression" => self.check_elements(node, self.options.object_expression),
            "ArrayExpression" => self.check_elements(node, self.options.array_expression),
            "MemberExpression" => self.check_member(node),
            "SwitchStatement" => {
                let switch_indent = self.indent_of(self.node(node), false)?.good;
                let case_indent = self.case_indent(node, switch_indent);
                self.check_list(node, "cases", 0, case_indent)?;
                self.check_last_line(node, switch_indent)
            }
            "SwitchCase" => {
                if self.is_single_line(node)? {
                    return None;
                }
                let switch = self.tree.parent(node)?;
                let indent = self.case_indent(switch, self.indent_of(self.node(switch), false)?.good);
                self.check_list(node, "consequent", 0, indent + self.indent_size)
            }
            "FunctionDeclaration" => {
                self.check_arguments(node, "params", self.options.function_declaration.parameters)
            }
            "FunctionExpression" => {
                self.check_arguments(node, "params", self.options.function_expression.parameters)
            }
            "CallExpression" => {
                self.check_arguments(node, "arguments", self.options.call_expression.arguments)
            }
            "ReturnStatement" => {
                if self.is_single_line(node)? {
                    return None;
                }
                let indent = self.indent_of(self.node(node), false)?.good;
                if self.is_wrapped_in_parentheses(node) {
                    self.check_end_of_return(node, indent)
                } else {
                    self.check_target(self.node(node), indent)
                }
            }
            _ => None,
        }
    }

    // Shortcuts for the tree

    fn node(&self, node: EstreeId) -> Target {
        Target { span: self.tree.span(node), node: Some(node) }
    }

    fn token(token: &Token) -> Target {
        Target { span: token.span(), node: None }
    }

    fn child(&self, node: EstreeId, name: &str) -> Option<EstreeId> {
        self.tree.node(node, name)
    }

    fn child_type(&self, node: EstreeId, name: &str) -> &str {
        self.child(node, name).map_or("", |child| self.tree.r#type(child))
    }

    fn line_of(&self, offset: u32) -> usize {
        self.source_code.line_of(offset)
    }

    fn first_line(&self, node: EstreeId) -> usize {
        self.line_of(self.tree.span(node).start)
    }

    fn last_line(&self, node: EstreeId) -> usize {
        self.line_of(self.tree.span(node).end)
    }

    #[expect(clippy::cast_precision_loss, reason = "columns are never that large")]
    fn column_of(&self, node: EstreeId) -> f64 {
        self.source_code.column_of(self.tree.span(node).start) as f64
    }

    fn is_single_line(&self, node: EstreeId) -> Option<bool> {
        let last = self.source_code.last_token(self.tree.span(node))?;
        Some(self.first_line(node) == self.line_of(last.end()))
    }

    /// Levels of a declarator, or `NaN` for kinds such as `using` that the options do not know.
    fn variable_levels(&self, declaration: EstreeId) -> f64 {
        let levels = match self.options.variable_declarator {
            Some(VariableIndent::All(levels)) => {
                VariableKinds { var: Some(levels), r#let: Some(levels), r#const: Some(levels) }
            }
            Some(VariableIndent::ByKind(kinds)) => kinds,
            None => VariableKinds::default(),
        };
        let levels = match self.tree.string(declaration, "kind") {
            "var" => levels.var,
            "let" => levels.r#let,
            "const" => levels.r#const,
            _ => return f64::NAN,
        };
        f64::from(levels.unwrap_or(1))
    }

    /// Closest ancestor of one type. The search ends at `Program` and at the types in `stop_at`.
    fn ancestor(&self, node: EstreeId, r#type: &str, stop_at: &[&str]) -> Option<EstreeId> {
        let mut parent = self.tree.parent(node)?;
        loop {
            let found = self.tree.r#type(parent);
            if found == r#type {
                return Some(parent);
            }
            if found == "Program" || stop_at.contains(&found) {
                return None;
            }
            parent = self.tree.parent(parent)?;
        }
    }

    /// Whether `node` starts on the line of a declaration that has more declarators.
    fn is_in_var_on_top(&self, node: EstreeId, declarator: Option<EstreeId>) -> Option<EstreeId> {
        let declaration = self.tree.parent(declarator?)?;
        (self.first_line(declaration) == self.first_line(node)
            && self.tree.nodes(declaration, "declarations").count() > 1)
            .then_some(declaration)
    }

    /// Whether the node is a function that is called right away at the top of the file.
    fn is_outer_iife(&self, node: EstreeId) -> bool {
        let Some(call) = self.tree.parent(node) else { return false };
        if self.tree.r#type(call) != "CallExpression" || self.child(call, "callee") != Some(node) {
            return false;
        }
        let mut statement = self.tree.parent(call);
        while let Some(node) = statement {
            let is_passed = match self.tree.r#type(node) {
                "UnaryExpression" => {
                    matches!(self.tree.string(node, "operator"), "!" | "~" | "+" | "-")
                }
                "AssignmentExpression"
                | "LogicalExpression"
                | "SequenceExpression"
                | "VariableDeclarator" => true,
                _ => false,
            };
            if !is_passed {
                break;
            }
            statement = self.tree.parent(node);
        }
        statement.is_some_and(|statement| {
            matches!(self.tree.r#type(statement), "ExpressionStatement" | "VariableDeclaration")
                && self.tree.parent(statement).is_some_and(|p| self.tree.r#type(p) == "Program")
        })
    }

    // Single lines

    /// Indentation of the line where the first or the last token of the target starts.
    fn indent_of(&self, target: Target, by_last_token: bool) -> Option<LineIndent> {
        let token = if by_last_token {
            self.source_code.last_token(target.span)?
        } else {
            self.source_code.first_token(target.span)?
        };
        let start = self.source_code.line_span(self.line_of(token.start())).start;
        let text = self.source_code.text_of(Span::new(start, token.end()));
        // Without any other character, the original leaves out the last one
        let end = text.find(|char| char != ' ' && char != '\t').unwrap_or(text.len() - 1);
        let count = |wanted: u8| {
            let count = text.as_bytes()[..end].iter().filter(|byte| **byte == wanted).count();
            u32::try_from(count).unwrap_or(u32::MAX)
        };
        let (spaces, tabs) = (count(b' '), count(b'\t'));
        let (good, bad) = if self.is_tab { (tabs, spaces) } else { (spaces, tabs) };
        Some(LineIndent { spaces, tabs, good: f64::from(good), bad })
    }

    fn is_first_in_line(&self, target: Target) -> bool {
        self.source_code
            .token_before(target.span.start)
            .is_none_or(|before| self.line_of(before.end()) != self.line_of(target.span.start))
    }

    fn check_list(&self, node: EstreeId, name: &str, skip: usize, needed: f64) -> Option<()> {
        for child in self.tree.nodes(node, name).skip(skip) {
            self.check_target(self.node(child), needed)?;
        }
        Some(())
    }

    fn check_target(&self, target: Target, needed: f64) -> Option<()> {
        let actual = self.indent_of(target, false)?;
        let r#type = target.node.map_or("", |node| self.tree.r#type(node));
        #[expect(clippy::float_cmp, reason = "both are whole numbers, and NaN equals nothing")]
        if !matches!(r#type, "ArrayExpression" | "ObjectExpression")
            && (actual.good != needed || actual.bad != 0)
            && self.is_first_in_line(target)
        {
            self.report(needed, &actual, target.span, target.span.start);
        }

        // Keywords inside a statement line up with its start
        let Some(node) = target.node else { return Some(()) };
        let token_before =
            |node| self.source_code.token_before(self.tree.span(node).start).map(Self::token);
        match r#type {
            "IfStatement" => {
                if let Some(alternate) = self.child(node, "alternate") {
                    self.check_target(token_before(alternate)?, needed)?;
                    if !self.is_first_in_line(self.node(alternate)) {
                        self.check_target(self.node(alternate), needed)?;
                    }
                }
            }
            "TryStatement" => {
                if let Some(handler) = self.child(node, "handler") {
                    let catch = self.source_code.first_token(self.tree.span(handler))?;
                    self.check_target(Self::token(catch), needed)?;
                }
                if let Some(finalizer) = self.child(node, "finalizer") {
                    self.check_target(token_before(finalizer)?, needed)?;
                }
            }
            "DoWhileStatement" => {
                let body = self.tree.span(self.child(node, "body")?);
                let r#while = self.source_code.token_after(body.end)?;
                self.check_target(Self::token(r#while), needed)?;
            }
            _ => {}
        }
        Some(())
    }

    /// Checks the line where the node ends, for example the one with its `}`.
    fn check_last_line(&self, node: EstreeId, needed: f64) -> Option<()> {
        let span = self.tree.span(node);
        let last = self.source_code.last_token(span)?;
        let actual = self.indent_of(Self::token(last), true)?;
        let tokens = self.source_code.tokens_in(span);
        let is_first_in_line = tokens
            .iter()
            .nth_back(1)
            .is_none_or(|before| self.line_of(before.end()) != self.line_of(span.end));
        #[expect(clippy::float_cmp, reason = "both are whole numbers, and NaN equals nothing")]
        if (actual.good != needed || actual.bad != 0) && is_first_in_line {
            self.report(needed, &actual, last.span(), span.end);
        }
        Some(())
    }

    /// Checks the line with the `)` of `return (`, which a `;` can follow.
    fn check_end_of_return(&self, node: EstreeId, needed: f64) -> Option<()> {
        let span = self.tree.span(node);
        let tokens = self.source_code.tokens_in(span);
        let paren = tokens.iter().rfind(|token| token.kind() == Kind::RParen)?;
        let start = self.source_code.line_span(self.line_of(paren.start())).start;
        let before = self.source_code.text_of(Span::new(start, paren.start()));
        if !before.chars().all(is_whitespace) {
            return None;
        }
        let actual = self.indent_of(Self::token(paren), true)?;
        #[expect(clippy::float_cmp, reason = "both are whole numbers, and NaN equals nothing")]
        if actual.good != needed {
            self.report(needed, &actual, paren.span(), span.end);
        }
        Some(())
    }

    /// @param `fixed` - Any offset on the line whose indentation the fix replaces.
    fn report(&self, needed: f64, actual: &LineIndent, label: Span, fixed: u32) {
        // `no-mixed-spaces-and-tabs` reports lines with both
        if actual.spaces > 0 && actual.tabs > 0 {
            return;
        }
        let plural = |amount: f64| if (amount - 1.0).abs() < f64::EPSILON { "" } else { "s" };
        let unit = if self.is_tab { "tab" } else { "space" };
        let found = match (actual.spaces, actual.tabs) {
            (0, 0) => "0".to_string(),
            (0, tabs) if self.is_tab => tabs.to_string(),
            (0, tabs) => format!("{tabs} tab{}", plural(f64::from(tabs))),
            (spaces, _) if self.is_tab => format!("{spaces} space{}", plural(f64::from(spaces))),
            (spaces, _) => spaces.to_string(),
        };
        let message = format!(
            "Expected indentation of {needed} {unit}{} but found {found}.",
            plural(needed)
        );
        let start = self.source_code.line_span(self.line_of(fixed)).start;
        // A `;` below `return (\n)` ends the node on another line than the measured one, so the
        // original can replace more than whitespace, up to the end of the file
        let length = (actual.spaces + actual.tabs) as usize;
        let replaced = Span::new(start, self.source_code.offset_after(start, length));
        // `NaN` and other odd numbers become 0, as in `String.prototype.repeat`
        #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "checked")]
        let count = needed.max(0.0) as usize;
        let indent = if self.is_tab { "\t" } else { " " }.repeat(count);
        self.ctx.diagnostic_with_fix(OxcDiagnostic::warn(message).with_label(label), |fixer| {
            fixer.replace(replaced, indent)
        });
    }

    // Node types

    fn check_arguments(
        &self,
        node: EstreeId,
        name: &str,
        indent: Option<LevelsOrFirst>,
    ) -> Option<()> {
        if self.is_single_line(node)? {
            return None;
        }
        match indent? {
            LevelsOrFirst::First(_) => {
                let first = self.tree.nodes(node, name).next()?;
                self.check_list(node, name, 1, self.column_of(first))
            }
            LevelsOrFirst::Levels(levels) => {
                let indent = self.indent_of(self.node(node), false)?.good;
                self.check_list(node, name, 0, indent + self.indent_size * f64::from(levels))
            }
        }
    }

    fn check_function_body(&self, node: EstreeId) -> Option<()> {
        let function = self.tree.parent(node)?;
        let r#type = self.tree.r#type(function);
        let mut indent = self.indent_of(self.node(function), false)?.good;
        let parent = self.tree.parent(function)?;
        if self.tree.r#type(parent) == "CallExpression" {
            let callee = self.child(parent, "callee")?;
            // A function after a long first argument counts from the call:
            //   foo(function() {
            //   }, function() {
            if self.follows_multiline_argument(function, parent)
                && self.first_line(callee) == self.last_line(callee)
                && !self.is_first_in_line(self.node(function))
            {
                indent = self.indent_of(self.node(parent), false)?.good;
            }
        }
        let levels = match (self.options.outer_iife_body, r#type) {
            (Some(levels), _) if self.is_outer_iife(function) => levels,
            (_, "FunctionExpression") => self.options.function_expression.body.unwrap_or(1),
            (_, "FunctionDeclaration") => self.options.function_declaration.body.unwrap_or(1),
            _ => 1,
        };
        let offset = f64::from(levels) * self.indent_size;
        indent += offset;
        let declarator = self.ancestor(node, "VariableDeclarator", &[]);
        if let Some(declaration) = self.is_in_var_on_top(node, declarator) {
            indent += self.indent_size * self.variable_levels(declaration);
        }
        self.check_list(node, "body", 0, indent)?;
        self.check_last_line(node, indent - offset)
    }

    /// Whether the node is the second argument of a call, and the first one has several lines.
    fn follows_multiline_argument(&self, node: EstreeId, call: EstreeId) -> bool {
        let mut arguments = self.tree.nodes(call, "arguments");
        let (first, second) = (arguments.next(), arguments.next());
        second == Some(node)
            && first.is_some_and(|first| self.last_line(first) > self.first_line(first))
    }

    fn check_block(&self, node: EstreeId) -> Option<()> {
        if self.is_single_line(node)? {
            return None;
        }
        let r#type = self.tree.r#type(node);
        let parent = self.tree.parent(node)?;
        let parent_type = self.tree.r#type(parent);
        if matches!(
            parent_type,
            "FunctionExpression" | "FunctionDeclaration" | "ArrowFunctionExpression"
        ) {
            return self.check_function_body(node);
        }
        let is_body = matches!(r#type, "BlockStatement" | "ClassBody")
            || self.child_type(node, "body") == "BlockStatement"
            || self.child_type(node, "consequent") == "BlockStatement";
        // A `{` can stand on a line of its own, so the statement around it counts
        let base = match parent_type {
            "IfStatement" | "WhileStatement" | "ForStatement" | "ForInStatement"
            | "ForOfStatement" | "DoWhileStatement" | "ClassDeclaration" | "TryStatement"
                if is_body =>
            {
                parent
            }
            "CatchClause" => self.tree.parent(parent)?,
            _ => node,
        };
        let indent = self.indent_of(self.node(base), false)?.good;
        let needed = indent + self.indent_size;
        if r#type == "IfStatement" && self.child_type(node, "consequent") != "BlockStatement" {
            self.check_target(self.node(self.child(node, "consequent")?), needed)?;
        } else if let Some(body) = self.child(node, "body") {
            self.check_target(self.node(body), needed)?;
        } else {
            self.check_list(node, "body", 0, needed)?;
        }
        if r#type == "BlockStatement" {
            self.check_last_line(node, indent)?;
        }
        Some(())
    }

    /// Checks the elements of an array or the properties of an object.
    fn check_elements(&self, node: EstreeId, indent: Option<LevelsOrFirst>) -> Option<()> {
        if self.is_single_line(node)? {
            return None;
        }
        let name =
            if self.tree.r#type(node) == "ArrayExpression" { "elements" } else { "properties" };
        let declarator = self.ancestor(node, "VariableDeclarator", &[]);
        let node_indent = if self.is_first_in_line(self.node(node)) {
            let indent = self.indent_of_opening(node, declarator)?;
            let actual = self.indent_of(self.node(node), false)?;
            #[expect(clippy::float_cmp, reason = "both are whole numbers, and NaN equals nothing")]
            if actual.good != indent || actual.bad != 0 {
                let span = self.tree.span(node);
                self.report(indent, &actual, span, span.start);
            }
            indent
        } else {
            self.indent_of(self.node(node), false)?.good
        };

        let of_declaration = self
            .is_in_var_on_top(node, declarator)
            .map_or(0.0, |declaration| self.indent_size * self.variable_levels(declaration));
        let elements_indent = match indent.unwrap_or(LevelsOrFirst::Levels(1)) {
            LevelsOrFirst::First(_) => {
                self.tree.nodes(node, name).next().map_or(0.0, |first| self.column_of(first))
            }
            LevelsOrFirst::Levels(levels) => node_indent + self.indent_size * f64::from(levels),
        };
        self.check_list(node, name, 0, elements_indent + of_declaration)?;

        // A closing bracket behind the last element has no line of its own
        if let Some(last) = self.tree.nodes(node, name).last()
            && self.last_line(last) == self.last_line(node)
        {
            return None;
        }
        self.check_last_line(node, node_indent + of_declaration)
    }

    /// Indentation for an array or object that opens on a line of its own.
    fn indent_of_opening(&self, node: EstreeId, declarator: Option<EstreeId>) -> Option<f64> {
        let parent = self.tree.parent(node)?;
        let parent_type = self.tree.r#type(parent);
        let mut indent = self.indent_of(self.node(parent), false)?.good;
        if declarator.is_some_and(|d| self.first_line(d) == self.first_line(node)) {
            return Some(indent);
        }
        match parent_type {
            "VariableDeclarator" => {
                // Only the first declarator gets the levels, the others have them already
                let declaration = self.tree.parent(parent)?;
                if declarator == self.tree.nodes(declaration, "declarations").next() {
                    indent += self.indent_size * self.variable_levels(declaration);
                }
            }
            "ObjectExpression" | "ArrayExpression" => {
                let (name, levels) = if parent_type == "ObjectExpression" {
                    ("properties", self.options.object_expression)
                } else {
                    ("elements", self.options.array_expression)
                };
                let first = self.tree.list(parent, name).next()?;
                let line = self.first_line(parent);
                // A first element that starts beside the bracket and spans lines sets the level
                let is_level_set = first.is_some_and(|first| {
                    self.first_line(first) == line && self.last_line(first) != line
                });
                if !is_level_set {
                    match levels.unwrap_or(LevelsOrFirst::Levels(1)) {
                        LevelsOrFirst::Levels(levels) => {
                            indent += self.indent_size * f64::from(levels);
                        }
                        LevelsOrFirst::First(_) => indent = self.column_of(first?),
                    }
                }
            }
            "CallExpression" | "NewExpression" => match self.options.call_expression.arguments {
                Some(LevelsOrFirst::Levels(levels)) => {
                    indent += self.indent_size * f64::from(levels);
                }
                Some(LevelsOrFirst::First(_)) => {
                    let mut arguments = self.tree.nodes(parent, "arguments");
                    if arguments.any(|argument| argument == node) {
                        let first = self.tree.nodes(parent, "arguments").next()?;
                        indent = self.column_of(first);
                    }
                }
                None => indent += self.indent_size,
            },
            "LogicalExpression" | "ArrowFunctionExpression" => indent += self.indent_size,
            _ => {}
        }
        Some(indent)
    }

    fn check_variable_declaration(&self, node: EstreeId) -> Option<()> {
        // Only the first declarator of each line counts
        let mut elements: Vec<EstreeId> = vec![];
        for declarator in self.tree.nodes(node, "declarations") {
            let previous = elements.last().copied().unwrap_or(node);
            if self.first_line(previous) != self.first_line(declarator) {
                elements.push(declarator);
            }
        }
        let last = *elements.last()?;
        let indent = self.indent_of(self.node(node), false)?.good;
        let elements_indent = indent + self.indent_size * self.variable_levels(node);
        for element in elements {
            self.check_target(self.node(element), elements_indent)?;
        }
        let last_token = self.source_code.last_token(self.tree.span(node))?;
        if self.line_of(last_token.end()) <= self.last_line(last) {
            return None;
        }
        let before = self.source_code.token_before(self.tree.span(last).start)?;
        // With leading commas, the `;` stands below them
        if before.kind() == Kind::Comma {
            self.check_last_line(node, self.indent_of(Self::token(before), false)?.good)
        } else {
            self.check_last_line(node, elements_indent - self.indent_size)
        }
    }

    fn check_member(&self, node: EstreeId) -> Option<()> {
        let levels = self.options.member_expression?;
        if self.is_single_line(node)? {
            return None;
        }
        // Chains in declarations and assignments have too many styles to check
        let functions = ["FunctionExpression", "ArrowFunctionExpression"];
        if self.ancestor(node, "VariableDeclarator", &functions).is_some()
            || self.ancestor(node, "AssignmentExpression", &functions[..1]).is_some()
        {
            return None;
        }
        let indent =
            self.indent_of(self.node(node), false)?.good + self.indent_size * f64::from(levels);
        let property = self.child(node, "property")?;
        self.check_target(self.node(property), indent)?;
        let dot = self.source_code.token_before(self.tree.span(property).start)?;
        if dot.kind() == Kind::Dot {
            self.check_target(Self::token(dot), indent)?;
        }
        Some(())
    }

    fn case_indent(&self, switch: EstreeId, switch_indent: f64) -> f64 {
        let line = self.first_line(switch);
        // An earlier `switch` on the same line decides, unless its amount is falsy
        if let Some(indent) = self.case_indents.borrow().get(&line)
            && *indent > 0.0
        {
            return *indent;
        }
        let indent = switch_indent + self.indent_size * f64::from(self.options.switch_case);
        self.case_indents.borrow_mut().insert(line, indent);
        indent
    }

    /// Whether the statement is `return ( ... )`.
    fn is_wrapped_in_parentheses(&self, node: EstreeId) -> bool {
        let Some(argument) = self.child(node, "argument") else { return false };
        let text = self.source_code.text_of(self.tree.span(node));
        // The original removes the first place with this text, even one inside `return`
        let text = text.replacen(self.source_code.text_of(self.tree.span(argument)), "", 1);
        text.strip_prefix("return")
            .map(|rest| rest.trim_start_matches(is_whitespace))
            .and_then(|rest| rest.strip_prefix('('))
            .is_some_and(|rest| rest.trim_start_matches(is_whitespace).starts_with(')'))
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<IndentLegacy>();
}
