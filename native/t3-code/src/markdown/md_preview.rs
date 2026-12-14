//! A local source/preview switch for a single completed assistant fence.
//! Only a bounded, inert subset of Markdown can enter the normal renderer.
use super::{options, render, tr};
use egui::{Id, Rect, Response, Sense, Stroke, Ui, WidgetInfo, WidgetType, pos2, vec2};
use pulldown_cmark::{Event, Parser, Tag, TagEnd};

const MAX_BYTES: usize = 8192;

fn inert(source: &str) -> bool {
    let start = source.trim_start();
    if start.is_empty()
        || start.starts_with("---")
        || start.starts_with("+++")
        || source.contains(['[', '<', '\u{feff}'])
        || source.contains("://")
        || source.chars().any(|c| {
            (c.is_control() && !matches!(c, '\t' | '\n' | '\r'))
                || matches!(c, '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        || source.contains("::artifact-template")
        || source.contains(":codex-")
        || source.lines().count() > 128
    {
        return false;
    }
    let mut visible = false;
    let mut list = false;
    for (index, (event, range)) in Parser::new_ext(source, options())
        .into_offset_iter()
        .enumerate()
    {
        if index >= 256 {
            return false;
        }
        match event {
            Event::Start(
                Tag::Paragraph
                | Tag::Heading { .. }
                | Tag::Strong
                | Tag::Emphasis
                | Tag::Strikethrough
                | Tag::Item,
            )
            | Event::End(
                TagEnd::Paragraph
                | TagEnd::Heading(_)
                | TagEnd::Strong
                | TagEnd::Emphasis
                | TagEnd::Strikethrough
                | TagEnd::Item,
            )
            | Event::SoftBreak
            | Event::HardBreak => {}
            Event::Start(Tag::List(_)) if !list => list = true,
            Event::End(TagEnd::List(_)) => list = false,
            Event::Text(text) if source.get(range.clone()) == Some(text.as_ref()) => {
                visible |= !text.trim().is_empty();
            }
            Event::Code(text) if super::segments::literal(&source[range], &text) => visible = true,
            // No nested fences, tables, images, links, HTML, file actions
            // or unsupported events. Reject the whole preview rather than
            // silently dropping part of the author's example.
            _ => return false,
        }
    }
    visible && !list
}

pub(super) fn key(owner: Id, document: &str, raw: &str, lang: &str, source: &str) -> Option<Id> {
    if !matches!(lang.len(), 2 | 8)
        || !(lang.eq_ignore_ascii_case("md") || lang.eq_ignore_ascii_case("markdown"))
        || document.len() > MAX_BYTES
        || document.trim_end_matches(['\n', '\r']) != raw.trim_end_matches(['\n', '\r'])
    {
        return None;
    }
    // End(CodeBlock) is also emitted at EOF. Check the physical closing
    // line and the exact body before proposing a preview, not just its tag.
    let (open, rest) = raw.trim_end_matches(['\n', '\r']).split_once('\n')?;
    let delim @ ('`' | '~') = open.chars().next()? else {
        return None;
    };
    let info = open.trim_start_matches(delim);
    let count = open.len() - info.len();
    let (_, close) = rest.rsplit_once('\n')?;
    let last = close.trim_end_matches([' ', '\t']);
    let body = rest.strip_suffix(close)?;
    if count < 3
        || info.trim() != lang
        || last.len() < count
        || !last.trim_matches(delim).is_empty()
        || !source.ends_with('\n')
        || !body.lines().eq(source.lines())
        || !inert(source)
    {
        return None;
    }
    // Neither source nor title is kept in the UI state.
    Some(owner.with(("md-preview", document)))
}

fn rect(copy: Rect) -> Rect {
    Rect::from_center_size(pos2(copy.left() - 39., copy.center().y), vec2(20., 20.))
}

pub(super) fn fits(ui: &Ui, copy: Rect) -> bool {
    rect(copy).left() >= ui.max_rect().left() + 1.
}

pub(super) fn button(ui: &mut Ui, copy: Rect, key: Id, showing: bool) -> Response {
    let rect = rect(copy);
    let label = if showing {
        tr("Show markdown source", "Markdown 소스 표시")
    } else {
        tr("Show rendered markdown", "렌더링된 Markdown 표시")
    };
    ui.expand_to_include_rect(rect);
    let r = ui.interact(rect, key, Sense::click());
    r.widget_info(|| WidgetInfo::selected(WidgetType::Button, r.enabled(), showing, label));
    let p = ui.painter();
    let hot = r.hovered() || r.has_focus();
    if hot || showing {
        p.rect_filled(
            rect,
            4.,
            if hot {
                super::hover_fill()
            } else {
                super::pale()
            },
        );
    }
    if r.has_focus() {
        p.rect_stroke(
            rect,
            4.,
            Stroke::new(1_f32, super::accent()),
            egui::StrokeKind::Inside,
        );
    }
    let stroke = Stroke::new(1.25_f32, if hot { super::ink() } else { super::muted() });
    let at = |x, y| rect.center() + vec2(x, y);
    if showing {
        for sign in [-1., 1.] {
            p.add(egui::Shape::line(
                vec![at(2.5 * sign, -4.), at(6. * sign, 0.), at(2.5 * sign, 4.)],
                stroke,
            ));
        }
    } else {
        p.add(egui::Shape::ellipse_stroke(
            rect.center(),
            vec2(6., 4.),
            stroke,
        ));
        p.circle_filled(rect.center(), 1.7, stroke.color);
    }
    r.on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(label)
}

pub(super) fn show(ui: &mut Ui, key: Id, source: &str) {
    egui::ScrollArea::vertical()
        .id_salt(key.with("md-scroll"))
        .max_height(390.)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            // Same parser, options and bytes as inert(). Never deliver an
            // action to the host or inherit the raw selection/scroll IDs.
            ui.push_id(key, |ui| {
                let _ = render(ui, source);
            });
        });
}

#[cfg(test)]
mod tests;
