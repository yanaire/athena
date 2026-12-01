//! Public stage metadata. Prompts, model output and private bot state stay in the child session.
use super::{Receipt, Result, StageReceipt, Status};
use athena_core::{EngineError, Event};

pub struct StageTask {
    pub operation: &'static str,
    pub bot: String,
    pub revision: i64,
    pub session: String,
    pub run: String,
    pub task: String,
}

pub enum StageUpdate<'a> {
    Started {
        input_editions: &'a [Receipt],
    },
    Completed {
        editions: &'a [Receipt],
        editorial_status: Option<Status>,
    },
    Failed(&'static str),
}

pub type Observer<'a> = dyn Fn(&StageTask, StageUpdate<'_>) -> Result<()> + Sync + 'a;

pub(super) struct Progress<'a> {
    observe: &'a Observer<'a>,
    active: Option<StageTask>,
}

impl<'a> Progress<'a> {
    pub(super) fn new(observe: &'a Observer<'a>) -> Self {
        Self {
            observe,
            active: None,
        }
    }

    pub(super) fn admit(&mut self, receipt: &StageReceipt, event: &Event) -> Result<()> {
        if event.session_id != receipt.session
            || event.run_id != receipt.run
            || event.bot_id != receipt.bot
            || event.task_id != receipt.task
        {
            return Err(EngineError::new(
                "writing_actor_mismatch",
                "The manuscript stage admission changed.",
            ));
        }
        let task = StageTask {
            operation: receipt.stage.operation(),
            bot: event.bot_id.clone(),
            revision: receipt.revision,
            session: event.session_id.clone(),
            run: event.run_id.clone(),
            task: event.task_id.clone(),
        };
        (self.observe)(
            &task,
            StageUpdate::Started {
                input_editions: &receipt.parents,
            },
        )?;
        self.active = Some(task);
        Ok(())
    }

    pub(super) fn complete(
        &mut self,
        editions: &[Receipt],
        editorial_status: Option<Status>,
    ) -> Result<()> {
        let task = self.active.as_ref().ok_or_else(|| {
            EngineError::new(
                "writing_not_admitted",
                "The manuscript stage has no admitted run.",
            )
        })?;
        if let Err(error) = (self.observe)(
            task,
            StageUpdate::Completed {
                editions,
                editorial_status,
            },
        ) {
            self.fail(error.code)?;
            return Err(error);
        }
        self.active = None;
        Ok(())
    }

    pub(super) fn fail(&mut self, code: &'static str) -> Result<()> {
        if let Some(task) = self.active.as_ref() {
            (self.observe)(task, StageUpdate::Failed(code))?;
            self.active = None;
        }
        Ok(())
    }
}

impl Drop for Progress<'_> {
    fn drop(&mut self) {
        // A dropped command also drops its isolated run. Leave an explicit parent terminal.
        let _ = self.fail("workflow_interrupted");
    }
}
