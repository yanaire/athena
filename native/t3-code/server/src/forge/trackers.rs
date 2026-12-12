//! Standalone issue trackers. Connection metadata is safe to return to the
//! client. Tokens are only unsealed after the project and scope match.
use super::*;
use super::{
    client::{self, escape},
    documents::*,
    issues,
    routing::*,
};
mod jira;
mod linear;

const ACCOUNTS: &str = "issue-accounts";
const BINDINGS: &str = "issue-bindings";

pub(super) struct Tracker {
    pub connection: Value,
    token: String,
}
pub(super) fn domain(kind: &str) -> Result<&'static str> {
    match kind {
        "linear" => Ok("linear.app"),
        "jira" => Ok("atlassian.net"),
        _ => bail!("Unknown issue tracker"),
    }
}

fn descriptor(kind: &str) -> Result<Value> {
    let mut row = json!({"tracker":kind,"host":domain(kind)?,"connected":false,"account":null,"detail":null,"scopes":[]});
    if kind == "jira" {
        row["displayName"] = json!("Jira");
        row["scopeNoun"] = json!("project");
        row["credential"] = json!({"label":"API token","helpUrl":"https://id.atlassian.com/manage-profile/security/api-tokens",
            "fields":[{"key":"site","label":"Site","placeholder":"yourteam.atlassian.net"},{"key":"email","label":"Account email","placeholder":"you@example.com"}]});
    } else {
        row["displayName"] = json!("Linear");
        row["scopeNoun"] = json!("team");
        row["credential"] = json!({"label":"Personal API key","helpUrl":"https://linear.app/settings/account/security"});
    }
    Ok(row)
}

fn account_key(kind: &str, v: &Value) -> Result<String> {
    domain(kind)?;
    let account = s(v, "accountId");
    ensure!(
        account.len() <= 64
            && !account.starts_with('-')
            && account
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-'),
        "Invalid account ID"
    );
    Ok(format!("issue:{kind}:{account}"))
}
fn allows(binding: &Value, key: &str) -> bool {
    std::iter::once(s(binding, "scope"))
        .chain(strings(binding, "additionalScopes"))
        .any(|scope| scope.eq_ignore_ascii_case(key))
}

impl Host {
    pub(super) fn tracker_request(&self, method: &str, input: &Value) -> Result<Value> {
        match method {
            "issueTrackers.list" => self.database.read(|db| {
                let mut out =
                    json!({"trackers":[],"accounts":[],"bindings":{},"accountBindings":{}});
                for kind in ["linear", "jira"] {
                    let entry = records::read(db, ACCOUNTS, &account_key(kind, &Value::Null)?)?
                        .unwrap_or(descriptor(kind)?);
                    out["trackers"].as_array_mut().unwrap().push(entry);
                }
                let mut extra = records::list(db, ACCOUNTS)?
                    .into_iter()
                    .filter(|m| m["accountId"].is_string())
                    .collect::<Vec<_>>();
                extra.reverse();
                out["accounts"] = Value::Array(extra);
                for row in records::list(db, BINDINGS)? {
                    let key = if row["accountId"].is_string() {
                        "accountBindings"
                    } else {
                        "bindings"
                    };
                    out[key][required(&row, "projectId")?] =
                        picked(&row, &["tracker", "accountId", "scope", "additionalScopes"]);
                }
                Ok(out)
            }),
            "issueTrackers.connect" => self.connect_tracker(input),
            "issueTrackers.bindProject" => {
                let pid = required(input, "projectId")?;
                self.project(pid)?;
                let binding = &input["binding"];
                self.database.edit_records(|db|{
                    if let Some(prev)=records::read(db,BINDINGS,pid)?{
                        ensure!(prev["accountId"]==input["accountId"]||prev["accountId"].is_null()||prev["accountId"]==binding["accountId"],
                            "The project is bound to another account. Refresh the project first.");
                    }
                    if binding.is_null(){records::delete(db,BINDINGS,pid)?;return Ok(Value::Null);}
                    let kind=required(binding,"tracker")?;
                    let key=account_key(kind,binding)?;
                    let account=records::read(db,ACCOUNTS,&key)?.context("Connect this account before assigning a project")?;
                    let mut scopes=vec![];
                    ensure!(list(binding,"additionalScopes").len()<=250,"Too many scopes");
                    for requested in std::iter::once(required(binding,"scope")?).chain(strings(binding,"additionalScopes")){
                        let actual=list(&account,"scopes").iter().find(|v|s(v,"key").eq_ignore_ascii_case(requested)).context("Scope is not accessible with this account")?;
                        if !scopes.contains(&actual["key"]){scopes.push(actual["key"].clone());}
                    }
                    let mut row=json!({"projectId":pid,"tracker":kind,"scope":scopes.remove(0),"additionalScopes":scopes});
                    if binding["accountId"].is_string(){row["accountId"]=binding["accountId"].clone();}
                    records::put(db,BINDINGS,pid,&row)?;
                    Ok(Value::Null)
                })
            }
            _ => bail!("Unknown issue tracker operation"),
        }
    }
    fn connect_tracker(&self, input: &Value) -> Result<Value> {
        let kind = required(input, "tracker")?;
        let mut info = descriptor(kind)?;
        let adding = flag(input, "addAccount");
        if adding {
            info["accountId"] = json!(id());
        } else if input["accountId"].is_string() {
            info["accountId"] = input["accountId"].clone();
        }
        let key = account_key(kind, &info)?;
        if !adding && info["accountId"].is_string() {
            ensure!(
                self.database.record(ACCOUNTS, &key)?.is_some(),
                "Unknown account"
            );
        }
        if input["token"].is_null() {
            ensure!(!adding, "A new account needs a credential");
            self.database.edit_records(|db| {
                vault::remove(db, &key)?;
                records::delete(db, ACCOUNTS, &key)?;
                for row in records::list(db, BINDINGS)? {
                    if row["tracker"] == kind && row["accountId"] == info["accountId"] {
                        records::delete(db, BINDINGS, required(&row, "projectId")?)?;
                    }
                }
                Ok(())
            })?;
            return Ok(info);
        }
        let token = required(input, "token")?.trim();
        ensure!(
            token.len() <= 16 * 1024 && !token.contains(['\r', '\n', '\0']),
            "Invalid token"
        );
        info["fields"] = if kind == "jira" {
            jira::credentials(&input["fields"])?
        } else {
            json!({})
        };
        let mut tracker = Tracker {
            connection: info,
            token: token.to_owned(),
        };
        if kind == "jira" {
            tracker.probe_jira()?;
        } else {
            tracker.probe_linear()?;
        }
        tracker.connection["connected"] = json!(true);
        let info = tracker.connection;
        self.database.edit_records(|db| {
            for row in records::list(db, ACCOUNTS)? {
                let other = account_key(required(&row, "tracker")?, &row)?;
                if other != key && row["tracker"] == kind && row["fields"] == info["fields"] {
                    ensure!(
                        vault::get(self, db, &other)?.as_deref() != Some(token),
                        "This credential is already connected"
                    );
                }
                if other == key && row["workspace"] != info["workspace"] {
                    ensure!(
                        !records::list(db, BINDINGS)?
                            .iter()
                            .any(|v| v["tracker"] == kind && v["accountId"] == info["accountId"]),
                        "Unbind projects before changing this account's workspace"
                    );
                }
            }
            vault::set(self, db, &key, token)?;
            records::put(db, ACCOUNTS, &key, &info)
        })?;
        Ok(info)
    }
}

impl Tracker {
    pub(super) fn load(host: &Host, input: &Value) -> Result<Self> {
        let pid = required(input, "projectId")?;
        let kind = required(input, "tracker")?;
        let domain = domain(kind)?;
        ensure!(
            input["host"]
                .as_str()
                .is_none_or(|h| h.eq_ignore_ascii_case(domain)),
            "Issue host does not match"
        );
        let scope = required(input, "scope")?;
        if let Some(identifier) = input["key"].as_str() {
            let (team, n) = identifier
                .rsplit_once('-')
                .context("Expected issue identifier")?;
            ensure!(
                team.eq_ignore_ascii_case(scope) && n.parse::<u64>().is_ok_and(|n| n > 0),
                "Issue is outside the selected scope"
            );
        }
        host.database.read(|db| {
            let binding = records::read(db, BINDINGS, pid)?
                .context("No issue tracker connected to project")?;
            ensure!(
                binding["tracker"] == kind && allows(&binding, scope),
                "Scope is not bound to project"
            );
            let key = account_key(kind, &binding)?;
            let connection =
                records::read(db, ACCOUNTS, &key)?.context("Issue account disconnected")?;
            let token = vault::get(host, db, &key)?.context("No saved credential")?;
            Ok(Self { connection, token })
        })
    }
    pub(super) fn list(
        &self,
        project: &Value,
        scope: &str,
        input: &Value,
        cursor: &Value,
        limit: u64,
    ) -> Result<(Vec<Value>, Value)> {
        if self.connection["tracker"] == "linear" {
            self.linear_list(project, scope, input, cursor, limit)
        } else {
            self.jira_list(project, scope, input, cursor, limit)
        }
    }
    pub(super) fn request(&self, project: &Value, method: &str, input: &Value) -> Result<Value> {
        if self.connection["tracker"] == "linear" {
            self.linear_request(project, method, input)
        } else {
            self.jira_request(project, method, input)
        }
    }
}

fn summary(project: &Value, scope: &str, kind: &str, key: &str) -> Result<Value> {
    Ok(
        json!({"projectId":required(project,"id")?,"projectTitle":required(project,"title")?,
        "scope":scope,"host":domain(kind)?,"tracker":kind,"key":key,"displayKey":key}),
    )
}

fn detail(item: &mut Value, account: &Value, body: &str, states: Vec<Value>, comments: Value) {
    let kind = s(account, "tracker");
    item["viewer"] = account["account"].clone();
    item["body"] = json!(body);
    item["writable"] = json!(true);
    item["viewerPermissions"] = issues::permissions(true, true, true);
    item["capabilities"] = issues::capabilities(kind);
    if kind == "linear" {
        for k in ["reactions", "templates", "linkedPullRequests"] {
            item["capabilities"][k] = json!(true);
        }
    }
    item["comments"] = comments["comments"].clone();
    item["commentsCursor"] = comments["nextCursor"].clone();
    item["states"] = Value::Array(states);
    item["linkedPullRequests"] = json!([]);
    item["events"] = json!([]);
}
