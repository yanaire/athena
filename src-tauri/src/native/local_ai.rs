//! Project-scoped diagnostics for endpoints configured through Provider Settings.
#![forbid(unsafe_code)]
// The central invoke handler is wired in Wave 8.
#![allow(dead_code)]

use super::{host, require_selected_project, unavailable, NativeHost, ProviderRoute, Result};
use athena_core::{desktop::Snapshot, EngineError};
use athena_providers::local_runtime::{
    CancellationToken, ExecutionOrigin, HardwareBackend, LocalBenchmarkReport, LocalModelMetadata,
    LocalNetworkPolicy, LocalRuntimeManager, RuntimeHealth, VerifiedCapabilities,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs,
    io::{ErrorKind, Read},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
    time::{SystemTime, UNIX_EPOCH},
};
use tauri::{AppHandle, Manager};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Scope {
    project_id: String,
    profile_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ModelPin {
    binding: String,
    model: String,
}

#[derive(Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(crate) enum CancelTarget {
    Diagnostic { operation_id: String },
    Stream { session_id: String, run_id: String },
}

#[derive(Serialize)]
pub(crate) struct InstalledModel {
    #[serde(flatten)]
    metadata: LocalModelMetadata,
    probe: Option<Value>,
    benchmark: Option<Value>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Discovery {
    project_id: String,
    profile_id: Option<String>,
    adapter: String,
    binding: String,
    observed_at_unix_ms: u128,
    models: Vec<InstalledModel>,
}

#[derive(Serialize)]
pub(crate) struct HardwareStatus {
    backend: HardwareBackend,
    status: &'static str,
}

fn storage() -> EngineError {
    EngineError::new(
        "local_ai_storage",
        "Could not access the local runtime record.",
    )
}

fn changed() -> EngineError {
    EngineError::new(
        "provider_profile_changed",
        "Discover models again on the selected provider.",
    )
}

// Only hashes of host-bound identifiers enter filenames, including for names such as org/model.
fn record_path(dir: &Path, kind: &str, binding: &str, model: &str) -> PathBuf {
    let mut hash = Sha256::new();
    hash.update(binding);
    hash.update([0]);
    hash.update(model);
    dir.join(format!("{kind}-{:x}.json", hash.finalize()))
}

const MAX_RECORD: u64 = 16 * 1024 * 1024;

fn write_record(path: &Path, record: &impl Serialize) -> Result<()> {
    let dir = path.parent().ok_or_else(storage)?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir).map_err(|_| storage())?;
    serde_json::to_writer(tmp.as_file_mut(), record).map_err(|_| storage())?;
    let file = tmp.as_file();
    if file.metadata().map_err(|_| storage())?.len() > MAX_RECORD {
        return Err(storage());
    }
    file.sync_all().map_err(|_| storage())?;
    tmp.persist(path).map_err(|_| storage())?;
    #[cfg(unix)]
    fs::File::open(dir)
        .and_then(|dir| dir.sync_all())
        .map_err(|_| storage())?;
    Ok(())
}

fn read_record(path: &Path) -> Result<Option<Value>> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(storage()),
    };
    if !meta.is_file() || meta.len() > MAX_RECORD {
        return Err(storage());
    }
    let reader = fs::File::open(path)
        .map_err(|_| storage())?
        .take(MAX_RECORD + 1);
    serde_json::from_reader(reader)
        .map(Some)
        .map_err(|_| storage())
}

struct Destination {
    route: ProviderRoute,
    runtime: LocalRuntimeManager,
}

// Drop unregisters even if Tauri drops a future during a network await.
type OperationKey = (String, String);
type Operations = Mutex<HashMap<OperationKey, Option<CancellationToken>>>;
struct Operation<'a> {
    registry: &'a Operations,
    key: OperationKey,
    token: CancellationToken,
}
impl Drop for Operation<'_> {
    fn drop(&mut self) {
        if let Ok(mut registry) = self.registry.lock() {
            registry.remove(&self.key);
        }
    }
}

pub(crate) struct LocalAiService {
    host: Arc<NativeHost>,
    operations: Operations,
    origin: ExecutionOrigin,
}

impl LocalAiService {
    pub(crate) fn new(host: Arc<NativeHost>) -> Self {
        Self {
            host,
            operations: Mutex::default(),
            origin: ExecutionOrigin::RealLocalRuntime,
        }
    }

    fn destination(&self, scope: &Scope, pin: Option<&ModelPin>) -> Result<Destination> {
        require_selected_project(&self.host.store, &scope.project_id)?;
        let route = self.host.provider(scope.profile_id.as_deref())?;
        if route.profile_id() != scope.profile_id.as_deref()
            || pin.is_some_and(|p| p.binding != route.binding())
        {
            return Err(changed());
        }
        let runtime = route
            .provider()
            .local_runtime(&scope.project_id, LocalNetworkPolicy::default())?;
        Ok(Destination { route, runtime })
    }

    fn validate<'a>(&'a self, scope: &Scope, route: &ProviderRoute) -> Result<MutexGuard<'a, ()>> {
        let edit = self.host.provider_edit()?;
        require_selected_project(&self.host.store, &scope.project_id)?;
        self.host.require_route(route, scope.profile_id.is_some())?;
        Ok(edit)
    }

    fn directory(&self, scope: &Scope) -> Result<PathBuf> {
        self.host
            .store
            .v040_project_dir(&scope.project_id, "local_ai")
    }

    pub(crate) async fn discover(&self, scope: &Scope) -> Result<Discovery> {
        let Destination { route, runtime } = self.destination(scope, None)?;
        let metadata = runtime.discover_local_models().await?;
        let _edit = self.validate(scope, &route)?;
        let dir = self.directory(scope)?;
        let binding = route.binding();
        let observed_at_unix_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| storage())?
            .as_millis();
        let adapter = route.provider().adapter().id();
        let record = serde_json::json!({
            "projectId": scope.project_id, "profileId": scope.profile_id, "binding": binding,
            "adapter": adapter, "observedAtUnixMs": observed_at_unix_ms, "models": metadata,
        });
        write_record(&record_path(&dir, "runtime", binding, ""), &record)?;
        let models = metadata
            .into_iter()
            .map(|metadata| {
                let read =
                    |kind| read_record(&record_path(&dir, kind, binding, &metadata.model_id));
                Ok(InstalledModel {
                    probe: read("probe")?,
                    benchmark: read("benchmark")?,
                    metadata,
                })
            })
            .collect::<Result<_>>()?;
        Ok(Discovery {
            project_id: scope.project_id.clone(),
            profile_id: scope.profile_id.clone(),
            adapter: adapter.to_owned(),
            binding: binding.to_owned(),
            observed_at_unix_ms,
            models,
        })
    }

    pub(crate) async fn test_connection(&self, scope: &Scope) -> Result<RuntimeHealth> {
        let mut dest = self.destination(scope, None)?;
        let health = dest.runtime.probe_health().await;
        let _edit = self.validate(scope, &dest.route)?;
        Ok(health)
    }

    fn operation(&self, scope: &Scope, id: &str) -> Result<Operation<'_>> {
        if uuid::Uuid::parse_str(id).is_err() {
            return Err(EngineError::new(
                "invalid_operation",
                "Expected a diagnostic operation UUID.",
            ));
        }
        let key = (scope.project_id.clone(), id.to_owned());
        let mut registry = self.operations.lock().map_err(|_| unavailable())?;
        if registry.contains_key(&key) {
            return Err(EngineError::new(
                "operation_busy",
                "This diagnostic is already running.",
            ));
        }
        let token = CancellationToken::default();
        registry.insert(key.clone(), Some(token.clone()));
        Ok(Operation {
            registry: &self.operations,
            key,
            token,
        })
    }

    // Serialize the final cancellation check and receipt publication with cancel().
    fn publish<T: Serialize>(
        &self,
        scope: &Scope,
        route: &ProviderRoute,
        op: &Operation<'_>,
        pin: &ModelPin,
        kind: &str,
        value: T,
    ) -> Result<T> {
        let _edit = self.validate(scope, route)?;
        let mut registry = self.operations.lock().map_err(|_| unavailable())?;
        if registry.get_mut(&op.key).and_then(Option::take).is_none() {
            return Err(EngineError::new(
                "cancelled",
                "Local runtime request cancelled",
            ));
        }
        write_record(
            &record_path(&self.directory(scope)?, kind, route.binding(), &pin.model),
            &value,
        )?;
        Ok(value)
    }

    pub(crate) async fn probe(
        &self,
        scope: &Scope,
        pin: &ModelPin,
        id: &str,
    ) -> Result<VerifiedCapabilities> {
        let dest = self.destination(scope, Some(pin))?;
        let op = self.operation(scope, id)?;
        let result = dest
            .runtime
            .probe_model_capabilities(&pin.model, &op.token)
            .await?;
        self.publish(scope, &dest.route, &op, pin, "probe", result)
    }

    pub(crate) async fn benchmark(
        &self,
        scope: &Scope,
        pin: &ModelPin,
        id: &str,
    ) -> Result<LocalBenchmarkReport> {
        let dest = self.destination(scope, Some(pin))?;
        let op = self.operation(scope, id)?;
        let result = dest
            .runtime
            .run_local_benchmark(&pin.model, self.origin, &op.token)
            .await?;
        self.publish(scope, &dest.route, &op, pin, "benchmark", result)
    }

    pub(crate) async fn select_model(&self, scope: &Scope, pin: &ModelPin) -> Result<Snapshot> {
        let dest = self.destination(scope, Some(pin))?;
        if !dest
            .runtime
            .discover_local_models()
            .await?
            .iter()
            .any(|m| m.model_id == pin.model)
        {
            return Err(EngineError::new(
                "invalid_model",
                "Model missing from the local catalog.",
            ));
        }
        self.bind_verified(scope, pin, &dest.route)
    }

    fn bind_verified(
        &self,
        scope: &Scope,
        pin: &ModelPin,
        route: &ProviderRoute,
    ) -> Result<Snapshot> {
        let selection = {
            let _edit = self.validate(scope, route)?;
            self.host.require_active_provider(route)?;
            let binding = route.binding();
            let proof = read_record(&record_path(
                &self.directory(scope)?,
                "probe",
                binding,
                &pin.model,
            ))?;
            let proof = proof
                .filter(|p| p["model_id"] == pin.model && p["streaming"]["status"] == "Verified")
                .ok_or_else(|| {
                    EngineError::new(
                        "unverified_model",
                        "Verify streaming for this model before selection.",
                    )
                })?;
            let tools = proof["tool_calling"]["status"] == "Verified";
            match self.host.store.active_provider_profile()? {
                Some(p) => self.host.store.select_provider_model(
                    &p.id,
                    p.revision,
                    &scope.project_id,
                    &pin.model,
                    tools,
                    binding,
                    None,
                )?,
                None => self.host.store.select_bound_model(
                    &scope.project_id,
                    &pin.model,
                    tools,
                    Some(binding),
                )?,
            }
        };
        self.host.snapshot(selection)
    }

    pub(crate) fn cancel(&self, project: &str, target: &CancelTarget) -> Result<bool> {
        require_selected_project(&self.host.store, project)?;
        match target {
            CancelTarget::Diagnostic { operation_id } => {
                let mut registry = self.operations.lock().map_err(|_| unavailable())?;
                if let Some(token) = registry
                    .get_mut(&(project.to_owned(), operation_id.clone()))
                    .and_then(Option::take)
                {
                    token.cancel();
                    Ok(true)
                } else {
                    Ok(false)
                }
            }
            CancelTarget::Stream { session_id, run_id } => {
                self.host.cancel(project, session_id, run_id)
            }
        }
    }

    pub(crate) fn hardware_status(&self, project: &str) -> Result<Vec<HardwareStatus>> {
        require_selected_project(&self.host.store, project)?;
        use HardwareBackend::*;
        Ok([
            (Cpu, "Active"),
            (AppleSiliconMlx, "PendingHardware"),
            (Cuda, "PendingHardware"),
            (Rocm, "PendingHardware"),
        ]
        .map(|(backend, status)| HardwareStatus { backend, status })
        .into())
    }
}

fn service(app: &AppHandle) -> Result<Arc<LocalAiService>> {
    if app.try_state::<Arc<LocalAiService>>().is_none() {
        app.manage(Arc::new(LocalAiService::new(host(app)?)));
    }
    Ok(app.state::<Arc<LocalAiService>>().inner().clone())
}

#[tauri::command]
pub(crate) async fn native_local_ai_discover(app: AppHandle, scope: Scope) -> Result<Discovery> {
    service(&app)?.discover(&scope).await
}

#[tauri::command]
pub(crate) async fn native_local_ai_test_connection(
    app: AppHandle,
    scope: Scope,
) -> Result<RuntimeHealth> {
    service(&app)?.test_connection(&scope).await
}

#[tauri::command]
pub(crate) async fn native_local_ai_probe_capabilities(
    app: AppHandle,
    scope: Scope,
    pin: ModelPin,
    operation_id: String,
) -> Result<VerifiedCapabilities> {
    service(&app)?.probe(&scope, &pin, &operation_id).await
}

#[tauri::command]
pub(crate) async fn native_local_ai_select_model(
    app: AppHandle,
    scope: Scope,
    pin: ModelPin,
) -> Result<Snapshot> {
    service(&app)?.select_model(&scope, &pin).await
}

#[tauri::command]
pub(crate) async fn native_local_ai_benchmark(
    app: AppHandle,
    scope: Scope,
    pin: ModelPin,
    operation_id: String,
) -> Result<LocalBenchmarkReport> {
    service(&app)?.benchmark(&scope, &pin, &operation_id).await
}

#[tauri::command]
pub(crate) async fn native_local_ai_cancel(
    app: AppHandle,
    project_id: String,
    target: CancelTarget,
) -> Result<bool> {
    service(&app)?.cancel(&project_id, &target)
}

#[tauri::command]
pub(crate) async fn native_local_ai_hardware_status(
    app: AppHandle,
    project_id: String,
) -> Result<Vec<HardwareStatus>> {
    service(&app)?.hardware_status(&project_id)
}

#[cfg(test)]
mod tests {
    use super::super::test_http::{reply, request_any};
    use super::*;
    use athena_providers::local_runtime::{
        CapabilityVerificationStatus, LoadState, VerificationLevel,
    };
    use athena_storage::providers::{ProviderAuthMode, ProviderProfileDraft};
    use serde_json::json;
    use std::{io::Write, net::TcpListener, thread, time::Duration};

    const MODEL: &str = "lab/vision-tools-70b";
    const PROJECT: &str = "lab";
    fn id() -> String {
        uuid::Uuid::new_v4().to_string()
    }

    struct Fixture {
        service: LocalAiService,
        db: PathBuf,
        _temp: tempfile::TempDir,
    }

    impl Fixture {
        fn open(db: &Path, endpoint: &str) -> LocalAiService {
            let host = NativeHost::open(db, super::super::test_storage_helper(), endpoint).unwrap();
            LocalAiService {
                origin: ExecutionOrigin::LoopbackTestServer,
                ..LocalAiService::new(host)
            }
        }

        fn new(endpoint: &str) -> Self {
            let temp = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
            let db = temp.path().join("private/workspace.sqlite");
            let service = Self::open(&db, endpoint);
            service.host.store.create_project("other", "Other").unwrap();
            service.host.store.create_project(PROJECT, "Lab").unwrap();
            Self {
                service,
                db,
                _temp: temp,
            }
        }

        fn profile(&self, adapter: &str, endpoint: &str) -> String {
            self.service
                .host
                .store
                .save_provider_profile(
                    None,
                    ProviderProfileDraft {
                        adapter_id: adapter.into(),
                        display_name: "Local test".into(),
                        endpoint: Some(endpoint.into()),
                        api_key_origin: None,
                        auth_mode: ProviderAuthMode::None,
                        api_key_env: None,
                        default_model: None,
                        reasoning_level: None,
                    },
                )
                .unwrap()
                .id
        }
    }

    fn scope(profile_id: Option<String>) -> Scope {
        Scope {
            project_id: PROJECT.into(),
            profile_id,
        }
    }

    fn pin(route: &ProviderRoute) -> ModelPin {
        ModelPin {
            model: MODEL.into(),
            binding: route.binding().into(),
        }
    }

    #[test]
    fn rejects_external_lan_and_unpinned_routes_before_io() {
        let f = Fixture::new("http://127.0.0.1:1");
        for endpoint in [
            "https://outside.invalid/v1",
            "https://169.254.169.254/v1",
            "https://192.168.1.2/v1",
        ] {
            let target = scope(Some(f.profile("openai-compatible", endpoint)));
            assert_eq!(
                f.service.destination(&target, None).err().unwrap().code,
                "invalid_endpoint"
            );
        }
        for adapter in [
            "ollama",
            "openai-compatible",
            "mlx-lm",
            "llama-cpp",
            "lm-studio",
        ] {
            let url = if adapter == "ollama" {
                "http://127.0.0.1:1"
            } else {
                "http://127.0.0.1:1/v1"
            };
            let target = scope(Some(f.profile(adapter, url)));
            let dest = f.service.destination(&target, None).unwrap();
            let foreign = ModelPin {
                model: MODEL.into(),
                binding: format!("{}x", dest.route.binding()),
            };
            assert_eq!(
                f.service
                    .destination(&target, Some(&foreign))
                    .err()
                    .unwrap()
                    .code,
                "provider_profile_changed"
            );
        }
    }

    #[test]
    fn cpu_active_and_all_accelerators_pending() {
        let f = Fixture::new("http://127.0.0.1:1");
        let rows = serde_json::to_value(f.service.hardware_status(PROJECT).unwrap()).unwrap();
        assert_eq!(
            rows,
            json!([
                {"backend":"Cpu","status":"Active"}, {"backend":"AppleSiliconMlx","status":"PendingHardware"},
                {"backend":"Cuda","status":"PendingHardware"}, {"backend":"Rocm","status":"PendingHardware"}
            ])
        );
    }

    #[test]
    fn project_switch_blocks_in_flight_publication_and_foreign_commands() {
        let f = Fixture::new("http://127.0.0.1:1");
        let s = f.service;
        let target = scope(None);
        let dest = s.destination(&target, None).unwrap();
        let op = s.operation(&target, &id()).unwrap();
        s.host.store.select_project("other").unwrap();
        let p = pin(&dest.route);
        assert_eq!(
            s.publish(&target, &dest.route, &op, &p, "probe", json!({}))
                .unwrap_err()
                .code,
            "project_mismatch"
        );
        assert_eq!(
            s.destination(&target, None).err().unwrap().code,
            "project_mismatch"
        );
        assert_eq!(
            s.hardware_status(PROJECT).err().unwrap().code,
            "project_mismatch"
        );
        assert_eq!(
            s.cancel(
                PROJECT,
                &CancelTarget::Diagnostic {
                    operation_id: op.key.1.clone()
                }
            )
            .unwrap_err()
            .code,
            "project_mismatch"
        );
        assert!(!record_path(&s.directory(&target).unwrap(), "probe", &p.binding, MODEL).exists());
    }

    #[test]
    fn restart_restores_receipts_and_router_binding_for_exact_project_and_profile() {
        let endpoint = "http://127.0.0.1:1";
        let f = Fixture::new(endpoint);
        let profile = f.profile("ollama", endpoint);
        let target = scope(Some(profile.clone()));
        let s = f.service;
        let dest = s.destination(&target, None).unwrap();
        let p = pin(&dest.route);
        let proof = json!({"model_id":MODEL,"streaming":{"status":"Verified"},"tool_calling":{"status":"Unsupported"}});
        let report = json!({"model":{"model_id":MODEL},"execution_origin":"LoopbackTestServer","hardware_verification":"PendingHardware"});
        for (kind, value) in [("probe", &proof), ("benchmark", &report)] {
            let op = s.operation(&target, &id()).unwrap();
            s.publish(&target, &dest.route, &op, &p, kind, value)
                .unwrap();
        }
        // Inactive profiles are inspectable, but cannot be pinned to a project.
        assert!(s.bind_verified(&target, &p, &dest.route).is_err());
        let stored = s.host.store.provider_profile(&profile).unwrap();
        s.host
            .store
            .activate_provider_profile(&profile, stored.revision)
            .unwrap();
        drop(s);
        let resumed = Fixture::open(&f.db, endpoint);
        let dest = resumed.destination(&target, Some(&p)).unwrap();
        let dir = resumed.directory(&target).unwrap();
        assert_eq!(
            read_record(&record_path(&dir, "probe", &p.binding, MODEL)).unwrap(),
            Some(proof)
        );
        assert_eq!(
            read_record(&record_path(&dir, "benchmark", &p.binding, MODEL)).unwrap(),
            Some(report)
        );
        resumed.bind_verified(&target, &p, &dest.route).unwrap();
        let project = resumed
            .host
            .store
            .selection()
            .unwrap()
            .projects
            .into_iter()
            .find(|p| p.id == PROJECT)
            .unwrap();
        assert_eq!(project.model.as_deref(), Some(MODEL));
        assert_eq!(project.model_binding.as_deref(), Some(p.binding.as_str()));
        assert!(!project.model_tools);
        assert_eq!(
            resumed
                .host
                .store
                .provider_profile(&profile)
                .unwrap()
                .default_model
                .as_deref(),
            Some(MODEL)
        );
        resumed.host.store.select_project("other").unwrap();
        let other = Scope {
            project_id: "other".into(),
            profile_id: Some(profile),
        };
        let dest = resumed.destination(&other, Some(&p)).unwrap();
        assert_eq!(
            resumed
                .bind_verified(&other, &p, &dest.route)
                .err()
                .unwrap()
                .code,
            "unverified_model"
        );
    }

    #[test]
    fn cancellation_targets_one_operation_or_existing_chat_stream() {
        let f = Fixture::new("http://127.0.0.1:1");
        let s = f.service;
        let target = scope(None);
        let op_id = id();
        let op = s.operation(&target, &op_id).unwrap();
        assert_eq!(
            s.operation(&target, &op_id).err().unwrap().code,
            "operation_busy"
        );
        let cancel = CancelTarget::Diagnostic {
            operation_id: op_id.clone(),
        };
        assert!(s.cancel(PROJECT, &cancel).unwrap());
        assert!(!s.cancel(PROJECT, &cancel).unwrap());
        assert_eq!(
            tauri::async_runtime::block_on(op.token.run(std::future::pending::<Result<()>>()))
                .unwrap_err()
                .code,
            "cancelled"
        );
        let dest = s.destination(&target, None).unwrap();
        assert_eq!(
            s.publish(
                &target,
                &dest.route,
                &op,
                &pin(&dest.route),
                "probe",
                json!({})
            )
            .unwrap_err()
            .code,
            "cancelled"
        );
        drop(op);
        assert!(s.operation(&target, &op_id).is_ok());
        s.host
            .store
            .create_session(PROJECT, "chat", "Chat")
            .unwrap();
        let reservation = s.host.reserve("chat").unwrap();
        assert!(!s
            .cancel(
                PROJECT,
                &CancelTarget::Stream {
                    session_id: "chat".into(),
                    run_id: id()
                }
            )
            .unwrap());
        assert!(s
            .cancel(
                PROJECT,
                &CancelTarget::Stream {
                    session_id: "chat".into(),
                    run_id: reservation.run.clone()
                }
            )
            .unwrap());
        assert!(reservation.cancel.is_cancelled());
    }

    fn listener() -> Option<TcpListener> {
        match TcpListener::bind(("127.0.0.1", 0)) {
            Ok(tcp) => Some(tcp),
            Err(e) if e.kind() == ErrorKind::PermissionDenied => {
                eprintln!("SKIP live local AI fixture: loopback TCP bind denied ({e})");
                None
            }
            Err(e) => panic!("loopback fixture: {e}"),
        }
    }

    #[test]
    fn live_discovery_probe_benchmark_and_launcher_selection() {
        let Some(tcp) = listener() else { return };
        let endpoint = format!("http://{}", tcp.local_addr().unwrap());
        let f = Fixture::new(&endpoint);
        let server = thread::spawn(move || loop {
            let (mut stream, route, body) = request_any(&tcp);
            match route.as_str() {
                "/api/tags" => reply(
                    stream,
                    &json!({"models":[{"name":MODEL,"size":123}]}).to_string(),
                ),
                "/api/show" => reply(
                    stream,
                    r#"{"details":{"quantization_level":"Q4","hardware_backend":"cuda"},"context_length":4096,"capabilities":["tools","vision"]}"#,
                ),
                "/api/embed" => reply(stream, r#"{"embeddings":[[1,2]]}"#),
                "/api/chat" => {
                    let body: Value = serde_json::from_slice(&body).unwrap();
                    if body["stream"] == true {
                        let data = "{\"done\":false,\"message\":{\"role\":\"assistant\",\"content\":\"text\"}}\n{\"done\":true,\"message\":{\"role\":\"assistant\",\"content\":\"\"},\"eval_count\":2}\n";
                        write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: application/x-ndjson\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{data}", data.len()).unwrap();
                    } else if body["tools"].is_array() {
                        stream.write_all(b"HTTP/1.1 405 Method Not Allowed\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
                    } else {
                        let text = if body["format"].is_object() {
                            r#"{"probe":17}"#
                        } else {
                            "OK"
                        };
                        reply(stream, &json!({"message":{"role":"assistant","content":text},"load_duration":2500000}).to_string());
                    }
                }
                "/done" => break,
                _ => panic!("unexpected route {route}"),
            }
        });
        let s = f.service;
        tauri::async_runtime::block_on(async {
            tokio::time::timeout(Duration::from_secs(10), async {
                let target = scope(None);
                let health = s.test_connection(&target).await.unwrap();
                assert_eq!(health.state, LoadState::Ready);
                let found = s.discover(&target).await.unwrap();
                let m = &found.models[0];
                assert_eq!(m.metadata.quantization.as_deref(), Some("Q4"));
                assert_eq!(m.metadata.context_length, Some(4096));
                assert_eq!(m.metadata.disk_size_bytes, Some(123));
                assert_eq!(m.metadata.hardware_backend, HardwareBackend::Cuda);
                assert!(m.probe.is_none());
                let p = ModelPin {
                    binding: found.binding,
                    model: MODEL.into(),
                };
                assert_eq!(
                    s.select_model(&target, &p).await.err().unwrap().code,
                    "unverified_model"
                );
                let proof = s.probe(&target, &p, &id()).await.unwrap();
                use CapabilityVerificationStatus::*;
                assert_eq!(
                    [
                        proof.streaming.status,
                        proof.structured_json.status,
                        proof.embeddings.status,
                        proof.tool_calling.status,
                        proof.vision.status
                    ],
                    [Verified, Verified, Verified, Unsupported, Unverified]
                );
                let report = s.benchmark(&target, &p, &id()).await.unwrap();
                assert_eq!(report.execution_origin, ExecutionOrigin::LoopbackTestServer);
                assert_eq!(
                    report.hardware_verification,
                    VerificationLevel::PendingHardware
                );
                assert_eq!(report.load_time_ms, Some(2.5));
                assert_eq!(report.output_tokens, Some(2));
                assert_eq!(report.tool_call_success_rate, 0.);
                let snap = s.select_model(&target, &p).await.unwrap();
                assert!(snap
                    .selection
                    .projects
                    .iter()
                    .any(|p| p.model.as_deref() == Some(MODEL) && !p.model_tools));
                drop(s);
                let restarted = Fixture::open(&f.db, &endpoint);
                let found = restarted.discover(&target).await.unwrap();
                assert_eq!(
                    found.models[0].probe.as_ref().unwrap()["streaming"]["status"],
                    "Verified"
                );
                assert_eq!(
                    found.models[0].benchmark.as_ref().unwrap()["load_time_ms"],
                    2.5
                );
            })
            .await
            .unwrap();
        });
        let mut stop =
            std::net::TcpStream::connect(endpoint.trim_start_matches("http://")).unwrap();
        stop.write_all(b"GET /done HTTP/1.1\r\n\r\n").unwrap();
        server.join().unwrap();
    }

    #[test]
    fn live_cancel_aborts_stalled_probe_before_receipt() {
        let Some(tcp) = listener() else { return };
        let endpoint = format!("http://{}", tcp.local_addr().unwrap());
        let f = Fixture::new(&endpoint);
        let (started, waiting) = tokio::sync::oneshot::channel();
        let server = thread::spawn(move || {
            let (mut stream, route, _) = request_any(&tcp);
            assert_eq!(route, "/api/tags");
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            started.send(()).unwrap();
            let mut byte = [0];
            match stream.read(&mut byte) {
                Ok(0) => (),
                Err(e) if e.kind() == ErrorKind::ConnectionReset => (),
                result => panic!("client failed to close stalled request: {result:?}"),
            }
        });
        let s = Arc::new(f.service);
        tauri::async_runtime::block_on(async {
            tokio::time::timeout(Duration::from_secs(8), async {
                let target = scope(None);
                let p = pin(&s.destination(&target, None).unwrap().route);
                let op = id();
                let task = {
                    let svc = s.clone();
                    let op = op.clone();
                    tokio::spawn(async move { svc.probe(&target, &p, &op).await })
                };
                waiting.await.unwrap();
                assert!(s
                    .cancel(PROJECT, &CancelTarget::Diagnostic { operation_id: op })
                    .unwrap());
                assert_eq!(task.await.unwrap().unwrap_err().code, "cancelled");
                assert_eq!(
                    s.directory(&scope(None))
                        .unwrap()
                        .read_dir()
                        .unwrap()
                        .count(),
                    0
                );
            })
            .await
            .unwrap();
        });
        server.join().unwrap();
    }
}
