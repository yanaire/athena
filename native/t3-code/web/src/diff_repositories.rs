//! Select only a Git checkout advertised by the current workspace. A saved
//! source is a hint, never the cwd of a read and never a file/Git-write target.
use crate::{rows, s};
use serde_json::{Value, json};

pub const PREFIX: &str = "t3/diff-repository/v1/";

pub fn key(auth: &Value, environment: &str, project: &str, thread: &str) -> Option<String> {
    let session = s(auth, "sessionId");
    (auth["authenticated"] == true
        && auth["sessionMethod"] == "browser-session-cookie"
        && [session, environment, project, thread]
            .iter()
            .all(|id| !id.trim().is_empty()))
    .then(|| format!("{PREFIX}{}", json!([session, environment, project, thread])))
}

#[derive(Debug, PartialEq)]
pub struct Repository {
    pub name: String,
    pub source: String,
    pub cwd: String,
}

/// None = failed/incomplete catalog; don't erase the hint on a transient error.
/// Some([]) = no other checkout is available. A regular worktree may legitimately
/// have a null taskFolder; it must not expose the project's original checkouts.
pub fn catalog(
    project: &str,
    root: &str,
    folders: &Value,
    task_reply: Option<&Value>,
) -> Option<Vec<Repository>> {
    let folders = folders["folders"].as_array()?;
    let task = match task_reply {
        None => None,
        Some(reply) => {
            let task = reply.get("taskFolder")?;
            if task.is_null() {
                return Some(vec![]);
            }
            if task["projectId"] != project || task["projectPath"] != root {
                return None;
            }
            task["repositories"].as_array()?;
            Some(task)
        }
    };
    let mut options: Vec<Repository> = Vec::new();
    for row in folders.iter().filter(|f| f["state"] == "git") {
        let source = s(row, "path");
        let cwd = if let Some(task) = task {
            let Some(item) = rows(task, "repositories")
                .iter()
                .find(|r| r["repositoryPath"] == source)
            else {
                continue;
            };
            s(item, "worktreePath")
        } else {
            source
        };
        if source.trim().is_empty()
            || cwd.trim().is_empty()
            || cwd == root
            || options.iter().any(|r| r.source == source || r.cwd == cwd)
        {
            continue;
        }
        let name = s(row, "name").trim();
        options.push(Repository {
            name: if name.is_empty() { source } else { name }.to_owned(),
            source: source.to_owned(),
            cwd: cwd.to_owned(),
        });
    }
    Some(options)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choices_are_scoped_to_one_authenticated_browser_session() {
        let auth = json!({"authenticated":true, "sessionMethod":"browser-session-cookie","sessionId":"id"});
        let k = key(&auth, "e", "p", "t").unwrap();
        for (e, p, t) in [
            ("other", "p", "t"),
            ("e", "other", "t"),
            ("e", "p", "other"),
        ] {
            assert_ne!(k, key(&auth, e, p, t).unwrap());
        }
        assert_ne!(key(&auth, "e:a", "b", "t"), key(&auth, "e", "a:b", "t"));
        assert!(key(&auth, "e", "p", "").is_none());
        for (field, value) in [
            ("authenticated", json!(false)),
            ("sessionMethod", json!("guest")),
            ("sessionId", json!("")),
        ] {
            let mut other = auth.clone();
            other[field] = value;
            assert!(key(&other, "e", "p", "t").is_none());
        }
    }

    #[test]
    fn current_catalog_excludes_missing_duplicate_and_non_git_folders() {
        let folders = json!({"folders":[
            {"name":"root","state":"git","path":"/p"},
            {"name":"api","state":"git","path":"/p/api"},
            {"name":"dup","state":"git","path":"/p/api"},
            {"name":"web","state":"missing","path":"/p/web"},
            {"name":"docs","state":"plain","path":"/p/docs"}
        ]});
        let choices = catalog("p", "/p", &folders, None).unwrap();
        assert_eq!(choices.len(), 1);
        assert_eq!(choices[0].cwd, "/p/api");
        assert_eq!(choices[0].name, "api");
        assert!(catalog("p", "/p", &json!({}), None).is_none());
        assert!(
            catalog("p", "/p", &json!({"folders":[]}), None)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn only_an_in_scope_task_mapping_can_substitute_a_checkout() {
        let folders = json!({"folders":[
            {"name":"api","state":"git","path":"/p/api"},
            {"name":"web","state":"git","path":"/p/web"}
        ]});
        let task = json!({"taskFolder":{"projectId":"p","projectPath":"/work",
            "repositories":[{"repositoryPath":"/p/web","worktreePath":"/work/web"},
            {"repositoryPath":"/p/removed","worktreePath":"/work/old"}]}});
        let choices = catalog("p", "/work", &folders, Some(&task)).unwrap();
        assert_eq!(choices.len(), 1);
        assert_eq!(choices[0].source, "/p/web");
        assert_eq!(choices[0].cwd, "/work/web");
        assert!(catalog("other", "/work", &folders, Some(&task)).is_none());
        assert!(catalog("p", "/other", &folders, Some(&task)).is_none());
        assert!(catalog("p", "/work", &folders, Some(&json!({}))).is_none());
        assert!(
            catalog("p", "/work", &folders, Some(&json!({"taskFolder":null})))
                .unwrap()
                .is_empty()
        );
    }
}
