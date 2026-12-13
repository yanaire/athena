use super::*;

impl Menu {
    pub(super) fn draw(
        &mut self,
        field: &egui::Response,
        action: Action,
        pointer: bool,
    ) -> Option<String> {
        let ctx = &field.ctx;
        let mut chosen = None;
        let previous = std::mem::take(&mut self.visible);
        let popup = egui::Area::new(self.key.with(self.owner))
            .order(egui::Order::Foreground)
            .pivot(egui::Align2::LEFT_BOTTOM)
            .fixed_pos(field.interact_rect.left_top() + egui::vec2(3., -8.))
            .sense(egui::Sense::hover())
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.set_width((field.interact_rect.width() - 22.).max(1.));
                    let items = match &self.phase {
                        Phase::Delay(_) | Phase::Waiting(_) => {
                            ui.label(tr("Searching files…", "파일 검색 중…"));
                            return;
                        }
                        Phase::Blocked => {
                            ui.label(tr(
                                "File search unavailable · Esc to dismiss",
                                "파일 검색 불가 · Esc로 닫기",
                            ));
                            return;
                        }
                        Phase::Ready(rows) if rows.is_empty() => {
                            ui.label(tr(
                                "No files found · Esc to dismiss",
                                "검색 결과 없음 · Esc로 닫기",
                            ));
                            return;
                        }
                        Phase::Ready(rows) => rows,
                    };
                    ui.weak(tr(
                        "Files · ↑↓ to select · Esc to dismiss",
                        "파일 · ↑↓로 선택 · Esc로 닫기",
                    ));
                    if let Action::Move(next) = action {
                        let n = items.len();
                        self.selected = Some(match (self.selected, next) {
                            (None, true) => 0,
                            (None, false) => n - 1,
                            (Some(i), true) => (i + 1) % n,
                            (Some(i), false) => (i + n - 1) % n,
                        });
                    }
                    let available = (ctx.content_rect().height() / 3.).min(288.);
                    ui.spacing_mut().item_spacing.y = 0.;
                    egui::ScrollArea::vertical()
                        // The loading Area remembers its one-line height. Let
                        // results grow up to the same cap; auto-shrink still
                        // fits a shorter list to its actual content.
                        .min_scrolled_height(available)
                        .max_height(available)
                        .show(ui, |ui| {
                            for (i, entry) in items.iter().enumerate() {
                                let selected = self.selected == Some(i);
                                let title = if entry.directory {
                                    format!("{}/", entry.path)
                                } else {
                                    entry.path.clone()
                                };
                                let row = ui
                                    .push_id(&entry.path, |ui| {
                                        ui.add(
                                            egui::Button::selectable(
                                                selected,
                                                RichText::new(title).size(12.),
                                            )
                                            .wrap()
                                            .min_size(egui::vec2(ui.available_width(), 28.)),
                                        )
                                    })
                                    .inner;
                                let rect = row.interact_rect;
                                let shown = rect.is_positive()
                                    && rect.contains(row.rect.center())
                                    && ctx.layer_id_at(rect.center()) == Some(row.layer_id);
                                let seen = previous.iter().any(|(index, old)| {
                                    *index == i
                                        && (!pointer
                                            || ctx.input(|input| {
                                                input
                                                    .pointer
                                                    .interact_pos()
                                                    .is_some_and(|p| old.contains(p))
                                            }))
                                });
                                if shown {
                                    self.visible.push((i, rect));
                                }
                                let keyboard =
                                    selected && matches!(action, Action::Pick) && field.has_focus();
                                if selected
                                    && (matches!(action, Action::Move(_))
                                        || (keyboard && !(shown && seen)))
                                {
                                    row.scroll_to_me(None);
                                }
                                if shown
                                    && seen
                                    && !field.changed()
                                    && (keyboard
                                        || (pointer
                                            && row.clicked_by(egui::PointerButton::Primary)))
                                {
                                    chosen = Some(entry.path.clone());
                                }
                            }
                        });
                });
            });
        self.bounds = popup.response.rect;
        chosen
    }
}
