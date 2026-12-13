//! Native UI language. Install it on every UI frame, even on unchanged
//! theme frames: two windows on one UI thread can have different profiles.
//! This is never the transcription locale, model language or user content.
use serde::{Deserialize, Deserializer, Serialize};
use std::cell::Cell;
#[derive(Debug, Default, Clone, Copy, Eq, PartialEq, Serialize)]
pub(crate) enum Language {
    #[default]
    #[serde(rename = "en")]
    English,
    #[serde(rename = "ko")]
    Korean,
}
impl Language {
    pub(crate) fn window_title(self, raised: bool) -> &'static str {
        match (self, raised) {
            (Self::English, false) => "Athena  |  Unofficial T3 Code fork",
            (Self::Korean, false) => "Athena  |  비공식 T3 Code 포크",
            (Self::English, true) => "● Athena · New activity",
            (Self::Korean, true) => "● Athena · 새 활동",
        }
    }
}
impl<'de> Deserialize<'de> for Language {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let value = serde_json::Value::deserialize(d)?;
        Ok(
            match value
                .as_str()
                .map(str::trim)
                .and_then(|s| s.split(['-', '_']).next())
            {
                Some(s) if s.eq_ignore_ascii_case("ko") => Self::Korean,
                _ => Self::English,
            },
        )
    }
}
thread_local! {
    static CURRENT: Cell<Language> = const { Cell::new(Language::English) };
}
pub(crate) fn activate(language: Language) {
    CURRENT.set(language);
}
pub(crate) fn is_ko() -> bool {
    CURRENT.get() == Language::Korean
}
pub(crate) fn tr<'a>(english: &'a str, korean: &'a str) -> &'a str {
    if is_ko() { korean } else { english }
}
pub(crate) fn control(ui: &mut egui::Ui, language: &mut Language) {
    ui.horizontal_wrapped(|ui| {
        ui.label(tr("Language", "언어"));
        let en = ui.selectable_value(language, Language::English, "English");
        let ko = ui.selectable_value(language, Language::Korean, "한국어");
        if en.changed() || ko.changed() {
            // Keep the current frame in one language. Settings::apply reads
            // this preference at the start of the very next frame.
            ui.ctx().request_repaint();
        }
    });
}

// Formatting happens only in the selected language. Parameters are never
// looked up as labels: names, file contents and chat text stay unmodified.
macro_rules! message {
    ($en:literal, $ko:literal $(, $arg:expr)* $(,)?) => {
        if $crate::locale::is_ko() { std::format!($ko $(, $arg)*) }
        else { std::format!($en $(, $arg)*) }
    }
}
pub(crate) use message;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Settings;
    use serde_json::json;
    #[test]
    fn default_and_unknown_language_preserve_the_rest_of_a_profile() {
        for value in [
            json!(null),
            json!("fr"),
            json!(2),
            json!({}),
            json!("en-GB"),
        ] {
            let mut s = Settings::new(
                &json!({"preferences":{"locale":value,"theme":"dark","scale":1.25,"voice":{"language":"ko"}}}),
            );
            let ctx = egui::Context::default();
            s.apply(&ctx);
            assert_eq!(tr("Ready", "준비"), "Ready");
            assert_eq!(s.prefs.theme, "dark");
            assert_eq!(s.prefs.scale, 1.25);
        }
        assert_eq!(Settings::new(&json!({})).prefs.locale, Language::English);
    }
    #[test]
    fn explicit_korean_survives_saving_without_leaking_into_the_next_window() {
        let ctx = egui::Context::default();
        let mut other = Settings::new(&json!({"preferences":{"language":"en","theme":"dark"}}));
        for key in ["uiLanguage", "locale", "language"] {
            let mut first = Settings::new(
                &json!({"preferences":{(key):"ko-KR","theme":"dark","send_enter":false}}),
            );
            first.apply(&ctx);
            assert!(is_ko());
            let saved = json!({"preferences":first.prefs});
            assert_eq!(saved["preferences"]["locale"], "ko");
            let mut restored = Settings::new(&saved);
            other.apply(&ctx);
            assert!(!is_ko());
            restored.apply(&ctx);
            assert_eq!(tr("Next", "다음"), "다음");
            assert_eq!(restored.prefs.theme, "dark");
            assert_eq!(
                restored.prefs.send_shortcut,
                crate::settings::SendShortcut::Modified
            );
            other.apply(&ctx);
            assert!(!is_ko());
        }
    }

    #[test]
    fn choosing_language_changes_the_next_frame_and_only_this_window() {
        use egui::{Context, Event, Modifiers, PointerButton, Pos2, RawInput, Shape};
        let ctx = Context::default();
        let mut settings = Settings::default();
        let mut frame = |label: &str, events: Vec<Event>| -> (Pos2, Language, bool) {
            let out = ctx.run(
                RawInput {
                    events,
                    ..Default::default()
                },
                |ctx| {
                    settings.apply(ctx);
                    egui::CentralPanel::default()
                        .show(ctx, |ui| control(ui, &mut settings.prefs.locale));
                },
            );
            let pos = out
                .shapes
                .iter()
                .find_map(|clipped| match &clipped.shape {
                    Shape::Text(t) if t.galley.text() == label => {
                        Some(t.pos + t.galley.rect.center().to_vec2())
                    }
                    _ => None,
                })
                .expect("language action rendered");
            (pos, settings.prefs.locale, is_ko())
        };
        for (choice, target) in [("한국어", Language::Korean), ("English", Language::English)] {
            let (pos, from, _) = frame(choice, vec![]);
            for pressed in [true, false] {
                let (_, language, active) = frame(
                    choice,
                    vec![
                        Event::PointerMoved(pos),
                        Event::PointerButton {
                            pos,
                            button: PointerButton::Primary,
                            pressed,
                            modifiers: Modifiers::NONE,
                        },
                    ],
                );
                assert_eq!(language, if pressed { from } else { target });
                assert_eq!(active, from == Language::Korean);
            }
            let (_, language, active) = frame(choice, vec![]);
            assert_eq!(language, target);
            assert_eq!(active, target == Language::Korean);
        }
    }
}
