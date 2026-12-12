//! transcribe.cpp v0.4.1 public ABI. Records are checked for size and
//! alignment before passing any output pointers to the engine.
use super::*;
use std::mem::{align_of, size_of};

#[repr(C)]
#[derive(Default)]
struct ModelParams {
    size: u64,
    backend: i32,
    device: Handle,
    no_mmap: u8,
}
#[repr(C)]
#[derive(Default)]
struct SessionParams {
    size: u64,
    threads: i32,
    kv: i32,
    context: i32,
}
#[repr(C)]
#[derive(Default)]
struct Run {
    size: u64,
    task: i32,
    timestamps: i32,
    pnc: i32,
    itn: i32,
    diarize: i32,
    language: Str,
    target: Str,
    special: u8,
    family: Handle,
    drafts: i32,
    vocabulary: *const Str,
    count: i32,
    prompt: Str,
    prefix: Str,
}
#[repr(C)]
#[derive(Default)]
struct Stream {
    size: u64,
    family: Handle,
    commit: i32,
    agreement: u32,
}
#[repr(C)]
#[derive(Default)]
struct Update {
    size: u64,
    changed: u8,
    done: u8,
    revision: i32,
    received: i64,
    committed: i64,
    buffered: i64,
    changes: [u8; 2],
}
#[repr(C)]
#[derive(Default)]
struct Text {
    size: u64,
    full: Str,
    full_len: u64,
    committed: Str,
    committed_len: u64,
    tentative: Str,
    tentative_len: u64,
    raw: u64,
}
#[repr(C)]
#[derive(Default)]
struct Device {
    size: u64,
    name: Str,
    description: Str,
    kind: Str,
    id: Str,
    total: u64,
    free: u64,
    device_type: i32,
}
#[repr(C)]
#[derive(Default)]
struct Capabilities {
    size: u64,
    rate: i32,
    count: i32,
    languages: *const Str,
    timestamps: i32,
    detection: u8,
    translate: u8,
    stream: u8,
    spec: u8,
    max_ms: i64,
    targets: i32,
    translations: *const Str,
}

#[repr(C)]
#[derive(Default)]
struct VadSession {
    size: u64,
    threads: i32,
}
#[repr(C)]
#[derive(Default)]
struct VadParams {
    size: u64,
    threshold: f64,
    negative: f64,
    min_speech: i32,
    min_silence: i32,
    pad: i32,
    maximum: i32,
}
#[repr(C)]
#[derive(Default)]
struct VadResult {
    size: u64,
    count: i32,
    first: i64,
    segments: i32,
}
#[repr(C)]
#[derive(Default)]
struct Segment {
    size: u64,
    start: i64,
    end: i64,
}

bindings! {"transcribe_";
    vad_session_params_init(*mut VadSession);
    vad_session_init(Handle,*const VadSession,*mut Handle)->i32;vad_session_free(Handle);
    vad_params_init(*mut VadParams);vad_run(Handle,*const f32,i32,*const VadParams)->i32;
    vad_result_init(*mut VadResult);vad_get_result(Handle,*mut VadResult)->i32;
    vad_segment_init(*mut Segment);vad_get_segment(Handle,i32,*mut Segment)->i32;
    version()->Str; status_string(i32)->Str;
    abi_struct_size(i32)->u64; abi_struct_align(i32)->u64;
    init_backends(Str)->i32; init_backends_default()->i32;
    device_count()->i32; device_get(i32)->Handle;
    device_info_init(*mut Device); device_get_info(Handle,*mut Device)->i32;
    model_load_params_init(*mut ModelParams);
    model_load_file(Str,*const ModelParams,*mut Handle)->i32; model_free(Handle);
    model_supports(Handle,i32)->bool; model_backend(Handle)->Str;
    capabilities_init(*mut Capabilities); model_get_capabilities(Handle,*mut Capabilities)->i32;
    session_params_init(*mut SessionParams); session_init(Handle,*const SessionParams,*mut Handle)->i32; session_free(Handle);
    run_params_init(*mut Run); run(Handle,*const f32,i32,*const Run)->i32;
    full_text(Handle)->Str;
    stream_params_init(*mut Stream); stream_update_init(*mut Update); stream_text_init(*mut Text);
    stream_begin(Handle,*const Run,*const Stream)->i32; stream_feed(Handle,*const f32,i32,*mut Update)->i32;
    stream_finalize(Handle,*mut Update)->i32; stream_get_text(Handle,*mut Text)->i32; stream_reset(Handle);
}

// Own all pointees until after stream_reset, including the vector of pointers.
struct Options {
    language: Option<CString>,
    words: Vec<CString>,
    refs: Vec<Str>,
    params: Run,
    stream: Stream,
}
impl Options {
    fn new(api: &Api<'_>, input: &Value, supports_words: bool) -> Result<Box<Self>> {
        let language = optional(input, "language")?;
        let mut options = Box::new(Self {
            language,
            words: vec![],
            refs: vec![],
            params: Run::default(),
            stream: Stream::default(),
        });
        // SAFETY: struct layout is checked at startup and both values are writable.
        unsafe {
            (api.run_params_init)(&mut options.params);
            (api.stream_params_init)(&mut options.stream);
        }
        options.params.language = pointer(&options.language);
        if input["translate"] == true {
            options.params.task = 1;
            options.params.target = c"en".as_ptr();
        } else if supports_words {
            options.words = input["words"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .take(512)
                .map(CString::new)
                .collect::<Result<_, _>>()?;
            options.refs = options.words.iter().map(|item| item.as_ptr()).collect();
            if !options.refs.is_empty() {
                options.params.vocabulary = options.refs.as_ptr();
                options.params.count = options.refs.len().try_into()?;
            }
        }
        Ok(options)
    }
}

impl Api<'_> {
    fn validate<T>(&self, id: i32) -> Result<()> {
        // SAFETY: this ABI exposes layout by numeric ID without writing any memory.
        unsafe {
            ensure!(
                (self.abi_struct_size)(id) == size_of::<T>() as u64
                    && (self.abi_struct_align)(id) == align_of::<T>() as u64,
                "Unexpected transcription ABI for record {id}"
            );
        }
        Ok(())
    }
    fn check(&self, code: i32) -> Result<()> {
        // SAFETY: status_string returns a static string or null.
        if code != 0 {
            bail!("Transcription failed ({code}): {}", unsafe {
                copy((self.status_string)(code))
            })
        }
        Ok(())
    }

    fn devices(&self) -> Result<Vec<(Value, Handle)>> {
        let mut result = vec![];
        // SAFETY: devices belong to the initialized runtime; access is sequential.
        unsafe {
            for index in 0..(self.device_count)().clamp(0, 128) {
                let device = (self.device_get)(index);
                if device.is_null() {
                    continue;
                }
                let mut item = Device::default();
                (self.device_info_init)(&mut item);
                self.check((self.device_get_info)(device, &mut item))?;
                if !matches!(item.device_type, 1 | 2) {
                    continue;
                }
                let id = json!([
                    copy(item.kind),
                    copy(if item.id.is_null() {
                        item.name
                    } else {
                        item.id
                    })
                ])
                .to_string();
                let mut name = copy(item.description);
                if name.is_empty() {
                    name = copy(item.name)
                }
                result.push((json!({"id":id,"name":name}), device));
            }
        }
        Ok(result)
    }
}

pub(super) struct Engine<'lib> {
    api: Api<'lib>,
    model: Handle,
    session: Handle,
    detector: Handle,
    vad: Handle,
    supports_words: bool,
    active: Option<Box<Options>>,
}
impl<'lib> Engine<'lib> {
    pub(super) fn new(lib: &'lib Library) -> Result<Self> {
        // SAFETY: the parent pinned the release. Check the public ABI and
        // initialize both CPU and optional hardware backends before use.
        let api = unsafe { Api::bind(lib)? };
        api.validate::<VadSession>(25)?;
        api.validate::<VadParams>(26)?;
        api.validate::<VadResult>(27)?;
        api.validate::<Segment>(28)?;
        api.validate::<ModelParams>(0)?;
        api.validate::<SessionParams>(1)?;
        api.validate::<Run>(2)?;
        api.validate::<Stream>(3)?;
        api.validate::<Capabilities>(4)?;
        api.validate::<Update>(9)?;
        api.validate::<Text>(10)?;
        api.validate::<Device>(13)?;
        let dir = CString::new(
            std::env::current_dir()?
                .to_str()
                .context("Invalid library directory")?,
        )?;
        unsafe {
            if (api.init_backends)(dir.as_ptr()) != 0 {
                api.check((api.init_backends_default)())?
            }
        }
        Ok(Self {
            api,
            model: null_mut(),
            session: null_mut(),
            detector: null_mut(),
            vad: null_mut(),
            supports_words: false,
            active: None,
        })
    }
    fn load(&mut self, v: &Value) -> Result<Value> {
        ensure!(self.model.is_null(), "Already loaded");
        let path = string(v, "path")?;
        let api = &self.api;
        // SAFETY: library default initializers own the ABI defaults. The
        // model outlives its session, which in turn owns all result buffers.
        unsafe {
            let mut options = ModelParams::default();
            (api.model_load_params_init)(&mut options);
            match v["acceleration"].as_str().unwrap_or("auto") {
                "auto" => options.backend = 0,
                "cpu" => options.backend = 1,
                key => {
                    let id = key.strip_prefix("gpu:").context("Invalid acceleration")?;
                    options.device = api
                        .devices()?
                        .into_iter()
                        .find(|(d, _)| d["id"] == id)
                        .context("The selected speech GPU is unavailable")?
                        .1;
                }
            }
            api.check((api.model_load_file)(
                path.as_ptr(),
                &options,
                &mut self.model,
            ))?;
            ensure!(!self.model.is_null(), "Failed to load speech model");
            let mut caps = Capabilities::default();
            (api.capabilities_init)(&mut caps);
            api.check((api.model_get_capabilities)(self.model, &mut caps))?;
            ensure!(caps.rate == 16_000, "Unexpected input rate");
            let languages = if caps.count > 0 {
                ensure!(
                    caps.count <= 8192 && !caps.languages.is_null(),
                    "Invalid model languages"
                );
                std::slice::from_raw_parts(caps.languages, caps.count as usize)
                    .iter()
                    .map(|s| copy(*s))
                    .collect::<Vec<_>>()
            } else {
                Vec::new()
            };
            let mut session = SessionParams::default();
            (api.session_params_init)(&mut session);
            session.threads =
                std::thread::available_parallelism().map_or(2, |n| n.get().min(8) as i32);
            api.check((api.session_init)(self.model, &session, &mut self.session))?;
            ensure!(!self.session.is_null(), "Failed to start speech session");
            if let Some(vad) = optional(v, "vad")? {
                let mut cpu = ModelParams::default();
                (api.model_load_params_init)(&mut cpu);
                cpu.backend = 1;
                if (api.model_load_file)(vad.as_ptr(), &cpu, &mut self.detector) == 0
                    && !self.detector.is_null()
                {
                    let mut params = VadSession::default();
                    (api.vad_session_params_init)(&mut params);
                    params.threads = 1;
                    if (api.vad_session_init)(self.detector, &params, &mut self.vad) != 0 {
                        self.vad = null_mut();
                    }
                }
            }
            self.supports_words = (api.model_supports)(self.model, 7);
            Ok(
                json!({"vad":!self.vad.is_null(),"backend":copy((api.model_backend)(self.model)),"languages":languages,
                "streaming":caps.stream!=0,"longForm":(api.model_supports)(self.model,2),
                "translation":caps.translate!=0,"maxMs":caps.max_ms,"vocabulary":self.supports_words}),
            )
        }
    }
    fn reset(&mut self) {
        if self.active.is_some() {
            // SAFETY: only a live stream holds options and a session.
            unsafe {
                (self.api.stream_reset)(self.session);
            }
            self.active = None;
        }
    }
    pub(super) fn handle(&mut self, v: &Value, pcm: &[f32]) -> Result<Value> {
        let op = field(v, "op")?;
        match op {
            "load" => return self.load(v),
            "devices" => {
                return Ok(
                    json!({"devices":self.api.devices()?.into_iter().map(|p|p.0).collect::<Vec<_>>(),
                "version":unsafe{copy((self.api.version)())}}),
                );
            }
            "reset" => {
                self.reset();
                return Ok(Value::Null);
            }
            _ => ensure!(!self.session.is_null(), "No speech model"),
        }
        // SAFETY: calls are synchronous. Input slices remain alive for each
        // call, and all library-owned result strings are copied immediately.
        unsafe {
            if op == "detect" {
                ensure!(!self.vad.is_null() && !pcm.is_empty(), "No voice detector");
                let api = &self.api;
                let mut params = VadParams::default();
                (api.vad_params_init)(&mut params);
                params.min_speech = 80;
                params.min_silence = 700;
                params.pad = 350;
                api.check((api.vad_run)(
                    self.vad,
                    pcm.as_ptr(),
                    pcm.len().try_into()?,
                    &params,
                ))?;
                let mut result = VadResult::default();
                (api.vad_result_init)(&mut result);
                api.check((api.vad_get_result)(self.vad, &mut result))?;
                let mut ranges = Vec::new();
                for i in 0..result.segments.min(8192) {
                    let mut seg = Segment::default();
                    (api.vad_segment_init)(&mut seg);
                    api.check((api.vad_get_segment)(self.vad, i, &mut seg))?;
                    ranges.push([seg.start, seg.end]);
                }
                return Ok(json!({"segments":ranges}));
            }
            if matches!(op, "run" | "begin") {
                self.reset();
                let options = Options::new(&self.api, v, self.supports_words)?;
                if op == "run" {
                    ensure!(!pcm.is_empty(), "Empty audio");
                    self.api.check((self.api.run)(
                        self.session,
                        pcm.as_ptr(),
                        pcm.len().try_into()?,
                        &options.params,
                    ))?;
                    return Ok(json!({"text":copy((self.api.full_text)(self.session))}));
                }
                self.api.check((self.api.stream_begin)(
                    self.session,
                    &options.params,
                    &options.stream,
                ))?;
                self.active = Some(options);
                return Ok(Value::Null);
            }
            let api = &self.api;
            ensure!(self.active.is_some(), "No transcription in progress");
            let mut update = Update::default();
            (api.stream_update_init)(&mut update);
            match op {
                "feed" if !pcm.is_empty() => api.check((api.stream_feed)(
                    self.session,
                    pcm.as_ptr(),
                    pcm.len().try_into()?,
                    &mut update,
                ))?,
                "finish" => api.check((api.stream_finalize)(self.session, &mut update))?,
                _ => bail!("Invalid stream operation"),
            }
            let mut text = Text::default();
            (api.stream_text_init)(&mut text);
            api.check((api.stream_get_text)(self.session, &mut text))?;
            let result = json!({"text":copy(text.full),"committed":copy(text.committed),"tentative":copy(text.tentative),"changed":update.changed!=0});
            if op == "finish" {
                self.reset();
            }
            Ok(result)
        }
    }
}
impl Drop for Engine<'_> {
    fn drop(&mut self) {
        self.reset();
        // SAFETY: release children first, exactly once.
        unsafe {
            if !self.vad.is_null() {
                (self.api.vad_session_free)(self.vad);
            }
            if !self.detector.is_null() {
                (self.api.model_free)(self.detector);
            }
            if !self.session.is_null() {
                (self.api.session_free)(self.session);
            }
            if !self.model.is_null() {
                (self.api.model_free)(self.model);
            }
        }
    }
}
