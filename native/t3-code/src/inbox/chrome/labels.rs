//! One-line labels in the fork's sidebar and workspace header only. Never
//! override egui's body, input, code or terminal styles to change this chrome.
use crate::theme::heading::font;
use egui::{Align2, Color32, Painter, Rect, text::LayoutJob};

pub(in crate::inbox) enum Face {
    Brand,
    Title(bool),
    Small(bool),
}

impl Face {
    pub(in crate::inbox) fn job(self, p: &Painter, label: &str, color: Color32) -> LayoutJob {
        let (size, medium, height, tracking) = match self {
            Self::Brand => (14., true, 20., -0.35),
            Self::Title(medium) => (14., medium, 20., 0.),
            Self::Small(medium) => (12., medium, 16., 0.),
        };
        let face = font(p, size, medium);
        // In a mixed run the spaces come from Inter, not the Hangul fallback.
        // Keep the narrower advances from pulling Korean words together.
        let tracking = if matches!(self, Self::Title(_))
            && matches!(face.family, egui::FontFamily::Name(_))
            && label.contains(' ')
            && label.contains(|c: char| ('가'..='힣').contains(&c))
        {
            0.16
        } else {
            tracking
        };
        let mut job = LayoutJob::simple_singleline(label.to_owned(), face, color);
        job.sections[0].format.line_height = Some(height);
        job.sections[0].format.extra_letter_spacing = tracking;
        job
    }
}

pub(in crate::inbox) fn line(
    p: &Painter,
    area: Rect,
    label: &str,
    face: Face,
    color: Color32,
    right: bool,
) -> f32 {
    if label.is_empty() || area.width() < 5. {
        return area.right();
    }
    let mut job = face.job(p, label, color);
    job.wrap.max_width = area.width();
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let galley = p.layout_job(job);
    let (align, pos) = if right {
        (Align2::RIGHT_CENTER, area.right_center())
    } else {
        (Align2::LEFT_CENTER, area.left_center())
    };
    let rect = align.anchor_size(pos, galley.size());
    p.with_clip_rect(area).galley(rect.min, galley, color);
    rect.left()
}
