//! Repository matching for linked projects. Keep credentials out of project
//! metadata, including credentials embedded in a configured fetch URL.
use super::*;
use crate::forge::remote_provider;

fn parse(value: &str) -> Option<(String, String, String, String)> {
    if value.len() > 4096 || value.contains(char::is_control) {
        return None;
    }
    let (host, path, clean) = if let Ok(mut url) = url::Url::parse(value) {
        if !matches!(url.scheme(), "git" | "ssh" | "https" | "http") {
            return None;
        }
        let mut host = url.host_str()?.to_lowercase();
        if matches!(url.scheme(), "https" | "http")
            && let Some(port) = url.port()
        {
            host.push_str(&format!(":{port}"));
        }
        let path = url.path().to_string();
        url.set_password(None).ok()?;
        if url.username() != "git" || url.scheme() != "ssh" {
            url.set_username("").ok()?;
        }
        url.set_fragment(None);
        url.set_query(None);
        (host, path, url.to_string())
    } else {
        let raw = value.strip_prefix("git@").unwrap_or(value);
        let (host, path) = raw.split_once(':')?;
        if !host.contains('.') || host.contains(['@', '/']) || path.contains(['#', '?']) {
            return None;
        }
        (host.to_lowercase(), path.to_owned(), value.to_owned())
    };
    let path = path.trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    if !path.contains('/')
        || path
            .split('/')
            .any(|p| p.is_empty() || p == ".." || p == ".")
    {
        return None;
    }
    Some((
        format!("{host}/{}", path.to_lowercase()),
        path.to_string(),
        host,
        clean,
    ))
}

pub(crate) fn resolve(root: &Path) -> Option<Value> {
    let repo = Repo::new(root);
    let path = repo.root()?;
    let raw = repo
        .run(&[
            "config",
            "--local",
            "--get-regexp",
            r"^remote\..*\.(url|gh-resolved)$",
        ])
        .ok()?;
    let mut urls = BTreeMap::new();
    let mut marks = vec![];
    for line in raw.lines() {
        let Some((name, value)) = line.split_once(' ') else {
            continue;
        };
        let Some((key, kind)) = name
            .strip_prefix("remote.")
            .and_then(|k| k.rsplit_once('.'))
        else {
            continue;
        };
        if key.is_empty() || key.contains(char::is_control) {
            continue;
        }
        if kind == "url"
            && let Some(parsed) = parse(value)
        {
            urls.entry(key).or_insert(parsed);
        }
        if kind == "gh-resolved" {
            marks.push((key, value));
        }
    }
    let selected = if let [(key, mark)] = marks.as_slice() {
        if *mark == "base" {
            urls.get_key_value(*key)
        } else {
            urls.get(*key).and_then(|v| {
                urls.iter()
                    .find(|(_, m)| v.2 == m.2 && m.1.eq_ignore_ascii_case(mark))
            })
        }
    } else {
        None
    };
    let (name, (canonical, display, host, url)) = selected
        .or_else(|| urls.get_key_value("upstream"))
        .or_else(|| urls.get_key_value("origin"))
        .or_else(|| urls.first_key_value())?;
    let mut v = json!({"canonicalKey":canonical,"rootPath":path,"displayName":display,
        "locator":{"source":"git-remote","remoteName":name,"remoteUrl":url},
        "owner":display.split('/').next()?,"name":display.split('/').next_back()?});
    if let Some(provider) = remote_provider(host) {
        v["provider"] = json!(provider);
        v["webUrl"] = json!(format!("https://{host}/{display}"));
    }
    if let Some(origin) = urls.get("origin")
        && origin.0 != *canonical
    {
        v["origin"] = json!({"canonicalKey":origin.0,"displayName":origin.1,"remoteUrl":origin.3});
    }
    Some(v)
}

impl crate::Host {
    pub(crate) fn identify_project(&self, project: &mut Value) {
        if let Ok(root) = self.project_root(project) {
            project["repositoryIdentity"] = json!(resolve(&root));
        }
    }
    pub(crate) fn refresh_identities(&self) -> Result<()> {
        let projects = self.database.shell(false)?;
        for row in projects["projects"].as_array().context("No projects")? {
            let Ok(root) = self.project_root(row) else {
                continue;
            };
            let identity = json!(resolve(&root));
            if row["repositoryIdentity"] == identity {
                continue;
            }
            let id = required(row, "id")?;
            self.database.transaction(|db, _| {
                let mut stored = crate::db::project(db, id)?;
                if row["workspaceRoot"] == stored["workspaceRoot"] {
                    stored["repositoryIdentity"] = identity;
                    db.execute(
                        "UPDATE projects SET data=? WHERE id=?",
                        (stored.to_string(), id),
                    )?;
                }
                Ok(())
            })?;
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn identity_normalizes_protocols_and_removes_secrets() {
        let ssh = parse("git@github.com:Owner/Repo.git").unwrap();
        let https = parse("https://test:private@github.com/owner/repo.git?secret=bad").unwrap();
        assert_eq!(ssh.0, https.0);
        assert_eq!(https.3, "https://github.com/owner/repo.git");
        assert_eq!(
            parse("http://github.com:9999/owner/repo.git").unwrap().0,
            "github.com:9999/owner/repo"
        );
        assert!(parse("/Users/test/folder").is_none());
    }
}
