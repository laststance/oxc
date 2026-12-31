//! Describes what `utils/reference_tracker.rs` finds in a program.

use std::fmt::Write as _;

use serde_json::Value;

use oxc_ast::AstKind;
use oxc_span::GetSpan;

use super::with_context;
use crate::eslint_parity::utils::reference_tracker::{TraceMap, global_references};

/// A trace map of the input lives as long as the process, as the ones of rules do.
///
/// @param `entries` - `[[name, {"read", "call", "construct", "properties": entries}], ...]`.
fn trace_maps(entries: &Value) -> &'static [(&'static str, TraceMap)] {
    let maps = entries.as_array().into_iter().flatten().map(|entry| {
        let name: &'static str = entry[0].as_str().expect("an entry has a name").to_string().leak();
        let map = TraceMap {
            is_read: entry[1]["read"] == true,
            is_called: entry[1]["call"] == true,
            is_constructed: entry[1]["construct"] == true,
            properties: trace_maps(&entry[1]["properties"]),
        };
        (name, map)
    });
    maps.collect::<Vec<_>>().leak()
}

/// The ESTree type of a node that the tracker can give.
fn estree_type(node: AstKind) -> &'static str {
    match node {
        AstKind::CallExpression(_) => "CallExpression",
        AstKind::NewExpression(_) => "NewExpression",
        AstKind::IdentifierReference(_) => "Identifier",
        AstKind::StaticMemberExpression(_)
        | AstKind::ComputedMemberExpression(_)
        | AstKind::PrivateFieldExpression(_)
        | AstKind::TSQualifiedName(_) => "MemberExpression",
        AstKind::BindingProperty(_)
        | AstKind::AssignmentTargetPropertyIdentifier(_)
        | AstKind::AssignmentTargetPropertyProperty(_) => "Property",
        _ => "?",
    }
}

/// @param `input` - `{"code", "type": "script" | "module" | "ts", "map": entries}`.
pub(super) fn describe(input: &Value) -> String {
    let code = input["code"].as_str().expect("the input has code");
    let map = trace_maps(&input["map"]);
    let kind = input["type"].as_str().unwrap_or("module");
    let found = with_context(code, kind, &Value::Null, |ctx| {
        let mut log = String::new();
        for reference in global_references(ctx, map) {
            let node = ctx.nodes().get_node(reference.node);
            let start = ctx.source_text()[..node.span().start as usize].encode_utf16().count();
            let _ =
                writeln!(log, "{}@{start} {}", estree_type(node.kind()), reference.path.join("."));
        }
        log
    });
    found.unwrap_or_else(|| "parse error".to_string())
}
