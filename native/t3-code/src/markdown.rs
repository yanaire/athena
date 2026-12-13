//! Render agent text as native widgets. Markdown and inline HTML never create
//! a browser context and remote image links are never fetched implicitly.
use crate::{locale::tr, theme::*};
use egui::{Color32, FontId, Frame, Label, RichText, Stroke, TextFormat, Ui, text::LayoutJob};
use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};

#[derive(Default)]
struct Block {
    job: LayoutJob,
    list: Vec<Option<u64>>,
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

impl Block {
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
            background: if mono { pale() } else { Color32::TRANSPARENT },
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
                        ui.add(label);
                    });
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
        if !self.links.is_empty() {
            ui.horizontal_wrapped(|ui| {
                for url in self.links.drain(..) {
                    if url.starts_with("https://") || url.starts_with("http://") {
                        ui.hyperlink_to(
                            RichText::new(url.chars().take(64).collect::<String>()).small(),
                            url,
                        );
                    } else if !url.contains("://")
                        && !url.starts_with('#')
                        && !url.contains(':')
                        && ui
                            .link(
                                RichText::new(format!("{} · {url}", tr("Open file", "파일 열기")))
                                    .small(),
                            )
                            .clicked()
                    {
                        self.selected = Some(url);
                    }
                }
            });
        }
    }
    fn table(&mut self, ui: &mut Ui) {
        let table = std::mem::take(&mut self.table);
        let width = (ui.available_width() / table.first().map_or(1, Vec::len).max(1) as f32 - 16.)
            .max(100.);
        egui::ScrollArea::horizontal()
            .id_salt(ui.next_auto_id())
            .show(ui, |ui| {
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
    Frame::new()
        .fill(side())
        .corner_radius(8)
        .inner_margin(10)
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                caption(
                    ui,
                    if lang.is_empty() {
                        tr("Code", "코드")
                    } else {
                        lang
                    },
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button(tr("Copy code", "코드 복사")).clicked() {
                        ui.ctx().copy_text(source.to_owned());
                    }
                });
            });
            ui.separator();
            egui::ScrollArea::both()
                .id_salt(ui.next_auto_id())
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
                    ui.add(Label::new(text).extend().selectable(true));
                });
        });
}

pub fn render(ui: &mut Ui, text: &str) -> Option<String> {
    render_with_prose(ui, text, None)
}

// Match the reply body without restyling tool results or other Markdown panels.
pub(crate) fn render_reply(ui: &mut Ui, text: &str) -> Option<String> {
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
    let prose = TextFormat {
        color: ink().gamma_multiply(0.9),
        line_height: Some(font.size * 1.625),
        font_id: font,
        ..Default::default()
    };
    render_with_prose(ui, text, Some(&prose))
}

fn render_with_prose(ui: &mut Ui, text: &str, prose: Option<&TextFormat>) -> Option<String> {
    let options = Options::ENABLE_TABLES
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_GFM;
    let mut b = Block::default();
    let mut source = String::new();
    let mut lang = None;
    for e in Parser::new_ext(text, options) {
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
                }
                Tag::BlockQuote(_) => {
                    b.flush(ui);
                    b.quote += 1;
                }
                Tag::Strong => b.strong = true,
                Tag::Emphasis => b.italics = true,
                Tag::Strikethrough => b.strike = true,
                Tag::Link { dest_url, .. } | Tag::Image { dest_url, .. } => {
                    b.url = Some(dest_url.into_string())
                }
                Tag::Table(_) => {
                    b.flush(ui);
                    b.in_table = true;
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
                    code(ui, lang.take().as_deref().unwrap_or_default(), &source);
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
                TagEnd::Image | TagEnd::Link => {
                    if let Some(url) = b.url.take() {
                        b.links.push(url);
                    }
                }
                TagEnd::TableCell => {
                    if let Some(row) = b.table.last_mut() {
                        row.push(std::mem::take(&mut b.job));
                    }
                }
                TagEnd::TableHead => b.strong = false,
                TagEnd::Table => {
                    b.in_table = false;
                    b.table(ui);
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
