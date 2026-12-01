use super::{CostLimit, MemberInput, NativeHost, Scope};
use crate::native::Result;
use athena_core::{EngineError, Event};
use athena_research::budget::WorkflowLimits;
use athena_storage::{BotDispatch, BotProfile, DesktopStore};
use std::{collections::HashSet, time::Duration};
use uuid::Uuid;

#[cfg(test)]
mod tests;

/// The research command uses the same project profiles and revisions as its chat request.
pub(in crate::native) struct ResearchScope {
    pub(in crate::native) lead: Option<BotProfile>,
    chief_revision: Option<i64>,
    members: Vec<BotProfile>,
    scoped: bool,
    local_only: bool,
    max_tokens: u64,
    pub(in crate::native) timeout: Duration,
}

fn outside_scope() -> EngineError {
    EngineError::new(
        "research_scope",
        "Include the required research bots in the collaboration scope before continuing.",
    )
}

impl NativeHost {
    pub(in crate::native) fn require_research_session_actor(
        &self,
        project: &str,
        session: &str,
        scope: Option<&Scope>,
    ) -> Result<()> {
        self.store.require_session_lead(
            project,
            session,
            scope
                .and_then(|s| s.lead.as_ref())
                .map(|p| p.bot_id.as_str()),
        )
    }

    pub(in crate::native) fn research_scope(
        &self,
        project: &str,
        session: &str,
        scope: Option<&Scope>,
    ) -> Result<ResearchScope> {
        self.require_research_session_actor(project, session, scope)?;
        let Some(scope) = scope else {
            // Earlier operator controls supplied individual roles in the action itself.
            return Ok(ResearchScope {
                lead: None,
                chief_revision: None,
                members: Vec::new(),
                scoped: false,
                local_only: false,
                max_tokens: 32_768,
                timeout: Duration::from_secs(600),
            });
        };
        let limits = WorkflowLimits::new(scope.timeout_seconds, scope.max_tokens)?;
        if scope.attachment.is_some()
            || scope.members.len() > 4
            || (!scope.allow_delegation && !scope.members.is_empty())
        {
            return Err(outside_scope());
        }
        let lead = scope
            .lead
            .as_ref()
            .map(|pin| self.pinned_bot(project, pin))
            .transpose()?;
        let chief_revision = if lead.is_none() {
            let chief = self.store.bot(project, "chief")?;
            if !chief.enabled {
                return Err(outside_scope());
            }
            Some(chief.revision)
        } else {
            None
        };
        let mut ids = HashSet::from([lead.as_ref().map_or("chief", |bot| bot.id.as_str())]);
        let members = scope
            .members
            .iter()
            .map(|pin| {
                if !ids.insert(pin.bot_id.as_str()) {
                    return Err(outside_scope());
                }
                self.pinned_bot(project, pin)
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(ResearchScope {
            lead,
            chief_revision,
            members,
            scoped: true,
            local_only: matches!(scope.cost_limit, CostLimit::LocalOnly),
            max_tokens: scope.max_tokens,
            timeout: limits.timeout,
        })
    }
}

impl ResearchScope {
    pub(in crate::native) fn lead_id(&self) -> &str {
        self.lead.as_ref().map_or("chief", |bot| bot.id.as_str())
    }

    pub(in crate::native) fn delegate(&self, id: &str) -> Option<&BotProfile> {
        self.members.iter().find(|bot| bot.id == id)
    }

    pub(in crate::native) fn require_actor(&self, id: &str, revision: Option<i64>) -> Result<()> {
        if !self.scoped {
            return Ok(());
        }
        let approved = if id == self.lead_id() {
            self.lead
                .as_ref()
                .map(|bot| bot.revision)
                .or(self.chief_revision)
        } else {
            self.delegate(id).map(|bot| bot.revision)
        };
        if approved.is_some() && revision.is_none_or(|expected| approved == Some(expected)) {
            Ok(())
        } else {
            Err(outside_scope())
        }
    }

    pub(in crate::native) fn for_inference(
        &self,
        host: &NativeHost,
        seconds: Option<u64>,
        tokens: Option<u64>,
        legacy_seconds: u64,
    ) -> Result<WorkflowLimits> {
        if self.local_only {
            self.authorize_provider(&host.provider_id()?)?;
        }
        let seconds = seconds.unwrap_or(if self.scoped {
            self.timeout.as_secs()
        } else {
            legacy_seconds
        });
        let tokens = tokens.unwrap_or(if self.scoped { self.max_tokens } else { 16_384 });
        WorkflowLimits::new(seconds, tokens)?;
        WorkflowLimits::new(
            seconds.min(self.timeout.as_secs()),
            tokens.min(self.max_tokens),
        )
    }

    pub(in crate::native) fn authorize_provider(&self, provider: &str) -> Result<()> {
        if self.local_only {
            CostLimit::LocalOnly.authorize(provider)?;
        }
        Ok(())
    }

    pub(in crate::native) fn recheck(
        &self,
        host: &NativeHost,
        project: &str,
        session: &str,
    ) -> Result<()> {
        host.store.require_session_lead(
            project,
            session,
            self.lead.as_ref().map(|bot| bot.id.as_str()),
        )?;
        if let Some(revision) = self.chief_revision {
            host.pinned_bot(
                project,
                &MemberInput {
                    bot_id: "chief".into(),
                    revision,
                },
            )?;
        }
        for bot in self.lead.iter().chain(&self.members) {
            host.pinned_bot(
                project,
                &MemberInput {
                    bot_id: bot.id.clone(),
                    revision: bot.revision,
                },
            )?;
        }
        Ok(())
    }

    pub(in crate::native) fn begin_run(
        &self,
        store: &DesktopStore,
        project: &str,
        session: &str,
        run: &str,
        prompt: &str,
    ) -> Result<Event> {
        let Some(lead) = &self.lead else {
            return store.journal().begin_run(session, run, prompt);
        };
        let task = Uuid::new_v4().to_string();
        store.dispatch_bot_revision(
            BotDispatch {
                project,
                session,
                bot: &lead.id,
                task: &task,
                body: prompt,
                source_run: None,
            },
            Some(lead.revision),
        )?;
        let event = store
            .journal()
            .begin_bot_run(project, session, run, &task, prompt);
        if event.is_err() {
            store.discard_unadmitted_direct_bot_delivery(project, session, &task)?;
        }
        event
    }
}
