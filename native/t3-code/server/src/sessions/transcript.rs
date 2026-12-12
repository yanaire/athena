use super::*;
use std::collections::VecDeque;

const MAX_MESSAGES: usize = 200;
const MAX_HISTORY: usize = 32 * 1024 * 1024;
const MAX_LINE: u64 = 8 * 1024 * 1024;

pub(super) struct History {
    pub native: String,
    pub model: String,
    pub title: String,
    pub updated: String,
    pub messages: Vec<Message>,
    pub omitted: usize,
}
pub(super) struct Message {
    pub user: bool,
    pub at: String,
    pub text: String,
}
struct Record {
    entry: String,
    parent: String,
    source: &'static str,
    turn: String,
    message: Option<Message>,
}
#[derive(Default)]
struct Reader {
    records: VecDeque<Record>,
    size: usize,
    omitted: usize,
    first: Option<Message>,
    lines: usize,
    native: String,
    model: String,
    name: String,
    custom: String,
    synthetic: bool,
    real_reply: bool,
}
fn at(v: &Value, fallback: &str) -> String {
    time::OffsetDateTime::parse(
        s(v, "timestamp"),
        &time::format_description::well_known::Rfc3339,
    )
    .map(|v| timestamp(v.to_offset(time::UtcOffset::UTC)))
    .unwrap_or_else(|_| fallback.into())
}
fn body(content: &Value) -> String {
    if let Some(text) = content.as_str() {
        return text.trim().into();
    }
    content
        .as_array()
        .into_iter()
        .flatten()
        .filter(|b| matches!(s(b, "type"), "text" | "input_text" | "output_text"))
        .map(|b| s(b, "text"))
        .filter(|t| !t.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}
fn claude_input(mut text: &str) -> String {
    for tag in [
        "local-command-caveat",
        "local-command-stdout",
        "local-command-stderr",
        "bash-stdout",
        "bash-stderr",
    ] {
        if text.starts_with(&format!("<{tag}>")) {
            text = text
                .split_once(&format!("</{tag}>"))
                .map_or("", |v| v.1.trim_start());
        }
    }
    if text.starts_with("<command-") {
        let field = |tag: &str| {
            text.split_once(&format!("<{tag}>"))
                .and_then(|v| v.1.split_once(&format!("</{tag}>")))
                .map(|v| v.0.trim())
                .unwrap_or("")
        };
        return format!("{} {}", field("command-name"), field("command-args"))
            .trim()
            .into();
    }
    if let Some(cmd) = text
        .strip_prefix("<bash-input>")
        .and_then(|s| s.strip_suffix("</bash-input>"))
    {
        return format!("!{cmd}");
    }
    text.trim().into()
}
fn title(mut request: &str) -> String {
    for _ in 0..16 {
        request = request.trim_start();
        if request.starts_with("# AGENTS.md instructions")
            || request.starts_with("## My request for Codex:")
        {
            request = request.split_once('\n').map_or("", |v| v.1);
            continue;
        }
        let Some(tag) = [
            "environment_context",
            "user_instructions",
            "INSTRUCTIONS",
            "recommended_plugins",
            "in-app-browser-context",
            "external_codex_apps_open_page",
        ]
        .into_iter()
        .find(|t| request.starts_with(&format!("<{t}"))) else {
            break;
        };
        let Some((_, rest)) = request.split_once(&format!("</{tag}>")) else {
            break;
        };
        request = rest;
    }
    request
        .trim()
        .lines()
        .next()
        .unwrap_or("")
        .chars()
        .take(100)
        .collect()
}
fn set(dst: &mut String, text: &str) {
    if !text.is_empty() && !text.contains('\0') && text.len() <= 2048 {
        *dst = text.to_owned();
    }
}
impl Reader {
    fn ingest(&mut self, driver: &str, row: &Value, fallback: &str) {
        let kind = s(row, "type");
        let msg = &row["message"];
        let payload = &row["payload"];
        let mut turn = String::new();
        let (source, user, text) = match driver {
            "codex" => match (kind, s(payload, "type")) {
                ("session_meta", _) => {
                    set(&mut self.native, s(payload, "session_id"));
                    set(&mut self.native, s(payload, "id"));
                    return;
                }
                ("turn_context", _) => {
                    set(&mut self.model, s(payload, "model"));
                    return;
                }
                ("event_msg", "user_message") => {
                    set(&mut turn, s(payload, "turn_id"));
                    ("event", true, s(payload, "message").to_owned())
                }
                ("response_item", "message")
                    if matches!(s(payload, "role"), "user" | "assistant") =>
                {
                    let metadata = &payload["internal_chat_message_metadata_passthrough"];
                    if let Some(v) = metadata
                        .as_str()
                        .and_then(|t| serde_json::from_str::<Value>(t).ok())
                    {
                        set(&mut turn, s(&v, "turn_id"));
                    } else {
                        set(&mut turn, s(metadata, "turn_id"));
                    }
                    (
                        "response",
                        payload["role"] == "user",
                        body(&payload["content"]),
                    )
                }
                _ => return,
            },
            "claudeAgent" => {
                if ["isSidechain", "isMeta", "isCompactSummary"]
                    .iter()
                    .any(|k| row[*k] == true)
                {
                    return;
                }
                set(&mut self.native, s(row, "sessionId"));
                set(&mut self.name, s(row, "aiTitle"));
                if row["customTitle"].is_string() {
                    self.custom = s(row, "customTitle").chars().take(256).collect();
                }
                if !matches!(kind, "user" | "assistant") {
                    return;
                }
                let mut text = body(&msg["content"]);
                if kind == "user" {
                    text = claude_input(&text);
                } else if msg["model"] == "<synthetic>" {
                    self.synthetic = true;
                } else {
                    set(&mut self.model, s(msg, "model"));
                    self.real_reply |= !text.is_empty();
                }
                ("claude", kind == "user", text)
            }
            _ => {
                if kind == "session" {
                    return;
                }
                if kind == "session_info" {
                    self.name = s(row, "name").chars().take(256).collect();
                }
                if kind == "model_change" {
                    set(&mut self.model, s(row, "modelId"));
                }
                let role = s(msg, "role");
                let text = if kind == "message" && matches!(role, "user" | "assistant") {
                    body(&msg["content"])
                } else {
                    String::new()
                };
                ("pi", role == "user", text)
            }
        };
        if text.is_empty() && source != "pi" {
            return;
        }
        if user && driver == "codex" {
            let mut duplicate = None;
            for (i, record) in self.records.iter().enumerate().rev() {
                let Some(m) = &record.message else { continue };
                if !m.user {
                    break;
                }
                if record.source != source
                    && (text.trim() == m.text.trim() || !turn.is_empty() && record.turn == turn)
                {
                    if source == "response" {
                        return;
                    }
                    duplicate = Some(i);
                    break;
                }
            }
            if let Some(i) = duplicate
                && let Some(old) = self.records.remove(i).and_then(|r| r.message)
            {
                self.size -= old.text.len();
            }
        }
        self.size += text.len();
        let message = (!text.is_empty()).then(|| Message {
            user,
            at: at(row, fallback),
            text,
        });
        let short = |k| s(row, k).chars().take(128).collect();
        self.records.push_back(Record {
            source,
            entry: short("id"),
            parent: short("parentId"),
            turn,
            message,
        });
        let max = if driver == "pi" { 100000 } else { MAX_MESSAGES };
        while self.size > MAX_HISTORY || self.records.len() > max {
            let Some(record) = self.records.pop_front() else {
                break;
            };
            if let Some(m) = record.message {
                self.size -= m.text.len();
                if m.user && self.first.is_none() && driver != "pi" {
                    self.first = Some(m);
                } else {
                    self.omitted += 1;
                }
            }
        }
    }

    fn finish(mut self, entry: &File) -> Result<History> {
        if entry.driver == "pi" {
            self.native = entry
                .path
                .to_str()
                .context("Invalid Pi session path")?
                .to_owned();
            if let Some(leaf) = self.records.back().filter(|r| !r.entry.is_empty()) {
                let mut key = leaf.entry.clone();
                let mut links = self
                    .records
                    .iter()
                    .filter(|r| !r.entry.is_empty())
                    .map(|r| (r.entry.clone(), r.parent.clone()))
                    .collect::<HashMap<_, _>>();
                let mut selected = HashSet::new();
                while let Some(parent) = links.remove(&key) {
                    selected.insert(key);
                    key = parent;
                }
                self.records.retain(|r| selected.contains(&r.entry));
            }
        } else if entry.driver == "claudeAgent" {
            if self.native.is_empty() {
                self.native = entry
                    .path
                    .file_stem()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned();
            }
            let identity = uuid::Uuid::parse_str(&self.native)?;
            ensure!(
                identity.get_variant() == uuid::Variant::RFC4122
                    && (1..=8).contains(&identity.get_version_num()),
                "Unresumable Claude session"
            );
            ensure!(self.real_reply || !self.synthetic, "Local error only");
        }
        ensure!(
            !self.native.is_empty() && !self.native.starts_with('-') && self.native.len() <= 4096,
            "Missing session ID"
        );
        let mut messages = self
            .first
            .into_iter()
            .chain(self.records.into_iter().filter_map(|m| m.message))
            .collect::<VecDeque<_>>();
        let first = messages
            .iter()
            .position(|v| v.user)
            .context("Missing user message")?;
        let mut derived = messages
            .iter()
            .filter(|v| v.user)
            .map(|m| title(&m.text))
            .find(|s| !s.is_empty())
            .unwrap_or_default();
        if entry.driver == "claudeAgent"
            && derived.starts_with('/')
            && !derived.contains(' ')
            && !self.real_reply
        {
            bail!("Bare command");
        }
        if derived.is_empty() {
            derived = "Imported conversation".into();
        }
        if messages.len() > MAX_MESSAGES {
            let user = messages.remove(first).unwrap();
            self.omitted += messages.len() + 1 - MAX_MESSAGES;
            messages.drain(..messages.len() + 1 - MAX_MESSAGES);
            messages.push_front(user);
        }
        if self.model.is_empty() {
            self.model = providers::default_model(&entry.driver);
        }
        let title = if !self.custom.is_empty() {
            self.custom
        } else if !self.name.is_empty() {
            self.name
        } else {
            derived
        };
        Ok(History {
            native: self.native,
            model: self.model,
            title,
            updated: as_time(entry.modified),
            messages: messages.into(),
            omitted: self.omitted,
        })
    }
}

struct Loader<'a> {
    entry: &'a File,
    catalog: &'a Catalog,
    budget: &'a mut u64,
    seen: HashSet<PathBuf>,
    acc: Reader,
    fallback: String,
}
impl Loader<'_> {
    fn collect(&mut self, path: &Path, until: Option<u64>) -> Result<()> {
        let file = self.entry;
        ensure!(
            self.seen.len() < 24 && self.seen.insert(path.to_owned()),
            "Cyclic history base"
        );
        let stamp = (path == file.path).then_some(file.fingerprint.as_str());
        let reader = discover::reader(path, &file.home, stamp)?;
        let max = until.unwrap_or(*self.budget).min(*self.budget);
        let mut lines = BufReader::new(reader.take(max));
        let mut bytes = Vec::new();
        let mut total = 0u64;
        let mut first = true;
        loop {
            bytes.clear();
            let n = (&mut lines)
                .take(MAX_LINE + 1)
                .read_until(b'\n', &mut bytes)? as u64;
            if n == 0 {
                break;
            }
            self.acc.lines += 1;
            ensure!(self.acc.lines <= 100000, "Transcript record limit reached");
            let extra = if n > MAX_LINE && !bytes.ends_with(b"\n") {
                lines.skip_until(b'\n')? as u64
            } else {
                0
            };
            total += n + extra;
            ensure!(*self.budget >= n + extra, "Import read limit reached");
            *self.budget -= n + extra;
            if n > MAX_LINE {
                self.acc.omitted += 1;
                continue;
            }
            let Ok(row) = serde_json::from_slice::<Value>(&bytes) else {
                continue;
            };
            if first && file.driver == "codex" && row["type"] == "session_meta" {
                first = false;
                let base = &row["payload"]["history_base"];
                if let (Some(key), Some(offset)) =
                    (base["thread_id"].as_str(), base["end_byte_offset"].as_u64())
                    && offset > 0
                {
                    let path = self
                        .catalog
                        .rollouts
                        .get(&(file.instance.clone(), key.to_owned()))
                        .context("Missing history base")?;
                    self.collect(path, Some(offset))?;
                }
            }
            self.acc.ingest(&file.driver, &row, &self.fallback);
        }
        ensure!(until.is_none_or(|n| n == total), "Incomplete history base");
        Ok(())
    }
}
pub(super) fn load(entry: &File, catalog: &Catalog, budget: &mut u64) -> Result<History> {
    let mut load = Loader {
        entry,
        catalog,
        budget,
        seen: HashSet::new(),
        acc: Reader::default(),
        fallback: as_time(entry.modified),
    };
    load.collect(&entry.path, None)?;
    ensure!(
        discover::signature(&entry.path.symlink_metadata()?) == entry.fingerprint,
        "Transcript changed during import"
    );
    load.acc.finish(entry)
}
