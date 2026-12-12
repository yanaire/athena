//! Local diagnostics expose program names and numeric counters for this host
//! tree. Never include command arguments, prompts or environment variables.
use crate::{Host, now, required};
use anyhow::{Context, Result, bail, ensure};
use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    sync::Mutex,
    time::Instant,
};
use sysinfo::{Disks, Pid, ProcessRefreshKind, ProcessesToUpdate, System};

pub(crate) mod distribution;
pub(crate) mod telemetry;
mod triage;
pub(crate) mod update;
mod usage;

const SAMPLE_INTERVAL: u64 = 2000;
const HISTORY: usize = 900;

#[derive(Default)]
pub struct Diagnostics {
    distribution: distribution::Manager,
    resource: Mutex<Resources>,
    npm: Mutex<HashMap<String, (Instant, Value)>>,
    spans: Mutex<VecDeque<Span>>,
    serial: std::sync::atomic::AtomicU64,
}

#[derive(Clone)]
struct Span {
    serial: u64,
    method: String,
    at: String,
    elapsed: f64,
    failed: bool,
}
#[derive(Default)]
struct Resources {
    system: System,
    samples: VecDeque<(i64, Value)>,
    last: Option<Instant>,
}

fn time_string(timestamp: i64) -> String {
    DateTime::<Utc>::from_timestamp_millis(timestamp)
        .map(|t| t.to_rfc3339())
        .unwrap_or_else(now)
}

fn no() -> Value {
    json!({"_tag":"None"})
}
fn optional(value: Option<&str>) -> Value {
    value
        .map(|s| json!({"_tag":"Some","value":s}))
        .unwrap_or_else(no)
}
fn bytes(v: &Value, k: &str) -> u64 {
    v[k].as_u64().unwrap_or(0)
}
fn number(v: &Value, k: &str) -> f64 {
    v[k].as_f64().unwrap_or(0.)
}

fn aggregate(rows: &[Value]) -> Value {
    let sum = |k: &str| rows.iter().map(|p| bytes(p, k)).sum::<u64>();
    let floats = |k: &str| rows.iter().map(|p| number(p, k)).sum::<f64>();
    json!({"processCount":rows.len(),"currentCpuPercent":floats("cpuPercent"),"cpuTimeMs":sum("cpuTimeMs"),
        "currentRssBytes":sum("residentBytes"),"peakRssBytes":sum("peakResidentBytes"),
        "ioReadBytes":sum("ioReadBytes"),"ioWriteBytes":sum("ioWriteBytes"),"ioReadBytesPerSecond":floats("ioReadBytesPerSecond"),
        "ioWriteBytesPerSecond":floats("ioWriteBytesPerSecond"),"processStarts":0,"processExits":0})
}

impl Resources {
    fn sample(&mut self, forced: bool) -> Result<Value> {
        if !forced
            && self
                .last
                .is_some_and(|t| t.elapsed().as_millis() < u128::from(SAMPLE_INTERVAL))
            && let Some((_, previous)) = self.samples.back()
        {
            return Ok(previous.clone());
        }
        let start = Instant::now();
        let at = now();
        let timestamp = Utc::now().timestamp_millis();
        let system = &mut self.system;
        system.refresh_memory();
        system.refresh_cpu_all();
        system.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing()
                .with_memory()
                .with_cpu()
                .with_disk_usage(),
        );
        let elapsed = self.last.map(|v| v.elapsed().as_secs_f64().max(0.001));
        let prev = self
            .samples
            .back()
            .and_then(|(_, v)| v["processes"].as_array());
        let root = Pid::from_u32(std::process::id());
        let mut tree = HashMap::<Pid, Vec<Pid>>::new();
        for (&pid, p) in system.processes() {
            if let Some(parent) = p.parent() {
                tree.entry(parent).or_default().push(pid);
            }
        }
        let mut queue = VecDeque::from([(root, 0)]);
        let mut processes = Vec::<Value>::new();
        while let Some((pid, depth)) = queue.pop_front() {
            let Some(p) = system.process(pid) else {
                continue;
            };
            if processes.len() >= 1024 || depth > 64 {
                break;
            }
            let start_ms = p.start_time() * 1000;
            let children = tree.remove(&pid).unwrap_or_default();
            for &child in &children {
                queue.push_back((child, depth + 1));
            }
            let child_ids = children.iter().map(|p| p.as_u32()).collect::<Vec<_>>();
            let name = p.name().to_string_lossy().into_owned();
            let kind = match name.as_str() {
                _ if pid == root => "server",
                "zsh" | "sh" | "bash" | "pwsh" | "fish" | "cmd.exe" => "terminal-root",
                "codex" | "claude" | "opencode" | "cursor-agent" | "grok" => "provider-root",
                _ => "server-child",
            };
            let previous = prev.and_then(|rows| {
                rows.iter().find(|q| {
                    q["identity"]["pid"] == pid.as_u32() && q["identity"]["startTimeMs"] == start_ms
                })
            });
            let peak = previous
                .map(|v| bytes(v, "peakResidentBytes"))
                .unwrap_or_default()
                .max(p.memory());
            let disk = p.disk_usage();
            let rate = |n: u64| elapsed.map_or(0., |secs| n as f64 / secs);
            processes.push(json!({"identity":{"pid":pid.as_u32(),"startTimeMs":start_ms},"ppid":p.parent().map(|p|p.as_u32()).unwrap_or_default(),
                "childPids":child_ids,"depth":depth,"name":name,"command":name,"status":p.status().to_string(),"category":kind,
                "cpuPercent":p.cpu_usage(),"cpuTimeMs":p.accumulated_cpu_time(),"residentBytes":p.memory(),"peakResidentBytes":peak,
                "virtualBytes":p.virtual_memory(),"ioReadBytes":disk.total_read_bytes,"ioWriteBytes":disk.total_written_bytes,
                "ioReadBytesPerSecond":rate(disk.read_bytes),"ioWriteBytesPerSecond":rate(disk.written_bytes),
                "ioSemantics":"storage","runTimeMs":p.run_time()*1000,
                "firstSeenAt":previous.map(|v|&v["firstSeenAt"]).cloned().unwrap_or_else(||json!(at)),"lastSeenAt":at}));
        }
        ensure!(!processes.is_empty(), "Could not inspect the current host");
        let mut all = aggregate(&processes);
        let launched = processes
            .iter()
            .filter(|p| !prev.is_some_and(|v| v.iter().any(|q| p["identity"] == q["identity"])))
            .count();
        all["processStarts"] = json!(launched);
        all["processExits"] = json!(
            prev.map_or(0, Vec::len)
                .saturating_sub(processes.len() - launched)
        );
        let empty = aggregate(&[]);
        let status =
            json!({"status":"healthy","lastSampleAt":optional(Some(&at)),"lastError":no()});
        let health = json!({"native":status,"desktop":{"status":"unavailable","lastSampleAt":no(),"lastError":no()},
            "sidecarVersion":no(),"sidecarPid":no(),"restartCount":0,"collectionDurationMicros":start.elapsed().as_micros() as u64,
            "scannedProcessCount":system.processes().len(),"retainedProcessCount":processes.len(),"inaccessibleProcessCount":0});
        let snapshot = json!({"readAt":at,"sampleIntervalMs":SAMPLE_INTERVAL,"processes":processes,
            "groups":{"backend":all,"electron":empty,"monitor":empty,"allT3":all},"health":health,"speedLimitPercent":no(),
            "power":{"source":"unknown","idle":"unknown","idleSeconds":null,"locked":"unknown","suspended":false,"onBattery":"unknown",
                "lowPowerMode":"unknown","thermalState":"unknown","stale":true,"updatedAt":at},"attribution":{"readAt":at,"entries":[]}});
        self.last = Some(start);
        self.samples.push_back((timestamp, snapshot.clone()));
        if self.samples.len() > HISTORY {
            self.samples.pop_front();
        }
        Ok(snapshot)
    }

    fn history(&self, input: &Value, current: &Value) -> Result<Value> {
        let window = input["windowMs"]
            .as_i64()
            .context("Expected a time window")?;
        let interval = input["bucketMs"]
            .as_i64()
            .context("Expected a sample bucket")?;
        ensure!(
            window > 0 && interval > 0 && window <= 86_400_000,
            "Invalid resource window"
        );
        let start = Utc::now().timestamp_millis() - window;
        let since = input["sinceTimestamp"].as_i64();
        let mut grouped = BTreeMap::<i64, Vec<&Value>>::new();
        let mut by_process = BTreeMap::<String, Vec<&Value>>::new();
        for (at, snap) in &self.samples {
            if *at < start {
                continue;
            }
            if since.is_none_or(|n| *at >= n) {
                grouped
                    .entry(at / interval * interval)
                    .or_default()
                    .push(&snap["groups"]["allT3"]);
            }
            for p in snap["processes"].as_array().into_iter().flatten() {
                let ident = &p["identity"];
                by_process
                    .entry(format!("{}:{}", ident["pid"], ident["startTimeMs"]))
                    .or_default()
                    .push(p);
            }
        }
        let mut total = 0.;
        let mut top = Vec::new();
        for (key, rows) in by_process {
            let last = rows.last().unwrap();
            let cpu = rows.iter().map(|p| number(p, "cpuPercent")).sum::<f64>();
            let cpu_seconds =
                ((bytes(last, "cpuTimeMs").saturating_sub(bytes(rows[0], "cpuTimeMs"))) as f64)
                    / 1000.;
            total += cpu_seconds;
            let peak = rows
                .iter()
                .map(|p| number(p, "cpuPercent"))
                .fold(0., f64::max);
            top.push(json!({"processKey":key,"identity":last["identity"],"pid":last["identity"]["pid"],"ppid":last["ppid"],"name":last["name"],
                "command":last["command"],"depth":last["depth"],"isServerRoot":last["depth"]==0,"category":last["category"],
                "firstSeenAt":last["firstSeenAt"],"lastSeenAt":last["lastSeenAt"],"currentCpuPercent":last["cpuPercent"],"maxCpuPercent":peak,
                "avgCpuPercent":cpu/rows.len() as f64,"cpuSecondsApprox":cpu_seconds,"cpuTimeMs":last["cpuTimeMs"],"currentRssBytes":last["residentBytes"],
                "maxRssBytes":last["peakResidentBytes"],"peakRssBytes":last["peakResidentBytes"],"sampleCount":rows.len(),
                "ioReadBytes":last["ioReadBytes"],"ioWriteBytes":last["ioWriteBytes"],"ioSemantics":last["ioSemantics"]}));
        }
        top.sort_by_key(|v| std::cmp::Reverse(bytes(v, "currentRssBytes")));
        top.truncate(100);
        let mut buckets = Vec::new();
        for (start, rows) in grouped {
            let largest = |name| {
                rows.iter()
                    .map(|p| bytes(p, name))
                    .max()
                    .unwrap_or_default()
            };
            let cpu = rows
                .iter()
                .map(|p| number(p, "currentCpuPercent"))
                .collect::<Vec<_>>();
            let io = |name| bytes(rows[rows.len() - 1], name).saturating_sub(bytes(rows[0], name));
            buckets.push(json!({"startedAt":time_string(start),"endedAt":time_string(start.saturating_add(interval)),
                "avgCpuPercent":cpu.iter().sum::<f64>()/cpu.len() as f64,"maxCpuPercent":cpu.into_iter().fold(0.,f64::max),
                "maxRssBytes":largest("currentRssBytes"),"maxProcessCount":largest("processCount"),
                "ioReadBytes":io("ioReadBytes"),"ioWriteBytes":io("ioWriteBytes")}));
        }
        Ok(
            json!({"readAt":current["readAt"],"windowMs":window,"bucketMs":interval,"sampleIntervalMs":SAMPLE_INTERVAL,
            "retainedSampleCount":self.samples.len(),"incremental":since.is_some(),"buckets":buckets,"topProcesses":top,
            "health":current["health"],"totalCpuSecondsApprox":total,"error":no()}),
        )
    }
}

impl Diagnostics {
    pub fn span(&self, method: &str, started: Instant, failed: bool) {
        if let Ok(mut entries) = self.spans.lock() {
            if entries.len() >= 2048 {
                entries.pop_front();
            }
            let serial = self
                .serial
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
                + 1;
            entries.push_back(Span {
                serial,
                method: method.to_string(),
                elapsed: started.elapsed().as_secs_f64() * 1000.,
                at: now(),
                failed,
            });
        }
    }

    fn traces(&self) -> Result<Value> {
        let spans = self
            .spans
            .lock()
            .map_err(|_| anyhow::anyhow!("Cannot access traces"))?;
        let mut groups = BTreeMap::<String, (usize, usize, f64, f64)>::new();
        let mut slow = Vec::new();
        let mut failures = Vec::new();
        for (i, span) in spans.iter().enumerate() {
            let row = groups.entry(span.method.clone()).or_default();
            row.0 += 1;
            row.1 += usize::from(span.failed);
            row.2 += span.elapsed;
            row.3 = row.3.max(span.elapsed);
            if span.elapsed >= 250. || span.failed {
                let value = json!({"name":span.method,"durationMs":span.elapsed,"endedAt":span.at,"cause":"Request failed",
                    "traceId":format!("local-{i}"),"spanId":format!("{i}")});
                if span.failed {
                    failures.push(value.clone());
                }
                if span.elapsed >= 250. {
                    slow.push(value);
                }
            }
        }
        let mut top = Vec::new();
        let mut common = Vec::new();
        for (name, (count, bad, total, max)) in groups {
            top.push(json!({"name":name,"count":count,"failureCount":bad,"totalDurationMs":total,"averageDurationMs":total/count as f64,"maxDurationMs":max}));
            if bad > 0
                && let Some(last) = failures.iter().rev().find(|r| r["name"] == name)
            {
                common.push(json!({"name":name,"count":bad,"cause":"Request failed","lastSeenAt":last["endedAt"],"traceId":last["traceId"],"spanId":last["spanId"]}));
            }
        }
        top.sort_by_key(|v| std::cmp::Reverse(bytes(v, "count")));
        slow.sort_by(|a, b| number(b, "durationMs").total_cmp(&number(a, "durationMs")));
        let slow_count = slow.len();
        let bad = failures.len();
        failures.reverse();
        failures.truncate(20);
        slow.truncate(20);
        top.truncate(20);
        Ok(
            json!({"traceFilePath":"memory://t3-code/rpc","scannedFilePaths":[],"readAt":now(),"recordCount":spans.len(),"parseErrorCount":0,
            "firstSpanAt":optional(spans.front().map(|s|s.at.as_str())),"lastSpanAt":optional(spans.back().map(|s|s.at.as_str())),
            "failureCount":bad,"interruptionCount":0,"slowSpanThresholdMs":250,"slowSpanCount":slow_count,"logLevelCounts":{},
            "topSpansByCount":top,"slowestSpans":slow,"commonFailures":common,"latestFailures":failures,"latestWarningAndErrorLogs":[],
            "partialFailure":no(),"error":no()}),
        )
    }
}
impl Host {
    pub(crate) fn diagnostics(&self, method: &str, input: &Value) -> Result<Value> {
        match method{
            "server.getTraceDiagnostics"=>return self.diagnostics.traces(),
            "server.getUsageSummary"=>return self.usage_summary(input),
            "server.refreshUsageRates"=>return self.usage_rates(),
            "server.getStorageCleanupReport"=>return Ok(self.database.record("reports","cleanup")?.unwrap_or_default()),
            "server.runStorageCleanup"=>return self.cleanup(),
            "server.reportClientActivity"=>{
                let client=required(input,"clientId")?;
                ensure!(client.len()<=256,"Client ID too long");
                let expire=Utc::now().timestamp_millis()+input["ttlMs"].as_i64().unwrap_or(60_000).clamp(1000,600000);
                self.database.edit_records(|db|{
                    db.execute("DELETE FROM records WHERE namespace='activity' AND value->>'expires' < ?",[Utc::now().timestamp_millis()])?;
                    crate::db::records::put(db,"activity",client,&json!({"expires":expire,"visible":input["visible"],"focused":input["focused"],
                        "clientKind":input["clientKind"],"recentlyInteracted":input["recentlyInteracted"],"observedAt":input["observedAt"]}))
                })?;
                return Ok(Value::Null);
            }
            "server.getDatabaseStorage"|"server.reclaimDatabaseSpace"=>return self.database.read(|db|{
                let query=|key:&str|->Result<i64>{Ok(db.query_row(&format!("PRAGMA {key}"),[],|r|r.get(0))?)};
                let page=query("page_size")?;
                if method=="server.reclaimDatabaseSpace"{
                    db.execute_batch("PRAGMA wal_checkpoint(TRUNCATE); VACUUM; PRAGMA optimize;")?;
                    return Ok(Value::Null);
                }
                Ok(json!({"databaseBytes":page*query("page_count")?,"reclaimableBytes":page*query("freelist_count")?,
                    "incrementalVacuumEnabled":query("auto_vacuum")?==2,"compactCommand":"VACUUM","canReclaim":true}))
            }),
            _=>{}
        }
        let mut resource = self
            .diagnostics
            .resource
            .lock()
            .map_err(|_| anyhow::anyhow!("Resource collection unavailable"))?;
        let first = resource.last.is_none();
        let snapshot = resource.sample(matches!(
            method,
            "server.signalProcess" | "server.retryResourceTelemetry"
        ))?;
        let system = &resource.system;
        let processes = snapshot["processes"].as_array().unwrap();
        match method {
            "server.getHostResources" => {
                let disks = Disks::new_with_refreshed_list();
                let storage = disks
                    .iter()
                    .filter(|d| self.state.starts_with(d.mount_point()))
                    .max_by_key(|d| d.mount_point().components().count());
                let mut result = json!({"sampledAt":Utc::now().timestamp_millis(),"cpuUtilization":(!first).then_some(system.global_cpu_usage()/100.),
                    "cpuCount":system.cpus().len().max(1),"availableMemoryBytes":system.available_memory(),"totalMemoryBytes":system.total_memory()});
                if let Some(disk) = storage {
                    result["diskFreeBytes"] = json!(disk.available_space());
                    result["diskTotalBytes"] = json!(disk.total_space());
                    result["disks"] = json!([{"mount":disk.mount_point(),"label":disk.name().to_string_lossy(),
                        "freeBytes":disk.available_space(),"totalBytes":disk.total_space(),"isT3Storage":true}]);
                }
                Ok(result)
            }
            "server.getProcessDiagnostics" => {
                let mut rows = Vec::new();
                for process in processes {
                    let mut row = process.clone();
                    row["pid"] = row["identity"]["pid"].clone();
                    row["startTimeMs"] = row["identity"]["startTimeMs"].clone();
                    row["rssBytes"] = row["residentBytes"].clone();
                    row["pgid"] = no();
                    row["elapsed"] = json!(format!("{}s", bytes(&row, "runTimeMs") / 1000));
                    rows.push(row);
                }
                let stats = &snapshot["groups"]["allT3"];
                Ok(
                    json!({"serverPid":std::process::id(),"readAt":snapshot["readAt"],"processCount":rows.len(),
                    "totalRssBytes":stats["currentRssBytes"],"totalCpuPercent":stats["currentCpuPercent"],"processes":rows,"error":no()}),
                )
            }
            "server.getProcessResourceHistory" | "server.getResourceTelemetryHistory" => {
                resource.history(input, &snapshot)
            }
            "subscribeResourceTelemetry" => Ok(snapshot),
            "server.retryResourceTelemetry" => Ok(json!({"accepted":true,"snapshot":snapshot})),
            "server.signalProcess" => {
                let pid = u32::try_from(input["pid"].as_u64().context("PID required")?)?;
                ensure!(
                    pid != std::process::id()
                        && pid > 1
                        && processes.iter().any(|p| p["identity"]["pid"] == pid
                            && p["identity"]["startTimeMs"] == input["startTimeMs"]),
                    "Process changed or not a child of this host"
                );
                let signal = match required(input, "signal")? {
                    "SIGINT" => sysinfo::Signal::Interrupt,
                    "SIGKILL" => sysinfo::Signal::Kill,
                    _ => bail!("Unknown signal"),
                };
                let process = system
                    .process(Pid::from_u32(pid))
                    .context("Process ended")?;
                let sent = process.kill_with(signal).unwrap_or(false);
                Ok(
                    json!({"pid":pid,"signal":input["signal"],"signaled":sent,"message":optional((!sent).then_some("Signal unavailable"))}),
                )
            }
            _ => bail!("Unknown diagnostics request"),
        }
    }

    fn cleanup(&self) -> Result<Value> {
        let started = now();
        let mut entries = Vec::new();
        let (mut removed, mut kept, mut failed, mut freed) = (0, 0, 0, 0_u64);
        for (kind, dir) in [
            ("logs", "logs"),
            ("worktree", "worktrees"),
            ("browser-artifacts", "browser-artifacts"),
        ] {
            let root = self.state.join(dir);
            if !root.is_dir() || root.is_symlink() {
                continue;
            }
            for entry in std::fs::read_dir(&root)?.flatten() {
                let meta = entry.path().symlink_metadata()?;
                let old = meta
                    .modified()
                    .ok()
                    .and_then(|m| m.elapsed().ok())
                    .is_some_and(|age| age.as_secs() > 30 * 86400);
                let name = entry.file_name();
                let allowed = match kind {
                    "logs" => name.to_string_lossy().ends_with(".log"),
                    "browser-artifacts" => name.to_string_lossy().starts_with("capture-"),
                    _ => false,
                };
                let (result, reason) = if old && allowed && meta.is_file() {
                    match std::fs::remove_file(entry.path()) {
                        Ok(()) => {
                            removed += 1;
                            freed += meta.len();
                            ("removed", "Expired generated artifact")
                        }
                        Err(_) => {
                            failed += 1;
                            ("failed", "Could not remove file")
                        }
                    }
                } else {
                    kept += 1;
                    (
                        "kept",
                        if kind == "worktree" {
                            "Review worktree changes before removal"
                        } else {
                            "Retained"
                        },
                    )
                };
                entries.push(json!({"kind":kind,"outcome":result,"reason":reason,"path":entry.path(),"threadId":null,"threadTitle":null,
                    "bytes":meta.is_file().then_some(meta.len())}));
            }
        }
        let omitted = entries.len().saturating_sub(500);
        entries.truncate(500);
        let report = json!({"trigger":"manual","startedAt":started,"finishedAt":now(),"entries":entries,
            "counts":{"removed":removed,"kept":kept,"failed":failed},"omittedCount":omitted,"bytesFreed":freed});
        self.database.put("reports", "cleanup", &report)?;
        Ok(report)
    }
}
