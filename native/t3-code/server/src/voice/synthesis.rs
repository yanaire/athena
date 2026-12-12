use super::*;
use crate::auth::Session;
use engine::Lease;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Instant,
};
use tokio::sync::watch;

#[derive(Default)]
pub struct Jobs(Mutex<HashMap<String, Arc<Job>>>);
#[derive(Default)]
struct Progress {
    audio: Vec<axum::body::Bytes>,
    words: Vec<Value>,
    levels: Vec<Value>,
    seconds: f64,
    done: bool,
    failed: bool,
    total: usize,
}
pub struct Job {
    owner: Session,
    started: Instant,
    progress: Mutex<Progress>,
    signal: watch::Sender<u64>,
}
impl Job {
    fn active(&self) -> bool {
        self.owner.active() && self.started.elapsed().as_secs() < 1800
    }
    fn notify(&self) {
        self.signal.send_modify(|n| *n += 1);
    }
    fn append(&self, part: Part, bytes: Vec<u8>) -> Result<()> {
        let mut p = self.progress.lock().unwrap();
        ensure!(
            self.active() && p.total + bytes.len() <= 24 * 1024 * 1024,
            "Voice stream expired"
        );
        p.total += bytes.len();
        let offset = p.seconds;
        for mut word in part.words {
            for key in ["startSeconds", "endSeconds"] {
                word[key] = json!(word[key].as_f64().unwrap_or(0.) + offset);
            }
            p.words.push(word);
        }
        for (i, block) in part.samples.chunks(codec::RATE as usize / 20).enumerate() {
            let level = (block.iter().map(|x| x * x).sum::<f32>() / block.len() as f32).sqrt();
            p.levels
                .push(json!({"seconds":offset+i as f64/20.,"level":(level*4.).min(1.)}));
        }
        p.seconds += part.samples.len() as f64 / codec::RATE as f64;
        p.audio.push(bytes.into());
        drop(p);
        self.notify();
        Ok(())
    }

    // Stream MP3 frames as each utterance finishes. Re-open reads from
    // the retained prefix, without a second provider charge.
    pub fn audio(self: Arc<Self>, at: f64) -> axum::body::Body {
        let changes = self.signal.subscribe();
        let skip = if at.is_finite() && at > 0. {
            (at * 8000. / 192.).floor().min(1_000_000.) as usize * 192
        } else {
            0
        };
        let stream = futures_util::stream::try_unfold(
            (self, changes, 0usize, skip),
            |(job, mut changes, mut index, mut skip)| async move {
                loop {
                    if !job.active() {
                        return Ok(None);
                    }
                    changes.borrow_and_update();
                    let (bytes, done, failed) = {
                        let progress = job.progress.lock().unwrap();
                        (
                            progress.audio.get(index).cloned(),
                            progress.done,
                            progress.failed,
                        )
                    };
                    if let Some(bytes) = bytes {
                        index += 1;
                        if skip >= bytes.len() {
                            skip -= bytes.len();
                            continue;
                        }
                        return Ok(Some((bytes.slice(skip..), (job, changes, index, 0))));
                    }
                    if failed {
                        return Err(std::io::Error::other("Speech playback failed"));
                    }
                    if done {
                        return Ok(None);
                    }
                    tokio::select! {
                        _=job.owner.revoked.cancelled()=>return Ok(None),
                        changed=tokio::time::timeout(Duration::from_secs(150),changes.changed())=>if !matches!(changed,Ok(Ok(()))){return Ok(None)},
                    }
                }
            },
        );
        axum::body::Body::from_stream(stream)
    }
    async fn timings(&self, request: &Value) -> Result<Value> {
        let after = request["after"]
            .as_u64()
            .context("Missing speech position")? as usize;
        let levels = request["levelsAfter"].as_u64().map(|n| n as usize);
        let mut changes = self.signal.subscribe();
        let wait = {
            let state = self.progress.lock().unwrap();
            !state.done
                && after >= state.words.len()
                && levels.is_none_or(|n| n >= state.levels.len())
        };
        if wait {
            let _ = tokio::time::timeout(Duration::from_secs(2), changes.changed()).await;
        }
        ensure!(self.active(), "Expired speech stream");
        let state = self.progress.lock().unwrap();
        let mut data = json!({"words":state.words.get(after..).unwrap_or(&[]),"done":state.done});
        if let Some(from) = levels {
            data["levels"] = json!(state.levels.get(from..).unwrap_or(&[]));
        }
        if state.done && !state.failed {
            data["durationSeconds"] = json!(state.seconds);
        }
        Ok(data)
    }
}
impl Jobs {
    pub fn prune(&self) {
        self.0.lock().unwrap().retain(|_, job| job.active());
    }
    pub fn get(&self, token: &str) -> Option<Arc<Job>> {
        self.0
            .lock()
            .unwrap()
            .get(token)
            .filter(|j| j.active())
            .cloned()
    }
    pub async fn timings(&self, caller: &Session, input: &Value) -> Result<Value> {
        let job = self
            .get(required(input, "token")?)
            .filter(|j| j.owner.id == caller.id)
            .context("Unknown voice stream")?;
        job.timings(input).await
    }
    pub fn start(
        &self,
        host: &Shared,
        caller: &Session,
        provider: &str,
        input: &Value,
    ) -> Result<Value> {
        validate(provider, input)?;
        if provider == "local" {
            let model = store::model(required(input, "model")?, true)?;
            ensure!(store::installed(host, model)?, "Download this voice first");
        } else if cloud::keys(host)?[provider] != true {
            return Err(cloud::Failure("missing-key").into());
        }
        self.prune();
        let token = crate::auth::secret();
        let job = Arc::new(Job {
            owner: caller.clone(),
            started: Instant::now(),
            progress: Mutex::new(Progress::default()),
            signal: watch::channel(0).0,
        });
        let mut all = self.0.lock().unwrap();
        let active = all
            .values()
            .filter(|j| !j.progress.lock().unwrap().done)
            .count();
        ensure!(active < 4, "Speech engine busy");
        if all.len() >= 10
            && let Some(oldest) = all
                .iter()
                .filter(|(_, j)| j.progress.lock().unwrap().done)
                .min_by_key(|(_, j)| j.started)
                .map(|(k, _)| k.clone())
        {
            all.remove(&oldest);
        }
        all.insert(token.clone(), job.clone());
        let host = host.clone();
        let input = input.clone();
        let provider = provider.to_owned();
        tokio::spawn(async move {
            let rendering = render(&host, &provider, &input, |part| {
                let job = job.clone();
                async move {
                    let (part, bytes) = tokio::task::spawn_blocking(move || -> Result<_> {
                        let bytes = codec::mp3(&part.samples)?;
                        Ok((part, bytes))
                    })
                    .await??;
                    job.append(part, bytes)
                }
            });
            let failed = tokio::select! {
                _=job.owner.revoked.cancelled()=>true,
                _=host.shutdown.cancelled()=>true,
                result=rendering=>result.is_err(),
            };
            let mut p = job.progress.lock().unwrap();
            p.done = true;
            p.failed = failed;
            drop(p);
            job.notify();
        });
        Ok(json!({"token":token}))
    }
}

fn validate(provider: &str, input: &Value) -> Result<()> {
    ensure!(
        matches!(provider, "local" | "xai" | "elevenlabs" | "openrouter"),
        "Invalid speech provider"
    );
    let text = required(input, "text")?;
    let size = text.encode_utf16().count();
    ensure!(
        size <= 32000 && input["from"].as_u64().unwrap_or(0) < size as u64,
        "Invalid speech text"
    );
    ensure!(
        input["model"].as_str().is_some_and(|s| s.len() <= 640)
            && input["voice"].as_str().is_some_and(|s| s.len() <= 640),
        "Invalid voice"
    );
    ensure!(
        input["speed"]
            .as_f64()
            .is_some_and(|v| (0.7..=1.5).contains(&v)),
        "Invalid speech speed"
    );
    ensure!(
        (2..=16).contains(&required(input, "language")?.len()),
        "Invalid speech language"
    );
    Ok(())
}

pub async fn prepare(host: &Shared, id: &str) -> Result<()> {
    let slot = if id == "word-timing" {
        &host.voice.align
    } else {
        &host.voice.tts
    };
    slot.open(host, id, true, "auto").await?.release(600);
    Ok(())
}

struct Local<'a> {
    lease: Lease<'a>,
    request: Value,
    clip: Vec<f32>,
    supertonic: bool,
}
impl<'a> Local<'a> {
    async fn start(host: &'a Shared, input: &Value) -> Result<Self> {
        let id = required(input, "model")?;
        ensure!(id != "word-timing", "Select a voice model");
        let model = store::model(id, true)?;
        let lease = host.voice.tts.open(host, id, true, "auto").await?;
        let voice = model["voices"]
            .as_array()
            .and_then(|list| {
                list.iter()
                    .find(|v| v["id"] == input["voice"])
                    .or_else(|| list.first())
            })
            .context("No voice")?;
        let mut options = model.get("options").cloned().unwrap_or(json!({}));
        let mut clip = Vec::new();
        let mut rate = 16000;
        if let Some(file) = voice.get("file").or_else(|| voice["clip"].get("file")) {
            let host = host.clone();
            let path = tokio::task::spawn_blocking(move || store::verified(&host, file)).await??;
            if let Some(spoken) = voice.get("clip") {
                (clip, rate) = codec::decode(tokio::fs::read(path).await?)?;
                if let Some(k) = model["clipText"].as_str() {
                    options[k] = spoken["text"].clone();
                }
            } else {
                options["voice_embedding_file"] = json!(path);
            }
        } else if model["voiceOption"] != false {
            options["voice_id"] = voice["id"].clone();
        }
        if model["appliesSpeed"] == true {
            options["speed"] = json!(input["speed"].to_string());
        }
        let language = if model["takesLanguage"] == false {
            None
        } else {
            engine::language(&lease.caps()["languages"], required(input, "language")?)
        };
        let request = json!({"op":"speak","options":options,"language":language,"rate":rate});
        Ok(Self {
            lease,
            request,
            clip,
            supertonic: model["speakable"] == "supertonic",
        })
    }
    async fn part(&mut self, text: &str) -> Result<Vec<f32>> {
        let mut text = if self.supertonic {
            text.replace(['—', '–'], "-")
                .replace(['“', '”'], "\"")
                .replace(['’', '‘'], "'")
        } else {
            text.to_string()
        };
        for _ in 0..12 {
            self.request["text"] = json!(text);
            match self.lease.call(&self.request, &self.clip).await {
                Ok((meta, pcm)) => {
                    return codec::convert(
                        &pcm,
                        meta["rate"].as_u64().context("Missing synthesis rate")? as u32,
                        codec::RATE,
                    );
                }
                Err(e) => {
                    let msg = e.to_string();
                    let ch = msg
                        .split_once("no entry for codepoint ")
                        .and_then(|(_, v)| v.split(|c: char| !c.is_ascii_digit()).next())
                        .and_then(|n| n.parse().ok())
                        .and_then(char::from_u32);
                    if let Some(ch) = ch
                        && text.contains(ch)
                    {
                        text = text.replace(ch, " ");
                    } else {
                        return Err(e);
                    }
                }
            }
        }
        bail!("Text contains too many unsupported characters")
    }
}

fn sentences(text: &str, limit: usize) -> Vec<(usize, &str)> {
    let mut result = Vec::new();
    let mut start = 0;
    let mut offset = 0;
    let mut len = 0;
    let mut split = None;
    for (byte, ch) in text.char_indices() {
        len += ch.len_utf16();
        let end = byte + ch.len_utf8();
        let boundary = matches!(ch, '\n' | '。' | '！' | '？')
            || (matches!(ch, '.' | '!' | '?') && text[end..].starts_with(char::is_whitespace));
        if ch.is_whitespace() {
            split = Some(end);
        }
        if len >= limit || boundary {
            let cut = if boundary {
                end
            } else {
                split.filter(|s| *s > start).unwrap_or(end)
            };
            let line = &text[start..cut];
            if !line.trim().is_empty() {
                result.push((offset, line));
            }
            offset += line.encode_utf16().count();
            start = cut;
            split = None;
            len = text[cut..end].encode_utf16().count();
        }
    }
    if !text[start..].trim().is_empty() {
        result.push((offset, &text[start..]));
    }
    result
}
fn spans(line: &str) -> Vec<(usize, usize, &str)> {
    static TOKEN: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"[\p{Han}\p{Hiragana}\p{Katakana}]|[\p{L}\p{M}\p{N}]+(?:['’\-][\p{L}\p{M}\p{N}]+)*|[^\s]").unwrap()
    });
    let mut out = vec![];
    for m in TOKEN.find_iter(line) {
        if m.as_str().chars().any(char::is_alphanumeric) {
            let a = line[..m.start()].encode_utf16().count();
            out.push((a, a + m.as_str().encode_utf16().count(), m.as_str()));
        }
    }
    out
}
struct Part {
    samples: Vec<f32>,
    words: Vec<Value>,
}
fn timed(
    line: &str,
    offset: usize,
    from: usize,
    mut samples: Vec<f32>,
    characters: &[[f64; 2]],
    aligned: &[Value],
) -> Part {
    let duration = samples.len() as f64 / codec::RATE as f64;
    let len = line.encode_utf16().count().max(1) as f64;
    let mut words = vec![];
    let mut skip = 0.;
    for (index, (start, end, _)) in spans(line).into_iter().enumerate() {
        if offset + start < from {
            continue;
        }
        let (a, b) = if let (Some(x), Some(y)) = (characters.get(start), characters.get(end - 1)) {
            (x[0], y[1])
        } else if let Some(w) = aligned.get(index) {
            (
                w["startSeconds"].as_f64().unwrap_or(0.),
                w["endSeconds"].as_f64().unwrap_or(duration),
            )
        } else {
            (duration * start as f64 / len, duration * end as f64 / len)
        };
        if from > offset && words.is_empty() {
            skip = a.clamp(0., duration);
        }
        words.push(json!({"start":start+offset,"end":end+offset,
            "startSeconds":a.clamp(skip,duration)-skip,"endSeconds":b.clamp(skip,duration)-skip}));
    }
    if from > offset && words.is_empty() {
        samples.clear();
    }
    samples.drain(..(skip * codec::RATE as f64).floor() as usize);
    Part { samples, words }
}
async fn render<F, Fut>(host: &Shared, provider: &str, input: &Value, mut emit: F) -> Result<()>
where
    F: FnMut(Part) -> Fut,
    Fut: std::future::Future<Output = Result<()>>,
{
    validate(provider, input)?;
    let mut engine = if provider == "local" {
        Some(Local::start(host, input).await?)
    } else {
        None
    };
    let mut align = if provider != "elevenlabs"
        && store::installed(host, store::model("word-timing", true)?)?
    {
        host.voice
            .align
            .open(host, "word-timing", true, "auto")
            .await
            .ok()
    } else {
        None
    };
    let from = input["from"].as_u64().unwrap_or(0) as usize;
    for (offset, line) in sentences(
        required(input, "text")?,
        if provider == "local" { 215 } else { 980 },
    ) {
        if offset + line.encode_utf16().count() <= from {
            continue;
        }
        let (samples, characters) = if let Some(local) = engine.as_mut() {
            (local.part(line).await?, vec![])
        } else {
            cloud::speak(host, provider, input, line).await?
        };
        let mut aligned = vec![];
        if let Some(worker) = align.as_mut() {
            let text = spans(line)
                .into_iter()
                .map(|t| t.2)
                .collect::<Vec<_>>()
                .join(" ");
            let pcm = codec::convert(&samples, codec::RATE, 16000)?;
            if let Ok((reply, _)) = worker
                .call(&json!({"op":"align","text":text,"rate":16000}), &pcm)
                .await
            {
                aligned = reply["words"].as_array().cloned().unwrap_or_default();
            } else {
                align = None;
            }
        }
        let part = timed(line, offset, from, samples, &characters, &aligned);
        if !part.samples.is_empty() {
            emit(part).await?;
        }
    }
    if let Some(e) = engine {
        e.lease.release(600);
    }
    if let Some(a) = align {
        a.release(600);
    }
    Ok(())
}
pub async fn native(
    host: &Shared,
    provider: &str,
    input: &Value,
    output: tokio::sync::mpsc::Sender<(Vec<f32>, Vec<Value>)>,
) -> Result<()> {
    render(host, provider, input, |part| {
        let sender = output.clone();
        async move {
            sender
                .send((part.samples, part.words))
                .await
                .context("Voice playback stopped")
        }
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn offsets_include_emojis_and_seeking_keeps_source_positions() {
        let text = "😀 Rust 한글. Next line.";
        let parts = sentences(text, 200);
        assert_eq!(parts[1].0, 11);
        let part = timed(parts[0].1, 0, 8, vec![0.; 24000], &[], &[]);
        assert_eq!(part.words[0]["start"], 8);
        assert_eq!(part.words[0]["end"], 10);
        assert_eq!(part.words[0]["startSeconds"], 0.0);
        assert!(part.samples.len() < 9000);
    }
}
