//! Host-dispatched scientific tool tasks. These receipts describe tool execution, not model speech.
use super::{emg, Pin, Reservation, Result};
use athena_core::{EngineError, Event};
use athena_research::discovery;
use athena_runtime::CancellationToken;
use athena_storage::{publication::Receipt, BotDispatch, BotProfile, DesktopStore};
use serde::Serialize;
use serde_json::{json, Value};
use tokio::time::Instant;
use uuid::Uuid;

pub(super) struct Parent<'a> {
    pub store: &'a DesktopStore,
    pub project: &'a str,
    pub session: &'a str,
    pub run: &'a str,
    pub emit: &'a (dyn Fn(&Event) + Sync),
}

impl Parent<'_> {
    pub(super) fn record(&self, kind: &str, payload: &Value) -> Result<()> {
        let event = self
            .store
            .journal()
            .record_event(self.session, self.run, kind, payload)?;
        (self.emit)(&event);
        Ok(())
    }
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Operation {
    EmgAnalysis,
    LiteratureSearch,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Identity {
    task_id: String,
    session_id: String,
    run_id: String,
    bot_id: String,
    bot_revision: i64,
    operation: Operation,
    delegated: bool,
}

pub(super) struct Task<'a> {
    parent: &'a Parent<'a>,
    identity: Identity,
    settled: bool,
}

impl<'a> Task<'a> {
    pub fn start(
        parent: &'a Parent<'a>,
        lead: &BotProfile,
        member: Option<&BotProfile>,
        operation: Operation,
    ) -> Result<Self> {
        let actor = member.unwrap_or(lead);
        let current = parent.store.bot(parent.project, &actor.id)?;
        if current.project != actor.project
            || current.revision != actor.revision
            || !current.enabled
        {
            return Err(EngineError::new(
                "bot_revision_changed",
                "The research bot is unavailable or its profile changed.",
            ));
        }
        let delegated = actor.id != lead.id;
        let identity = Identity {
            task_id: Uuid::new_v4().to_string(),
            session_id: if delegated {
                Uuid::new_v4().to_string()
            } else {
                parent.session.to_owned()
            },
            run_id: if delegated {
                Uuid::new_v4().to_string()
            } else {
                parent.run.to_owned()
            },
            bot_id: actor.id.clone(),
            bot_revision: actor.revision,
            operation,
            delegated,
        };
        if delegated {
            let instruction = match operation {
                Operation::EmgAnalysis => {
                    "Measure the approved EMG dataset with the registered RMS tool."
                }
                Operation::LiteratureSearch => {
                    "Retrieve literature records for the approved Crossref query."
                }
            };
            parent.store.create_research_tool_session(
                parent.project,
                &identity.session_id,
                parent.run,
            )?;
            parent.store.dispatch_bot_revision(
                BotDispatch {
                    project: parent.project,
                    session: &identity.session_id,
                    bot: &actor.id,
                    task: &identity.task_id,
                    body: instruction,
                    source_run: None,
                },
                Some(actor.revision),
            )?;
            if let Err(err) = parent.store.journal().begin_bot_run(
                parent.project,
                &identity.session_id,
                &identity.run_id,
                &identity.task_id,
                instruction,
            ) {
                parent.store.discard_unadmitted_direct_bot_delivery(
                    parent.project,
                    &identity.session_id,
                    &identity.task_id,
                )?;
                return Err(err);
            }
        }
        let task = Self {
            parent,
            identity,
            settled: false,
        };
        task.parent
            .record("workflow.task_started", &json!(task.identity))?;
        Ok(task)
    }

    pub fn finish<T>(
        mut self,
        output: Result<T>,
        editions: impl FnOnce(&T) -> Vec<&Receipt>,
    ) -> Result<T> {
        let checked = output.and_then(|value| {
            let editions = editions(&value);
            for receipt in &editions {
                let (current, _) =
                    Pin::from(*receipt).open(self.parent.store, self.parent.project)?;
                if &current != *receipt {
                    return Err(EngineError::new(
                        "edition_changed",
                        "The research tool output did not match its stored publication.",
                    ));
                }
            }
            let mut payload = json!(self.identity);
            payload["editions"] = json!(editions);
            Ok((value, payload))
        });
        match checked {
            Ok((value, payload)) => {
                if self.identity.delegated {
                    self.parent.store.journal().complete(
                        &self.identity.session_id,
                        &self.identity.run_id,
                        &[],
                        &payload,
                    )?;
                }
                self.settled = true;
                self.parent.record("workflow.task_completed", &payload)?;
                Ok(value)
            }
            Err(error) => {
                self.fail(error.code)?;
                Err(error)
            }
        }
    }

    pub async fn measure(
        self,
        reservation: &Reservation,
        input: Pin,
        synthetic: bool,
        deadline: Instant,
    ) -> Result<emg::Output> {
        let host = reservation.host.clone();
        let cancel = reservation.cancel.clone();
        let project = self.parent.project.to_owned();
        let result = tauri::async_runtime::spawn_blocking(move || {
            emg::analyze_while(&host.store, &project, &input, synthetic, || {
                active(&cancel, deadline)
            })
        })
        .await
        .unwrap_or_else(|_| {
            Err(EngineError::new(
                "analysis_failed",
                "The EMG analysis worker stopped.",
            ))
        });
        self.finish(result, |data| {
            vec![
                &data.metrics,
                &data.figure,
                &data.verification,
                &data.summary,
                &data.windows,
            ]
        })
    }

    fn fail(&mut self, code: &str) -> Result<()> {
        let mut payload = json!(self.identity);
        payload["code"] = json!(code);
        let cancelled = code == "cancelled";
        if self.identity.delegated {
            self.parent.store.journal().finish(
                &self.identity.session_id,
                &self.identity.run_id,
                if cancelled {
                    "run.cancelled"
                } else {
                    "run.failed"
                },
                &payload,
            )?;
        }
        self.settled = true;
        self.parent.record(
            if cancelled {
                "workflow.task_cancelled"
            } else {
                "workflow.task_failed"
            },
            &payload,
        )
    }
}

impl Drop for Task<'_> {
    fn drop(&mut self) {
        if !self.settled {
            // Settle already admitted work even if a sibling fails admission or the command unwinds.
            let _ = self.fail("workflow_interrupted");
        }
    }
}

fn active(cancel: &CancellationToken, deadline: Instant) -> Result<()> {
    if cancel.is_cancelled() {
        return Err(EngineError::new(
            "cancelled",
            "The research tool task was cancelled.",
        ));
    }
    if Instant::now() >= deadline {
        return Err(EngineError::new(
            "timeout",
            "The research tool task time limit was reached.",
        ));
    }
    Ok(())
}

pub(super) async fn search_literature(
    job: Option<(String, Task<'_>)>,
    reservation: &Reservation,
    deadline: Instant,
) -> Result<Option<Value>> {
    let Some((query, job)) = job else {
        return Ok(None);
    };
    let credentials = discovery::Credentials {
        contact: None,
        openalex_key: None,
        semantic_key: None,
    };
    let lookup = discovery::search_and_publish_checked(
        job.parent.store,
        job.parent.project,
        "crossref",
        &query,
        5,
        credentials,
        || active(&reservation.cancel, deadline),
    );
    let result = tokio::select! {
        biased;
        () = reservation.cancel.cancelled() => Err(EngineError::new("cancelled", "Literature search was cancelled.")),
        () = tokio::time::sleep_until(deadline) => Err(EngineError::new("timeout", "The literature search time limit was reached.")),
        response = lookup => response,
    };
    let lookup_error = result.as_ref().err().map(|e| e.code);
    match job.finish(result, |data| vec![&data.0]) {
        Ok((receipt, records)) => Ok(Some(
            json!({"receipt":receipt, "count":records.papers.len()}),
        )),
        // A failed remote search remains visible separately from a successful local measurement.
        Err(error)
            if Some(error.code) == lookup_error
                && !matches!(error.code, "cancelled" | "timeout") =>
        {
            Ok(Some(json!({"error":error})))
        }
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::open_test_store;
    use athena_storage::{BotDraft, BotRole};
    use std::sync::Mutex;

    const DATA: &[u8] = include_bytes!(
        "../../../../docs/native-engine/evidence/synthetic-emg/experimental_results/emg-input.csv"
    );

    #[test]
    fn delegated_tool_publications_and_cancelled_lookup_replay_with_their_actors() {
        let dir = tempfile::tempdir().unwrap();
        let store = open_test_store(dir.path());
        store.create_project("p", "Tool study").unwrap();
        store.ensure_default_team("p").unwrap();
        store
            .create_session("p", "s", "Study conversation")
            .unwrap();
        let input = store
            .publish("p", "input.csv", "text/csv", None, DATA)
            .unwrap();
        let source = Pin::from(&input);
        let journal = store.journal();
        journal
            .begin_run(
                "s",
                "run-1",
                "Analyze the approved EMG input and find related work.",
            )
            .unwrap();
        journal
            .record_event(
                "s",
                "run-1",
                "workflow.started",
                &json!({"stage":"emg_analysis","source":source}),
            )
            .unwrap();
        let events = Mutex::new(Vec::new());
        let emit = |event: &Event| events.lock().unwrap().push(event.clone());
        let parent = Parent {
            store: &store,
            project: "p",
            session: "s",
            run: "run-1",
            emit: &emit,
        };
        let lead = store.bot("p", "chief").unwrap();
        let analyst = store.bot("p", "data-analyst").unwrap();
        let explorer = store.bot("p", "paper-explorer").unwrap();
        let measure = Task::start(&parent, &lead, Some(&analyst), Operation::EmgAnalysis).unwrap();
        let lookup =
            Task::start(&parent, &lead, Some(&explorer), Operation::LiteratureSearch).unwrap();
        let actual = emg::analyze(&store, "p", &source, true);
        let output = measure
            .finish(actual, |data| {
                vec![
                    &data.metrics,
                    &data.figure,
                    &data.verification,
                    &data.summary,
                    &data.windows,
                ]
            })
            .unwrap();
        let err = lookup
            .finish::<Receipt>(
                Err(EngineError::new("cancelled", "Test cancelled lookup.")),
                |r| vec![r],
            )
            .unwrap_err();
        assert_eq!(err.code, "cancelled");
        let editions = [
            &output.metrics,
            &output.figure,
            &output.verification,
            &output.summary,
            &output.windows,
        ];
        journal.complete("s","run-1",&[],&json!({"summary":"EMG measured; literature cancelled.","workflowReceipt":{"editions":editions}})).unwrap();
        let visible = store.selection().unwrap();
        assert_eq!(visible.sessions.len(), 1);
        assert_eq!(visible.selected_session_id.as_deref(), Some("s"));
        assert_eq!(visible.sessions[0].id, "s");
        let events = events.into_inner().unwrap();
        assert_eq!(events.len(), 4);
        for (start, end, actor, outcome) in [
            (0, 2, "data-analyst", "run.completed"),
            (1, 3, "paper-explorer", "run.cancelled"),
        ] {
            let first = &events[start].payload;
            let last = &events[end].payload;
            assert_eq!(first["botId"], actor);
            assert_eq!(first["taskId"], last["taskId"]);
            assert_eq!(first["botRevision"], last["botRevision"]);
            assert_eq!(first["delegated"], true);
            let child_id = first["sessionId"].as_str().unwrap();
            assert!(store.select_session("p", child_id).is_err());
            assert!(store.require_writable_session("p", child_id).is_err());
            let child = store
                .bot_run(
                    "p",
                    first["sessionId"].as_str().unwrap(),
                    first["runId"].as_str().unwrap(),
                )
                .unwrap();
            assert_eq!(child.bot_id, actor);
            assert_eq!(child.state, outcome);
            assert_eq!(child.task_id, first["taskId"].as_str().unwrap());
        }
        assert_eq!(events[2].payload["editions"], json!(editions));
        assert!(events[3].payload.get("editions").is_none());
        let reopened = open_test_store(dir.path());
        let normal = reopened.select_session("p", "s").unwrap();
        assert_eq!(normal.sessions.len(), 1);
        assert_eq!(normal.sessions[0].id, "s");
        let restored = reopened.journal().replay("s", 0).unwrap();
        assert_eq!(json!(&restored[2..6]), json!(events));
        if let Some(path) = std::env::var_os("ATHENA_EMG_TASK_EVIDENCE") {
            let file = std::fs::File::create_new(path).unwrap();
            serde_json::to_writer_pretty(file, &restored).unwrap();
        }
    }

    #[test]
    fn internal_worker_sessions_stay_out_of_public_replay_and_selection_after_reopening() {
        use crate::native::NativeHost;
        use athena_providers::{ConfiguredProvider, Ollama};
        use std::path::Path;
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("private/workspace.sqlite");
        let open = || {
            let helper = cfg!(windows).then(|| {
                Path::new(env!("CARGO_MANIFEST_DIR")).join("../runtime/windows-private-storage.exe")
            });
            NativeHost::with_provider(
                &db,
                helper,
                ConfiguredProvider::Ollama(Ollama::new("http://127.0.0.1:11434").unwrap()),
            )
            .unwrap()
        };
        let host = open();
        host.store.create_project("p", "Study").unwrap();
        host.store
            .create_session("p", "normal", "Research tool task")
            .unwrap();
        host.store
            .create_detached_session("p", "internal", "Research tool task")
            .unwrap();
        host.store
            .journal()
            .begin_run("internal", "internal-run", "Private worker instruction.")
            .unwrap();
        assert_eq!(
            host.replay("p", "internal", 0, None)
                .err()
                .expect("internal replay was permitted")
                .code,
            "session_not_found"
        );
        host.store
            .journal()
            .complete(
                "internal",
                "internal-run",
                &[],
                &json!({"summary":"Private worker result."}),
            )
            .unwrap();
        drop(host);
        let reopened = open();
        assert_eq!(
            reopened
                .replay("p", "internal", 0, Some(1))
                .err()
                .expect("pinned internal replay was permitted")
                .code,
            "session_not_found"
        );
        assert_eq!(
            reopened
                .store
                .journal()
                .replay("internal", 0)
                .unwrap()
                .len(),
            2
        );
        assert!(reopened.store.select_session("p", "internal").is_err());
        let approved = reopened.store.select_session("p", "normal").unwrap();
        assert_eq!(approved.sessions.len(), 1);
        assert_eq!(approved.sessions[0].id, "normal");
        assert_eq!(
            reopened.replay("p", "normal", 0, None).unwrap().high_water,
            0
        );
    }

    #[test]
    fn solo_lead_stays_in_its_session_and_stale_specialist_does_not_start() {
        let dir = tempfile::tempdir().unwrap();
        let store = open_test_store(dir.path());
        store.create_project("p", "Solo study").unwrap();
        store.ensure_default_team("p").unwrap();
        store
            .create_session("p", "s", "Study conversation")
            .unwrap();
        store
            .journal()
            .begin_run("s", "run-1", "Analyze this study.")
            .unwrap();
        let parent = Parent {
            store: &store,
            project: "p",
            session: "s",
            run: "run-1",
            emit: &|_| {},
        };
        let lead = store.bot("p", "chief").unwrap();
        let old = store.bot("p", "data-analyst").unwrap();
        store
            .revise_bot(
                "p",
                &old.id,
                old.revision,
                BotDraft {
                    name: &old.name,
                    role: BotRole::Worker,
                    enabled: false,
                    instructions: &old.instructions,
                },
            )
            .unwrap();
        assert!(Task::start(&parent, &lead, Some(&old), Operation::EmgAnalysis).is_err());
        assert_eq!(store.journal().last_seq("s").unwrap(), 1);
        let task = Task::start(&parent, &lead, None, Operation::EmgAnalysis).unwrap();
        let bad = store
            .publish("p", "copy.csv", "text/csv", None, DATA)
            .unwrap();
        let altered = Receipt {
            size: bad.size + 1,
            ..bad
        };
        let err = task.finish(Ok(altered), |r| vec![r]).unwrap_err();
        assert_eq!(err.code, "edition_changed");
        let events = store.journal().replay("s", 1).unwrap();
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].payload["delegated"], false);
        assert_eq!(events[0].payload["botId"], "chief");
        assert_eq!(events[0].payload["sessionId"], "s");
        assert_eq!(events[0].payload["runId"], "run-1");
        assert_eq!(events[1].kind, "workflow.task_failed");
        assert!(events[1].payload.get("editions").is_none());
    }
}
