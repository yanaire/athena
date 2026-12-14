//! For explicit, required multi-select questions, custom text does not count
//! as a checkbox. Do not reinterpret the submission payload for any question.
use super::*;
use egui::Id;
use std::collections::HashSet;

pub(super) fn limit(q: &Value) -> Option<u64> {
    if q["required"] != true || q["multiSelect"] != true {
        return None;
    }
    q["minSelections"].as_u64().filter(|n| *n > 0)
}

#[derive(Default)]
pub(super) struct Checks {
    versions: HashMap<Id, Id>,
    epoch: u64,
}

impl Checks {
    // A provider may reuse the same request and question ids. Drop only
    // checks whose options changed, not typed answers or unrelated choices.
    pub(super) fn observe(
        &mut self,
        item: &Value,
        selected: &mut HashMap<String, Vec<String>>,
        pass: u64,
    ) -> Option<u64> {
        let mut next = HashMap::new();
        if item["type"] == "user_input_request" {
            for q in rows(item, "questions") {
                let Some(min) = limit(q) else { continue };
                let key = Id::new(s(q, "id"));
                let scope = Id::new((s(item, "threadId"), s(item, "runId"), key, min));
                let stamp = rows(q, "options").iter().fold(scope, |id, o| {
                    id.with((
                        s(o, "label"),
                        o.get("value").and_then(Value::as_str),
                        s(o, "description"),
                    ))
                });
                next.insert(key, stamp);
            }
        }
        if self.versions != next {
            selected.retain(|name, _| {
                let key = Id::new(name);
                self.versions.get(&key) == next.get(&key)
            });
            self.versions = next;
            self.epoch = pass;
        }
        (!self.versions.is_empty()).then_some(self.epoch)
    }
}

// Scope just the affected checkboxes and submit, not the text editor,
// other answers, scroll position or Stop. A -> B -> A gets a fresh epoch.
pub(super) fn control(
    ui: &mut Ui,
    epoch: Option<u64>,
    index: usize,
    draw: impl FnOnce(&mut Ui) -> egui::Response,
) -> egui::Response {
    match epoch {
        Some(epoch) => ui.push_id(("required-options", epoch, index), draw).inner,
        None => draw(ui),
    }
}

pub(super) fn ready(ui: &mut Ui, item: &Value, q: &Value, chosen: &[String], min: u64) -> bool {
    let mut offered: HashSet<_> = rows(q, "options")
        .iter()
        .filter_map(|option| {
            let label = option["label"].as_str().filter(|v| !v.trim().is_empty())?;
            match option.get("value") {
                Some(value) => value.as_str(),
                None => Some(label),
            }
        })
        .collect();
    let count = chosen
        .iter()
        .filter(|value| offered.remove(value.as_str()))
        .count();
    caption(
        ui,
        tr(
            &format!("Select at least {min} · {count} selected"),
            &format!("최소 {min}개 선택 · {count}개 선택됨"),
        ),
    );
    // Never send stale or duplicate entries by silently filtering the wire list.
    let key = s(q, "id");
    count as u64 >= min
        && count == chosen.len()
        && !key.trim().is_empty()
        && rows(item, "questions")
            .iter()
            .filter(|question| s(question, "id") == key)
            .count()
            == 1
}
