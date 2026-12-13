//! Search positions within each paragraph count Unicode scalars, as do egui
//! rows. Never edit the layout job, split a selectable label, or copy text
//! into widget memory to mark a result.
use super::{Visit, folded, term};
use crate::app::{rows, s};
use egui::{Color32, Galley, Pos2, Rect, Shape, Ui, layers::ShapeIdx};
use serde_json::Value;
use std::{cell::Cell, ops::Range};

/// One group per matching row, not one entry per occurrence. For structured
/// content with no proven source-to-layout map, keep row navigation.
struct Group<'a> {
    id: &'a str,
    slot: usize,
    matches: Range<usize>,
    plain: bool,
}

#[derive(Default)]
pub(crate) struct Results<'a> {
    groups: Vec<Group<'a>>,
    query: String,
    chars: usize,
    count: usize,
}

impl Visit {
    pub(super) fn results<'a>(&self, detail: &'a Value, query: &str) -> Results<'a> {
        let thread = &detail["thread"];
        let query = term(query);
        if query.is_empty()
            || self.thread.trim().is_empty()
            || self.project.trim().is_empty()
            || self.environment.trim().is_empty()
            || thread["id"] != self.thread
            || thread["projectId"] != self.project
            || !self.owns(detail)
            || !self.owns(thread)
        {
            return Results::default();
        }
        let query = folded(query);
        let mut results = Results {
            chars: query.chars().count(),
            query,
            ..Default::default()
        };
        let rows = rows(detail, "turnItems");
        // Include non-matching siblings: a duplicate would direct us to
        // the wrong widget even when it does not itself contain the query.
        let mut unique = std::collections::HashMap::new();
        for item in rows {
            unique
                .entry(s(item, "id"))
                .and_modify(|one| *one = false)
                .or_insert(true);
        }
        for (slot, item) in rows.iter().enumerate() {
            let id = s(item, "id");
            if id.trim().is_empty()
                || unique.get(id) != Some(&true)
                || !self.owns(item)
                || crate::chat::hidden_queued_turn(detail, item)
            {
                continue;
            }
            let visible = crate::chat::visible_find_text(item);
            // Plans have no searchable raw text fallback: only their displayed
            // title and Markdown prose can correspond to a selectable range.
            if item["type"] == "proposed_plan" && visible.is_none() {
                continue;
            }
            // A mapped reply contains no literal line feeds within a
            // paragraph. A query may not span separate selectable labels.
            if visible.is_some()
                && matches!(s(item, "type"), "assistant_message" | "proposed_plan")
                && results.query.contains('\n')
            {
                continue;
            }
            let body = folded(visible.as_deref().unwrap_or_else(|| s(item, "text")));
            let mut hits = body.match_indices(&results.query);
            if hits.next().is_none() {
                continue;
            }
            let plain = visible.is_some();
            let count = 1 + if plain { hits.count() } else { 0 };
            let start = results.count;
            results.count += count;
            results.groups.push(Group {
                id,
                slot,
                matches: start..results.count,
                plain,
            });
        }
        results
    }

    #[cfg(test)]
    pub(super) fn matches<'a>(&self, detail: &'a Value, query: &str) -> Vec<&'a str> {
        self.results(detail, query)
            .groups
            .into_iter()
            .map(|g| g.id)
            .collect()
    }
}

impl<'a> Results<'a> {
    pub(super) fn len(&self) -> usize {
        self.count
    }
    pub(super) fn is_empty(&self) -> bool {
        self.count == 0
    }
    pub(super) fn target(&self, index: usize) -> Option<(&'a str, usize)> {
        let group = self
            .groups
            .get(self.groups.partition_point(|g| g.matches.end <= index))?;
        Some((group.id, index - group.matches.start))
    }

    pub(crate) fn mark<'b>(
        &'b self,
        slot: usize,
        index: usize,
        jump: bool,
        bounds: &'b Cell<Option<Rect>>,
    ) -> Mark<'b> {
        let Ok(i) = self.groups.binary_search_by_key(&slot, |g| g.slot) else {
            return Mark::default();
        };
        let group = &self.groups[i];
        if !group.plain {
            return Mark::default();
        }
        Mark {
            query: &self.query,
            chars: self.chars,
            jump,
            chosen: group
                .matches
                .contains(&index)
                .then(|| index - group.matches.start),
            bounds: Some(bounds),
            layer: None,
            skip: 0,
        }
    }
}

#[derive(Clone, Copy, Default)]
pub(crate) struct Mark<'a> {
    query: &'a str,
    chars: usize,
    chosen: Option<usize>,
    jump: bool,
    bounds: Option<&'a Cell<Option<Rect>>>,
    layer: Option<ShapeIdx>,
    // Byte length of a generated list marker. It is part of the galley
    // but not of the source text indexed by the web timeline.
    skip: usize,
}

fn color(active: bool, dark: bool) -> Color32 {
    match (active, dark) {
        (false, false) => Color32::from_rgb(255, 222, 139),
        (true, false) => Color32::from_rgb(238, 165, 43),
        (false, true) => Color32::from_rgb(140, 108, 31),
        // Keep the app's light foreground legible without recoloring glyphs.
        (true, true) => Color32::from_rgb(145, 74, 22),
    }
}

impl Mark<'_> {
    pub(crate) fn selected(self) -> bool {
        self.jump && self.chosen.is_some()
    }

    pub(crate) fn active(self) -> bool {
        !self.query.is_empty()
    }

    /// A direct bookmark still reveals its whole target. A find request
    /// needs to expand only if this occurrence isn't in the visible prefix.
    pub(crate) fn covered_by_preview(self, prefix: &str) -> bool {
        self.jump
            && self
                .chosen
                .is_some_and(|num| folded(prefix).match_indices(self.query).nth(num).is_some())
    }

    /// A precomputed bubble label owns its final position. Reserve a shape
    /// behind it, then fill it using the actual selectable prefix, if folded.
    pub(crate) fn background(mut self, ui: &Ui) -> Self {
        if self.active() {
            self.layer = Some(ui.painter().add(Shape::Noop));
        }
        self
    }

    /// Translate the single reply-wide selected index to each label's
    /// local occurrence, even if earlier paragraphs are off screen.
    pub(crate) fn take_paragraph(&mut self, body: &str, skip: usize) -> Self {
        let local = Self { skip, ..*self };
        if let Some(chosen) = self.chosen {
            let count = folded(&body[skip..]).matches(self.query).count();
            self.chosen = chosen.checked_sub(count);
        }
        local
    }

    pub(crate) fn paint(self, ui: &Ui, pos: Pos2, galley: &Galley) {
        if !self.active() || galley.elided {
            return;
        }
        let Some((marker, body)) = galley.text().split_at_checked(self.skip) else {
            return;
        };
        let text = folded(body);
        // match_indices returns disjoint byte ranges. Lowercasing İ can
        // change UTF-8 length, but folded preserves scalar positions.
        let mut byte = 0;
        let mut scalar = marker.chars().count();
        let mut hits = text
            .match_indices(self.query)
            .map(|(start, found)| {
                scalar += text[byte..start].chars().count();
                let range = scalar..scalar + self.chars;
                scalar = range.end;
                byte = start + found.len();
                range
            })
            .enumerate()
            .peekable();
        let mut first = 0;
        let mut marks = Vec::new();
        for row in &galley.rows {
            if hits.peek().is_none() {
                break;
            }
            let last = first + row.char_count_excluding_newline();
            while let Some((num, span)) = hits.peek() {
                if span.start >= last {
                    break;
                }
                if span.end > first {
                    let x0 = row.x_offset(span.start.saturating_sub(first));
                    let x1 = row.x_offset(span.end.min(last) - first);
                    let origin = pos + row.pos.to_vec2();
                    let rect = Rect::from_min_max(
                        origin + egui::vec2(x0, 0.),
                        origin + egui::vec2(x1, row.size.y),
                    );
                    if rect.is_positive() {
                        let selected = self.chosen == Some(*num);
                        if selected
                            && let Some(bounds) = self.bounds
                            && bounds.get().is_none()
                        {
                            bounds.set(Some(rect));
                        }
                        if ui.is_rect_visible(rect) {
                            marks.push(Shape::rect_filled(
                                rect,
                                1.,
                                color(selected, ui.visuals().dark_mode),
                            ));
                        }
                    }
                }
                if span.end > last {
                    break;
                }
                hits.next();
            }
            first += row.char_count_including_newline();
        }
        if let Some(layer) = self.layer {
            ui.painter().set(layer, Shape::Vec(marks));
        } else {
            ui.painter().extend(marks);
        }
    }
}
