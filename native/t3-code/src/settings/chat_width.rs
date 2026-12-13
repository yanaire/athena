//! Native counterpart of T3 v0.1.15's client-only chatWidth setting.
//! The entire lane is shared by the timeline, composer and workspace controls.
use egui::{Rect, Ui, vec2};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase", from = "serde_json::Value")]
pub(crate) enum ChatWidth {
    #[default]
    Comfortable,
    Wide,
    Full,
}

// An unknown or damaged width must not reset a saved draft or other preferences.
impl From<serde_json::Value> for ChatWidth {
    fn from(value: serde_json::Value) -> Self {
        match value.as_str() {
            Some("wide") => Self::Wide,
            Some("full") => Self::Full,
            _ => Self::Comfortable,
        }
    }
}

impl ChatWidth {
    pub(crate) fn lane(self, available: Rect, viewport: f32) -> Rect {
        // apps/web/src/index.css: 46rem / 72rem / 100%, padding 3rem or .75rem.
        // egui already applies the user's display zoom to its logical points.
        let width = available.width().max(0.);
        let cap = match self {
            Self::Comfortable => 46. * 16.,
            Self::Wide => 72. * 16.,
            Self::Full => width,
        };
        // A native side panel can leave less than 400pt. Preserve the narrow
        // composer's existing 12pt gutters rather than clipping its controls.
        let padding = if viewport < 640. || width < 435. {
            12.
        } else {
            48.
        };
        let gutter = ((width - cap) / 2.).max(padding).min(width / 2.);
        available.shrink2(vec2(gutter, 0.))
    }

    pub(super) fn controls(&mut self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.label(crate::locale::tr("Chat width", "대화 폭"));
            for (choice, label) in [
                (Self::Comfortable, crate::locale::tr("Default", "기본")),
                (Self::Wide, crate::locale::tr("Wide", "넓게")),
                (Self::Full, crate::locale::tr("Full width", "전체 폭")),
            ] {
                ui.selectable_value(self, choice, label);
            }
        });
        super::caption(
            ui,
            crate::locale::tr(
                "Set the maximum message and composer width in wide windows.",
                "넓은 창에서 메시지와 입력창의 최대 너비를 정합니다.",
            ),
        );
    }
}

#[cfg(test)]
mod tests;
