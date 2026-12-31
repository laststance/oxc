//! Describes what `utils/code_path.rs` tells a rule about a program.

use std::fmt::Write as _;

use rustc_hash::FxHashMap;
use serde_json::Value;

use oxc_allocator::Allocator;
use oxc_ast::{
    AstKind,
    ast::{FunctionType, Program, PropertyDefinitionType},
};
use oxc_parser::Source;
use oxc_semantic::SemanticBuilder;
use oxc_span::{GetSpan, SourceType};

use crate::eslint_parity::utils::code_path::{
    CodePathRule, CurrentPath, Dialect, FinishedPath, SegmentId, SegmentWalk, Segments,
    analyze_code_paths_like,
};

/// @param `input` - `{"code", "type": "script" | "module" | "ts", "dialect": "eslint" | "react"}`.
pub(super) fn describe(input: &Value) -> String {
    let code = input["code"].as_str().expect("the input has code");
    let source_type = match input["type"].as_str() {
        Some("ts") => SourceType::ts().with_module(true),
        Some("script") => SourceType::script(),
        _ => SourceType::mjs(),
    };
    let allocator = Allocator::default();
    let parsed = Source::from_str(code, source_type, &allocator).parse();
    if parsed.diagnostics.iter().next().is_some() {
        return "parse error".to_string();
    }
    let program: &Program = allocator.alloc(parsed.program);
    // Gives every node its id
    SemanticBuilder::new().build(program);
    let is_react = input["dialect"].as_str() == Some("react");
    let dialect = if is_react { Dialect::ReactHooks } else { Dialect::Eslint };
    let mut recorder = Recorder { is_react, ..Recorder::default() };
    analyze_code_paths_like(dialect, program, &mut recorder);
    recorder.log
}

#[derive(Default)]
struct Recorder {
    /// Segments are numbered in the order in which the log names them.
    names: FxHashMap<SegmentId, usize>,
    /// The segments of each open code path that have started and not ended.
    current: Vec<Vec<SegmentId>>,
    /// The copy of `eslint-plugin-react-hooks` tells rules nothing when it leaves a node.
    is_react: bool,
    log: String,
}

impl Recorder {
    /// What a walk visits. It leaves out what only every third segment leads to, so that skipping
    /// shows too.
    fn walked(&mut self, walk: &SegmentWalk) -> String {
        let mut visited = vec![];
        walk.visit(|step| {
            let name = self.name(step.segment);
            visited.push(format!("{name}<{}", self.list(&step.prev)));
            self.names[&step.segment] % 3 == 2
        });
        visited.join(" ")
    }

    fn name(&mut self, segment: SegmentId) -> String {
        let next = self.names.len();
        format!("s{}", *self.names.entry(segment).or_insert(next))
    }

    fn list(&mut self, segments: &[SegmentId]) -> String {
        segments.iter().map(|segment| self.name(*segment)).collect::<Vec<_>>().join(",")
    }

    fn probe(&mut self, mark: char, node: AstKind, path: &CurrentPath<'_>) {
        let Some(name) = estree_type(node) else { return };
        // An unreachable segment has no start, so only its number is known
        let started = self.current.last().cloned().unwrap_or_default();
        let mut reachable: Vec<String> = path
            .current_segments
            .iter()
            .filter(|segment| started.contains(segment))
            .map(|segment| self.name(*segment))
            .collect();
        reachable.sort();
        let dead = path.current_segments.len() - reachable.len();
        let _ = write!(self.log, "{mark}{name}@{} {}", node.span().start, reachable.join(","));
        if !self.is_react {
            let _ = write!(self.log, " dead {dead} {}", path.is_reachable());
        }
        self.log.push('\n');
    }
}

impl<'a> CodePathRule<'a> for Recorder {
    // The rules of Hooks never ask about loops
    fn follows_loops(&self) -> bool {
        !self.is_react
    }

    // The walk ahead is only for ESLint's analysis, whatever a rule asks
    fn reads_links(&self) -> bool {
        true
    }

    fn on_code_path_start(&mut self, node: AstKind<'a>) {
        self.current.push(Vec::new());
        let name = estree_type(node).unwrap_or("?");
        // ESLint's `Program` starts at its first token, Oxc's at the start of the file
        let start = if matches!(node, AstKind::Program(_)) { 0 } else { node.span().start };
        let _ = writeln!(self.log, "path {name}@{start}");
    }

    fn on_code_path_finish(&mut self, _node: AstKind<'a>, path: &FinishedPath<'_>) {
        let initial = self.name(path.initial_segment);
        let segments = path.segments;
        let mark = |recorder: &mut Self, list: &[SegmentId]| {
            list.iter()
                .map(|segment| {
                    let dead = if segments.is_reachable(*segment) { "" } else { "!" };
                    format!("{}{dead}", recorder.name(*segment))
                })
                .collect::<Vec<_>>()
                .join(",")
        };
        let returned = mark(self, path.ends.returned());
        let thrown = mark(self, path.ends.thrown());
        let all = mark(self, path.ends.all());
        let _ =
            writeln!(self.log, "initial {initial} returned {returned} thrown {thrown} final {all}");
        // Every segment that code reaches from the first one, breadth first
        let mut queue = vec![path.initial_segment];
        let mut index = 0;
        while let Some(&segment) = queue.get(index) {
            index += 1;
            let name = self.name(segment);
            let next = self.list(segments.next(segment));
            let prev = self.list(segments.prev(segment));
            let all_prev = self.list(segments.all_prev(segment));
            let _ = writeln!(self.log, " {name} next {next} prev {prev} all {all_prev}");
            for following in segments.next(segment) {
                if !queue.contains(following) {
                    queue.push(*following);
                }
            }
        }
        if !self.is_react {
            let visited = self.walked(&path.walk());
            let _ = writeln!(self.log, "walk {visited}");
        }
    }

    fn on_code_path_end(&mut self) {
        self.current.pop();
        self.log.push_str("end\n");
    }

    fn on_segment_start(&mut self, segment: SegmentId, segments: &Segments) {
        if let Some(current) = self.current.last_mut() {
            current.push(segment);
        }
        let name = self.name(segment);
        let prev = self.list(segments.prev(segment));
        let _ = writeln!(self.log, "+{name} after {prev}");
    }

    fn on_segment_end(&mut self, segment: SegmentId) {
        if let Some(current) = self.current.last_mut() {
            current.retain(|other| *other != segment);
        }
        let name = self.name(segment);
        let _ = writeln!(self.log, "-{name}");
    }

    fn on_segment_loop(&mut self, walk: &SegmentWalk) {
        let visited = self.walked(walk);
        let _ = writeln!(self.log, "loop {visited}");
    }

    fn enter_node(&mut self, node: AstKind<'a>, path: &CurrentPath<'_>) {
        self.probe('>', node, path);
    }

    fn leave_node(&mut self, node: AstKind<'a>, path: &CurrentPath<'_>) {
        if !self.is_react {
            self.probe('<', node, path);
        }
    }
}

/// The ESTree type of the nodes that both trees have at the same place. Others are not logged.
fn estree_type(node: AstKind) -> Option<&'static str> {
    Some(match node {
        AstKind::Program(_) => "Program",
        AstKind::Function(function) => match function.r#type {
            FunctionType::FunctionDeclaration => "FunctionDeclaration",
            FunctionType::FunctionExpression => "FunctionExpression",
            _ => return None,
        },
        AstKind::ArrowFunctionExpression(_) => "ArrowFunctionExpression",
        AstKind::StaticBlock(_) => "StaticBlock",
        AstKind::PropertyDefinition(property)
            if property.r#type == PropertyDefinitionType::PropertyDefinition =>
        {
            "PropertyDefinition"
        }
        AstKind::BlockStatement(_) => "BlockStatement",
        AstKind::ExpressionStatement(_) | AstKind::Directive(_) => "ExpressionStatement",
        AstKind::IfStatement(_) => "IfStatement",
        AstKind::ReturnStatement(_) => "ReturnStatement",
        AstKind::ThrowStatement(_) => "ThrowStatement",
        AstKind::BreakStatement(_) => "BreakStatement",
        AstKind::ContinueStatement(_) => "ContinueStatement",
        AstKind::SwitchStatement(_) => "SwitchStatement",
        AstKind::SwitchCase(_) => "SwitchCase",
        AstKind::TryStatement(_) => "TryStatement",
        AstKind::CatchClause(_) => "CatchClause",
        AstKind::WhileStatement(_) => "WhileStatement",
        AstKind::DoWhileStatement(_) => "DoWhileStatement",
        AstKind::ForStatement(_) => "ForStatement",
        AstKind::ForInStatement(_) => "ForInStatement",
        AstKind::ForOfStatement(_) => "ForOfStatement",
        AstKind::LabeledStatement(_) => "LabeledStatement",
        AstKind::VariableDeclaration(_) => "VariableDeclaration",
        AstKind::VariableDeclarator(_) => "VariableDeclarator",
        AstKind::CallExpression(_) => "CallExpression",
        AstKind::NewExpression(_) => "NewExpression",
        AstKind::ConditionalExpression(_) => "ConditionalExpression",
        AstKind::LogicalExpression(_) => "LogicalExpression",
        AstKind::AssignmentExpression(_) => "AssignmentExpression",
        AstKind::AwaitExpression(_) => "AwaitExpression",
        AstKind::YieldExpression(_) => "YieldExpression",
        AstKind::UpdateExpression(_) => "UpdateExpression",
        AstKind::UnaryExpression(_) => "UnaryExpression",
        AstKind::BinaryExpression(_) => "BinaryExpression",
        AstKind::ArrayExpression(_) => "ArrayExpression",
        AstKind::ObjectExpression(_) => "ObjectExpression",
        AstKind::SequenceExpression(_) => "SequenceExpression",
        AstKind::ImportExpression(_) => "ImportExpression",
        AstKind::StaticMemberExpression(_)
        | AstKind::ComputedMemberExpression(_)
        | AstKind::PrivateFieldExpression(_) => "MemberExpression",
        AstKind::StringLiteral(_)
        | AstKind::NumericLiteral(_)
        | AstKind::BooleanLiteral(_)
        | AstKind::NullLiteral(_)
        | AstKind::BigIntLiteral(_)
        | AstKind::RegExpLiteral(_) => "Literal",
        _ => return None,
    })
}
