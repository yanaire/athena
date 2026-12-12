//! audio.cpp release t3-2026.11.30, C ABI 0.x. A process holds one
//! registry, one model and one TTS or forced-alignment session.
use super::*;
#[repr(C)]
struct Backend {
    backend: Str,
    device: i32,
    threads: i32,
}
bindings! {"audiocpp_";
    abi_version()->u32; build_version()->Str;last_error()->Str;status_string(i32)->Str;
    registry_create(Str,*mut Handle)->i32;registry_free(Handle);
    model_load(Handle,Str,Handle,Handle,*mut Handle)->i32;model_free(Handle);
    model_supports(Handle,Str,Str)->i32;
    model_language_count(Handle)->usize;model_language(Handle,usize,*mut Str)->i32;
    session_create(Handle,Str,Str,*const Backend,Handle,*mut Handle)->i32;session_free(Handle);
    session_run(Handle,Handle,*mut Handle)->i32;
    result_free(Handle);
    stream_start(Handle,Handle)->i32;stream_next_event(Handle,*mut Handle)->i32;
    stream_reset(Handle)->i32;event_free(Handle);event_as_result(Handle)->Handle;
    result_named_audio_count(Handle)->usize;
    result_named_audio(Handle,usize,*mut Str,*mut *const f32,*mut usize,*mut i32,*mut i32)->i32;
    result_audio(Handle,*mut *const f32,*mut usize,*mut i32,*mut i32)->i32;
    request_create()->Handle;request_free(Handle);
    request_set_text(Handle,Str,Str)->i32;request_set_option(Handle,Str,Str)->i32;
    request_set_voice_audio(Handle,*const f32,usize,i32,i32)->i32;
    request_set_audio(Handle,*const f32,usize,i32,i32)->i32;
    result_word_count(Handle)->usize;
    result_word(Handle,usize,*mut Str,*mut i64,*mut i64,*mut f32)->i32;
}

impl Api<'_> {
    fn check(&self, status: i32) -> Result<()> {
        // SAFETY: both pointers are borrowed from the runtime for this call.
        if status != 0 {
            let last = unsafe { copy((self.last_error)()) };
            let reason = unsafe { copy((self.status_string)(status)) };
            bail!("Speech synthesis failed ({reason}): {last}");
        }
        Ok(())
    }
}

pub(super) struct Engine<'lib> {
    api: Api<'lib>,
    registry: Handle,
    model: Handle,
    session: Handle,
    streaming: bool,
    align: bool,
}
impl<'lib> Engine<'lib> {
    pub(super) fn new(lib: &'lib Library) -> Result<Self> {
        // SAFETY: parent verified the pinned runtime archive. Check ABI before load.
        let api = unsafe { Api::bind(lib)? };
        let mut registry = null_mut();
        unsafe {
            ensure!((api.abi_version)() >> 16 == 0, "Unsupported audio.cpp ABI");
            api.check((api.registry_create)(null(), &mut registry))?;
        }
        ensure!(!registry.is_null(), "Cannot create audio.cpp registry");
        Ok(Self {
            api,
            registry,
            model: null_mut(),
            session: null_mut(),
            streaming: false,
            align: false,
        })
    }
    fn load(&mut self, v: &Value) -> Result<Value> {
        ensure!(self.model.is_null(), "Already loaded");
        let path = string(v, "path")?;
        let api = &self.api;
        // SAFETY: each child is owned until before its parent is freed, and
        // string arguments are live until the library returns.
        unsafe {
            api.check((api.model_load)(
                self.registry,
                path.as_ptr(),
                null_mut(),
                null_mut(),
                &mut self.model,
            ))?;
            ensure!(!self.model.is_null(), "Missing voice model");
            self.align = v["align"] == true;
            let task = if self.align { c"align" } else { c"tts" };
            self.streaming = !self.align
                && (api.model_supports)(self.model, task.as_ptr(), c"streaming".as_ptr()) == 1;
            let mode = if self.streaming {
                c"streaming"
            } else {
                c"offline"
            };
            let backend = match v["backend"].as_str() {
                Some("metal") => c"metal",
                Some("vulkan") => c"vulkan",
                _ => c"cpu",
            };
            let mut config = Backend {
                backend: backend.as_ptr(),
                device: 0,
                threads: std::thread::available_parallelism().map_or(2, |n| n.get().min(8) as i32),
            };
            let mut status = (api.session_create)(
                self.model,
                task.as_ptr(),
                mode.as_ptr(),
                &config,
                null_mut(),
                &mut self.session,
            );
            if status != 0 && backend != c"cpu" {
                config.backend = c"cpu".as_ptr();
                status = (api.session_create)(
                    self.model,
                    task.as_ptr(),
                    mode.as_ptr(),
                    &config,
                    null_mut(),
                    &mut self.session,
                );
            }
            api.check(status)?;
            ensure!(!self.session.is_null(), "Missing voice session");
            let mut languages = Vec::new();
            for index in 0..(api.model_language_count)(self.model).min(8192) {
                let mut language = null();
                api.check((api.model_language)(self.model, index, &mut language))?;
                languages.push(copy(language));
            }
            Ok(
                json!({"version":copy((api.build_version)()),"languages":languages,"backend":copy(config.backend),"streaming":self.streaming}),
            )
        }
    }
    fn aligned(&self, result: Handle, rate: i32) -> Result<Audio> {
        let mut words = Vec::new();
        // SAFETY: result remains live while copying each word.
        unsafe {
            for index in 0..(self.api.result_word_count)(result).min(65536) {
                let (mut text, mut a, mut b, mut score) = (null(), 0i64, 0i64, 0.0);
                self.api.check((self.api.result_word)(
                    result, index, &mut text, &mut a, &mut b, &mut score,
                ))?;
                words.push(json!({"word":copy(text),"startSeconds":a as f64/f64::from(rate),"endSeconds":b as f64/f64::from(rate)}));
            }
        }
        Ok((json!({"words":words}), Vec::new()))
    }

    fn chunk(&self, result: Handle, pcm: &mut Vec<f32>, rate: &mut i32) -> Result<()> {
        let api = &self.api;
        ensure!(!result.is_null(), "Missing audio result");
        let (mut samples, mut count, mut next, mut channels) = (null(), 0usize, 0, 0);
        // SAFETY: the native buffer contains frames × channels floats.
        // Copy before releasing this event or running the next operation.
        unsafe {
            if (api.result_named_audio_count)(result) > 0 {
                let mut name = null();
                api.check((api.result_named_audio)(
                    result,
                    0,
                    &mut name,
                    &mut samples,
                    &mut count,
                    &mut next,
                    &mut channels,
                ))?;
            } else {
                api.check((api.result_audio)(
                    result,
                    &mut samples,
                    &mut count,
                    &mut next,
                    &mut channels,
                ))?;
            }
            ensure!(
                (8000..=192000).contains(&next)
                    && matches!(channels, 1..=8)
                    && (*rate == 0 || *rate == next),
                "Unusable output format"
            );
            *rate = next;
            if count == 0 {
                return Ok(());
            }
            ensure!(
                count <= 8_000_000 - pcm.len() && !samples.is_null(),
                "Speech output exceeds the worker limit"
            );
            let data = std::slice::from_raw_parts(samples, count * channels as usize);
            pcm.extend(data.chunks_exact(channels as usize).map(|frame| {
                let sample = frame.iter().sum::<f32>() / channels as f32;
                if sample.is_finite() { sample } else { 0.0 }
            }));
        }
        Ok(())
    }

    fn generate(&self, request: Handle, input_rate: i32) -> Result<Audio> {
        let api = &self.api;
        let mut pcm = Vec::new();
        let mut rate = 0;
        // SAFETY: event_as_result is a borrow, while session_run returns
        // owned results. Always release each event/result even on error.
        unsafe {
            if self.streaming {
                api.check((api.stream_start)(self.session, request))?;
                let streamed: Result<()> = (|| loop {
                    let mut event = null_mut();
                    api.check((api.stream_next_event)(self.session, &mut event))?;
                    if event.is_null() {
                        break Ok(());
                    }
                    let part = self.chunk((api.event_as_result)(event), &mut pcm, &mut rate);
                    (api.event_free)(event);
                    part?;
                })();
                (api.stream_reset)(self.session);
                streamed?;
            } else {
                let mut result = null_mut();
                api.check((api.session_run)(self.session, request, &mut result))?;
                ensure!(!result.is_null(), "Empty voice result");
                if self.align {
                    let words = self.aligned(result, input_rate);
                    (api.result_free)(result);
                    return words;
                }
                let part = self.chunk(result, &mut pcm, &mut rate);
                (api.result_free)(result);
                part?;
            }
        }
        ensure!(!pcm.is_empty(), "Speech engine returned no samples");
        Ok((json!({"rate":rate}), pcm))
    }

    pub(super) fn handle(&mut self, v: &Value, pcm: &[f32]) -> Result<Audio> {
        match field(v, "op")? {
            "load" => return Ok((self.load(v)?, Vec::new())),
            "speak" if !self.align => {}
            "align" if self.align => {}
            _ => bail!("Invalid operation for this voice session"),
        }
        ensure!(!self.session.is_null(), "No speech model");
        let text = string(v, "text")?;
        let language = optional(v, "language")?;
        let mut options = Vec::new();
        for (key, val) in v["options"].as_object().into_iter().flatten() {
            options.push((
                CString::new(key.as_str())?,
                CString::new(val.as_str().context("Invalid voice option")?)?,
            ));
        }
        let api = &self.api;
        // SAFETY: the pointers to all text, options and audio remain valid
        // throughout inference. Request has a single cleanup point.
        unsafe {
            let req = (api.request_create)();
            ensure!(!req.is_null(), "Cannot allocate speech request");
            let result = (|| {
                api.check((api.request_set_text)(
                    req,
                    text.as_ptr(),
                    pointer(&language),
                ))?;
                for (key, value) in &options {
                    api.check((api.request_set_option)(req, key.as_ptr(), value.as_ptr()))?;
                }
                let rate = i32::try_from(v["rate"].as_u64().unwrap_or(16000))?;
                ensure!((8000..=192000).contains(&rate), "Invalid sample rate");
                if !pcm.is_empty() {
                    let status = if self.align {
                        (api.request_set_audio)(req, pcm.as_ptr(), pcm.len(), rate, 1)
                    } else {
                        (api.request_set_voice_audio)(req, pcm.as_ptr(), pcm.len(), rate, 1)
                    };
                    api.check(status)?;
                }
                self.generate(req, rate)
            })();
            (api.request_free)(req);
            result
        }
    }
}
impl Drop for Engine<'_> {
    fn drop(&mut self) {
        // SAFETY: reverse order of ownership, no handles escape the worker.
        unsafe {
            if !self.session.is_null() {
                (self.api.session_free)(self.session);
            }
            if !self.model.is_null() {
                (self.api.model_free)(self.model);
            }
            (self.api.registry_free)(self.registry);
        }
    }
}
