use super::*;
use crate::worker::Turn;
use std::sync::{LazyLock, OnceLock};

struct Entry {
    tool: Value,
    validator: OnceLock<jsonschema::Validator>,
}
static CATALOG: LazyLock<BTreeMap<String, Entry>> = LazyLock::new(|| {
    let tools: Vec<Value> = serde_json::from_str(include_str!("../../contracts/tools.json"))
        .expect("generated MCP catalog");
    tools
        .into_iter()
        .map(|tool| {
            (
                s(&tool, "name").to_owned(),
                Entry {
                    tool,
                    validator: OnceLock::new(),
                },
            )
        })
        .collect()
});
pub(crate) fn known_tool(key: &str) -> bool {
    CATALOG.contains_key(key)
}
pub(super) fn tools(turn: &Turn) -> Vec<&'static Value> {
    CATALOG
        .iter()
        .filter_map(|(name, v)| actions::available(turn, name).then_some(&v.tool))
        .collect()
}
pub(super) fn lookup(turn: &Turn, name: &str) -> Option<&'static Value> {
    CATALOG
        .get(name)
        .filter(|_| actions::available(turn, name))
        .map(|e| &e.tool)
}
pub(super) fn valid(tool: &Value, input: &Value) -> bool {
    let Some(entry) = CATALOG.get(s(tool, "name")) else {
        return false;
    };
    let validate = entry.validator.get_or_init(|| {
        jsonschema::validator_for(&entry.tool["inputSchema"]).expect("checked tool schema")
    });
    input.is_object() && validate.is_valid(input)
}
pub(super) fn search(turn: &Turn, query: &str) -> Value {
    let tokens = query.to_ascii_lowercase();
    let mut found = Vec::new();
    for item in tools(turn) {
        let name = s(item, "name");
        if name == "tool_search" {
            continue;
        }
        let description = s(item, "description").to_lowercase();
        let score = tokens
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .filter(|v| !v.is_empty())
            .take(24)
            .map(|q| {
                if name == q {
                    100
                } else if name.contains(q) {
                    3
                } else {
                    i32::from(description.contains(q))
                }
            })
            .sum::<i32>();
        if score > 0 {
            found.push((score, item));
        }
    }
    found.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
    json!({"tools":found.into_iter().take(10).map(|(_,item)|item).collect::<Vec<_>>()})
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn generated_tool_inputs_compile() {
        assert_eq!(CATALOG.len(), 99);
        for entry in CATALOG.values() {
            jsonschema::validator_for(&entry.tool["inputSchema"])
                .unwrap_or_else(|e| panic!("{}: {e}", entry.tool["name"]));
        }
    }
}
