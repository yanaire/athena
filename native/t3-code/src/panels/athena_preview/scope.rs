//! In-memory ownership for the opt-in sample. Keys use actual identities,
//! never a display name, language, filename or title. No user content lives here.
use super::{
    App,
    index::{Kind, Sample},
};
use crate::{
    app::{ThreadTarget, s},
    jobs::Job,
};
use egui::{Context, Id};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Visit {
    project: Id,
    thread: Id,
    generation: u64,
    clock: (i64, u64),
}

impl Visit {
    fn current(t: &ThreadTarget<'_>, project: &serde_json::Value, clock: (i64, u64)) -> Self {
        let project = Id::new((
            "sample-library-v1",
            t.env,
            t.project,
            s(project, "workspaceRoot"),
            clock.1,
        ));
        Self {
            project,
            thread: project.with(("results", t.thread)),
            generation: t.generation,
            clock,
        }
    }

    pub(super) fn id(self) -> Id {
        self.thread.with((self.generation, self.clock))
    }

    pub(super) fn begin(self, ctx: &Context, data: &Sample<'_>) -> Snapshot {
        ctx.data(|memory| {
            let initial = memory.get_temp::<Id>(first_thread()).unwrap_or(self.thread);
            Snapshot {
                owner: self,
                loaded: memory
                    .get_temp::<bool>(self.thread)
                    .unwrap_or(self.thread == initial),
                books: std::array::from_fn(|i| {
                    memory
                        .get_temp::<Book>(self.book(data, i))
                        .unwrap_or_default()
                }),
            }
        })
    }

    fn book(self, data: &Sample<'_>, i: usize) -> Id {
        let r = &data.receipts[i];
        self.project.with(("book", r.name, r.version, r.sha256))
    }
}

fn first_thread() -> Id {
    Id::new("athena-preview-sample-thread")
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(super) struct Book {
    pub(super) saved: bool,
    pub(super) section: usize,
}

pub(super) struct Snapshot {
    pub(super) owner: Visit,
    pub(super) loaded: bool,
    pub(super) books: [Book; 3],
}

impl Snapshot {
    pub(super) fn book(&mut self, kind: Kind) -> &mut Book {
        &mut self.books[kind as usize]
    }

    // Check the visit again before accepting a result or an action. In
    // particular a return to the same conversation is a *new* visit.
    pub(super) fn commit(&self, ctx: &Context, data: &Sample<'_>, current: Option<Visit>) -> bool {
        if current != Some(self.owner) {
            return false;
        }
        ctx.data_mut(|memory| {
            memory.get_temp_mut_or_insert_with(first_thread(), || self.owner.thread);
            memory.insert_temp(self.owner.thread, self.loaded);
            for (i, book) in self.books.iter().copied().enumerate() {
                memory.insert_temp(self.owner.book(data, i), book);
            }
        });
        true
    }
}

// A handoff can reach the list and the open thread in different frames.
fn moving(row: &serde_json::Value, detail: &serde_json::Value) -> bool {
    [row, detail].iter().any(|r| {
        matches!(
            s(&r["handoff"], "state"),
            "pending" | "departing" | "departed" | "moving"
        )
    })
}

impl App {
    pub(super) fn sample_visit(&self) -> Option<Visit> {
        let t = self.command_target()?;
        let project = self.settings.ready_checkout(&t)?;
        let clock = self.jobs.provider_clock();
        if moving(t.row, &self.detail["thread"])
            || !self.jobs.provider_catalog_ready(clock)
            || self.jobs.busy(Job::Thread)
            || self.jobs.busy(Job::Shell)
        {
            return None;
        }
        Some(Visit::current(&t, project, clock))
    }
}

#[cfg(test)]
mod tests {
    use super::super::index::sample;
    use super::*;
    use serde_json::json;
    fn visit(env: &str, project: &str, thread: &str, generation: u64) -> Visit {
        let p = json!({"id":project,"title":"Duplicate","workspaceRoot":"/same"});
        let row = json!({"id":thread,"projectId":project,"title":"Duplicate"});
        let shell = json!({"projects":[p],"threads":[row]});
        let detail = json!({"thread":row});
        let t = ThreadTarget {
            env,
            project,
            thread,
            generation,
            row: &row,
            detail: &detail,
            shell: &shell,
        };
        Visit::current(&t, t.resolve().unwrap(), (1, 0))
    }

    #[test]
    fn stop_the_preview_if_either_copy_of_the_thread_is_leaving() {
        let stable = json!({"id":"same"});
        assert!(!moving(&stable, &stable));
        for state in ["pending", "departing", "departed", "moving"] {
            let moving_copy = json!({"id":"same","handoff":{"state":state}});
            assert!(moving(&moving_copy, &stable));
            assert!(moving(&stable, &moving_copy));
        }
    }

    #[test]
    fn library_and_reading_position_belong_to_the_project_not_the_result_list() {
        let ctx = Context::default();
        let data = sample().unwrap();
        let a1 = visit("local", "a", "t1", 1);
        let a2 = visit("local", "a", "t2", 2);
        let b = visit("local", "b", "t1", 3);
        let other = visit("other", "a", "t1", 4);
        let mut first = a1.begin(&ctx, data);
        assert!(first.loaded);
        first.book(Kind::Report).saved = true;
        first.book(Kind::Report).section = 2;
        assert!(first.commit(&ctx, data, Some(a1)));
        let mut second = a2.begin(&ctx, data);
        assert!(!second.loaded);
        assert_eq!(second.book(Kind::Report), first.book(Kind::Report));
        assert_eq!(second.book(Kind::Model).section, 0);
        second.book(Kind::Data).saved = true;
        assert!(second.commit(&ctx, data, Some(a2)));
        for unrelated in [b, other] {
            let outside = unrelated.begin(&ctx, data);
            assert!(!outside.loaded);
            assert_eq!(outside.books, [Book::default(); 3]);
        }
        let mut back = visit("local", "a", "t1", 5).begin(&ctx, data);
        assert!(back.loaded);
        assert_eq!(back.book(Kind::Report).section, 2);
        assert!(back.book(Kind::Data).saved);
    }

    #[test]
    fn quoting_appends_once_without_replacing_text_or_attachments() {
        use super::super::quote::Edit;
        use crate::app::Draft;
        let ctx = Context::default();
        let mut draft = Draft {
            text: "한글 🙂".into(),
            attachments: vec![json!({"id":"a","name":"sample.md"})],
        };
        let a = visit("local", "a", "t1", 1);
        let b = visit("local", "b", "t2", 2);
        let frame = ctx.cumulative_frame_nr();
        let edit = || Edit::new(a, &draft, "> note".to_owned(), &ctx);
        let mut other = draft.clone();
        assert!(!edit().append(Some(b), &mut other, frame));
        assert!(!edit().append(Some(a), &mut other, frame + 1));
        assert!(!edit().append(None, &mut other, frame));
        assert!(other == draft);
        let late = edit();
        let changed = edit();
        let mut replacement = draft.clone();
        replacement.attachments.clear();
        assert!(!changed.append(Some(a), &mut replacement, frame));
        let click = edit();
        assert!(click.append(Some(a), &mut draft, frame));
        assert_eq!(draft.text, "한글 🙂\n\n> note");
        assert_eq!(draft.attachments, other.attachments);
        assert!(!late.append(Some(a), &mut draft, frame));
    }

    #[test]
    fn late_delivery_never_crosses_a_visit_or_changes_another_shelf() {
        let ctx = Context::default();
        let data = sample().unwrap();
        let a = visit("local", "a", "t1", 1);
        let b = visit("local", "b", "t2", 2);
        let mut pending = a.begin(&ctx, data);
        assert!(pending.commit(&ctx, data, Some(a)));
        pending.loaded = false;
        pending.book(Kind::Report).saved = true;
        for new_owner in [
            None,
            Some(b),
            Some(Visit { generation: 3, ..a }),
            Some(Visit { clock: (2, 0), ..a }),
            Some(Visit { clock: (1, 5), ..a }),
            Some(visit("local", "a", "t2", 1)),
        ] {
            assert!(!pending.commit(&ctx, data, new_owner));
        }
        assert!(a.begin(&ctx, data).loaded);
        assert_eq!(a.begin(&ctx, data).books, [Book::default(); 3]);
        assert!(!b.begin(&ctx, data).loaded);
        assert_eq!(b.begin(&ctx, data).books, [Book::default(); 3]);
    }
}
