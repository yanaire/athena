//! Dictation and reading share the same native engines, profiles and
//! credentials whether the caller is the desktop app or a paired device.
use crate::{Host, Shared, Workspace, auth::Session, required};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{path::Path, sync::Mutex, time::Duration};
mod cloud;
mod codec;
mod engine;
mod http;
mod math;
mod recognize;
mod store;
mod synthesis;
pub(crate) use http::routes;

const MAX_SAMPLES: usize = 16000 * 60 * 5;
#[derive(Default)]
pub(crate) struct Voice {
    downloads: store::Downloads,
    devices: Mutex<Value>,
    asr: engine::Slot,
    tts: engine::Slot,
    align: engine::Slot,
    login: cloud::Login,
    jobs: synthesis::Jobs,
}

pub(crate) async fn service(host: Shared) {
    let v = &host.voice;
    loop {
        tokio::select! {
            _=host.shutdown.cancelled()=>break,
            _=tokio::time::sleep(Duration::from_secs(10))=>{},
        }
        v.jobs.prune();
        v.login.prune();
        v.asr.retire(
            host.database
                .settings()
                .map_or(900, |s| engine::timeout(&s)),
        );
        v.tts.retire(600);
        v.align.retire(600);
    }
    v.asr.retire(0);
    v.tts.retire(0);
    v.align.retire(0);
}
fn status(host: &Host) -> Result<Value> {
    if store::runtime(false).is_err() {
        return Ok(json!({"supported":false,"reason":"Speech is unavailable on this platform"}));
    }
    let settings = host.database.settings()?;
    let id = store::selected(&settings);
    let model = store::model(id, false)?;
    let acceleration = engine::acceleration(&settings);
    let loaded = host.voice.asr.state(id, acceleration);
    let available = store::installed(host, model)?;
    let devices = host
        .voice
        .devices
        .lock()
        .unwrap()
        .as_array()
        .cloned()
        .unwrap_or_default();
    Ok(
        json!({"supported":true,"state":if loaded=="busy"{"transcribing"}else if available{"ready"}else{"missing-model"},
        "modelId":id,"model":model["name"],"size":model["size"],"languages":model["languages"],
        "supportsStreaming":model["supportsStreaming"],"supportsBufferedStreaming":true,
        "supportsTranslation":model["supportsTranslation"],"supportsLanguageDetection":model["supportsLanguageDetection"],
        "supportsModelLinking":true,"gpuDevices":devices,"acceleration":acceleration,
        "benchmarkTier":if acceleration=="cpu"||devices.is_empty(){"cpu"}else{"accelerated"},
        "modelLoadState":loaded,"modelUnloadTimeout":settings["speechModelUnloadTimeout"].as_str().unwrap_or("min_15")}),
    )
}
fn modifies(path: &str) -> bool {
    matches!(path, "acceleration" | "model-unload-timeout")
        || path.contains("models/") && !path.ends_with("/unload") && !path.ends_with("/prepare")
        || path.ends_with("/key")
        || path.contains("/sign-in")
}

async fn call(
    host: &Shared,
    session: Option<&Session>,
    path: &str,
    input: &Value,
) -> Result<Value> {
    let visible = session.is_none_or(|s| s.permits("filesystem:read"));
    let segments = path.split('/').collect::<Vec<_>>();
    let voice = &host.voice;
    let settings = |patch| host.database.update_settings(host, &patch, None);
    match segments.as_slice() {
        ["status"] => status(host),
        ["models"] => store::catalog(host, false, visible, input["benchmarks"] == "1"),
        ["models", "prepare"] => {
            recognize::prepare(host).await?;
            Ok(Value::Null)
        }
        ["models", "unload"] => {
            voice.asr.unload()?;
            Ok(Value::Null)
        }
        ["acceleration"] => {
            let acceleration = required(input, "acceleration")?;
            ensure!(
                matches!(acceleration, "cpu" | "auto")
                    || acceleration.strip_prefix("gpu:").is_some_and(|id| voice
                        .devices
                        .lock()
                        .unwrap()
                        .as_array()
                        .into_iter()
                        .flatten()
                        .any(|v| v["id"] == id)),
                "Unknown speech device"
            );
            voice.asr.unload()?;
            settings(json!({"speechAcceleration":acceleration}))?;
            status(host)
        }
        ["model-unload-timeout"] => {
            let timeout = required(input, "timeout")?;
            ensure!(
                matches!(
                    timeout,
                    "never" | "immediately" | "min_2" | "min_5" | "min_10" | "min_15" | "hour_1"
                ),
                "Invalid unload timeout"
            );
            let settings = settings(json!({"speechModelUnloadTimeout":timeout}))?;
            voice.asr.retire(engine::timeout(&settings));
            status(host)
        }
        ["models", action] | ["synthesis", "local", "models", action] => {
            let speak = segments.len() == 4;
            let id = input["modelId"].as_str().unwrap_or_default();
            let slot = if !speak {
                &voice.asr
            } else if id == "word-timing" {
                &voice.align
            } else {
                &voice.tts
            };
            let mut canceled = None;
            match *action {
                "link" => {
                    store::link(
                        host,
                        Path::new(required(input, "path")?),
                        speak,
                        session.is_none(),
                    )
                    .await?
                }
                "select" if !speak => {
                    ensure!(
                        store::installed(host, store::model(id, false)?)?,
                        "Install this speech model first"
                    );
                    slot.unload()?;
                    settings(json!({"speechModelId":id}))?;
                }
                "download" => canceled = Some(store::download(host, id, speak).await?),
                "remove" => {
                    slot.unload()?;
                    store::remove(host, id, speak)?;
                }
                "cancel" => voice.downloads.cancel(id),
                _ => bail!("Unknown voice operation"),
            }
            let mut result = store::catalog(host, speak, visible, false)?;
            if !speak && let Some(canceled) = canceled {
                result["cancelled"] = json!(canceled);
            }
            Ok(result)
        }
        ["post-process"] => recognize::post_process(host, input).await,
        ["cloud", "keys"] => cloud::keys(host),
        ["cloud", provider, "key"] => {
            let value = input.get("key").context("Missing speech key")?.clone();
            let provider = provider.to_string();
            let host = host.clone();
            tokio::task::spawn_blocking(move || cloud::save(&host, &provider, &value)).await??;
            Ok(Value::Null)
        }
        ["cloud", "openrouter", "models"] => cloud::models().await,
        ["cloud", "openrouter", "sign-in"] => voice.login.start(session, input),
        ["cloud", "openrouter", "sign-in", "status"] => {
            Ok(voice.login.status(required(input, "state")?, session))
        }
        ["cloud", "openrouter", "sign-in", "code"] => {
            voice
                .login
                .finish(
                    host,
                    required(input, "state")?,
                    required(input, "code")?,
                    session,
                    None,
                )
                .await?;
            Ok(Value::Null)
        }
        ["synthesis", "local", "models"] => store::catalog(host, true, visible, false),
        ["synthesis", provider, "models"] => cloud::catalog(host, provider).await,
        ["synthesis", "local", "prepare"] => {
            synthesis::prepare(host, required(input, "model")?).await?;
            Ok(Value::Null)
        }
        ["synthesis", "math"] => math::words(input),
        ["synthesis", "timings"] => {
            voice
                .jobs
                .timings(session.context("Use native voice playback")?, input)
                .await
        }
        ["synthesis", provider, "stream"] => voice.jobs.start(
            host,
            session.context("Use native voice playback")?,
            provider,
            input,
        ),
        _ => bail!("Unknown voice operation"),
    }
}
async fn dictate(
    host: &Shared,
    provider: &str,
    model: &str,
    options: &Value,
    samples: &[f32],
) -> Result<String> {
    if provider == "local" {
        recognize::transcribe(host, options, samples).await
    } else {
        cloud::transcribe(host, provider, model, options, samples).await
    }
}

pub struct Dictation<'a>(recognize::Stream<'a>);
impl Dictation<'_> {
    pub async fn feed(&mut self, samples: &[f32]) -> Result<Option<Value>> {
        self.0.feed(samples).await
    }
    pub async fn finish(self) -> Result<String> {
        self.0.finish().await
    }
}
impl Workspace {
    pub async fn voice(&self, path: &str, input: Value) -> Result<Value> {
        call(&self.0, None, path, &input).await
    }
    pub async fn dictate(
        &self,
        provider: &str,
        model: &str,
        options: &Value,
        samples: &[f32],
    ) -> Result<String> {
        dictate(&self.0, provider, model, options, samples).await
    }
    pub async fn begin_dictation(&self, options: Value) -> Result<Dictation<'_>> {
        Ok(Dictation(recognize::Stream::open(&self.0, options).await?))
    }
    pub async fn read_aloud(
        &self,
        provider: &str,
        input: &Value,
        output: tokio::sync::mpsc::Sender<(Vec<f32>, Vec<Value>)>,
    ) -> Result<()> {
        synthesis::native(&self.0, provider, input, output).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    #[ignore = "Requires the pinned offline T3_VOICE_CACHE and cargo build --bin t3-audio"]
    async fn installed_models_round_trip_and_restore() {
        assert!(
            std::env::var_os("T3_VOICE_CACHE").is_some(),
            "Do not run this test with live downloads"
        );
        let root = tempfile::tempdir().unwrap();
        let project = root.path().join("workspace");
        std::fs::create_dir(&project).unwrap();
        let opts = crate::Options::new(project.clone(), root.path().join("state"));
        let host = crate::start(opts.clone()).await.unwrap();
        let api = host.workspace();
        let id = "handy-computer/whisper-tiny-gguf";
        let speech_id = json!({"modelId":id});
        let voice_id = json!({"modelId":"piper-lessac"});
        api.voice("models/download", speech_id.clone())
            .await
            .unwrap();
        api.voice("synthesis/local/models/download", voice_id.clone())
            .await
            .unwrap();
        api.voice("models/select", speech_id.clone()).await.unwrap();
        api.voice("acceleration", json!({"acceleration":"cpu"}))
            .await
            .unwrap();
        api.voice("models/prepare", json!({})).await.unwrap();
        assert_eq!(
            api.voice("status", json!({})).await.unwrap()["modelLoadState"],
            "loaded"
        );
        let text = "The quick brown fox jumps over the lazy dog.";
        let (tx, mut rx) = tokio::sync::mpsc::channel(4);
        api.read_aloud("local",&json!({"model":"piper-lessac","text":text,"voice":"lessac","speed":1.0,"language":"en"}),tx).await.unwrap();
        let (audio, words) = rx.recv().await.unwrap();
        assert_eq!(words.len(), 9);
        let bytes = codec::mp3(&audio).unwrap();
        let (decoded, rate) = codec::decode(bytes).unwrap();
        let mut speech = vec![0.; 4000];
        speech.extend(codec::convert(&decoded, rate, 16000).unwrap());
        speech.extend(vec![0.; 12000]);
        let options = json!({"speechLanguage":"en","speechCustomWords":[],"speechRemoveFillerWords":true,"speechTranslateToEnglish":false,"speechSilenceFiltering":true});
        let recognized = api.dictate("local", "", &options, &speech).await.unwrap();
        assert!(
            recognized.to_lowercase().contains("quick brown fox")
                && recognized.to_lowercase().contains("lazy dog"),
            "{recognized}"
        );
        let mut stream = api.begin_dictation(options.clone()).await.unwrap();
        assert!(api.begin_dictation(options.clone()).await.is_err());
        for frame in speech.chunks(15000) {
            stream.feed(frame).await.unwrap();
        }
        assert_eq!(stream.finish().await.unwrap(), recognized);
        assert!(
            api.dictate("local", "", &options, &vec![0.; 16000])
                .await
                .unwrap()
                .is_empty()
        );
        api.voice("models/unload", json!({})).await.unwrap();
        drop(api);
        host.stop().await.unwrap();
        let host = crate::start(opts).await.unwrap();
        let api = host.workspace();
        let state = api.voice("status", json!({})).await.unwrap();
        assert_eq!(state["modelId"], id);
        assert_eq!(state["state"], "ready");
        assert_eq!(state["modelLoadState"], "unloaded");
        api.voice("models/remove", speech_id.clone()).await.unwrap();
        api.voice("synthesis/local/models/remove", voice_id)
            .await
            .unwrap();
        assert_eq!(
            api.voice("status", json!({})).await.unwrap()["state"],
            "missing-model"
        );
        let file = project.join("linked.gguf");
        std::fs::copy(
            Path::new(&std::env::var_os("T3_VOICE_CACHE").unwrap()).join("whisper-tiny-Q8_0.gguf"),
            &file,
        )
        .unwrap();
        api.voice("models/link", json!({"path":file}))
            .await
            .unwrap();
        assert_eq!(
            api.voice("status", json!({})).await.unwrap()["state"],
            "ready"
        );
        api.voice("models/remove", speech_id).await.unwrap();
        assert!(file.is_file());
        drop(api);
        host.stop().await.unwrap();
    }
}
