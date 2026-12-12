//! Pairing credentials are single-use. Persistent records contain digests,
//! session metadata and public key thumbprints. Socket tickets stay in memory.
use crate::{
    Host, Shared, WIRE,
    db::{Database, records},
    digest, id, required, timestamp,
};
use anyhow::{Context, Result, bail, ensure};
use axum::{
    Extension, Form, Json,
    extract::{OriginalUri, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::Mutex,
};
use time::{Duration, OffsetDateTime};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

pub(crate) mod access;
mod connect;
mod http;
pub(crate) mod oauth;
mod proof;
pub(crate) use http::{access_action, browser, exchange, logout, status, ticket};
use proof::Proof;

pub(crate) const STANDARD: &[&str] = &[
    "orchestration:read",
    "orchestration:operate",
    "settings:write",
    "providers:manage",
    "environment:maintain",
    "preview:operate",
    "diagnostics:read",
    "terminal:read",
    "terminal:operate",
    "source-control:write",
    "filesystem:read",
    "filesystem:write",
    "relay:read",
    "access:read",
    "access:write",
    "relay:write",
];
const ALPHABET: &[u8; 32] = b"23456789ABCDEFGHJKLMNPQRSTUVWXYZ";
const BROWSER: &str = "browser-session-cookie";
const BEARER: &str = "bearer-access-token";
const DPOP: &str = "dpop-access-token";
const PAIR: &str = "one-time-token";

pub fn secret() -> String {
    format!("{}{}", id(), id())
}

fn legacy(permissions: &[String]) -> Vec<&String> {
    permissions
        .iter()
        .filter(|s| {
            matches!(
                s.as_str(),
                "orchestration:read"
                    | "orchestration:operate"
                    | "terminal:operate"
                    | "access:read"
                    | "access:write"
                    | "relay:read"
                    | "relay:write"
            )
        })
        .collect()
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Session {
    pub id: String,
    method: String,
    subject: String,
    permissions: Vec<String>,
    pub expires: OffsetDateTime,
    issued: OffsetDateTime,
    renewal: Option<OffsetDateTime>,
    proof: Option<String>,
    client: Value,
    last: Option<OffsetDateTime>,
    #[serde(default)]
    access: Option<String>,
    #[serde(skip)]
    pub revoked: CancellationToken,
}

impl Session {
    pub(crate) fn active(&self) -> bool {
        !self.revoked.is_cancelled() && self.expires > OffsetDateTime::now_utc()
    }
    pub fn permits(&self, permission: &str) -> bool {
        self.active() && self.permissions.iter().any(|p| p == permission)
    }

    pub fn authorize(&self, method: &str) -> Result<(), Value> {
        let scope = WIRE["scopes"][method].as_str().unwrap_or("access:write");
        if self.permits(scope) && WIRE["scopes"].get(method).is_some() {
            return Ok(());
        }
        let legacy = match scope {
            "filesystem:read" | "diagnostics:read" => "orchestration:read",
            "terminal:read" => "terminal:operate",
            "settings:write"
            | "filesystem:write"
            | "source-control:write"
            | "providers:manage"
            | "preview:operate"
            | "environment:maintain" => "orchestration:operate",
            "relay:configure" => "relay:write",
            _ => scope,
        };
        Err(
            json!({"_tag":"EnvironmentAuthorizationError","message":format!("Permission required: {scope}"),
            "requiredPermission":scope,"requiredScope":legacy}),
        )
    }

    fn response(&self) -> Value {
        json!({"authenticated":true,"scopes":legacy(&self.permissions),"permissions":self.permissions,
            "sessionMethod":self.method,"sessionId":self.id,"expiresAt":timestamp(self.expires)})
    }

    fn summary(&self, current: Option<&str>, connected: bool) -> Value {
        json!({"sessionId":self.id,"scopes":legacy(&self.permissions),"permissions":self.permissions,"subject":self.subject,
            "method":self.method,"client":self.client,"issuedAt":timestamp(self.issued),"expiresAt":timestamp(self.expires),
            "lastConnectedAt":self.last.map(timestamp),"connected":connected,"current":current==Some(&self.id)})
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct Grant {
    id: String,
    subject: String,
    label: Option<String>,
    permissions: Vec<String>,
    created: OffsetDateTime,
    expires: OffsetDateTime,
    proof: Option<String>,
    waiting: bool,
    client: Option<Value>,
}

impl Grant {
    fn startup(token: &str) -> Self {
        let created = OffsetDateTime::now_utc();
        Self {
            id: digest(token),
            subject: "startup".into(),
            label: None,
            permissions: STANDARD
                .iter()
                .copied()
                .chain(["relay:configure"])
                .map(str::to_owned)
                .collect(),
            created,
            expires: created + Duration::minutes(10),
            proof: None,
            waiting: false,
            client: None,
        }
    }
    fn summary(&self) -> Value {
        let mut row = json!({"id":self.id,"subject":self.subject,"scopes":legacy(&self.permissions),"permissions":self.permissions,
            "createdAt":timestamp(self.created),"expiresAt":timestamp(self.expires)});
        if let Some(label) = &self.label {
            row["label"] = json!(label);
        }
        if self.waiting
            && let Some(key) = &self.proof
        {
            let mut request = json!({"verificationCode":access::device_code(key)});
            if let Some(client) = &self.client {
                request["client"] = client.clone();
            }
            row["connectDeviceRequest"] = request;
        }
        row
    }
}

#[derive(Default, Clone, Serialize, Deserialize)]
struct Book {
    #[serde(default)]
    codes: BTreeMap<String, oauth::Code>,
    grants: BTreeMap<String, Grant>,
    sessions: BTreeMap<String, Session>,
    devices: BTreeMap<String, Value>,
}
impl Book {
    /// Credentials removed on policy rollout must not become usable again
    /// after another restart. A startup URL, unlike a pairing code, can sign
    /// in a local browser; keep only sessions issued on a known local origin.
    fn restrict(&mut self, remote: bool, connect: bool) -> bool {
        let before =
            self.grants.len() + self.sessions.len() + self.codes.len() + self.devices.len();
        if !remote {
            self.grants.clear();
            self.codes.clear();
            self.sessions.retain(|_, session| {
                session.subject == "startup" && session.client["ipAddress"] == "127.0.0.1"
            });
        }
        if !remote || !connect {
            self.devices.clear();
            self.grants.retain(|_, g| g.subject != connect::CLOUD);
            self.sessions.retain(|_, s| s.subject != connect::CLOUD);
        }
        before != self.grants.len() + self.sessions.len() + self.codes.len() + self.devices.len()
    }

    fn purge(&mut self) {
        let now = OffsetDateTime::now_utc();
        self.grants.retain(|_, g| g.expires > now);
        self.codes.retain(|_, c| c.expires > now);
        self.sessions
            .retain(|_, s| s.renewal.unwrap_or(s.expires) > now);
    }
    fn insert(&mut self, session: Session) -> Result<(String, Session)> {
        ensure!(self.sessions.len() < 512, "Too many sessions");
        let key = secret();
        self.sessions.insert(digest(&key), session.clone());
        Ok((key, session))
    }
}

struct Ticket {
    session: Session,
    expires: OffsetDateTime,
    purpose: String,
}
struct Credentials {
    book: Book,
    tickets: HashMap<String, Ticket>,
    connections: HashMap<String, usize>,
    startup: Option<Grant>,
}

pub struct Auth {
    cookie: String,
    credentials: Mutex<Credentials>,
    pub changes: watch::Sender<u64>,
}

impl Auth {
    pub fn new(db: &Database, token: &str, port: u16) -> Result<Self> {
        let mut book = db
            .record("access", "book")?
            .map(serde_json::from_value::<Book>)
            .transpose()?
            .unwrap_or_default();
        book.purge();
        if book.restrict(
            crate::policy::client("remote"),
            crate::policy::allowed("connect"),
        ) {
            db.put("access", "book", &serde_json::to_value(&book)?)?;
        }
        let cookie = if port == 0 {
            format!("t3code_session_{}", &digest(&db.environment)[..12])
        } else {
            format!("t3code_session_{port}")
        };
        Ok(Self {
            cookie,
            credentials: Mutex::new(Credentials {
                book,
                startup: (port > 0).then(|| Grant::startup(token)),
                tickets: HashMap::new(),
                connections: HashMap::new(),
            }),
            changes: watch::channel(0).0,
        })
    }

    pub fn descriptor(&self) -> Value {
        json!({"policy":"loopback-browser","bootstrapMethods":[PAIR],"sessionMethods":[BROWSER,BEARER,DPOP],
            "sessionCookieName":self.cookie,"serverUpdateScope":"environment:maintain"})
    }

    fn changed(&self) {
        self.changes.send_modify(|v| *v = v.wrapping_add(1));
    }

    fn change<T>(
        &self,
        db: &Database,
        proof: Option<&Proof>,
        action: impl FnOnce(&mut Book) -> Result<T>,
    ) -> Result<T> {
        let mut c = self
            .credentials
            .lock()
            .map_err(|_| anyhow::anyhow!("Access unavailable"))?;
        let mut next = c.book.clone();
        if let Some(credential) = &c.startup {
            next.grants
                .insert(credential.id.clone(), credential.clone());
        }
        next.purge();
        let result = action(&mut next)?;
        let startup = c.startup.as_ref().and_then(|v| next.grants.remove(&v.id));
        db.edit_records(|conn| {
            if let Some(proof) = proof {
                proof.consume(conn)?;
            }
            records::put(conn, "access", "book", &serde_json::to_value(&next)?)
        })?;
        // Invalidate outstanding tickets and live sockets only after commit.
        for (key, old) in &c.book.sessions {
            if !next.sessions.contains_key(key) {
                old.revoked.cancel();
            }
        }
        c.tickets
            .retain(|_, t| t.session.active() && t.expires > OffsetDateTime::now_utc());
        c.startup = startup;
        c.book = next;
        self.changed();
        Ok(result)
    }

    fn issue(
        &self,
        host: &Host,
        token: &str,
        method: &str,
        requested: Option<&str>,
        proof: Option<&Proof>,
        mut client: Value,
    ) -> Result<(String, Session)> {
        let now = OffsetDateTime::now_utc();
        self.change(&host.database, proof, |book| {
            let key = access::grant_key(token);
            let mut grant = book.grants.remove(&key).context("Unknown pairing code")?;
            ensure!(
                !grant.subject.starts_with("mcp-approval:"),
                "Wrong audience"
            );
            if let Some(expected) = &grant.proof {
                ensure!(
                    proof.is_some_and(|p| p.thumbprint == *expected),
                    "Different proof key"
                );
            }
            if grant.subject == connect::CLOUD {
                let proof = proof.context("Connect requires a proof")?;
                ensure!(method == DPOP, "Connect requires DPoP");
                if grant.waiting {
                    grant.client = Some(client);
                    book.grants.insert(key, grant);
                    return Ok(None);
                }
                connect::trust(book, proof, &client);
            }
            ensure!(!grant.waiting, "Wrong audience");
            let permissions: Vec<String> = grant
                .permissions
                .into_iter()
                .filter(|permission| {
                    requested
                        .is_none_or(|scope| scope.split_ascii_whitespace().any(|v| v == permission))
                })
                .collect();
            ensure!(!permissions.is_empty(), "No granted permissions");
            if client["label"].is_null()
                && let Some(label) = grant.label
            {
                client["label"] = json!(label);
            }
            let renewal =
                (method == DPOP && grant.subject == PAIR).then_some(now + Duration::days(30));
            let expires = now
                + if method == BROWSER {
                    Duration::days(30)
                } else {
                    Duration::hours(1)
                };
            book.insert(Session {
                id: id(),
                method: method.into(),
                subject: grant.subject,
                permissions,
                expires,
                issued: now,
                proof: proof.map(|p| p.thumbprint.clone()),
                client,
                last: None,
                renewal,
                access: None,
                revoked: CancellationToken::new(),
            })
            .map(Some)
        })?
        .context(connect::PENDING)
    }

    fn renew(&self, host: &Host, token: &str, proof: &Proof) -> Result<(String, Session)> {
        self.change(&host.database, Some(proof), |book| {
            let mut session = book
                .sessions
                .remove(&digest(token))
                .context("Unknown session")?;
            ensure!(
                session.renewal.is_some()
                    && session.method == DPOP
                    && session.proof.as_deref() == Some(&proof.thumbprint),
                "Not renewable"
            );
            let now = OffsetDateTime::now_utc();
            session.renewal = Some(now + Duration::days(30));
            session.expires = now + Duration::hours(1);
            session.revoked = CancellationToken::new();
            book.insert(session)
        })
    }

    pub(crate) fn authenticate(
        &self,
        host: &Host,
        headers: &HeaderMap,
        method: &str,
        url: &str,
    ) -> Option<Session> {
        let (token, kind) = if let Some(header) = headers.get(header::AUTHORIZATION) {
            let (scheme, token) = header.to_str().ok()?.split_once(' ')?;
            let kind = if scheme.eq_ignore_ascii_case("Bearer") {
                BEARER
            } else if scheme.eq_ignore_ascii_case("DPoP") {
                DPOP
            } else {
                return None;
            };
            (token, kind)
        } else {
            let cookie = headers.get(header::COOKIE)?.to_str().ok()?;
            (
                cookie.split(';').find_map(|pair| {
                    let (k, v) = pair.trim().split_once('=')?;
                    (k == self.cookie).then_some(v)
                })?,
                BROWSER,
            )
        };
        let session = self
            .credentials
            .lock()
            .ok()?
            .book
            .sessions
            .get(&digest(token))?
            .clone();
        if session.access.is_some() || session.method != kind || !session.active() {
            return None;
        }
        if kind == DPOP {
            let proof = proof::check(
                headers.get("dpop")?.to_str().ok()?,
                method,
                url,
                Some(token),
            )?;
            if session.proof.as_ref() != Some(&proof.thumbprint) {
                return None;
            }
            host.database.edit_records(|db| proof.consume(db)).ok()?;
        } else if headers.contains_key("dpop") {
            return None;
        }
        Some(session)
    }

    pub fn socket(
        &self,
        direct: Option<Extension<Session>>,
        ticket: Option<&str>,
        purpose: &str,
    ) -> Option<Session> {
        if let Some(token) = ticket {
            let ticket = self
                .credentials
                .lock()
                .ok()?
                .tickets
                .remove(&digest(token))?;
            return (ticket.expires > OffsetDateTime::now_utc()
                && ticket.session.active()
                && ticket.purpose == purpose)
                .then_some(ticket.session);
        }
        direct
            .map(|v| v.0)
            .filter(|s| s.active() && s.method != DPOP)
    }

    pub fn connection(host: &Shared, session: &Session) -> Result<Connection> {
        let mut c = host
            .auth
            .credentials
            .lock()
            .map_err(|_| anyhow::anyhow!("Access unavailable"))?;
        let stored = c
            .book
            .sessions
            .values_mut()
            .find(|s| s.id == session.id && s.active())
            .context("Session revoked")?;
        stored.last = Some(OffsetDateTime::now_utc());
        *c.connections.entry(session.id.clone()).or_default() += 1;
        host.auth.changed();
        Ok(Connection(host.clone(), session.id.clone()))
    }
}

pub struct Connection(Shared, String);
impl Drop for Connection {
    fn drop(&mut self) {
        if let Ok(mut c) = self.0.auth.credentials.lock()
            && let Some(count) = c.connections.get_mut(&self.1)
        {
            *count = count.saturating_sub(1);
            if *count == 0 {
                c.connections.remove(&self.1);
                self.0.auth.changed();
            }
        }
    }
}
