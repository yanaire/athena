use super::*;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use sha2::{Digest, Sha256};

const CALLBACK: &str = "http://127.0.0.1/t3code-peer-link";
fn refused() -> Problem {
    problem(
        "pairing_rejected",
        "The environment refused pairing. Check the code and the chosen access level.",
    )
}

async fn exchange(req: reqwest::RequestBuilder) -> Result<Value> {
    let reply = req
        .timeout(TIMEOUT)
        .send()
        .await
        .map_err(|_| unreachable())?;
    ensure!(reply.status().is_success(), refused());
    events::json(reply, 64 * 1024)
        .await
        .map_err(|_| incompatible().into())
}

async fn sign_in(host: &Host, client: &Client, base: &str, input: &Value) -> Result<(String, i64)> {
    let verifier = auth::secret();
    let state = crate::id();
    let challenge = B64.encode(Sha256::digest(&verifier));
    let resource = format!("{base}/mcp");
    let name = format!("T3 Code · {}", s(&host.environment(), "label"));
    let registration = exchange(
        client
            .post(format!("{base}/oauth/mcp/register"))
            .json(&json!({
        "client_name":name,"software_id":"t3code-peer-link","redirect_uris":[CALLBACK]})),
    )
    .await?;
    let id = required(&registration, "client_id").map_err(|_| incompatible())?;
    let result=exchange(client.post(format!("{base}/oauth/mcp/decision")).json(&json!({
        "authorization":{"response_type":"code","client_id":id,"redirect_uri":CALLBACK,"state":state,"resource":resource,
            "code_challenge":challenge,"code_challenge_method":"S256"},
        "decision":{"_tag":"pairing-code","access":input["access"],"code":required(input,"pairingCode")?.trim()}
    }))).await?;
    let mut redirect = Url::parse(s(&result, "redirectTo")).map_err(|_| incompatible())?;
    let fields = redirect
        .query_pairs()
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect::<std::collections::HashMap<_, _>>();
    redirect.set_query(None);
    ensure!(
        redirect.as_str() == CALLBACK
            && fields.get("state") == Some(&state)
            && fields.get("iss").is_none_or(|iss| iss == base),
        refused()
    );
    let code = fields.get("code").ok_or_else(refused)?;
    let issued = exchange(client.post(format!("{base}/oauth/mcp/token")).form(&[
        ("grant_type", "authorization_code"),
        ("redirect_uri", CALLBACK),
        ("client_id", id),
        ("code", code),
        ("code_verifier", &verifier),
        ("resource", &resource),
    ]))
    .await?;
    ensure!(issued["token_type"] == "Bearer", incompatible());
    let secs = issued["expires_in"]
        .as_i64()
        .filter(|n| (1..=315360000).contains(n))
        .ok_or_else(incompatible)?;
    let token = required(&issued, "access_token").map_err(|_| incompatible())?;
    ensure!(
        token.len() <= 16384 && token.is_ascii() && !token.contains(char::is_control),
        incompatible()
    );
    Ok((token.into(), secs))
}

pub(super) async fn link(host: &Host, input: &Value, keep: bool) -> Result<Value> {
    ensure!(host.links_enabled(), disabled());
    auth::access::access_levels(s(input, "access")).map_err(|_| refused())?;
    ensure!(
        !s(input, "pairingCode").trim().is_empty() && s(input, "pairingCode").len() <= 128,
        refused()
    );
    let mut bases = vec![origin(required(input, "url")?)?];
    ensure!(
        rows(input, "alternateUrls").len() < 8,
        "Too many alternate addresses"
    );
    for url in rows(input, "alternateUrls") {
        let address = origin(url.as_str().context("Invalid alternate address")?)?;
        if !bases.contains(&address) {
            bases.push(address);
        }
    }
    let client = client()?;
    let expected = input["expectedEnvironmentId"].as_str();
    let (desc, urls) = find(&client, &bases, expected).await?;
    let id = required(&desc, "environmentId")?;
    ensure!(
        id != host.database.environment,
        problem("self", "This address belongs to the current environment.")
    );
    let previous = host.database.record(LINKS, id)?;
    if let Some(current) = previous.as_ref().filter(|v| active(v)) {
        if keep {
            return Ok(current.clone());
        }
        ensure!(
            expected.is_some() || rows(current, "urls").contains(&json!(urls[0])),
            problem(
                "pairing_rejected",
                "This environment is linked at a different address. Verify it before changing the link."
            )
        );
    }
    ensure!(host.links_enabled(), disabled());
    let (token, secs) = sign_in(host, &client, &urls[0], input).await?;
    let created = OffsetDateTime::now_utc();
    let link = json!({"environmentId":id,"label":desc["label"],"urls":urls,"access":input["access"],"linkedAt":timestamp(created),
        "expiresAt":timestamp(created+time::Duration::seconds(secs)),"lastReachedAt":timestamp(created),"lastError":null});
    let result = host.database.edit_records(|db| {
        let current = records::read(db, LINKS, id)?;
        ensure!(
            current.as_ref().map(|v| &v["linkedAt"]) == previous.as_ref().map(|v| &v["linkedAt"]),
            "Link concurrently changed"
        );
        let old = vault::get(host, db, &key(id))?;
        vault::set(host, db, &key(id), &token)?;
        records::put(db, LINKS, id, &link)?;
        Ok(old)
    });
    match result {
        Err(_) => {
            revoke(&link, &token).await;
            Err(storage().into())
        }
        Ok(old) => {
            if let (Some(previous), Some(old)) = (previous, old)
                && old != token
            {
                revoke(&previous, &old).await;
            }
            Ok(link)
        }
    }
}

async fn revoke(link: &Value, token: &str) -> bool {
    let Ok(client) = client() else {
        return false;
    };
    let Ok((_, urls)) = find(&client, &addresses(link), link["environmentId"].as_str()).await
    else {
        return false;
    };
    client
        .post(format!("{}/oauth/mcp/revoke", urls[0]))
        .form(&[("token", token)])
        .timeout(TIMEOUT)
        .send()
        .await
        .is_ok_and(|r| r.status().is_success())
}

pub(crate) async fn unlink(host: &Host, id: &str) -> Result<Value> {
    let (previous, token) = host.database.edit_records(|db| {
        let link = records::read(db, LINKS, id)?;
        let token = vault::get(host, db, &key(id)).ok().flatten();
        records::delete(db, LINKS, id)?;
        vault::remove(db, &key(id))?;
        Ok((link, token))
    })?;
    if let Some(link) = previous {
        let ended = if let Some(t) = token {
            revoke(&link, &t).await
        } else {
            false
        };
        return Ok(json!({"removed":true,"endedThere":ended}));
    }
    Ok(json!({"removed":false,"endedThere":false}))
}

pub(super) async fn pair(
    host: &Host,
    method: &str,
    input: &Value,
    session: Option<&Session>,
) -> Result<Value> {
    ensure!(host.links_enabled(), disabled());
    let id = required(input, "environmentId")?;
    let link = stored(host, id)?;
    let mut result = json!({"environmentId":id,"label":link["label"],"urls":link["urls"]});
    let unsupported = |reason: &str| {
        let mut out = result.clone();
        out["type"] = json!("unsupported");
        out["reason"] = json!(reason);
        Ok(out)
    };
    if link["access"] != "full-access" {
        return unsupported("link_access");
    }
    ensure!(active(&link), expired());
    let Ok(remote) = resolve(host, id).await else {
        return unsupported("unreachable");
    };
    let caps = &remote.descriptor["capabilities"];
    let pairing = method == "peerLinks.pairLink";
    if caps["linkClientPairing"] != true || pairing && caps["linkPairingForLink"] != true {
        return unsupported("version");
    }
    let mut payload =
        json!({"clientLabel":format!("T3 Code · {}",s(&host.environment(),"label")),"scopes":[]});
    if pairing {
        auth::access::access_levels(s(input, "access")).map_err(|_| refused())?;
        payload["link"] = json!({"access":input["access"]});
    } else {
        payload["scopes"] = json!(
            auth::STANDARD
                .iter()
                .filter(|scope| session.is_none_or(|s| s.permits(scope)))
                .collect::<Vec<_>>()
        );
    }
    let post = remote
        .client
        .post(format!("{}/api/peer-link/client-pairing", remote.base))
        .timeout(TIMEOUT)
        .bearer_auth(&remote.token)
        .json(&payload);
    let Ok(reply) = post.send().await else {
        return unsupported("unreachable");
    };
    if !reply.status().is_success() {
        return unsupported("refused");
    }
    remote.record(host, reply.headers())?;
    let data = events::json(reply, 8192)
        .await
        .map_err(|_| incompatible())?;
    ensure!(
        data["credential"].is_string()
            && crate::schedule::clock::date(s(&data, "expiresAt")).is_ok(),
        incompatible()
    );
    result["type"] = json!("credential");
    result["credential"] = data["credential"].clone();
    result["expiresAt"] = data["expiresAt"].clone();
    Ok(result)
}
