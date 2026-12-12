//! Share the fork's wire documents with the native code. This module only
//! accepts operation names from Rust call sites. Variables travel separately.
use super::client::Api;
use super::routing::{first, identifier};
use super::*;
use std::{collections::HashSet, sync::LazyLock};
macro_rules! github {
    ($name:literal) => {
        include_str!(concat!("../../contracts/graphql/", $name, ".graphql"))
    };
}
const SOURCES: &[&str] = &[
    github!("issues"),
    github!("pullRequestBatches"),
    github!("pullRequestListings"),
    github!("pullRequestMutations"),
    github!("pullRequestReads"),
    github!("pullRequestReviews"),
    github!("stackActions"),
    github!("sourceControlProvider"),
    include_str!("../../contracts/graphql/LinearApi.graphql"),
];

static TABLE: LazyLock<HashMap<&'static str, String>> = LazyLock::new(|| {
    let mut table = HashMap::<&str, String>::new();
    for source in SOURCES {
        let mut definition = None;
        for line in source.lines() {
            if line.trim_start().starts_with('#') || line.trim().is_empty() {
                continue;
            }
            if ["query ", "mutation ", "fragment "]
                .into_iter()
                .any(|v| line.starts_with(v))
            {
                let name = line
                    .split_whitespace()
                    .nth(1)
                    .unwrap()
                    .split('(')
                    .next()
                    .unwrap();
                definition = Some(name);
            }
            if let Some(name) = definition {
                let def = table.entry(name).or_default();
                def.push_str(line);
                def.push('\n');
            }
        }
    }
    table
});
pub(super) fn operation(name: &str) -> Result<String> {
    let mut query = String::new();
    let mut queue = vec![name];
    let mut used = HashSet::new();
    while let Some(next) = queue.pop() {
        if !used.insert(next) {
            continue;
        }
        let def = TABLE
            .get(next)
            .with_context(|| format!("Unknown GraphQL document {next}"))?;
        query.push_str(def);
        for rest in def.split("...").skip(1) {
            let part = rest
                .trim_start()
                .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                .next()
                .unwrap();
            if !matches!(part, "on" | "") {
                queue.push(part);
            }
        }
    }
    Ok(query)
}

impl Api {
    pub(super) fn document(&self, name: &str, mut vars: Value) -> Result<Value> {
        let query = operation(name)?;
        if query.contains("$owner:") && query.contains("$name:") {
            let (owner, repo) = self
                .remote
                .repo
                .split_once('/')
                .context("Expected owner and repository")?;
            vars["owner"] = json!(owner);
            vars["name"] = json!(repo);
        }
        self.graphql(&query, vars)
    }
}

pub(super) fn nodes(v: &Value) -> &[Value] {
    list(v, "nodes")
}
pub(super) fn more(v: &Value) -> Value {
    if flag(&v["pageInfo"], "hasNextPage") {
        v["pageInfo"]["endCursor"].clone()
    } else {
        Value::Null
    }
}
pub(super) fn earlier(v: &Value) -> Value {
    if flag(&v["pageInfo"], "hasPreviousPage") {
        v["pageInfo"]["startCursor"].clone()
    } else {
        Value::Null
    }
}
pub(super) fn reactions(v: &Value) -> Value {
    Value::Array(list(v,"reactionGroups").iter().filter_map(|group|{
        let n=group["reactors"]["totalCount"].as_u64()?;
        if n==0{return None;}
        let content=s(group,"content").replace('_',"-").to_lowercase();
        let actors=nodes(&group["reactors"]).iter().filter_map(|v|first(v,&["login"])).collect::<Vec<_>>();
        Some(json!({"content":content,"count":n,"actors":actors,"viewerHasReacted":flag(group,"viewerHasReacted")}))
    }).collect())
}
pub(super) fn ref_id(v: &Value) -> Result<String> {
    first(v, &["node_id"])
        .map(str::to_owned)
        .or_else(|| identifier(&v["id"]))
        .context("Missing object ID")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn resolves_fork_graphql_documents() {
        assert!(TABLE.len() > 70);
        for (key, text) in TABLE.iter() {
            let result = operation(key).unwrap();
            assert!(result.starts_with(text));
            assert_eq!(
                result.matches('{').count(),
                result.matches('}').count(),
                "{key}"
            );
        }
        let d = operation("IssueDetail").unwrap();
        assert!(d.contains("fragment IssueRow"));
        assert_eq!(d.matches("fragment Reactions ").count(), 1);
        assert!(!d.contains("query IssueSearch"));
    }
}
