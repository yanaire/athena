use super::*;
use ring::rand::{SecureRandom, SystemRandom};

pub(super) fn check_action(operation: &str) -> Result<()> {
    match operation {
        "pairing-token" => crate::policy::check_client("remote"),
        "connect-devices/approve" => crate::policy::require("connect"),
        _ => Ok(()),
    }
}

fn new_code() -> Result<String> {
    let mut bytes = [0; 12];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| anyhow::anyhow!("Randomness unavailable"))?;
    Ok(bytes
        .into_iter()
        .map(|c| char::from(ALPHABET[(c & 31) as usize]))
        .collect())
}
pub(super) fn grant_key(code: &str) -> String {
    let raw = code.trim();
    if raw.len() > 32 {
        return digest(raw);
    }
    let normalized: String = raw
        .chars()
        .filter(|c| !c.is_ascii_whitespace() && *c != '-')
        .map(|c| c.to_ascii_uppercase())
        .collect();
    digest(normalized)
}
pub(super) fn device_code(thumbprint: &str) -> String {
    const URL: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut code = String::new();
    for (index, c) in thumbprint.bytes().take(8).enumerate() {
        if index == 4 {
            code.push('-');
        }
        code.push(char::from(
            ALPHABET[URL.iter().position(|&b| b == c).unwrap_or_default() % 32],
        ));
    }
    code
}

pub(crate) fn access_levels(level: &str) -> Result<(&'static str, Vec<String>)> {
    let prefix = match level {
        "read-only" => "READ",
        "approval-required" => "SUPERVISED",
        "auto-accept-edits" => "EDITS",
        "auto" => "AUTO",
        "full-access" => "FULL",
        _ => bail!("Unknown access level"),
    };
    let mut permissions = vec!["orchestration:read".to_owned()];
    if level != "read-only" {
        permissions.push("orchestration:operate".into());
    }
    if level == "full-access" {
        permissions.extend(["settings:write".into(), "source-control:write".into()]);
    }
    Ok((prefix, permissions))
}

impl Auth {
    fn pairing(&self, host: &Host, source: Option<&Session>, input: &Value) -> Result<Value> {
        let label = input["label"]
            .as_str()
            .map(str::trim)
            .filter(|v| !v.is_empty());
        ensure!(
            label.is_none_or(|v| v.len() <= 192 && !v.contains(char::is_control)),
            "Invalid label"
        );
        let level = input["access"].as_str();
        let peer = input["purpose"] == "peer-link";
        ensure!(
            input.get("purpose").is_none() || peer && level.is_some(),
            "Invalid pairing purpose"
        );
        let mut credential = new_code()?;
        let (subject, permissions) = if let Some(access) = level {
            let (prefix, permissions) = access_levels(access)?;
            if peer {
                (format!("mcp-approval:peer-link:{access}"), permissions)
            } else {
                credential = format!("{prefix}-{credential}");
                (format!("mcp-approval:{access}"), permissions)
            }
        } else {
            let permissions = if let Some(values) = input.get("scopes") {
                let mut seen = HashSet::new();
                let mut permissions = vec![];
                for input in values.as_array().context("Invalid permissions")? {
                    let scope = input.as_str().context("Invalid permission")?;
                    ensure!(
                        (STANDARD.contains(&scope) || scope == "relay:configure")
                            && seen.insert(scope),
                        "Invalid permission"
                    );
                    permissions.push(scope.into());
                }
                ensure!(!permissions.is_empty(), "Empty permissions");
                permissions
            } else {
                STANDARD.iter().map(|s| s.to_string()).collect()
            };
            (PAIR.into(), permissions)
        };
        if let Some(session) = source {
            ensure!(
                permissions.iter().all(|p| session.permits(p)),
                "Cannot delegate these permissions"
            );
        }
        let created = OffsetDateTime::now_utc();
        // Only the owner CLI may request a custom duration. A paired HTTP
        // client always gets the standard five minute lifetime.
        let ttl = if source.is_none() && input.get("ttlMs").is_some() {
            input["ttlMs"]
                .as_i64()
                .filter(|ms| *ms > 0)
                .context("Invalid pairing duration")?
        } else {
            300_000
        };
        let expires = created
            .checked_add(Duration::milliseconds(ttl))
            .context("Invalid expiry date")?;
        let id = id();
        let key = grant_key(&credential);
        self.change(&host.database, None, |book| {
            ensure!(
                source.is_none_or(|s| s.permits("access:write")),
                "Access expired"
            );
            ensure!(
                book.grants.len() < 128 && !book.grants.contains_key(&key),
                "Pairing limit reached"
            );
            book.grants.insert(
                key,
                Grant {
                    id: id.clone(),
                    subject,
                    permissions,
                    created,
                    expires,
                    label: label.map(str::to_owned),
                    waiting: false,
                    proof: None,
                    client: None,
                },
            );
            let mut result =
                json!({"id":id,"credential":credential,"expiresAt":timestamp(expires)});
            if peer {
                result["purpose"] = json!("peer-link");
            }
            if let Some(level) = level {
                result["access"] = json!(level);
            }
            if let Some(label) = label {
                result["label"] = json!(label);
            }
            Ok(result)
        })
    }

    pub(crate) fn snapshot(&self, current: Option<&str>) -> Result<Value> {
        let c = self
            .credentials
            .lock()
            .map_err(|_| anyhow::anyhow!("Access unavailable"))?;
        let now = OffsetDateTime::now_utc();
        let mut links = c
            .book
            .grants
            .values()
            .filter(|g| g.expires > now && !g.subject.starts_with("mcp-approval:"))
            .collect::<Vec<_>>();
        links.sort_by_key(|g| std::cmp::Reverse(g.created));
        let mut clients = c
            .book
            .sessions
            .values()
            .filter(|s| s.renewal.unwrap_or(s.expires) > now)
            .collect::<Vec<_>>();
        clients.sort_by_key(|s| std::cmp::Reverse(s.issued));
        Ok(
            json!({"version":1,"revision":*self.changes.borrow(),"type":"snapshot","payload":{
            "pairingLinks":links.into_iter().map(Grant::summary).collect::<Vec<_>>(),
            "clientSessions":clients.into_iter().map(|s|s.summary(current,c.connections.contains_key(&s.id))).collect::<Vec<_>>(),
            "connectDevices":c.book.devices.values().collect::<Vec<_>>()}}),
        )
    }

    pub(crate) fn action(
        &self,
        host: &Host,
        source: Option<&Session>,
        operation: &str,
        input: &Value,
    ) -> Result<Value> {
        if operation == "list" {
            ensure!(
                source.is_none_or(|s| s.permits("access:read")),
                "Access denied"
            );
            return self.snapshot(source.map(|s| s.id.as_str()));
        }
        ensure!(
            source.is_none_or(|s| s.permits("access:write")),
            "Access denied"
        );
        check_action(operation)?;
        if operation == "pairing-token" {
            return self.pairing(host, source, input);
        }
        self.change(&host.database,None,|book|{
            if let Some(session)=source{ensure!(session.active(),"Access expired");}
            match operation{
                "clients/revoke"|"clients/revoke-others"=>{
                    let target=if operation=="clients/revoke"{Some(required(input,"sessionId")?)}else{None};
                    let current=source.map(|s|s.id.as_str());
                    ensure!(target.is_none()||target!=current,"Cannot revoke the current session");
                    let count=book.sessions.len();
                    book.sessions.retain(|_,s|Some(s.id.as_str())==current||target.is_some_and(|id|s.id!=id));
                    let count=count-book.sessions.len();
                    Ok(if target.is_none(){json!({"revokedCount":count})}else{json!({"revoked":count!=0})})
                }
                "pairing-links/revoke"=>{
                    let target=required(input,"id")?;
                    let count=book.grants.len();
                    book.grants.retain(|_,g|g.id!=target);
                    Ok(json!({"revoked":book.grants.len()!=count}))
                }
                "connect-devices/approve"=>{
                    let target=required(input,"pairingLinkId")?;
                    let Some(g)=book.grants.values_mut().find(|g|g.id==target&&g.waiting)else{return Ok(json!({"approved":false}));};
                    let key=g.proof.clone().context("Device key missing")?;
                    let mut device=json!({"verificationCode":device_code(&key),"proofKeyThumbprint":key,"approvedAt":crate::now()});
                    if let Some(client)=&g.client{device["client"]=client.clone();}
                    book.devices.insert(key,device);
                    g.waiting=false;
                    Ok(json!({"approved":true}))
                }
                "connect-devices/revoke"=>{
                    let key=required(input,"proofKeyThumbprint")?;
                    let revoked=book.devices.remove(key).is_some();
                    book.grants.retain(|_,g|g.proof.as_deref()!=Some(key));
                    book.sessions.retain(|_,s|s.proof.as_deref()!=Some(key));
                    Ok(json!({"revoked":revoked}))
                }
                _=>bail!("Unknown access operation"),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn codes_have_the_original_alphabet_and_length() {
        assert_eq!(device_code("ABCDEFGHabcdefgh"), "2345-6789");
        let code = new_code().unwrap();
        assert!(code.len() == 12 && code.bytes().all(|c| ALPHABET.contains(&c)));
        assert_eq!(grant_key("CAFE-abC3-DEFG"), grant_key("cafeabc3defg"));
    }
}
