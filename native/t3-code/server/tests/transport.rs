//! Real sockets, temporary profiles and worktrees only.
use futures_util::{SinkExt, StreamExt};
use reqwest::{Client, StatusCode};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};
use t3_server::{LocalServer, Options, start};
use tempfile::TempDir;
use tokio::net::TcpStream;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async, tungstenite::Message};

struct Harness {
    _root: TempDir,
    project: PathBuf,
    opts: Options,
    server: LocalServer,
    client: Client,
}

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

impl Harness {
    async fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let project = root.path().join("workspace");
        fs::create_dir(&project).unwrap();
        let project = project.canonicalize().unwrap();
        let opts = Options::new(project.clone(), root.path().join("data"));
        let server = start(opts.clone()).await.unwrap();
        Self {
            _root: root,
            project,
            opts,
            server,
            client: Client::new(),
        }
    }
    fn url(&self, path: &str) -> String {
        format!("http://{}{path}", self.server.address)
    }
    fn bootstrap(&self) -> &str {
        self.server.pairing_url().split_once("#token=").unwrap().1
    }
    async fn login(&self) -> String {
        let r = self
            .client
            .post(self.url("/api/auth/browser-session"))
            .json(&json!({"credential":self.bootstrap()}))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap();
        let cookie = r.headers()["set-cookie"].to_str().unwrap().to_string();
        assert!(cookie.contains("HttpOnly") && cookie.contains("SameSite=Strict"));
        cookie.split(';').next().unwrap().to_string()
    }
    async fn ws_url(&self, cookie: &str) -> String {
        let r = self
            .client
            .post(self.url("/api/auth/websocket-ticket/rpc"))
            .header("cookie", cookie)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json::<Value>()
            .await
            .unwrap();
        format!(
            "ws://{}/ws?orchestrationProtocol=2&wsTicket={}",
            self.server.address,
            r["ticket"].as_str().unwrap()
        )
    }
    async fn socket(&self) -> Socket {
        connect_async(self.ws_url(&self.login().await).await)
            .await
            .unwrap()
            .0
    }
}

async fn send(socket: &mut Socket, value: Value) {
    socket.send(Message::text(value.to_string())).await.unwrap();
}

async fn receive(socket: &mut Socket) -> Value {
    let msg = tokio::time::timeout(std::time::Duration::from_secs(8), socket.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    serde_json::from_str(msg.to_text().unwrap()).unwrap()
}

async fn call(socket: &mut Socket, method: &str, input: Value) -> Value {
    let key = uuid::Uuid::new_v4().to_string();
    send(
        socket,
        json!({"_tag":"Request","id":key,"tag":method,"payload":input,"headers":[]}),
    )
    .await;
    let result = receive(socket).await;
    assert_eq!(result["requestId"], key, "{result}");
    result
}

async fn ok(socket: &mut Socket, method: &str, input: Value) -> Value {
    let response = call(socket, method, input).await;
    assert_eq!(response["exit"]["_tag"], "Success", "{response}");
    response["exit"]["value"].clone()
}

#[tokio::test]
async fn bootstrap_and_tickets_are_single_use_and_interrupt_is_per_request() {
    let h = Harness::new().await;
    assert!(start(h.opts.clone()).await.is_err());
    for (header, value) in [
        ("origin", "https://untrusted.invalid"),
        ("host", "untrusted.invalid"),
    ] {
        let result = h
            .client
            .post(h.url("/api/auth/browser-session"))
            .header(header, value)
            .json(&json!({"credential":h.bootstrap()}))
            .send()
            .await
            .unwrap();
        assert_eq!(result.status(), StatusCode::FORBIDDEN);
    }
    let cookie = h.login().await;
    let r = h
        .client
        .post(h.url("/api/auth/browser-session"))
        .json(&json!({"credential":h.bootstrap()}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
    assert!(
        connect_async(format!(
            "ws://{}/ws?orchestrationProtocol=2",
            h.server.address
        ))
        .await
        .is_err()
    );
    let url = h.ws_url(&cookie).await;
    let mut ws = connect_async(&url).await.unwrap().0;
    assert!(connect_async(&url).await.is_err());
    let r = call(&mut ws, "subscribeServerConfig", json!({})).await;
    assert_eq!(r["values"][0]["type"], "snapshot");
    send(
        &mut ws,
        json!({"_tag":"Interrupt","requestId":r["requestId"]}),
    )
    .await;
    send(&mut ws, json!({"_tag":"Ping"})).await;
    assert_eq!(receive(&mut ws).await["_tag"], "Pong");
    assert!(ok(&mut ws, "server.probe", json!({})).await["serverTime"].is_string());
    ws.close(None).await.unwrap();
    h.server.stop().await.unwrap();
}

#[tokio::test]
async fn narrower_bearer_cannot_use_write_or_terminal_methods() {
    let h = Harness::new().await;
    let r = h
        .client
        .post(h.url("/oauth/token"))
        .form(&[
            (
                "grant_type",
                "urn:ietf:params:oauth:grant-type:token-exchange",
            ),
            (
                "requested_token_type",
                "urn:ietf:params:oauth:token-type:access_token",
            ),
            (
                "subject_token_type",
                "urn:t3:params:oauth:token-type:environment-bootstrap",
            ),
            ("subject_token", h.bootstrap()),
            ("scope", "orchestration:read filesystem:read"),
        ])
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    let token = r["access_token"].as_str().unwrap();
    let r = h
        .client
        .post(h.url("/api/auth/websocket-ticket/rpc"))
        .bearer_auth(token)
        .send()
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    let mut ws = connect_async(format!(
        "ws://{}/ws?orchestrationProtocol=2&wsTicket={}",
        h.server.address,
        r["ticket"].as_str().unwrap()
    ))
    .await
    .unwrap()
    .0;
    for method in [
        "projects.writeFile",
        "terminal.open",
        "orchestration.dispatchCommand",
        "vcs.init",
    ] {
        let failure = call(
            &mut ws,
            method,
            json!({"cwd":h.project,"relativePath":"no.txt","contents":"no"}),
        )
        .await;
        assert_eq!(
            failure["exit"]["cause"][0]["error"]["_tag"],
            "EnvironmentAuthorizationError"
        );
    }
    assert!(!h.project.join("no.txt").exists());
    assert!(
        ok(&mut ws, "projects.listEntries", json!({"cwd":h.project})).await["entries"].is_array()
    );
}

fn git(cwd: &Path, args: &[&str]) -> String {
    let result = Command::new("git")
        .args([
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "commit.gpgSign=false",
            "-c",
            "core.hooksPath=/dev/null",
        ])
        .args(args)
        .current_dir(cwd)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    String::from_utf8(result.stdout).unwrap()
}

#[tokio::test]
async fn unicode_search_and_diffs_respect_paths_ignores_and_the_index() {
    let h = Harness::new().await;
    let cwd = &h.project;
    git(cwd, &["init", "-b", "main"]);
    fs::write(cwd.join(".gitignore"), "secret.txt\n").unwrap();
    fs::write(cwd.join("secret.txt"), "find\n").unwrap();
    fs::write(cwd.join("한 글.md"), "first\n").unwrap();
    git(cwd, &["add", "."]);
    git(cwd, &["commit", "-m", "sample"]);
    fs::write(cwd.join("한 글.md"), "first\nstaged\n").unwrap();
    git(cwd, &["add", "한 글.md"]);
    let staged = git(cwd, &["write-tree"]);
    let mut ws = h.socket().await;
    for name in ["한 글.md", "new/note.md"] {
        ok(
            &mut ws,
            "projects.writeFile",
            json!({"cwd":cwd,"relativePath":name,"contents":"한🌎 Find find\n"}),
        )
        .await;
    }
    let hits=ok(&mut ws,"projects.searchContents",json!({"cwd":cwd,"limit":10,"caseSensitive":false,"useRegex":false,"wholeWord":true,"query":"find"})).await;
    assert_eq!(hits["matches"].as_array().unwrap().len(), 2, "{hits}");
    assert_eq!(
        hits["matches"][0]["matchRanges"],
        json!([{"start":4,"end":8},{"start":9,"end":13}])
    );
    let ignored = ok(&mut ws, "projects.listIgnoredFiles", json!({"cwd":cwd})).await;
    assert_eq!(
        ignored["files"],
        json!([{"path":"secret.txt","byteLength":5}])
    );
    let listing = ok(&mut ws, "projects.listEntries", json!({"cwd":cwd})).await;
    assert!(
        listing["entries"]
            .as_array()
            .unwrap()
            .iter()
            .any(|x| x["path"] == "secret.txt" && x["ignored"] == true)
    );
    let diff = ok(&mut ws, "review.getDiffPreview", json!({"cwd":cwd})).await;
    let patch = diff["sources"][0]["diff"].as_str().unwrap();
    assert!(
        patch.contains("new/note.md")
            && patch.contains("한 글.md")
            && !patch.contains("secret.txt"),
        "{patch}"
    );
    assert_eq!(git(cwd, &["write-tree"]), staged);
    let refs = ok(&mut ws, "vcs.listRefs", json!({"cwd":cwd})).await;
    assert_eq!(refs["refs"][0]["name"], "main");
    let tree = ok(
        &mut ws,
        "vcs.createWorktree",
        json!({"cwd":cwd,"refName":"main","newRefName":"task/a","path":null}),
    )
    .await;
    let path = Path::new(tree["worktree"]["path"].as_str().unwrap());
    assert!(path.join("한 글.md").is_file());
    ok(
        &mut ws,
        "vcs.removeWorktree",
        json!({"cwd":cwd,"path":path}),
    )
    .await;
    assert!(!path.exists());
    assert_eq!(git(cwd, &["branch", "--show-current"]).trim(), "main");
}

#[tokio::test]
async fn workspace_paths_cannot_escape_by_dot_dot_or_symlink() {
    let h = Harness::new().await;
    let outside = h._root.path().join("external");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("sample"), "unchanged").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, h.project.join("link")).unwrap();
    let mut ws = h.socket().await;
    for path in ["../external/sample", "link/sample", ".git/config"] {
        #[cfg(not(unix))]
        if path.starts_with("link/") {
            continue;
        }
        for method in ["projects.writeFile", "projects.readFile"] {
            let reply = call(
                &mut ws,
                method,
                json!({"cwd":h.project,"relativePath":path,"contents":"changed"}),
            )
            .await;
            assert_eq!(reply["exit"]["_tag"], "Failure", "{reply}");
        }
    }
    assert_eq!(
        fs::read_to_string(outside.join("sample")).unwrap(),
        "unchanged"
    );
}

impl Harness {
    async fn access(&self, cookie: &str, operation: &str, input: Value) -> reqwest::Response {
        self.client
            .post(self.url(&format!("/api/auth/{operation}")))
            .header("cookie", cookie)
            .json(&input)
            .send()
            .await
            .unwrap()
    }
    async fn pair(&self, cookie: &str, input: Value) -> Value {
        self.access(cookie, "pairing-token", input)
            .await
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap()
    }
}

#[tokio::test]
async fn session_revocation_closes_only_the_selected_socket_and_revokes_its_tickets() {
    let h = Harness::new().await;
    let admin = h.login().await;
    let mut a = connect_async(h.ws_url(&admin).await).await.unwrap().0;
    let pair = h
        .pair(
            &admin,
            json!({"label":"tablet","scopes":["orchestration:read"]}),
        )
        .await;
    let state = call(&mut a, "subscribeAuthAccess", json!({})).await;
    let payload = &state["values"][0]["payload"];
    assert_eq!(payload["clientSessions"][0]["connected"], true);
    assert_eq!(payload["clientSessions"][0]["current"], true);
    assert_eq!(payload["pairingLinks"][0]["label"], "tablet");
    assert!(
        !payload
            .to_string()
            .contains(pair["credential"].as_str().unwrap())
    );
    let result = h
        .access(
            "",
            "browser-session",
            json!({"credential":pair["credential"]}),
        )
        .await
        .error_for_status()
        .unwrap();
    let limited = result.headers()["set-cookie"]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();
    let who = result.json::<Value>().await.unwrap();
    assert_eq!(who["permissions"], json!(["orchestration:read"]));
    assert_eq!(
        h.access(&limited, "pairing-token", json!({}))
            .await
            .status(),
        StatusCode::FORBIDDEN
    );
    let mut b = connect_async(h.ws_url(&limited).await).await.unwrap().0;
    let ticket = h.ws_url(&limited).await;
    let denied = call(&mut b, "subscribeAuthAccess", json!({})).await;
    assert_eq!(denied["exit"]["_tag"], "Failure");
    send(&mut a, json!({"_tag":"Ack","requestId":state["requestId"]})).await;
    let updated = receive(&mut a).await;
    assert_eq!(updated["values"][0]["payload"]["pairingLinks"], json!([]));
    send(
        &mut a,
        json!({"_tag":"Interrupt","requestId":state["requestId"]}),
    )
    .await;
    let r = h
        .access(
            &admin,
            "clients/revoke",
            json!({"sessionId":who["sessionId"]}),
        )
        .await;
    assert_eq!(r.json::<Value>().await.unwrap()["revoked"], true);
    let end = tokio::time::timeout(std::time::Duration::from_secs(2), b.next())
        .await
        .unwrap();
    assert!(matches!(
        end,
        None | Some(Err(_)) | Some(Ok(Message::Close(_)))
    ));
    assert!(connect_async(ticket).await.is_err());
    assert_eq!(
        h.access(&limited, "websocket-ticket/rpc", json!({}))
            .await
            .status(),
        StatusCode::UNAUTHORIZED
    );
    assert!(ok(&mut a, "server.probe", json!({})).await["serverTime"].is_string());
    let more = h
        .pair(&admin, json!({"access":"read-only","purpose":"peer-link"}))
        .await;
    assert_eq!(
        h.access(
            "",
            "browser-session",
            json!({"credential":more["credential"]})
        )
        .await
        .status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        h.access(&admin, "pairing-links/revoke", json!({"id":more["id"]}))
            .await
            .json::<Value>()
            .await
            .unwrap()["revoked"],
        true
    );
    a.close(None).await.unwrap();
    h.server.stop().await.unwrap();
}

#[tokio::test]
async fn signed_login_is_bound_to_request_token_and_key_even_across_restart() {
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as b64};
    use ring::{
        rand::SystemRandom,
        signature::{ECDSA_P256_SHA256_FIXED_SIGNING as ALG, EcdsaKeyPair, KeyPair},
    };
    use sha2::{Digest, Sha256};
    let h = Harness::new().await;
    let rng = SystemRandom::new();
    let key = EcdsaKeyPair::from_pkcs8(
        &ALG,
        EcdsaKeyPair::generate_pkcs8(&ALG, &rng).unwrap().as_ref(),
        &rng,
    )
    .unwrap();
    let public = key.public_key().as_ref();
    let header = b64.encode(
        json!({"typ":"dpop+jwt","alg":"ES256","jwk":{"kty":"EC","crv":"P-256",
        "x":b64.encode(&public[1..33]),"y":b64.encode(&public[33..])}})
        .to_string(),
    );
    let proof = |url: &str, method: &str, token: Option<&str>| {
        let mut data = json!({"htu":url,"htm":method,"iat":chrono::Utc::now().timestamp(),"jti":uuid::Uuid::new_v4().to_string()});
        if let Some(token) = token {
            data["ath"] = json!(b64.encode(Sha256::digest(token.as_bytes())));
        }
        let signed = format!("{header}.{}", b64.encode(data.to_string()));
        let sig = key.sign(&rng, signed.as_bytes()).unwrap();
        format!("{signed}.{}", b64.encode(sig.as_ref()))
    };
    let cookie = h.login().await;
    let code = h
        .pair(&cookie, json!({"scopes":["orchestration:read"]}))
        .await;
    let token_url = h.url("/oauth/token");
    let access = "urn:ietf:params:oauth:token-type:access_token";
    let exchange = |subject: &str, kind: &str, signature: String| {
        h.client.post(&token_url).header("dpop", signature).form(&[
            (
                "grant_type",
                "urn:ietf:params:oauth:grant-type:token-exchange",
            ),
            ("requested_token_type", access),
            ("subject_token_type", kind),
            ("subject_token", subject),
        ])
    };
    let issued = exchange(
        code["credential"].as_str().unwrap(),
        "urn:t3:params:oauth:token-type:environment-bootstrap",
        proof(&token_url, "POST", None),
    )
    .send()
    .await
    .unwrap()
    .error_for_status()
    .unwrap()
    .json::<Value>()
    .await
    .unwrap();
    assert_eq!(issued["token_type"], "DPoP");
    let token = issued["access_token"].as_str().unwrap();
    let url = h.url("/api/projects");
    let read = |token: &str, signature: String| {
        h.client
            .get(&url)
            .header("authorization", format!("DPoP {token}"))
            .header("dpop", signature)
    };
    assert_eq!(
        h.client
            .get(&url)
            .bearer_auth(token)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        read(token, proof(&url, "GET", Some("incorrect")))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    let signature = proof(&url, "GET", Some(token));
    read(token, signature.clone())
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    assert_eq!(
        read(token, signature.clone())
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    let address = h.server.address;
    h.server.stop().await.unwrap();
    let mut opts = h.opts.clone();
    opts.port = address.port();
    let restarted = start(opts).await.unwrap();
    assert_eq!(
        read(token, signature).send().await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
    read(token, proof(&url, "GET", Some(token)))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    let renewal = exchange(token, access, proof(&token_url, "POST", None))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    assert_ne!(renewal["access_token"], token);
    assert_eq!(
        read(token, proof(&url, "GET", Some(token)))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    let next = renewal["access_token"].as_str().unwrap();
    read(next, proof(&url, "GET", Some(next)))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    restarted.stop().await.unwrap();
    let stored = fs::read(h.opts.state.join("t3-code.sqlite")).unwrap();
    let text = String::from_utf8_lossy(&stored);
    assert!(
        !text.contains(next)
            && !text.contains(token)
            && !text.contains(code["credential"].as_str().unwrap())
    );
}

mod external_mcp {
    use super::*;
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as b64};
    use sha2::{Digest, Sha256};

    struct Peer<'a> {
        h: &'a Harness,
        token: String,
        transport: String,
    }
    impl<'a> Peer<'a> {
        async fn connect(h: &'a Harness, cookie: &str, level: &str) -> Self {
            let mcp = h.url("/mcp");
            let meta = h
                .client
                .get(h.url("/.well-known/oauth-protected-resource/mcp"))
                .send()
                .await
                .unwrap()
                .json::<Value>()
                .await
                .unwrap();
            assert_eq!(meta["resource"], mcp);
            let callback = "http://127.0.0.1/t3code-peer-link";
            let client=h.client.post(h.url("/oauth/mcp/register")).json(&json!({
                "client_name":"Peer","software_id":"t3code-peer-link","redirect_uris":[callback],
            })).send().await.unwrap().error_for_status().unwrap().json::<Value>().await.unwrap();
            let pair = h
                .pair(cookie, json!({"access":level,"purpose":"peer-link"}))
                .await;
            let verifier = "a".repeat(64);
            let authorization = json!({"response_type":"code","client_id":client["client_id"],"redirect_uri":callback,"state":"unique",
                "code_challenge":b64.encode(Sha256::digest(&verifier)),"code_challenge_method":"S256","resource":mcp});
            let approve = |a: &str| {
                h.client
                    .post(h.url("/oauth/mcp/decision"))
                    .json(&json!({"authorization":authorization,
                "decision":{"_tag":"pairing-code","code":pair["credential"],"access":a}}))
            };
            if level != "full-access" {
                assert_eq!(
                    approve("full-access").send().await.unwrap().status(),
                    StatusCode::BAD_REQUEST
                );
            }
            let result = approve(level)
                .send()
                .await
                .unwrap()
                .error_for_status()
                .unwrap()
                .json::<Value>()
                .await
                .unwrap();
            assert_eq!(
                approve(level).send().await.unwrap().status(),
                StatusCode::BAD_REQUEST
            );
            let redirect = url::Url::parse(result["redirectTo"].as_str().unwrap()).unwrap();
            let query = redirect
                .query_pairs()
                .collect::<std::collections::HashMap<_, _>>();
            assert_eq!(query["iss"], h.url(""));
            assert_eq!(query["state"], "unique");
            let request = |proof: &str| {
                h.client.post(h.url("/oauth/mcp/token")).form(&[
                    ("grant_type", "authorization_code"),
                    ("client_id", client["client_id"].as_str().unwrap()),
                    ("code_verifier", proof),
                    ("code", &query["code"]),
                    ("redirect_uri", callback),
                    ("resource", &mcp),
                ])
            };
            assert_eq!(
                request(&"z".repeat(64)).send().await.unwrap().status(),
                StatusCode::BAD_REQUEST
            );
            let result = request(&verifier)
                .send()
                .await
                .unwrap()
                .error_for_status()
                .unwrap()
                .json::<Value>()
                .await
                .unwrap();
            assert_eq!(
                request(&verifier).send().await.unwrap().status(),
                StatusCode::BAD_REQUEST
            );
            let token = result["access_token"].as_str().unwrap().to_owned();
            assert_eq!(
                h.client
                    .post(h.url("/api/auth/websocket-ticket/rpc"))
                    .bearer_auth(&token)
                    .send()
                    .await
                    .unwrap()
                    .status(),
                StatusCode::UNAUTHORIZED
            );
            let init=h.client.post(&mcp).bearer_auth(&token).json(&json!({"jsonrpc":"2.0","id":1,"method":"initialize",
                "params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"Peer","version":"1"}}})).send().await.unwrap().error_for_status().unwrap();
            let transport = init.headers()["mcp-session-id"].to_str().unwrap().into();
            assert!(init.headers().contains_key("t3-link-expires-at"));
            assert_eq!(
                init.json::<Value>().await.unwrap()["result"]["protocolVersion"],
                "2025-06-18"
            );
            Self {
                h,
                token,
                transport,
            }
        }
        fn post(&self, session: &str, method: &str, params: Value) -> reqwest::RequestBuilder {
            self.h
                .client
                .post(self.h.url("/mcp"))
                .bearer_auth(&self.token)
                .header("mcp-session-id", session)
                .header("mcp-protocol-version", "2025-06-18")
                .header("t3-link-label", "test%20link")
                .json(&json!({"jsonrpc":"2.0","id":2,"method":method,"params":params}))
        }
        async fn tool(&self, name: &str, input: Value) -> Value {
            self.post(
                &self.transport,
                "tools/call",
                json!({"name":name,"arguments":input}),
            )
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json::<Value>()
            .await
            .unwrap()["result"]
                .clone()
        }
    }

    #[tokio::test]
    async fn permissions_follow_the_grant_and_stop_on_revocation() {
        let h = Harness::new().await;
        let cookie = h.login().await;
        h.server
            .workspace()
            .call(
                "server.updateSettings",
                json!({"patch":{"linkedEnvironmentsEnabled":true}}),
            )
            .await
            .unwrap();
        let a = Peer::connect(&h, &cookie, "approval-required").await;
        let b = Peer::connect(&h, &cookie, "approval-required").await;
        let c = Peer::connect(&h, &cookie, "read-only").await;
        assert_eq!(
            b.post(&a.transport, "ping", json!({}))
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::NOT_FOUND
        );
        let names = c
            .post(&c.transport, "tools/list", json!({}))
            .send()
            .await
            .unwrap()
            .json::<Value>()
            .await
            .unwrap();
        let names = names["result"]["tools"].as_array().unwrap();
        assert!(names.iter().any(|v| v["name"] == "t3_thread_read"));
        assert!(!names.iter().any(|v| v["name"] == "t3_thread_launch"));
        assert_eq!(
            a.tool(
                "t3_thread_launch",
                json!({"title":"bad","runtimeMode":"auto"})
            )
            .await["isError"],
            true
        );
        let launch = a
            .tool("t3_thread_launch", json!({"title":"Peer test"}))
            .await;
        let id = &launch["structuredContent"]["threadId"];
        assert!(id.is_string(), "{launch}");
        let change = json!({"threadId":id,"action":"pin"});
        assert_eq!(
            b.tool("t3_thread_organize", change.clone()).await["isError"],
            true
        );
        let pin = a.tool("t3_thread_organize", change).await;
        assert!(pin["isError"] != true && pin.is_object(), "{pin}");
        let read = c.tool("t3_thread_read", json!({"threadId":id})).await;
        assert!(read["structuredContent"].is_object(), "{read}");
        h.client
            .post(h.url("/oauth/mcp/revoke"))
            .form(&[("token", &a.token)])
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap();
        assert_eq!(
            a.post(&a.transport, "ping", json!({}))
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            b.post(&b.transport, "ping", json!({}))
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::OK
        );
        h.server
            .workspace()
            .call(
                "server.updateSettings",
                json!({"patch":{"linkedEnvironmentsEnabled":false}}),
            )
            .await
            .unwrap();
        assert_eq!(
            b.post(&b.transport, "ping", json!({}))
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::FORBIDDEN
        );
        h.server.stop().await.unwrap();
    }
}
