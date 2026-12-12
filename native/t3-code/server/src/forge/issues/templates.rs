use super::*;
use crate::forge::documents::nodes;

pub(super) fn load(api: &Api) -> Result<Value> {
    if api.remote.provider != "github" {
        return Ok(json!({"templates":[],"blankIssuesEnabled":true}));
    }
    let result = api.document("IssueTemplates", json!({}))?;
    Ok(convert(&result["repository"]))
}
fn names(value: &Value) -> Vec<String> {
    let values = if let Some(v) = value.as_str() {
        v.split(',').collect::<Vec<_>>()
    } else {
        arr(value).iter().filter_map(Value::as_str).collect()
    };
    values
        .into_iter()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_owned)
        .collect()
}
fn field(v: &Value) -> String {
    let a = &v["attributes"];
    if v["type"] == "markdown" {
        return s(a, "value").to_owned();
    }
    let mut sections = vec![format!(
        "### {}",
        first(a, &["label"])
            .or_else(|| first(v, &["id", "type"]))
            .unwrap_or("Details")
    )];
    if let Some(text) = first(a, &["description"]) {
        sections.push(text.to_owned());
    }
    if flag(&v["validations"], "required") {
        sections.push("Required.".into());
    }
    if let Some(text) = first(a, &["placeholder"]) {
        sections.push(format!("Example:\n> {}", text.trim().replace('\n', "\n> ")));
    }
    if let Some(text) = first(a, &["render"]) {
        sections.push(format!("Format: {text}"));
    }
    if let Some(text) = first(&v["validations"], &["accept"]) {
        sections.push(format!("Accepted files: {text}"));
    }
    let options = list(a, "options")
        .iter()
        .enumerate()
        .filter_map(|(i, o)| {
            let text = o.as_str().or_else(|| first(o, &["label"]))?;
            let selected = a["default"] == i || list(a, "default").contains(&json!(i));
            Some(format!(
                "- [{}] {text}{}",
                if selected { "x" } else { " " },
                if flag(o, "required") {
                    " (required)"
                } else {
                    ""
                }
            ))
        })
        .collect::<Vec<_>>();
    if !options.is_empty() {
        sections.push(options.join("\n"));
    }
    if let Some(text) = first(a, &["value"]) {
        sections.push(text.into());
    }
    sections.join("\n\n")
}
fn convert(repo: &Value) -> Value {
    let mut templates = std::collections::BTreeMap::new();
    let mut blank = true;
    let mut links = vec![];
    for t in list(repo, "issueTemplates") {
        let Some(name) = first(t, &["name"]) else {
            continue;
        };
        let key = first(t, &["filename"]).unwrap_or(name);
        templates.insert(key.to_owned(),json!({"key":key,"name":name,"about":s(t,"about"),"title":s(t,"title"),"body":s(t,"body"),
            "labels":nodes(&t["labels"]).iter().filter_map(|l|first(l,&["name"])).collect::<Vec<_>>(),
            "assignees":nodes(&t["assignees"]).iter().filter_map(|u|first(u,&["login"])).collect::<Vec<_>>()}));
    }
    for entry in list(&repo["templateDirectory"], "entries") {
        let key = s(entry, "name");
        if !key.ends_with(".yml") && !key.ends_with(".yaml") {
            continue;
        }
        let blob = &entry["object"];
        let text = s(blob, "text");
        if flag(blob, "isTruncated") || text.len() > 256 * 1024 {
            continue;
        }
        let Ok(form) = serde_yaml_ng::from_str::<Value>(text) else {
            continue;
        };
        if matches!(key, "config.yml" | "config.yaml") {
            blank = form["blank_issues_enabled"].as_bool().unwrap_or(true);
            for link in list(&form, "contact_links") {
                if first(link, &["name"]).is_some() && s(link, "url").starts_with("https://") {
                    links.push(
                        json!({"name":link["name"],"url":link["url"],"about":s(link,"about")}),
                    );
                }
            }
        } else if let Some(name) = first(&form, &["name"]) {
            let body = list(&form, "body")
                .iter()
                .map(field)
                .collect::<Vec<_>>()
                .join("\n\n");
            templates.insert(key.to_owned(),json!({"key":key,"name":name,"about":s(&form,"description"),"title":s(&form,"title"),
                "body":body,"labels":names(&form["labels"]),"assignees":names(&form["assignees"])}));
        }
    }
    json!({"templates":templates.into_values().collect::<Vec<_>>(),"blankIssuesEnabled":blank,"externalTemplates":links})
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn form_conversion() {
        let v = convert(&json!({"templateDirectory":{"entries":[
            {"name":"bug.yml","object":{"text":"name: Bug\nlabels: bug, triage\nbody:\n  - type: textarea\n    attributes:\n      label: Steps\n    validations:\n      required: true"}},
            {"name":"config.yml","object":{"text":"blank_issues_enabled: false\ncontact_links: [{name: Help, url: 'https://example.org', about: Ask}]"}}]}}));
        assert_eq!(v["blankIssuesEnabled"], false);
        assert_eq!(v["templates"][0]["labels"], json!(["bug", "triage"]));
        assert!(s(&v["templates"][0], "body").contains("### Steps"));
        assert_eq!(list(&v, "externalTemplates").len(), 1);
    }
}
