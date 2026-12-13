//! The local NativeHost is the only desktop connection. Keep model
//! favorites environment-wide and use the host's transactional patch rather
//! than replacing a stale list. Only a validated picker gesture can write.
use super::{App, Job, PaletteVisit, picker, rows, s, tr};
use crate::{jobs::Reply, settings::Policy};
use serde_json::{Value, json};
// Same boundary whitespace as server/src/db/favorites.rs. Refuse to rewrite
// malformed legacy records or extra fields as a side effect of another star.
fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.trim_matches(|c: char| c == '\u{feff}' || (c.is_whitespace() && c != '\u{85}'))
            == name
}

fn valid_list(value: &Value) -> bool {
    value.as_array().is_some_and(|list| {
        list.iter().all(|v| {
            v.as_object().is_some_and(|row| row.len() == 2)
                && picker::valid_instance_id(s(v, "provider"))
                && valid_name(s(v, "model"))
        })
    })
}

fn writable(config: &Value) -> bool {
    let settings = &config["settings"];
    settings.is_object()
        && !s(&config["environment"], "environmentId").trim().is_empty()
        && !Policy::from_config(config).locked("favorites")
        && (settings["favorites"].is_null() || valid_list(&settings["favorites"]))
}

// The desktop fork uses literal instanceId + slug pairs, not driver names,
// labels or aliases (modelOrdering.ts and hooks/useSettings.ts).
fn has(settings: &Value, intent: &picker::FavoriteIntent) -> bool {
    rows(settings, "favorites")
        .iter()
        .any(|row| row["provider"] == intent.provider && row["model"] == intent.model)
}

fn change(config: &Value, intent: &picker::FavoriteIntent) -> Option<Value> {
    if !writable(config)
        || !picker::valid_instance_id(&intent.provider)
        || !valid_name(&intent.model)
        || has(&config["settings"], intent) == intent.favorite
    {
        return None;
    }
    Some(json!({"patch":{"setModelFavorites":[{
        "provider":intent.provider, "model":intent.model,"favorite":intent.favorite
    }]}}))
}

pub(super) struct Change {
    visit: PaletteVisit,
    serial: u64,
    intent: picker::FavoriteIntent,
}

impl Change {
    fn failed(&self, reply: &Reply, current: &PaletteVisit, archive_changed_through: u64) -> bool {
        reply.generation == self.visit.generation
            && reply.serial == self.serial
            && reply.serial > archive_changed_through
            && self.visit == *current
            && !reply.result.as_ref().is_ok_and(|v| {
                valid_list(&v["favorites"]) && has(v, &self.intent) == self.intent.favorite
            })
    }
}

impl App {
    fn favorites_ready(&self) -> bool {
        if self.commands.favorite_change.is_some()
            || self.settings.visible
            || self.commands.palette
            || self.commands.find
            || self.guest.dialog_open()
            || self.inbox.tag_dialog_open()
            || self.tools.review.dialog_open()
            || self.rename.is_some()
            || self.stash_open
            || self.moving.is_some()
            || self.rewind.is_some()
            || self.forge.open()
            || self.permission_pending()
            || [
                Job::ModelFavorite,
                Job::Mutate,
                Job::Access,
                Job::ApplyPermission,
                Job::Guest,
                Job::Setup,
                Job::Create,
            ]
            .into_iter()
            .any(|job| self.jobs.busy(job))
            || !self.jobs.provider_catalog_ready(self.jobs.provider_clock())
            || !writable(&self.config)
        {
            return false;
        }
        self.command_target().is_some_and(|target| {
            self.settings.ready_checkout(&target).is_some()
                && !crate::chat::prompt_pending(target.row, target.detail)
        })
    }

    pub(super) fn model_window_with_settings(&mut self, ctx: &egui::Context) {
        if !self.favorites_ready() {
            self.model_window(ctx);
            return;
        }
        let visit = self.palette_visit();
        // checked_favorite revalidates the exact row, profile, policy,
        // provider handoff, visit and saved state against the release frame.
        if let Some(intent) = self.model_window_with_favorites(ctx, true)
            && self.favorites_ready()
            && self.palette_visit() == visit
            && let Some(patch) = change(&self.config, &intent)
        {
            self.load(Job::ModelFavorite, "server.updateSettings", patch);
            self.commands.favorite_change = Some(Change {
                visit,
                serial: self.jobs.last_issued(),
                intent,
            });
        }
    }

    pub(crate) fn favorite_reply(&mut self, reply: Reply, archive_changed_through: u64) {
        let slot = &mut self.commands.favorite_change;
        if slot
            .as_ref()
            .is_none_or(|saved| saved.serial != reply.serial)
        {
            return;
        }
        let Some(saved) = slot.take() else { return };
        // The existing config watch reloads authoritative settings. Never
        // install a late settings snapshot, reopen a picker or replay a write.
        if saved.failed(&reply, &self.palette_visit(), archive_changed_through) {
            self.error.get_or_insert_with(|| {
                tr(
                    "Could not confirm the favorite change.",
                    "즐겨찾기 변경을 확인하지 못했습니다.",
                )
                .to_owned()
            });
        }
    }
}

#[cfg(test)]
mod tests;
