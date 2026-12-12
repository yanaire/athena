use super::client::{self, Api, Remote, escape};
use super::*;

pub fn clone_url(remote: &Remote, input: &Value) -> String {
    if input["protocol"] == "ssh" {
        format!("git@{}:{}.git", remote.host, remote.repo)
    } else {
        format!("https://{}/{}.git", remote.host, remote.repo)
    }
}

fn option(value: Option<&str>) -> Value {
    match value.filter(|s| !s.is_empty()) {
        Some(text) => json!({"_tag":"Some","value":text}),
        None => json!({"_tag":"None"}),
    }
}
fn discover(kind: &str, label: &str, executable: &str) -> Value {
    let path = config::executable(executable);
    let version = path
        .as_ref()
        .and_then(|p| {
            process::output(Command::new(p).arg("--version"), &[], &[0], 4, 16384, label).ok()
        })
        .and_then(|bytes| {
            String::from_utf8(bytes)
                .ok()?
                .lines()
                .next()
                .map(|line| line.trim().chars().take(200).collect::<String>())
        });
    let mut item = json!({"kind":kind,"label":label,"status":if path.is_some(){"available"}else{"missing"},
        "installHint":format!("Install {label} ({executable}) to use this provider."),"version":option(version.as_deref()),"detail":option(None)});
    if let Some(path) = path {
        item["executable"] = json!(path);
    }
    item
}

fn fields(api: &Api, value: &Value) -> Value {
    let mut info = api.remote.info();
    for key in ["full_name", "path_with_namespace"] {
        if let Some(name) = value[key].as_str() {
            info["nameWithOwner"] = json!(name);
        }
    }
    for key in ["html_url", "web_url"] {
        if let Some(url) = value[key].as_str().filter(|v| v.starts_with("https://")) {
            info["url"] = json!(url);
        }
    }
    for key in ["ssh_url", "ssh_url_to_repo"] {
        if let Some(url) = value[key].as_str() {
            info["sshUrl"] = json!(url);
        }
    }
    info
}

impl Host {
    pub(super) fn discover_source_control(&self) -> Result<Value> {
        let mut git = discover("git", "Git", "git");
        git["implemented"] = json!(true);
        let mut jj = discover("jj", "Jujutsu", "jj");
        jj["implemented"] = json!(false);
        let mut providers = vec![];
        for (kind, label, exe) in [
            ("github", "GitHub", "gh"),
            ("gitlab", "GitLab", "glab"),
            ("forgejo", "Forgejo", "fj"),
            ("bitbucket", "Bitbucket", "bb"),
            ("azure-devops", "Azure DevOps", "az"),
            ("cursor-origin", "Cursor Origin", "agent"),
            ("gitcafe", "GitCafe", "cafe"),
            ("tanstack-source", "TanStack Source", "src"),
        ] {
            let mut info = discover(kind, label, exe);
            let host = client::default_host(kind)?;
            let auth = self
                .database
                .record("forge-accounts", host)?
                .unwrap_or_default();
            let user = auth["account"].as_str();
            let accounts = user
                .map(|account| {
                    vec![json!({"host":host,"account":account,"active":true,"authenticated":true})]
                })
                .unwrap_or_default();
            info["auth"] = json!({"account":option(user),"host":option(Some(host)),"detail":option(None),"accounts":accounts,
                "status":if user.is_some(){"authenticated"}else if info["status"]=="available"{"unknown"}else{"unauthenticated"}});
            info["appSignIn"] = json!(kind == "github" && login::client_id().is_some());
            if user.is_some() {
                info["status"] = json!("available");
            }
            providers.push(info);
        }
        Ok(json!({"sourceControlProviders":providers,"versionControlSystems":[git,jj]}))
    }

    pub(super) fn repository_action(&self, method: &str, input: &Value) -> Result<Value> {
        let provider = required(input, "provider")?;
        let repo = required(input, "repository")?;
        let cwd = if input["cwd"].is_string() {
            self.roots.cwd(input)?
        } else {
            self.roots.project.clone()
        };
        let remote = Remote::standard(provider, repo, input["host"].as_str())?;
        let api = Api::new(self, &cwd, remote)?;
        match method {
            "sourceControl.appAccess" => {
                let status = if api.token.is_none() {
                    "signed-out"
                } else if api.repo("").is_ok() {
                    "covered"
                } else {
                    "not-covered"
                };
                Ok(json!({"status":status}))
            }
            "sourceControl.lookupRepository" => Ok(fields(&api, &api.repo("")?)),
            "sourceControl.star" | "sourceControl.starred" => {
                let write = method == "sourceControl.star";
                let starred = match provider {
                    "github" if !write => {
                        let (owner, name) = repo.split_once('/').context("Missing owner")?;
                        let data=api.graphql("query($owner:String!,$name:String!){repository(owner:$owner,name:$name){viewerHasStarred}}",json!({"owner":owner,"name":name}))?;
                        data["repository"]["viewerHasStarred"]
                            .as_bool()
                            .context("Missing repository")?
                    }
                    "github" | "forgejo" => {
                        let path = format!("user/starred/{repo}");
                        if write {
                            api.request("PUT", &path, None)?;
                            true
                        } else {
                            let data = api.get("user/starred?limit=100")?;
                            data.as_array()
                                .is_some_and(|items| items.iter().any(|r| r["full_name"] == repo))
                        }
                    }
                    "gitlab" => {
                        if write {
                            api.change("POST", "star", &json!({}))?;
                            true
                        } else {
                            let project = api.repo("")?;
                            let starred = api.get(&format!(
                                "projects?starred=true&search={}",
                                escape(s(&project, "name"))
                            ))?;
                            starred
                                .as_array()
                                .is_some_and(|arr| arr.iter().any(|v| v["id"] == project["id"]))
                        }
                    }
                    _ => bail!("This provider has no repository stars"),
                };
                Ok(json!(starred))
            }
            "sourceControl.publishRepository" => self.publish(&api, input),
            _ => bail!("Unknown repository operation"),
        }
    }
    fn publish(&self, api: &Api, input: &Value) -> Result<Value> {
        let _lock = self.git_lock.lock().map_err(|_| anyhow!("Git is busy"))?;
        let git = Repo::new(&api.cwd);
        ensure!(
            git.root().as_deref() == Some(api.cwd.as_path()),
            "Open the repository root to publish"
        );
        let branch = git.head().context("Check out a branch before publishing")?;
        let remote_name = input["remoteName"].as_str().unwrap_or("origin");
        ensure!(
            !remote_name.is_empty()
                && !remote_name.starts_with('-')
                && remote_name
                    .bytes()
                    .all(|v| v.is_ascii_alphanumeric() || b"._-".contains(&v)),
            "Invalid remote name"
        );
        ensure!(
            !git.run(&["remote"])?.lines().any(|n| n == remote_name),
            "Remote already exists"
        );
        let (owner, name) = api.remote.repo.rsplit_once('/').context("Missing owner")?;
        let visibility = required(input, "visibility")?;
        ensure!(
            matches!(visibility, "private" | "public"),
            "Expected public or private"
        );
        let data = match api.remote.provider.as_str() {
            "github" | "forgejo" => {
                let user = api.get("user")?;
                let path = if s(&user, "login").eq_ignore_ascii_case(owner) {
                    "user/repos".into()
                } else {
                    format!("orgs/{owner}/repos")
                };
                api.request(
                    "POST",
                    &path,
                    Some(&json!({"name":name,"private":visibility=="private"})),
                )?
            }
            "gitlab" => {
                let ns = api.get(&format!("namespaces/{}", escape(owner)))?;
                api.request("POST","projects",Some(&json!({"name":name,"path":name,"visibility":visibility,"namespace_id":ns["id"]})))?
            }
            _ => bail!("Repository creation is not available for this host"),
        };
        let info = fields(api, &data);
        let remote_url = clone_url(&api.remote, input);
        git.run(&["remote", "add", remote_name, &remote_url])?;
        let pushed = git
            .run(&[
                "push",
                "--set-upstream",
                remote_name,
                &format!("HEAD:refs/heads/{branch}"),
            ])
            .is_ok();
        Ok(
            json!({"repository":info,"remoteName":remote_name,"remoteUrl":remote_url,"branch":branch,
            "status":if pushed{"pushed"}else{"remote_added"}}),
        )
    }
}
