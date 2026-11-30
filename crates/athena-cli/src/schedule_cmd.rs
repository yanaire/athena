use athena_core::EngineError;
use athena_storage::{reminder, DesktopStore};
use clap::{Args, Subcommand};
use std::path::PathBuf;
use uuid::Uuid;

#[derive(Args)]
pub struct Scope {
    /// Existing Athena Core desktop database.
    #[arg(long)]
    db: PathBuf,
    /// Native project ID.
    #[arg(long)]
    project: String,
}

#[derive(Subcommand)]
pub enum ScheduleCommand {
    /// Approve a recurring local reminder for this project.
    CreateReminder {
        #[command(flatten)]
        scope: Scope,
        #[arg(long)]
        every_seconds: u32,
        #[arg(long)]
        message: String,
    },
    /// List enabled and disabled reminder schedules.
    List {
        #[command(flatten)]
        scope: Scope,
    },
    /// Stop a reminder without removing its past receipts.
    Disable {
        #[command(flatten)]
        scope: Scope,
        #[arg(long)]
        schedule: String,
    },
    /// Read the receipts committed by a native desktop host.
    Receipts {
        #[command(flatten)]
        scope: Scope,
        #[arg(long, default_value_t = 0)]
        after: i64,
    },
}

pub fn execute(command: ScheduleCommand) -> Result<(), EngineError> {
    match command {
        ScheduleCommand::CreateReminder {
            scope,
            every_seconds,
            message,
        } => super::write_json(&DesktopStore::open_existing(&scope.db)?.create_reminder(
            &scope.project,
            &Uuid::new_v4().to_string(),
            &message,
            every_seconds,
            reminder::now()?,
        )?),
        ScheduleCommand::List { scope } => super::write_json(
            &DesktopStore::open_existing(&scope.db)?.reminder_schedules(&scope.project)?,
        ),
        ScheduleCommand::Disable { scope, schedule } => super::write_json(
            &DesktopStore::open_existing(&scope.db)?.disable_reminder(&scope.project, &schedule)?,
        ),
        ScheduleCommand::Receipts { scope, after } => super::write_json(
            &DesktopStore::open_existing(&scope.db)?.reminders(&scope.project, after)?,
        ),
    }
}
