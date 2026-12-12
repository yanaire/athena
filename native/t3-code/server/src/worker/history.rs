use super::*;

fn capabilities(driver: &str) -> Value {
    let codex = driver == "codex";
    let claude = driver == "claudeAgent";
    json!({
        "sessions":{"supportsMultipleProviderThreadsPerSession":false,
            "supportsModelSwitchInSession":true,"supportsProviderSwitchingViaHandoff":true,
            "supportsRuntimeModeSwitchInSession":true,"pendingRequestsSurviveRestart":false},
        "threads":{"canCreateEmptyThread":false,"canReadThreadSnapshot":false,"canRollbackThread":false,
            "canForkThread":false,"canForkFromTurn":false,"canForkFromSubagentThread":false,"exposesNativeThreadId":true},
        "turns":{"exposesNativeTurnId":codex,"emitsTurnStarted":true,"emitsTurnCompleted":true,"supportsInterrupt":true,
            "supportsActiveSteering":codex,"supportsSteeringByInterruptRestart":true,"supportsQueuedMessages":true,"terminalStatusQuality":"strong"},
        "streaming":{"streamsAssistantText":true,"streamsReasoning":codex,"streamsToolOutput":codex,
            "streamsPlanText":codex,"emitsMessageCompleted":true},
        "tools":{"exposesToolItemIds":true,"emitsToolStarted":true,"emitsToolCompleted":true,
            "emitsToolOutput":true,"supportsMcpTools":!matches!(driver,"muse"|"pi"),"supportsDynamicToolCallbacks":false},
        "approvals":{"supportsCommandApproval":true,"supportsFileReadApproval":true,"supportsFileChangeApproval":true,
            "supportsApplyPatchApproval":codex,"approvalsHaveNativeRequestIds":true,
            "approvalCallbacksAreLiveOnly":true,"approvalsCanOriginateFromSubagents":false},
        "planning":{"emitsPlanUpdated":codex,"emitsTodoList":codex,"emitsProposedPlan":codex,
            "supportsStructuredQuestions":codex,"planDeltasHaveItemIds":codex},
        "subagents":{"supportsSubagents":codex||claude,"exposesSubagentThreadIds":codex,
            "emitsSubagentLifecycle":codex||claude,"canWaitForSubagents":claude,"canCloseSubagents":claude,"canForkSubagentThread":false},
        "context":{"acceptsSystemContext":false,"acceptsDeveloperContext":false,"acceptsSyntheticUserContext":true,
            "canGenerateSummaries":false,"canConsumeHandoffSummaries":false,"supportsDeltaHandoff":false,
            "supportsFullThreadHandoff":true,"maxRecommendedHandoffChars":64000},
        "checkpointing":{"appCanCheckpointFilesystem":true,"supportsNestedCheckpointScopes":false,
            "providerCanRollbackConversation":false,"providerRollbackReturnsSnapshot":false,"providerCanReadConversationSnapshot":false},
        "identity":{"nativeThreadIds":"strong","nativeTurnIds":if codex{"strong"}else{"none"},
            "nativeItemIds":"weak","nativeRequestIds":"weak"},
        "runtimePolicy":{"enforcement":"native"}
    })
}

impl Projection {
    pub(super) fn bind_session(&mut self, turn: &Turn, native: &str) -> Result<()> {
        let at = now();
        let key = format!(
            "provider:{}",
            crate::digest(format!("{}\0{}\0{}", turn.thread, turn.provider, native))
        );
        let attempt = format!("attempt:{}", turn.run);
        let session = &attempt;
        let turn_key = format!("turn:{}", turn.run);
        let run = self
            .rows_mut("runs")
            .iter_mut()
            .find(|r| r["id"] == turn.run)
            .context("No matching run")?;
        let node_id = run["rootNodeId"].clone();
        let ordinal = run["ordinal"].clone();
        run["providerThreadId"] = json!(key);
        run["activeAttemptId"] = json!(attempt);
        self.0["thread"]["activeProviderThreadId"] = json!(key);
        for node in self.rows_mut("nodes") {
            if node["id"] == node_id {
                node["providerThreadId"] = json!(key);
                node["providerTurnId"] = json!(turn_key);
            }
        }
        self.add(
            "attempts",
            json!({"id":attempt,"runId":turn.run,"attemptOrdinal":1,"rootNodeId":node_id,
            "providerInstanceId":turn.provider,"providerThreadId":key,"providerTurnId":turn_key,
            "reason":"initial","status":"running","startedAt":at,"completedAt":null}),
        );
        self.add("providerSessions",json!({"id":session,"driver":turn.driver,"providerInstanceId":turn.provider,
            "status":"running","cwd":turn.cwd,"model":turn.model,"capabilities":capabilities(&turn.driver),
            "createdAt":at,"updatedAt":at,"lastError":null}));
        let native_ref = json!({"driver":turn.driver,"nativeId":native,"strength":"strong"});
        if let Some(current) = self
            .rows_mut("providerThreads")
            .iter_mut()
            .find(|t| t["id"] == key)
        {
            current["providerSessionId"] = json!(session);
            current["status"] = json!("active");
            current["lastRunOrdinal"] = ordinal.clone();
            current["updatedAt"] = json!(at);
        } else {
            self.add("providerThreads",json!({"id":key,"driver":turn.driver,"providerInstanceId":turn.provider,
                "providerSessionId":session,"appThreadId":turn.thread,"ownerNodeId":null,"nativeThreadRef":native_ref,
                "nativeConversationHeadRef":null,"status":"active","firstRunOrdinal":ordinal,"lastRunOrdinal":ordinal,
                "handoffIds":[],"forkedFrom":null,"createdAt":at,"updatedAt":at}));
        }
        self.add("providerTurns",json!({"id":turn_key,"providerThreadId":key,"nodeId":node_id,
            "runAttemptId":attempt,"nativeTurnRef":null,"nativeThreadRef":native_ref,
            "ordinal":ordinal,"status":"running","startedAt":at,"completedAt":null,"model":turn.model}));
        Ok(())
    }

    pub(crate) fn close_session(&mut self, run: &str, status: &str) {
        let attempt = format!("attempt:{run}");
        let timestamp = json!(now());
        for (table, field) in [
            ("attempts", "id"),
            ("providerTurns", "runAttemptId"),
            ("providerThreads", "providerSessionId"),
            ("providerSessions", "id"),
        ] {
            for record in self.rows_mut(table) {
                if record[field] != attempt {
                    continue;
                }
                match table {
                    "providerThreads" => {
                        record["status"] = json!("idle");
                        record["updatedAt"] = timestamp.clone();
                    }
                    "providerSessions" => {
                        record["status"] = json!("stopped");
                        record["updatedAt"] = timestamp.clone();
                    }
                    _ => {
                        record["status"] = json!(status);
                        record["completedAt"] = timestamp.clone();
                    }
                }
            }
        }
    }
}

impl Turn {
    pub async fn native_turn(&self, native: String) -> Result<()> {
        let key = format!("turn:{}", self.run);
        let driver = self.driver.clone();
        self.update(move |p, _| {
            let turn = p
                .rows_mut("providerTurns")
                .iter_mut()
                .find(|t| t["id"] == key)
                .context("Missing provider turn")?;
            turn["nativeTurnRef"] = json!({"driver":driver,"strength":"strong","nativeId":native});
            Ok(())
        })
        .await
    }
}
