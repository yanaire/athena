//! Shorten only unambiguous prose. The timeline owns title, eligibility,
//! navigation and actions on the original Markdown, never the preview.
use crate::{
    commands::find::Mark,
    locale::tr,
    markdown::{Block, code_gesture, marked_label, render_with_prose, reply_text},
};
use egui::{Galley, Id, Label, Ui};
use std::sync::Arc;

const HEIGHT: f32 = 26. * 16.;
const LINES: usize = 10;

fn long(source: &str) -> bool {
    source.encode_utf16().nth(900).is_some()
        || source
            .as_bytes()
            .iter()
            .enumerate()
            .filter(|(i, c)| {
                **c == b'\n' || (**c == b'\r' && source.as_bytes().get(i + 1) != Some(&b'\n'))
            })
            .nth(19)
            .is_some()
}

// One raw line is not one egui row. Prove the complete map first,
// including what would be hidden below the tenth nonempty line.
fn plain(body: &str) -> Option<(String, usize)> {
    if body.contains([
        '<', '>', '[', ']', '/', '\\', '@', '`', '\u{2028}', '\u{2029}',
    ]) || body
        .as_bytes()
        .windows(4)
        .any(|s| s.eq_ignore_ascii_case(b"www."))
    {
        return None;
    }
    let mut visible = String::new();
    let mut count = 0;
    let mut gap = false;
    let mut end = 0;
    for line in body.lines() {
        if line.is_empty() {
            gap = true;
            continue;
        }
        if line.trim() != line || line.contains(char::is_control) {
            return None;
        }
        if count > 0 {
            visible.push(if gap { '\n' } else { ' ' });
        }
        visible.push_str(line);
        gap = false;
        count += 1;
        if count <= LINES {
            end = visible.len();
        }
    }
    (end > 0 && reply_text(body)?.as_ref() == visible).then_some((visible, end))
}

fn layout(ui: &Ui, paragraph: &str) -> Arc<Galley> {
    let mut b = Block::default();
    b.span(paragraph, false);
    b.job.wrap.max_width = ui.available_width();
    b.job.halign = ui.layout().horizontal_placement();
    b.job.justify = ui.layout().horizontal_justify();
    ui.painter().layout_job(b.job)
}

fn preview(ui: &Ui, source: &str, body: &str) -> Option<Vec<Arc<Galley>>> {
    if source.len() > 64 * 1024
        || body.len() > 64 * 1024
        || !long(source)
        || ui.layout().main_dir() != egui::Direction::TopDown
        || ui.available_width() < 48.
    {
        return None;
    }
    let (visible, end) = plain(body)?;
    let mut cut = end < visible.len();
    let mut remaining = HEIGHT;
    let mut shown = Vec::new();
    for paragraph in visible[..end].split('\n') {
        let g = layout(ui, paragraph);
        if g.elided {
            return None;
        }
        if g.size().y > remaining {
            // A clipped selectable Label would still copy the hidden suffix.
            // Re-layout only whole visible rows, never an elided full galley.
            let count = g
                .rows
                .iter()
                .take_while(|r| r.max_y() <= remaining)
                .map(|r| r.char_count_including_newline())
                .sum::<usize>();
            if count > 0 {
                let edge = paragraph.char_indices().nth(count)?.0;
                let part = layout(ui, &paragraph[..edge]);
                if part.elided || part.size().y > remaining {
                    return None;
                }
                shown.push(part);
            }
            cut = true;
            break;
        }
        remaining -= g.size().y + ui.spacing().item_spacing.y;
        shown.push(g);
    }
    (cut && !shown.is_empty()).then_some(shown)
}

#[derive(Clone, Copy, Default)]
struct Fold {
    owner: Option<Id>,
    pass: u64,
    expanded: bool,
    blocked: bool,
}

pub(super) fn show(
    ui: &mut Ui,
    source: &str,
    body: &str,
    owner: Id,
    mark: Mark<'_>,
    reveal: bool,
    interactive: bool,
) -> Option<String> {
    let slot = ui.id().with("plan-preview");
    let Some(shown) = preview(ui, source, body) else {
        ui.data_mut(|d| d.remove::<Fold>(slot));
        return render_with_prose(ui, body, None, None, mark);
    };
    let owner = owner.with((source, body));
    let prior = ui.data(|d| d.get_temp::<Fold>(slot)).unwrap_or_default();
    let pass = ui.ctx().cumulative_pass_nr();
    let same = prior.owner == Some(owner);
    let mut remaining = mark;
    for g in &shown {
        remaining.take_paragraph(g.text(), 0);
    }
    // The title was consumed by the caller. Only a selected body match
    // beyond the real visible prefix should open this particular card.
    let expanded = (same && prior.expanded) || (reveal && remaining.selected());
    let r = ui
        .push_id((owner, expanded), |ui| {
            if expanded {
                let _ = render_with_prose(ui, body, None, None, mark);
            } else {
                let top = ui.cursor().top();
                let mut cursor = mark;
                for g in shown {
                    let local = cursor.take_paragraph(g.text(), 0);
                    let label = Label::new(g).selectable(true);
                    if local.active() {
                        marked_label(ui, label, local);
                    } else {
                        ui.add(label);
                    }
                }
                // The omission marker is visual only, never part of selection or Find.
                let more = layout(ui, "...");
                if ui.cursor().top() + more.size().y <= top + HEIGHT {
                    ui.add(Label::new(more).selectable(false));
                }
            }
            let hint = if expanded {
                tr("Collapse plan", "계획 접기")
            } else {
                tr("Expand plan", "계획 펼치기")
            };
            ui.vertical_centered(|ui| {
                ui.add_enabled(interactive, egui::Button::new(hint).small().wrap())
            })
            .inner
        })
        .inner;
    if !interactive {
        r.surrender_focus();
    }
    let (held, clean) = ui.input(|i| (i.pointer.any_down(), code_gesture(i)));
    let ready = interactive
        && same
        && prior.pass.checked_add(1) == Some(pass)
        && !prior.blocked
        && clean
        && !reveal
        && r.enabled()
        && ui.clip_rect().contains(r.rect.center());
    let toggle = ready
        && !held
        && r.clicked()
        && (!r.clicked_by(egui::PointerButton::Primary)
            || r.interact_pointer_pos()
                .is_some_and(|p| r.interact_rect.contains(p)));
    ui.data_mut(|d| {
        d.insert_temp(
            slot,
            Fold {
                owner: Some(owner),
                pass,
                expanded: expanded != toggle,
                blocked: !interactive || (held && !ready),
            },
        )
    });
    if toggle {
        ui.ctx().request_repaint();
    }
    None
}

#[cfg(test)]
mod tests;
