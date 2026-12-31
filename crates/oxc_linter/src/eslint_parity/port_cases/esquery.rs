//! Describes which nodes `utils/esquery.rs` matches with selectors.

use std::fmt::Write as _;

use serde_json::Value;

use super::with_context;
use crate::eslint_parity::utils::{
    esquery::{EsTree, Selector},
    estree_nodes::is_module,
};

/// @param `input` - `{"code", "type", "selectors": [selector]}`.
pub(super) fn describe(input: &Value) -> String {
    let code = input["code"].as_str().expect("the input has code");
    let kind = input["type"].as_str().unwrap_or("module");
    let sources = input["selectors"].as_array().expect("the input has selectors");
    // ESLint keeps one listener per selector, the last one
    let mut selectors: Vec<(usize, Selector)> = Vec::new();
    for (index, source) in sources.iter().enumerate() {
        let source = source.as_str().expect("a selector is text");
        match Selector::parse(source) {
            Ok(selector) => {
                selectors.retain(|(_, other)| other.source != source);
                selectors.push((index, selector));
            }
            Err(_) => return format!("syntax error in {index}"),
        }
    }
    selectors.sort_by(|(_, a), (_, b)| a.compare(b));
    let found = with_context(code, kind, &Value::Null, |ctx| {
        let program = ctx.nodes().program();
        let json = ctx.estree_json();
        let tree = EsTree::new(json, program, is_module(ctx));
        let text = ctx.source_text();
        // ESLint counts from behind a byte order mark
        let mark = usize::from(text.starts_with('\u{feff}'));
        let units =
            |offset: u32| text[..offset as usize].encode_utf16().count().saturating_sub(mark);
        let mut log = String::new();
        tree.traverse(&mut |node, is_exit| {
            for (index, selector) in &selectors {
                if selector.is_exit == is_exit && selector.matches(node, &tree) {
                    let found = &tree.nodes[node];
                    let at = if found.kind == "Program" {
                        String::new()
                    } else {
                        format!("{}-{}", units(found.span.start), units(found.span.end))
                    };
                    let _ = writeln!(log, "{index} {}@{at}", found.kind);
                }
            }
        });
        // The original throws as soon as it meets an unknown class
        match tree.unknown_class.get() {
            Some((_, name)) => format!("unknown class {name}"),
            None => log,
        }
    });
    found.unwrap_or_else(|| "parse error".to_string())
}
