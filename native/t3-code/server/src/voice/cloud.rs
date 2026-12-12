//! Cloud dictation is selected per recording. No local recognition error
//! retries against a cloud provider.
use super::*;
use crate::{
    auth::{Session, secret},
    vault,
};
use base64::{
    Engine,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use reqwest::{
    Client, RequestBuilder, Response,
    multipart::{Form, Part},
};
use sha2::{Digest, Sha256};
use std::{collections::HashMap, sync::Mutex, time::Instant};
use url::Url;

const SERVICES: [&str; 4] = ["openai", "xai", "openrouter", "elevenlabs"];
const ROUTER: &str = "openrouter";
const LOGIN: &str = "https://openrouter.ai/auth";
pub const CALLBACK: &str = "/api/voice/cloud/openrouter/callback";

#[derive(Debug)]
pub struct Failure(pub &'static str);
impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Speech provider: {}", self.0)
    }
}
impl std::error::Error for Failure {}
fn unavailable<T>(_: T) -> Failure {
    Failure("unavailable")
}
fn name(provider: &str) -> Result<String> {
    ensure!(SERVICES.contains(&provider), "Unknown speech service");
    Ok(format!("voice:{provider}"))
}
fn raw_key(host: &Host, provider: &str) -> Result<Option<String>> {
    let name = name(provider)?;
    host.database.read(|db| vault::get(host, db, &name))
}
pub fn keys(host: &Host) -> Result<Value> {
    let mut result = json!({});
    for id in SERVICES {
        result[id] = json!(raw_key(host, id)?.is_some());
    }
    Ok(result)
}
pub fn save(host: &Host, provider: &str, value: &Value) -> Result<()> {
    let name = name(provider)?;
    match value {
        Value::String(s) => ensure!(
            !s.is_empty() && s.len() <= 4096 && s.bytes().all(|b| b.is_ascii_graphic()),
            "Invalid speech key"
        ),
        Value::Null => {}
        Value::Object(_) => {
            required(value, "provider")?;
            required(value, "reference")?;
            crate::secrets::source::resolve(host, value).map_err(|_| Failure("unreadable-key"))?;
        }
        _ => bail!("Invalid speech credential"),
    }
    host.database.edit_records(|db| {
        if value.is_null() {
            vault::remove(db, &name)
        } else {
            vault::set(host, db, &name, &value.to_string())
        }
    })?;
    if provider == ROUTER {
        host.voice.login.invalidate();
    }
    Ok(())
}
struct Access {
    key: String,
    digest: [u8; 32],
}
async fn access(host: &Shared, provider: &str) -> Result<Access> {
    let stored = raw_key(host, provider)?.ok_or(Failure("missing-key"))?;
    let value: Value = serde_json::from_str(&stored).map_err(|_| Failure("unreadable-key"))?;
    let key = if let Some(key) = value.as_str() {
        key.to_owned()
    } else {
        let cloned = host.clone();
        tokio::task::spawn_blocking(move || crate::secrets::source::resolve(&cloned, &value))
            .await?
            .map_err(|_| Failure("unreadable-key"))?
    };
    Ok(Access {
        key,
        digest: Sha256::digest(stored.as_bytes()).into(),
    })
}
fn request(
    provider: &str,
    path: &str,
    post: bool,
    auth: Option<&Access>,
) -> Result<RequestBuilder> {
    let base = match provider {
        "openai" => "https://api.openai.com",
        "openrouter" => "https://openrouter.ai",
        "xai" => "https://api.x.ai",
        "elevenlabs" => "https://api.elevenlabs.io",
        _ => bail!("Unknown voice provider"),
    };
    let mut url = format!("{base}{path}");
    let mut client = Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(120))
        .connect_timeout(Duration::from_secs(12));
    if cfg!(debug_assertions)
        && let Ok(test) = std::env::var("T3_TEST_SPEECH_ORIGIN")
    {
        let origin = Url::parse(&test)?;
        ensure!(
            origin.host_str() == Some("127.0.0.1") && origin.scheme() == "http",
            "Invalid speech fixture"
        );
        url = format!("{test}/{provider}{path}");
        client = client.no_proxy();
    } else {
        client = client.https_only(true);
    }
    let client = client.build()?;
    let req = if post {
        client.post(url)
    } else {
        client.get(url)
    };
    Ok(match auth {
        Some(a) if provider == "elevenlabs" => req.header("xi-api-key", &a.key),
        Some(a) => req.bearer_auth(&a.key),
        None => req,
    })
}
async fn response(req: RequestBuilder) -> Result<Response> {
    let res = req.send().await.map_err(unavailable)?;
    match res.status().as_u16() {
        200..=299 => Ok(res),
        401 | 403 => Err(Failure("rejected-key").into()),
        402 | 429 => Err(Failure("rate-limit").into()),
        400 | 404 | 422 => Err(Failure("model-unavailable").into()),
        _ => Err(Failure("unavailable").into()),
    }
}
async fn read(mut res: Response, limit: usize) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    while let Some(chunk) = res.chunk().await.map_err(unavailable)? {
        if data.len() + chunk.len() > limit {
            return Err(Failure("unavailable").into());
        }
        data.extend_from_slice(&chunk);
    }
    Ok(data)
}
async fn get_json(req: RequestBuilder) -> Result<Value> {
    let data = read(response(req).await?, 2 * 1024 * 1024).await?;
    Ok(serde_json::from_slice(&data).map_err(unavailable)?)
}
fn same(host: &Host, provider: &str, access: &Access) -> Result<()> {
    if raw_key(host, provider)?
        .is_none_or(|s| <[u8; 32]>::from(Sha256::digest(s.as_bytes())) != access.digest)
    {
        return Err(Failure("key-changed").into());
    }
    Ok(())
}
fn valid_id(id: &str) -> bool {
    static ID: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"(?i)^[a-z\d][a-z\d.-]*/[a-z\d][a-z\d._-]*$").unwrap()
    });
    id.len() <= 160
        && id.is_ascii()
        && !id.to_ascii_lowercase().starts_with("openrouter/")
        && ID.is_match(id)
}
pub async fn models() -> Result<Value> {
    let result = get_json(request(
        ROUTER,
        "/api/v1/models?output_modalities=transcription&zdr=true",
        false,
        None,
    )?)
    .await?;
    let models: Vec<_> = result["data"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| {
            let id = m["id"].as_str().filter(|s| valid_id(s))?;
            Some(json!({"id":id,"name":m["name"].as_str().unwrap_or(id)}))
        })
        .collect();
    Ok(json!({"models":models}))
}
pub async fn transcribe(
    host: &Shared,
    provider: &str,
    model: &str,
    options: &Value,
    pcm: &[f32],
) -> Result<String> {
    recognize::validate(options)?;
    recognize::validate_pcm(pcm)?;
    let auth = access(host, provider).await?;
    let lang = required(options, "speechLanguage")?;
    let audio = codec::wav(pcm, 16000)?;
    let req = if provider == ROUTER {
        if !valid_id(model)
            || !models().await?["models"]
                .as_array()
                .unwrap()
                .iter()
                .any(|m| m["id"] == model)
        {
            return Err(Failure("model-unavailable").into());
        }
        let mut body = json!({"model":model,"input_audio":{"data":STANDARD.encode(audio),"format":"wav"},"provider":{"zdr":true}});
        if lang != "auto" {
            body["language"] = json!(lang);
        }
        request(provider, "/api/v1/audio/transcriptions", true, Some(&auth))?.json(&body)
    } else {
        let (path, id, field, language, words) = match provider {
            "openai" => (
                "/v1/audio/transcriptions",
                "gpt-transcribe",
                "model",
                "languages[]",
                "keywords[]",
            ),
            "xai" => (
                "/v1/stt",
                "grok-voice-transcribe-2.0",
                "model",
                "language",
                "keyterm",
            ),
            "elevenlabs" => (
                "/v1/speech-to-text",
                "scribe_v3",
                "model_id",
                "language_code",
                "keyterms",
            ),
            _ => bail!("Invalid provider"),
        };
        let mut form = Form::new().text(field, id);
        if lang != "auto" {
            form = form.text(language, lang.to_owned());
        }
        for term in recognize::words(options) {
            if provider == "openai" && term.contains(['<', '>', '\r', '\n'])
                || provider == "elevenlabs"
                    && (term.chars().count() > 50 || term.split_whitespace().count() > 5)
            {
                continue;
            }
            form = form.text(words, term.to_owned());
        }
        if provider == "xai" {
            if lang != "auto" {
                form = form.text("format", "true");
            }
            let keep = options["speechRemoveFillerWords"] != true
                || options["speechCorrectionWord"]
                    .as_str()
                    .is_some_and(|v| !v.is_empty());
            form = form.text("filler_words", keep.to_string());
            if options["speechSilenceFiltering"] == false {
                form = form.text("vad_threshold", "0");
            }
        } else if provider == "elevenlabs" {
            form = form.text("tag_audio_events", "false");
        }
        form = form.part(
            "file",
            Part::bytes(audio)
                .file_name("dictation.wav")
                .mime_str("audio/wav")?,
        );
        request(provider, path, true, Some(&auth))?.multipart(form)
    };
    same(host, provider, &auth)?;
    let result = get_json(req).await?;
    same(host, provider, &auth)?;
    Ok(recognize::clean(
        result["text"].as_str().ok_or(Failure("unavailable"))?,
        options,
    ))
}

pub async fn catalog(host: &Shared, provider: &str) -> Result<Value> {
    let mut models = vec![];
    let default = match provider {
        "xai" => {
            let key = access(host, provider).await?;
            let list = get_json(request(provider, "/v1/tts/voices", false, Some(&key))?).await?;
            let voices: Vec<_> = list["voices"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|v| v["voice_id"].as_str())
                .collect();
            models.push(json!({"id":"grok-tts","name":"Grok TTS","voices":voices}));
            "grok-tts".to_string()
        }
        "elevenlabs" => {
            let key = access(host, provider).await?;
            let list = get_json(request(provider, "/v1/models", false, Some(&key))?).await?;
            let raw = get_json(request(
                provider,
                "/v2/voices?page_size=100",
                false,
                Some(&key),
            )?)
            .await?;
            let voices: serde_json::Map<_, _> = raw["voices"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|v| {
                    Some((
                        v["voice_id"].as_str()?.to_string(),
                        json!(v["name"].as_str()?),
                    ))
                })
                .collect();
            let ids: Vec<_> = voices.keys().collect();
            for m in list
                .as_array()
                .into_iter()
                .flatten()
                .filter(|m| m["can_do_text_to_speech"] != false)
            {
                if let Some(id) = m["model_id"].as_str() {
                    models.push(json!({"id":id,"name":m["name"].as_str().unwrap_or(id),"voices":ids,"voiceNames":voices}));
                }
            }
            "eleven_multilingual_v2".to_string()
        }
        ROUTER => {
            let list = get_json(request(
                provider,
                "/api/v1/models?output_modalities=speech",
                false,
                None,
            )?)
            .await?;
            for m in list["data"].as_array().into_iter().flatten() {
                let Some(id) = m["id"].as_str() else { continue };
                models.push(json!({"id":id,"name":m["name"].as_str().unwrap_or(id),"voices":m["supported_voices"].as_array().cloned().unwrap_or_default()}));
            }
            let preferred = "qwen/qwen-audio-3.0-tts-flash";
            models
                .iter()
                .find(|m| m["id"] == preferred)
                .or_else(|| models.first())
                .and_then(|m| m["id"].as_str())
                .unwrap_or("")
                .to_owned()
        }
        _ => bail!("Unknown synthesis provider"),
    };
    Ok(
        json!({"models":models,"apiKeyProvider":provider,"defaultModel":default,"supportsModelSelection":true,"supportsVoiceSelection":true,
        "speedAppliedByProvider":provider=="xai","wordTimings":if provider=="elevenlabs"{"provider"}else{"estimated"}}),
    )
}

fn parameter(content: &str, key: &str, default: u32) -> u32 {
    content
        .split(';')
        .skip(1)
        .filter_map(|v| v.split_once('='))
        .find(|(k, _)| k.trim().eq_ignore_ascii_case(key))
        .and_then(|(_, v)| v.trim().parse().ok())
        .unwrap_or(default)
}
pub async fn speak(
    host: &Shared,
    provider: &str,
    input: &Value,
    text: &str,
) -> Result<(Vec<f32>, Vec<[f64; 2]>)> {
    let key = access(host, provider).await?;
    let voice = input["voice"].as_str().unwrap_or("");
    let model = input["model"].as_str().unwrap_or("");
    let req=match provider{
        "xai"=>request(provider,"/v1/tts",true,Some(&key))?.json(&json!({
            "text":text,"voice_id":if voice.is_empty(){"eve"}else{voice},"language":input["language"],"speed":input["speed"],
            "output_format":{"codec":"pcm","sample_rate":codec::RATE}})),
        ROUTER=>{
            let mut body=json!({"model":model,"input":text,"response_format":"pcm"});
            if !voice.is_empty(){body["voice"]=json!(voice);}
            request(provider,"/api/v1/audio/speech",true,Some(&key))?.json(&body)
        }
        "elevenlabs"=>{
            let voice=if voice.is_empty(){"JBFqnCBsd6RMkjVDRZzb"}else{voice};
            ensure!(voice.bytes().all(|b|b.is_ascii_alphanumeric()||matches!(b,b'-'|b'_')),"Invalid voice identifier");
            request(provider,&format!("/v1/text-to-speech/{voice}/stream/with-timestamps?output_format=mp3_44100_64"),true,Some(&key))?
            .json(&json!({"text":text,"model_id":if model.is_empty(){"eleven_multilingual_v2"}else{model}}))
        }
        _=>bail!("Unknown synthesis provider")
    };
    let res = response(req).await?;
    let kind = res
        .headers()
        .get("content-type")
        .and_then(|h| h.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    let bytes = read(res, 24 * 1024 * 1024).await?;
    same(host, provider, &key)?;
    let pcm = provider == "xai" || kind.starts_with("audio/pcm") || kind.starts_with("audio/l16");
    let aligned = provider == "elevenlabs";
    tokio::task::spawn_blocking(move || {
        let mut times = vec![];
        let audio = if pcm {
            codec::raw(
                &bytes,
                parameter(&kind, "rate", 24000),
                parameter(&kind, "channels", 1) as usize,
            )?
        } else {
            let encoded = if aligned {
                let mut data = Vec::new();
                let mut last = 0f64;
                for line in std::str::from_utf8(&bytes)?
                    .lines()
                    .filter(|l| !l.trim().is_empty())
                {
                    let chunk: Value = serde_json::from_str(line).map_err(unavailable)?;
                    if let Some(s) = chunk["audio_base64"].as_str() {
                        data.extend(STANDARD.decode(s).map_err(unavailable)?);
                    }
                    let alignment = &chunk["alignment"];
                    let mut offset = 0.;
                    for (i, ch) in alignment["characters"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .enumerate()
                    {
                        let Some(a) = alignment["character_start_times_seconds"][i].as_f64() else {
                            continue;
                        };
                        let Some(b) = alignment["character_end_times_seconds"][i].as_f64() else {
                            continue;
                        };
                        if i == 0 && a + 0.01 < last {
                            offset = last;
                        }
                        if b >= a && a >= 0. && times.len() < 65536 {
                            last = b + offset;
                            for _ in 0..ch.as_str().unwrap_or("").encode_utf16().count().min(64) {
                                times.push([a + offset, last]);
                            }
                        }
                    }
                }
                data
            } else {
                bytes
            };
            let (samples, rate) = codec::decode(encoded)?;
            codec::convert(&samples, rate, codec::RATE)?
        };
        Ok((audio, times))
    })
    .await?
}

struct Pending {
    origin: Option<String>,
    owner: Option<Session>,
    verifier: String,
    started: Instant,
    status: &'static str,
}
impl Pending {
    fn belongs(&self, session: Option<&Session>) -> bool {
        self.owner.as_ref().map(|s| &s.id) == session.map(|s| &s.id)
            && self.owner.as_ref().is_none_or(Session::active)
    }
}
#[derive(Default)]
pub struct Login(Mutex<HashMap<String, Pending>>);
impl Login {
    fn invalidate(&self) {
        self.0.lock().unwrap().clear();
    }
    pub fn prune(&self) {
        self.0.lock().unwrap().retain(|_, job| {
            job.started.elapsed().as_secs() < 600 && job.owner.as_ref().is_none_or(Session::active)
        });
    }
    pub fn start(&self, session: Option<&Session>, input: &Value) -> Result<Value> {
        self.prune();
        let mut entries = self.0.lock().unwrap();
        ensure!(entries.len() < 16, "Too many pending sign-ins");
        let state = secret();
        let verifier = secret();
        let mut url = Url::parse(LOGIN)?;
        let mut origin = None;
        if let Some(callback) = input["callbackUrl"].as_str() {
            let parsed = Url::parse(callback)?;
            ensure!(
                parsed.path() == CALLBACK
                    && parsed.username().is_empty()
                    && parsed.password().is_none()
                    && (parsed.scheme() == "https"
                        || parsed.scheme() == "http" && parsed.host_str() == Some("localhost"))
                    && parsed.query().is_none()
                    && parsed.fragment().is_none(),
                "Invalid sign-in callback"
            );
            origin = Some(parsed.origin().ascii_serialization());
            url.query_pairs_mut().append_pair("callback_url", callback);
        }
        url.query_pairs_mut()
            .append_pair(
                "code_challenge",
                &URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes())),
            )
            .append_pair("code_challenge_method", "S256")
            .append_pair("key_label", "T3 Code")
            .append_pair("state", &state);
        entries.insert(
            state.clone(),
            Pending {
                origin,
                owner: session.cloned(),
                verifier,
                started: Instant::now(),
                status: "pending",
            },
        );
        Ok(json!({"authorizationUrl":url.as_str(),"state":state}))
    }
    pub fn status(&self, state: &str, session: Option<&Session>) -> Value {
        self.prune();
        let entries = self.0.lock().unwrap();
        let status = entries
            .get(state)
            .filter(|job| job.belongs(session))
            .map_or("expired", |job| job.status);
        json!({"status":status})
    }
    pub async fn finish(
        &self,
        host: &Shared,
        state: &str,
        code: &str,
        session: Option<&Session>,
        origin: Option<&str>,
    ) -> Result<()> {
        self.prune();
        ensure!(
            !code.is_empty() && code.len() <= 4096,
            "Invalid OpenRouter code"
        );
        let verifier = {
            let mut entries = self.0.lock().unwrap();
            let item = entries
                .get_mut(state)
                .filter(|e| {
                    !e.verifier.is_empty()
                        && if origin.is_some() {
                            e.origin.as_deref() == origin
                        } else {
                            e.belongs(session)
                        }
                })
                .ok_or(Failure("expired"))?;
            std::mem::take(&mut item.verifier)
        };
        let result =
            get_json(request(ROUTER, "/api/v1/auth/keys", true, None)?.json(
                &json!({"code":code,"code_verifier":verifier,"code_challenge_method":"S256"}),
            ))
            .await;
        let mut entries = self.0.lock().unwrap();
        let entry = entries
            .get_mut(state)
            .filter(|e| {
                e.started.elapsed().as_secs() < 600 && e.owner.as_ref().is_none_or(Session::active)
            })
            .ok_or(Failure("expired"))?;
        let key = match result {
            Ok(json) => json["key"]
                .as_str()
                .filter(|s| {
                    !s.is_empty() && s.len() <= 4096 && s.bytes().all(|b| b.is_ascii_graphic())
                })
                .map(str::to_owned),
            Err(e)
                if e.downcast_ref::<Failure>()
                    .is_some_and(|f| matches!(f.0, "model-unavailable" | "rejected-key")) =>
            {
                entry.status = "rejected";
                return Err(Failure("rejected").into());
            }
            _ => None,
        };
        entry.status = "unavailable";
        let key = key.ok_or(Failure("unavailable"))?;
        host.database
            .edit_records(|db| vault::set(host, db, &name(ROUTER)?, &json!(key).to_string()))?;
        entry.status = "signed-in";
        entries.retain(|key, _| key == state);
        Ok(())
    }
}
