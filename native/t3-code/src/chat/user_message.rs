//! Own, plain turns use a content-sized bubble, as in TimelineUserMessageRow.
//! Keep the existing status, attribution and file controls on rich rows.
use super::*;
use crate::commands::find::Mark;

mod copy;
mod fold;
mod literal;

#[derive(Clone, Copy)]
pub(super) struct Visit<'a> {
    pub environment: &'a str,
    pub thread: &'a str,
    pub generation: u64,
    pub reveal: bool,
}

pub(super) fn plain(item: &Value) -> bool {
    item["createdBy"] == "user"
        && item["inputIntent"] == "turn_start"
        && item["freshContext"] != true
        && item["context"]["guest"].is_null()
        && rows(item, "attachments").is_empty()
        && !s(item, "text").trim().is_empty()
}

// epaint 0.33 treats kana and ideographs as break opportunities but
// not Hangul. Limit syllable wrapping to simple Korean prose; keep the
// normal word boundaries for names, numbers, links and mixed scripts.
fn hangul_prose(text: &str) -> bool {
    text.chars()
        .all(|ch| matches!(ch, '가'..='힣' | ' ' | '\n' | '.' | ',' | '!' | '?'))
}

pub(super) fn bubble(
    ui: &mut Ui,
    item: &Value,
    editable: bool,
    visit: Visit<'_>,
    mark: Mark<'_>,
) -> bool {
    let text = s(item, "text");
    let previous = ui.response().rect;
    ui.with_layout(Layout::top_down(Align::RIGHT), |ui| {
        let lane = ui.available_width();
        ui.set_max_width(lane * 0.8);
        let mut bubble = Frame::new()
            .fill(bubble_color(ui.visuals().dark_mode))
            .corner_radius(16)
            .inner_margin(12);
        let width = (ui.available_width() - bubble.total_margin().sum().x).max(1.);
        let style = egui::TextStyle::Body.resolve(ui.style());
        let face = crate::theme::heading::font(ui.painter(), style.size, false);
        let hangul = text.contains(|ch: char| ('가'..='힣').contains(&ch));
        let regular = style.family == egui::FontFamily::Proportional
            && ui.style().override_font_id.is_none()
            && ui.style().override_text_style.is_none()
            && matches!(face.family, egui::FontFamily::Name(_))
            && (!hangul || ui.fonts_mut(|f| f.has_glyph(&face, '가')));
        let korean = regular && hangul && hangul_prose(text);
        let mut rich = RichText::new(text).line_height(Some(style.size * 1.625));
        if regular {
            // Inter's line box sits high in the native label. Redistribute
            // one point of leading without changing the 24pt total padding.
            bubble.inner_margin.top += 1;
            bubble.inner_margin.bottom -= 1;
            rich = rich.font(face);
        }
        if korean {
            // Compensate fractional syllable advances in the fallback face.
            rich = rich.extra_letter_spacing(0.1);
        }
        let wrap = egui::text::TextWrapping {
            max_width: width,
            break_anywhere: korean,
            ..Default::default()
        };
        let mut body = egui::WidgetText::from(rich).into_galley_impl(
            ui.ctx(),
            ui.style(),
            wrap,
            egui::TextStyle::Body.into(),
            ui.text_valign(),
        );
        // Do not strand punctuation or spaces at a soft line start. Never
        // insert a separator: the same selectable Label owns the exact text.
        if korean
            && body.rows.windows(2).any(|pair| {
                !pair[0].ends_with_newline
                    && pair[1]
                        .glyphs
                        .first()
                        .is_some_and(|g| !('가'..='힣').contains(&g.chr))
            })
        {
            let mut job = (*body.job).clone();
            job.wrap.break_anywhere = false;
            body = ui.painter().layout_job(job);
        }
        ui.spacing_mut().item_spacing.y = 4.;
        // A line broken at whitespace is shorter than the CSS wrap width.
        // Keep a wrapped paragraph at that width; explicitly short lines
        // (for example a two-line address) still hug their content.
        let soft_wrapped = body.rows.len() > text.split('\n').count();
        let copy_id = copy::target(item, visit.generation);
        let owner = copy_id
            .filter(|_| {
                !visit.environment.trim().is_empty()
                    && s(item, "threadId") == visit.thread
                    && item
                        .get("environmentId")
                        .is_none_or(|v| v == visit.environment)
            })
            .map(|id| id.with(visit.environment));
        bubble.show(ui, |ui| {
            if owner.is_some()
                && !mark.active()
                && !soft_wrapped
                && item["streaming"] != true
                && item["delivery"] != "async"
                && literal::show(ui, &body)
            {
                return;
            }
            fold::show(
                ui,
                body,
                soft_wrapped.then_some(width),
                owner,
                visit.reveal,
                mark,
            );
        });

        // Keep the keyboard target in the layout even when its toolbar is at rest.
        let active = super::assistant_message::engaged(ui, previous)
            || super::assistant_message::engaged(ui, ui.min_rect());
        ui.spacing_mut().interact_size.y = ui.text_style_height(&egui::TextStyle::Button);
        if copy_id.is_some() {
            // The actions can use the whole lane even though the bubble is narrower.
            ui.set_max_width(lane);
        }
        ui.horizontal_wrapped(|ui| {
            if !active {
                ui.set_opacity(0.);
            }
            let copy = copy_id.map(|id| (copy::reserve(ui), id));
            let edit = editable
                && ui
                    .small_button(crate::locale::tr("Edit from here", "여기서 수정"))
                    .clicked()
                && active;
            let copy = copy.is_some_and(|(rect, id)| copy::clicked(ui, rect, id, active));
            if !active
                || !owner.is_some_and(|id| super::assistant_message::clock::prompt(ui, item, id))
            {
                caption(ui, crate::locale::tr("You", "나"));
            }
            if (copy || edit) && copy_id.is_some() && !copy::single_action(ui) {
                return false;
            }
            if copy && !edit {
                ui.ctx().copy_text(text.to_owned());
            }
            edit && !copy
        })
        .inner
    })
    .inner
}

fn bubble_color(dark: bool) -> egui::Color32 {
    if dark {
        side()
    } else {
        egui::Color32::from_rgb(235, 235, 237)
    }
}

#[cfg(test)]
mod tests;
