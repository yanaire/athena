//! Render agent text as native widgets. Markdown and inline HTML never create
//! a browser context and remote image links are never fetched implicitly.
use crate::{commands::find::Mark, locale::tr, theme::*};
use egui::{Color32, FontId, Frame, Label, RichText, Stroke, TextFormat, Ui, text::LayoutJob};
use pulldown_cmark::{CodeBlockKind, Event, LinkType, Options, Parser, Tag, TagEnd};
use std::borrow::Cow;
mod file_action;
pub(crate) mod plan;
mod segments;
mod table_copy;
mod table_layout;

#[derive(Default)]
struct Block<'a> {
    file_reply: Option<(egui::Id, &'a str)>,
    mark: Mark<'a>,
    job: LayoutJob,
    list: Vec<Option<u64>>,
    marker: usize,
    quote: usize,
    heading: f32,
    strong: bool,
    italics: bool,
    strike: bool,
    url: Option<String>,
    links: Vec<String>,
    table: Vec<Vec<LayoutJob>>,
    in_table: bool,
    selected: Option<String>,
}

impl Block<'_> {
    fn prose(&mut self, text: &str, style: Option<&TextFormat>) {
        if let Some(style) = style
            && self.heading == 0.
            && self.quote == 0
            && self.list.is_empty()
            && !self.in_table
            && self.url.is_none()
            && !self.strong
            && !self.italics
            && !self.strike
        {
            self.job.append(text, 0., style.clone());
        } else {
            self.span(text, false);
        }
    }

    fn span(&mut self, text: &str, mono: bool) {
        let size = if self.heading > 0. {
            self.heading
        } else if mono {
            13.5
        } else {
            15.
        };
        let fg = if self.url.is_some() || mono {
            accent()
        } else if self.quote > 0 {
            muted()
        } else if self.strong {
            ink()
        } else {
            text_color()
        };
        let format = TextFormat {
            font_id: if mono {
                FontId::monospace(size)
            } else {
                FontId::proportional(size)
            },
            color: fg,
            italics: self.italics,
            line_height: Some(size * 1.5),
            extra_letter_spacing: if self.strong { 0.25 } else { 0. },
            // Mark::paint sits behind the selectable galley. Use the same
            // tint as pale(), but composite it onto the search background
            // instead of baking a fully opaque canvas into this glyph run.
            background: if !mono {
                Color32::TRANSPARENT
            } else if self.mark.active() {
                crate::theme::pale_overlay()
            } else {
                pale()
            },
            underline: if self.url.is_some() {
                Stroke::new(1_f32, fg)
            } else {
                Stroke::NONE
            },
            strikethrough: if self.strike {
                Stroke::new(1_f32, fg)
            } else {
                Stroke::NONE
            },
            ..Default::default()
        };
        self.job.append(text, 0., format);
    }

    fn flush(&mut self, ui: &mut Ui) {
        if self.job.text.is_empty() || self.in_table {
            return;
        }
        let gap = self.list.len().saturating_sub(1) as f32 * 14.;
        let mark = self
            .mark
            .take_paragraph(&self.job.text, std::mem::take(&mut self.marker));
        let label = Label::new(std::mem::take(&mut self.job))
            .selectable(true)
            .wrap();
        let show = |ui: &mut Ui| {
            if self.quote > 0 {
                Frame::new()
                    .fill(side())
                    .inner_margin(10)
                    .corner_radius(6)
                    .show(ui, |ui| {
                        if mark.active() {
                            marked_label(ui, label, mark);
                        } else {
                            ui.add(label);
                        }
                    });
            } else if mark.active() {
                marked_label(ui, label, mark);
            } else {
                ui.add(label);
            }
        };
        if gap > 0. {
            ui.horizontal_top(|ui| {
                ui.add_space(gap);
                ui.vertical(show);
            });
        } else {
            show(ui);
        }
        self.show_links(ui);
    }

    fn finish_link(&mut self) {
        if let Some(url) = self.url.take() {
            self.links.push(url);
        }
    }

    fn show_links(&mut self, ui: &mut Ui) {
        if !self.links.is_empty() {
            ui.horizontal_wrapped(|ui| {
                for url in self.links.drain(..) {
                    if url.starts_with("https://") || url.starts_with("http://") {
                        file_action::hyperlink(
                            ui,
                            RichText::new(url.chars().take(64).collect::<String>()).small(),
                            url,
                            self.file_reply,
                        );
                    } else if !url.contains("://") && !url.starts_with('#') && !url.contains(':') {
                        let link = ui.link(
                            RichText::new(format!("{} · {url}", tr("Open file", "파일 열기")))
                                .small(),
                        );
                        if file_action::selected(&link, self.file_reply, &url) {
                            self.selected = Some(url);
                        }
                    }
                }
            });
        }
    }
    fn table(&mut self, ui: &mut Ui, plain_reply: bool) {
        let table = std::mem::take(&mut self.table);
        let layout = if plain_reply {
            table_layout::Plan::for_lane(ui, &table)
        } else {
            None
        };
        let width = (ui.available_width() / table.first().map_or(1, Vec::len).max(1) as f32 - 16.)
            .max(100.);
        egui::ScrollArea::horizontal()
            .id_salt(ui.next_auto_id())
            .show(ui, |ui| {
                if let Some(layout) = layout {
                    layout.show(ui, table);
                    return;
                }
                egui::Grid::new(ui.next_auto_id())
                    .striped(true)
                    .max_col_width(width)
                    .spacing([14., 6.])
                    .show(ui, |ui| {
                        for row in table {
                            for cell in row {
                                ui.add(Label::new(cell).wrap());
                            }
                            ui.end_row();
                        }
                    });
            });
    }
}

pub fn code(ui: &mut Ui, lang: &str, source: &str) {
    code_block(ui, lang, source, None, false);
}

mod alert;
mod fence_title;
mod json;
#[cfg(test)]
mod json_tests;
mod md_preview;

#[cfg(test)]
mod wrap_tests;

// The automatic Copy ID stays first. The response-specific second action
// uses its own ID and does not move Copy.
fn wrap_button(ui: &mut Ui, copy: egui::Rect, owner: egui::Id, wrapped: bool) -> egui::Response {
    use egui::{Rect, Sense, WidgetInfo, WidgetType, pos2, vec2};
    let mut center = pos2(copy.left() - 15., copy.center().y);
    if center.x - 10. < ui.max_rect().left() {
        // A narrow header may only fit one action at a time.
        center = pos2(copy.right() - 10., copy.bottom() + 14.);
    }
    let rect = Rect::from_center_size(center, vec2(20., 20.));
    ui.expand_to_include_rect(rect);
    let r = ui.interact(rect, owner.with("code-wrap-button"), Sense::click());
    let label = if wrapped {
        tr("Disable line wrap", "줄바꿈 끄기")
    } else {
        tr("Wrap lines", "줄바꿈 켜기")
    };
    r.widget_info(|| WidgetInfo::selected(WidgetType::Button, r.enabled(), wrapped, label));
    let p = ui.painter();
    let hot = r.hovered() || r.has_focus();
    if hot || wrapped {
        p.rect_filled(rect, 4., if hot { hover_fill() } else { pale() });
    }
    if r.has_focus() {
        p.rect_stroke(
            rect,
            4.,
            Stroke::new(1_f32, accent()),
            egui::StrokeKind::Inside,
        );
    }
    let color = if wrapped {
        accent()
    } else if hot {
        ink()
    } else {
        muted()
    };
    let stroke = Stroke::new(1.25_f32, color);
    let at = |x, y| center + vec2(x, y);
    p.line_segment([at(-6., -4.), at(6., -4.)], stroke);
    p.line_segment([at(-6., 4.), at(-2., 4.)], stroke);
    p.add(egui::Shape::line(
        vec![
            at(-6., 0.),
            at(4., 0.),
            at(5.5, 0.6),
            at(6., 2.),
            at(5.5, 3.4),
            at(4., 4.),
            at(1., 4.),
        ],
        stroke,
    ));
    p.add(egui::Shape::line(
        vec![at(3., 2.), at(1., 4.), at(3., 6.)],
        stroke,
    ));
    r.on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(label)
}

pub(crate) fn code_gesture(input: &egui::InputState) -> bool {
    use egui::{Event, Key, PointerButton};
    let (mut down, mut up, mut keys, mut spaces) = (0, 0, 0, 0);
    let mut space = false;
    for e in &input.raw.events {
        match e {
            Event::PointerButton {
                button: PointerButton::Primary,
                pressed,
                modifiers,
                ..
            } if modifiers.is_none() => {
                if *pressed {
                    down += 1
                } else {
                    up += 1
                }
            }
            Event::Key {
                key: key @ (Key::Space | Key::Enter),
                pressed: true,
                repeat: false,
                modifiers,
                ..
            } if modifiers.is_none() => {
                keys += 1;
                space = *key == Key::Space;
            }
            Event::Text(t) if t == " " => spaces += 1,
            Event::Key { pressed: true, .. }
            | Event::PointerButton { .. }
            | Event::Text(_)
            | Event::Paste(_)
            | Event::Copy
            | Event::Cut
            | Event::Ime(_)
            | Event::MouseWheel { .. }
            | Event::WindowFocused(false) => return false,
            _ => {}
        }
    }
    input.focused
        && input.modifiers.is_none()
        && (!input.pointer.any_down() || keys == 0)
        && (spaces == 0 || spaces == 1 && space)
        && matches!((down, up, keys), (0 | 1, 0 | 1, 0) | (0, 0, 1))
}

fn code_block(ui: &mut Ui, lang: &str, source: &str, owner: Option<egui::Id>, highlight: bool) {
    code_view(ui, lang, source, owner, highlight, None);
}

fn code_view(
    ui: &mut Ui,
    lang: &str,
    source: &str,
    owner: Option<egui::Id>,
    highlight: bool,
    preview: Option<egui::Id>,
) {
    let mut rendered = None;
    let mut wrapped = owner
        .is_some_and(|id| ui.data(|d| d.get_temp::<bool>(id.with("code-wrapped")).unwrap_or(true)));
    Frame::new()
        .fill(side())
        .corner_radius(8)
        .inner_margin(10)
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                let copy_label = tr("Copy code", "코드 복사");
                if owner.is_some() && !lang.is_empty() {
                    fence_title::show(ui, lang, copy_label);
                } else {
                    caption(
                        ui,
                        if lang.is_empty() {
                            tr("Code", "코드")
                        } else {
                            lang
                        },
                    );
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let copy = ui.small_button(copy_label);
                    let Some(id) = owner else {
                        if copy.clicked() {
                            ui.ctx().copy_text(source.to_owned());
                        }
                        return;
                    };
                    let view = preview.filter(|_| md_preview::fits(ui, copy.rect));
                    rendered = view.filter(|key| {
                        ui.data(|d| d.get_temp::<bool>(key.with("open")).unwrap_or(false))
                    });
                    let wrap = rendered
                        .is_none()
                        .then(|| wrap_button(ui, copy.rect, id, wrapped));
                    let toggle =
                        view.map(|key| md_preview::button(ui, copy.rect, key, rendered.is_some()));
                    // Copy's automatic ID can be reused for a different code
                    // block. Retire held input on a visit change or mixed batch.
                    let slot = copy.id.with("code-header");
                    let pass = ui.ctx().cumulative_pass_nr();
                    let mut clicks = [Some(&copy), wrap.as_ref(), toggle.as_ref()]
                        .into_iter()
                        .flatten()
                        .filter(|r| r.clicked());
                    let hit = clicks.next().filter(|_| clicks.next().is_none());
                    let revision = view.unwrap_or(id);
                    let (held, clean) = ui.input(|i| {
                        let held = i.pointer.any_down();
                        (held, (!held && hit.is_none()) || code_gesture(i))
                    });
                    let ready = ui.data_mut(|d| {
                        let same = d.get_temp::<(egui::Id, u64, bool)>(slot).is_some_and(
                            |(old, last, invalid)| {
                                old == revision && last.checked_add(1) == Some(pass) && !invalid
                            },
                        );
                        let ready = same && clean;
                        d.insert_temp(slot, (revision, pass, held && !ready));
                        ready && !held
                    });
                    if ready && let Some(hit) = hit {
                        if !ui.clip_rect().contains(hit.rect.center())
                            || hit.clicked_by(egui::PointerButton::Primary)
                                && !hit
                                    .interact_pointer_pos()
                                    .is_some_and(|at| hit.interact_rect.contains(at))
                        {
                            return;
                        }
                        if let Some(key) = view.filter(|key| *key == hit.id) {
                            rendered = rendered.is_none().then_some(key);
                            ui.data_mut(|d| d.insert_temp(key.with("open"), rendered.is_some()));
                            ui.ctx().request_repaint();
                        } else if !copy.clicked() {
                            wrapped = !wrapped;
                            ui.data_mut(|d| d.insert_temp(id.with("code-wrapped"), wrapped));
                            ui.ctx().request_repaint();
                        } else {
                            // T3's reply Copy code excludes exactly one final LF.
                            let code = source.strip_suffix('\n').unwrap_or(source);
                            ui.ctx().copy_text(code.to_owned());
                        }
                    }
                });
            });
            ui.separator();
            if let Some(key) = rendered {
                md_preview::show(ui, key, source);
                return;
            }
            let area = if wrapped {
                // An old horizontal offset must not clip the first wrapped frame.
                egui::ScrollArea::vertical().horizontal_scroll_offset(0.)
            } else {
                egui::ScrollArea::both()
            };
            area.id_salt(owner.map_or_else(|| ui.next_auto_id(), |id| id.with("code-scroll")))
                .max_height(390.)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    let mut text = LayoutJob::default();
                    for line in source.trim_end().split_inclusive('\n') {
                        let color = match line.trim_start() {
                            s if s.starts_with("//") || s.starts_with("# ") => muted(),
                            s if s.starts_with('+') => success(),
                            s if s.starts_with('-') => error_color(),
                            s if s.starts_with("@@") => accent(),
                            _ => ink(),
                        };
                        text.append(
                            line,
                            0.,
                            TextFormat {
                                font_id: FontId::monospace(13.),
                                color,
                                line_height: Some(19.),
                                ..Default::default()
                            },
                        );
                    }
                    if highlight {
                        json::tint(ui, source, wrapped, &mut text);
                    }
                    let label = Label::new(text).selectable(true);
                    ui.add(if wrapped {
                        label.wrap()
                    } else {
                        label.extend()
                    });
                });
        });
}

pub fn render(ui: &mut Ui, text: &str) -> Option<String> {
    render_with_prose(ui, text, None, None, Mark::default())
}

// Match the reply body without restyling tool results or other Markdown panels.
#[cfg(test)]
fn render_reply(ui: &mut Ui, text: &str) -> Option<String> {
    render_reply_marked(
        ui,
        text,
        Default::default(),
        egui::Id::new("markdown-test-reply"),
        true,
        None,
    )
}

fn reply_prose(ui: &Ui, text: &str) -> TextFormat {
    let style = ui.style();
    let mut font = egui::FontSelection::Default.resolve(style);
    if style.override_font_id.is_none()
        && style.override_text_style.is_none()
        && font.family == egui::FontFamily::Proportional
    {
        let face = heading::font(ui.painter(), font.size, false);
        if matches!(face.family, egui::FontFamily::Name(_))
            && (!text.contains(|ch: char| ('가'..='힣').contains(&ch))
                || ui.fonts_mut(|f| f.has_glyph(&face, '가')))
        {
            font = face;
        }
    }
    TextFormat {
        color: ink().gamma_multiply(0.9),
        line_height: Some(font.size * 1.625),
        font_id: font,
        ..Default::default()
    }
}

fn options() -> Options {
    Options::ENABLE_TABLES
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_GFM
}

// Only the link label is part of the prose. Keep the same lower-case
// schemes as the separate web-link buttons; never interpret local paths.
fn web_link(url: &str) -> bool {
    url.strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .and_then(|tail| tail.split(['/', '?', '#']).next())
        .is_some_and(|host| !host.is_empty() && !host.contains(['@', '\\']))
        && !url.contains(char::is_whitespace)
}

// Each paragraph is a selectable label. Keep a line feed between labels
// in the index, not as a painted character or part of a search result.
// Real soft breaks render as spaces. Reject the whole mapping before
// painting if any unsupported block, link or transformation is present.
pub(crate) fn reply_text(source: &str) -> Option<Cow<'_, str>> {
    answer_text(source, false)
}

// Alert markers are consumed by GFM. Index only their actual visible body;
// a generated, localized title does not correspond to source text.
pub(crate) fn answer_text(source: &str, completed: bool) -> Option<Cow<'_, str>> {
    if source.contains(":codex-file-citation")
        || source.contains(":codex-followup")
        || source.contains("::artifact-template")
    {
        return None;
    }
    let mut rest = source;
    let mut visible: Option<String> = None;
    let mut link_label = None;
    let mut inside = false;
    let mut started = false;
    for (event, range) in Parser::new_ext(source, options()).into_offset_iter() {
        // Leave the common plain-text path allocation free after parsing.
        if visible.is_none()
            && started
            && matches!(event, Event::Start(_) | Event::SoftBreak | Event::Code(_))
        {
            visible = Some(source[..source.len() - rest.len()].to_owned());
        }
        match event {
            Event::Start(Tag::Heading { .. } | Tag::BlockQuote(_) | Tag::List(_)) if !inside => {
                return segments::structured(source, completed).map(Cow::Owned);
            }
            Event::Start(Tag::Paragraph) if !inside => {
                if started {
                    let suffix = rest.trim_start_matches(['\r', '\n']);
                    if suffix.len() == rest.len() {
                        return None;
                    }
                    rest = suffix;
                    visible.as_mut()?.push('\n');
                }
                started = true;
                inside = true;
            }
            Event::End(TagEnd::Paragraph) if inside && link_label.is_none() => inside = false,
            _ if !inside => return None,
            Event::Text(span) => {
                rest = rest.strip_prefix(span.as_ref())?;
                if let Some(text) = &mut visible {
                    text.push_str(&span);
                }
                if let Some(label) = &mut link_label {
                    *label |= !span.trim().is_empty();
                }
            }
            Event::Code(span) => {
                // Only exact inline literals. File chips, normalization of
                // padded spans and embedded line breaks require other maps.
                let raw = source.get(range.clone())?;
                if !segments::literal(raw, &span) {
                    return None;
                }
                rest = rest.strip_prefix(raw)?;
                visible.as_mut()?.push_str(&span);
                if let Some(label) = &mut link_label {
                    *label = true;
                }
            }
            Event::SoftBreak => {
                rest = rest
                    .strip_prefix("\r\n")
                    .or_else(|| rest.strip_prefix('\n'))?;
                visible.as_mut()?.push(' ');
            }
            Event::Start(Tag::Strong) | Event::End(TagEnd::Strong) => {
                rest = rest
                    .strip_prefix("**")
                    .or_else(|| rest.strip_prefix("__"))?;
            }
            Event::Start(Tag::Emphasis) | Event::End(TagEnd::Emphasis) => {
                rest = rest.strip_prefix(['_', '*'])?;
            }
            Event::Start(Tag::Strikethrough) | Event::End(TagEnd::Strikethrough) => {
                rest = rest.strip_prefix("~~")?;
            }
            Event::Start(Tag::Link {
                link_type: LinkType::Inline,
                dest_url,
                ..
            }) if link_label.is_none() && web_link(&dest_url) => {
                rest = rest.strip_prefix('[')?;
                link_label = Some(false);
            }
            Event::End(TagEnd::Link) if link_label.take()? && rest.starts_with("](") => {
                rest = source.get(range.end..)?;
            }
            _ => return None,
        }
    }
    if !started || inside || !matches!(rest, "" | "\n" | "\r\n") {
        return None;
    }
    Some(visible.map_or(
        Cow::Borrowed(&source[..source.len() - rest.len()]),
        Cow::Owned,
    ))
}

pub(crate) fn render_reply_marked(
    ui: &mut Ui,
    source: &str,
    mark: crate::commands::find::Mark<'_>,
    code_owner: egui::Id,
    completed: bool,
    table_owner: Option<egui::Id>,
) -> Option<String> {
    let prose = reply_prose(ui, source);
    // A renderer can be reused outside the timeline. Do not rely on the
    // caller to validate an arbitrary mark against this exact response.
    let mark = if mark.active() && answer_text(source, completed).is_none() {
        Mark::default()
    } else {
        mark
    };
    render_blocks(
        ui,
        source,
        Some(&prose),
        Some((code_owner, completed)),
        table_owner.filter(|_| completed),
        mark,
    )
}

fn marked_label(ui: &mut Ui, label: Label, mark: Mark<'_>) {
    // egui 0.33.3 Label::ui for a selectable, wrapping, non-interactive
    // label. Allocate once, then pass the very same galley and response to
    // native selection. The active row may still be entirely off screen.
    let (pos, galley, mut response) = label.layout_in_ui(ui);
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Label, ui.is_enabled(), galley.text())
    });
    if !galley.elided {
        mark.paint(ui, pos, &galley);
    }
    if ui.is_rect_visible(response.rect) {
        if galley.elided {
            response = response.on_hover_text(LayoutJob {
                sections: galley.job.sections.clone(),
                text: galley.job.text.clone(),
                ..Default::default()
            });
        }
        let color = ui.visuals().text_color();
        let underline = if response.has_focus() || response.highlighted() {
            Stroke::new(1_f32, color)
        } else {
            Stroke::NONE
        };
        egui::text_selection::LabelSelectionState::label_text_selection(
            ui, &response, pos, galley, color, underline,
        );
    }
}

fn render_with_prose(
    ui: &mut Ui,
    text: &str,
    prose: Option<&TextFormat>,
    code_owner: Option<(egui::Id, bool)>,
    mark: Mark<'_>,
) -> Option<String> {
    render_blocks(ui, text, prose, code_owner, None, mark)
}

fn render_blocks(
    ui: &mut Ui,
    text: &str,
    prose: Option<&TextFormat>,
    code_owner: Option<(egui::Id, bool)>,
    table_owner: Option<egui::Id>,
    mark: Mark<'_>,
) -> Option<String> {
    let mut offer: Option<(egui::Id, Vec<pulldown_cmark::Alignment>)> = None;
    let mut block_index = 0_usize;
    let options = options();
    let mut b = Block {
        file_reply: code_owner.map(|(owner, done)| (owner.with((done, table_owner)), text)),
        mark,
        ..Default::default()
    };
    let mut source = String::new();
    let mut lang = None;
    let mut json = json::Budget::default();
    for (e, range) in Parser::new_ext(text, options).into_offset_iter() {
        // Only plain cells have a lossless mapping here. In particular, never
        // infer Markdown destinations from labels or export raw HTML.
        if b.in_table
            && !matches!(
                &e,
                Event::Text(_)
                    | Event::Start(Tag::TableHead | Tag::TableRow | Tag::TableCell)
                    | Event::End(
                        TagEnd::Table | TagEnd::TableHead | TagEnd::TableRow | TagEnd::TableCell
                    )
            )
        {
            offer = None;
        }
        match e {
            Event::Start(tag) => match tag {
                Tag::Heading { level, .. } => {
                    b.flush(ui);
                    b.heading = match level as u8 {
                        1 => 22.,
                        2 => 19.,
                        _ => 16.5,
                    };
                    b.strong = true;
                }
                Tag::CodeBlock(kind) => {
                    b.flush(ui);
                    lang = Some(match kind {
                        CodeBlockKind::Fenced(s) => s.into_string(),
                        CodeBlockKind::Indented => String::new(),
                    });
                }
                Tag::List(start) => {
                    b.flush(ui);
                    b.list.push(start);
                }
                Tag::Item => {
                    b.flush(ui);
                    let marker = if let Some(Some(n)) = b.list.last_mut() {
                        let marker = format!("{n}.  ");
                        *n = n.saturating_add(1);
                        marker
                    } else {
                        "•  ".into()
                    };
                    b.span(&marker, false);
                    b.marker = marker.len();
                }
                Tag::BlockQuote(kind) => {
                    b.flush(ui);
                    if let Some(kind) = kind
                        && matches!(code_owner, Some((_, true)))
                        && b.quote == 0
                        && b.list.is_empty()
                        && !b.in_table
                    {
                        alert::heading(ui, kind, &text[range]);
                    }
                    b.quote += 1;
                }
                Tag::Strong => b.strong = true,
                Tag::Emphasis => b.italics = true,
                Tag::Strikethrough => b.strike = true,
                Tag::Link { dest_url, .. } | Tag::Image { dest_url, .. } => {
                    b.url = Some(dest_url.into_string())
                }
                Tag::Table(align) => {
                    b.flush(ui);
                    b.in_table = true;
                    if b.quote == 0 && b.list.is_empty() {
                        offer =
                            table_owner.map(|owner| (owner.with((range.start, range.end)), align));
                    }
                }
                Tag::TableHead | Tag::TableRow => {
                    b.table.push(Vec::new());
                    b.strong = matches!(tag, Tag::TableHead);
                }
                _ => {}
            },
            Event::End(end) => match end {
                TagEnd::Heading(_) => {
                    b.flush(ui);
                    b.heading = 0.;
                    b.strong = false;
                }
                TagEnd::CodeBlock => {
                    let info = lang.take().unwrap_or_default();
                    let raw = &text[range];
                    let owner = code_owner.map(|(owner, _)| owner.with(block_index));
                    let completed = code_owner.is_some_and(|(_, done)| done)
                        && b.quote == 0
                        && b.list.is_empty();
                    let highlight = completed && json.admit(&info, &source, raw);
                    let preview = owner
                        .filter(|_| completed && block_index == 0 && !mark.active())
                        .and_then(|id| md_preview::key(id, text, raw, &info, &source));
                    code_view(ui, &info, &source, owner, highlight, preview);
                    block_index += 1;
                    source.clear();
                }
                TagEnd::Item | TagEnd::Paragraph | TagEnd::HtmlBlock => b.flush(ui),
                TagEnd::List(_) => {
                    b.flush(ui);
                    b.list.pop();
                }
                TagEnd::Strong => b.strong = false,
                TagEnd::Emphasis => b.italics = false,
                TagEnd::Strikethrough => b.strike = false,
                TagEnd::BlockQuote(_) => {
                    b.flush(ui);
                    b.quote = b.quote.saturating_sub(1);
                }
                TagEnd::Image | TagEnd::Link => b.finish_link(),
                TagEnd::TableCell => {
                    if let Some(row) = b.table.last_mut() {
                        row.push(std::mem::take(&mut b.job));
                    }
                }
                TagEnd::TableHead => b.strong = false,
                TagEnd::Table => {
                    b.in_table = false;
                    let menu = offer.take().and_then(|(owner, align)| {
                        table_copy::Menu::prepare(ui, owner, &b.table, &align)
                    });
                    b.table(ui, menu.is_some());
                    if let Some(menu) = menu {
                        menu.show(ui);
                    } else if code_owner.is_some() {
                        // Keep later controls' IDs stable as a stream becomes complete.
                        ui.skip_ahead_auto_ids(1);
                    }
                }
                _ => {}
            },
            Event::Text(s) if lang.is_some() => source.push_str(&s),
            Event::Text(s) => b.prose(&s, prose),
            Event::Html(s) | Event::InlineHtml(s) | Event::FootnoteReference(s) => {
                b.span(&s, false)
            }
            Event::Code(s) | Event::InlineMath(s) | Event::DisplayMath(s) => b.span(&s, true),
            Event::SoftBreak => b.prose(" ", prose),
            Event::HardBreak => b.prose("\n", prose),
            Event::Rule => {
                b.flush(ui);
                ui.separator();
            }
            Event::TaskListMarker(done) => b.span(if done { "[✓] " } else { "[ ] " }, false),
        }
    }
    b.flush(ui);
    b.selected
}

#[cfg(test)]
mod tests;
