//! Copy into crates/graph (owner: mig-a-pura).
//! Reproduction:
//!   cargo run -q -p liucast-app -- graph validate qa/logs/cli/overflow-x.lcg
//!   cargo test --manifest-path qa/Cargo.toml --test graph_edges -- --nocapture
//! Expected: from_json / graph validate reject x=1e20.
//! Actual: grafo OK; first node x clamped to 492.

use liucast_encoding::{parse_json, to_json, JsonValue};
use liucast_graph::Graph;

#[test]
fn from_json_rejects_out_of_range_node_coordinates() {
    let mut root = parse_json(&Graph::preset_local_mkv_1min().to_json().unwrap()).unwrap();
    if let JsonValue::Object(fields) = &mut root {
        if let Some((_, JsonValue::Array(nodes))) = fields.iter_mut().find(|(key, _)| key == "nodes")
        {
            if let JsonValue::Object(node) = &mut nodes[0] {
                for (key, value) in node.iter_mut() {
                    if key == "x" {
                        *value = JsonValue::Number(1e20);
                    }
                }
            }
        }
    }
    let text = to_json(&root).unwrap();
    let loaded = Graph::from_json(&text);
    assert!(
        loaded.is_err(),
        "out-of-range coordinates must be rejected, loaded x={:?}",
        loaded
            .ok()
            .and_then(|graph| graph.nodes.first().map(|node| node.x))
    );
}
