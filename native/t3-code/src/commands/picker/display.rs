//! A docked desktop model picker. The middle column and its controls stay
//! mounted during a global search. Only the 44-point account rail recedes.
use super::*;
use egui::{
    Align2, Color32, FontId, Pos2, Rect, Response, Sense, Stroke, StrokeKind, WidgetInfo,
    WidgetType, pos2, vec2,
};

mod configured;

const WIDTH: f32 = 554.;
const HEIGHT: f32 = 393.;
const RAIL: f32 = 44.;
const DETAIL: f32 = 192.;
const FOOTER: f32 = 45.;
const EDGE: f32 = 8.;

// The active model is not necessarily the hovered or filtered result. Display
// only the current selection; the composer owns effort and permission changes.
#[derive(Default, Clone, Copy)]
pub(super) struct Status {
    pub(super) mode: Option<&'static str>,
    pub(super) effort: Option<&'static str>,
    levels: Option<configured::Levels>,
}

impl Status {
    #[cfg(test)]
    pub(super) fn shows_custom_levels(&self) -> bool {
        self.levels.is_some()
    }

    pub(super) fn for_current(
        config: &Value,
        active: (&str, &str),
        runtime: &str,
        options: &Value,
        thread: &Value,
        blocked: bool,
        observed: Option<&Value>,
    ) -> Self {
        let mut status = Self::read(config, active.0, runtime, options, blocked);
        // The editable map can be empty while the wire selection is still
        // populated (including the array form). Never infer from it alone.
        let saved = &thread["modelSelection"];
        let saved_empty = match saved.get("options") {
            None => true,
            Some(Value::Object(map)) => map.is_empty(),
            Some(Value::Array(list)) => list.is_empty(),
            _ => false,
        };
        if status.effort.is_none()
            || !(saved_empty || saved["options"].is_array())
            || !options.as_object().is_some_and(|map| map.is_empty())
            || thread["providerInstanceId"] != active.0
            || saved["instanceId"] != active.0
            || saved["model"] != active.1
            || saved.get("provider").is_some_and(|id| id != active.0)
        {
            return status;
        }
        // Only the exact catalog row can describe the active model, not
        // another account, a search highlight, or a missing capabilities key.
        if let Some(entry) = filters::provider(config, active.0)
            && entry
                .get("environmentId")
                .is_none_or(|id| id == &config["environment"]["environmentId"])
        {
            let mut matching = rows(entry, "models")
                .iter()
                .filter(|m| m["slug"] == active.1);
            if let Some(model) = matching.next()
                && matching.next().is_none()
                && model.get("capabilities") == Some(&Value::Null)
            {
                if saved_empty && model["isCustom"] == true {
                    status.effort = Some(tr("Support unverified", "지원 여부 미확인"));
                    if status.mode.is_some()
                        && thread["runtimeMode"] == runtime
                        && let Some(shell) = observed
                        && let Some(levels) =
                            configured::Levels::read(config, thread, shell, entry, model)
                    {
                        status.levels = Some(levels);
                    }
                } else if saved_empty {
                    status.effort = Some(tr("No effort levels", "추론 수준 없음"));
                } else if status.mode.is_some()
                    && thread.get("runtimeMode").is_none_or(|mode| mode == runtime)
                    && let Some(shell) = observed
                    && let Some(label) = saved_effort(config, thread, shell, entry, model)
                {
                    status.effort = Some(label);
                }
            }
        }
        status
    }

    pub(super) fn read(
        config: &Value,
        provider: &str,
        runtime: &str,
        options: &Value,
        blocked: bool,
    ) -> Self {
        let Some(entry) = filters::provider(config, provider) else {
            return Self::default();
        };
        let supported = rows(entry, "supportedRuntimeModes")
            .iter()
            .any(|m| m == runtime);
        let mode = if !supported || blocked || Policy::from_config(config).mode_denied(runtime) {
            None
        } else {
            crate::chat::known_mode_label(runtime)
        };
        // Mirror the keys actually handled by chat/models.rs. An unknown
        // driver, value, or type is not a model capability or a default.
        let driver = s(entry, "driver");
        let effort = match driver {
            "pi" | "claudeAgent" | "muse" | "kiro" | "fx" | "codex" | "antigravity"
                if options.is_object() =>
            {
                match options.get("reasoningEffort") {
                    None => Some(tr("Not set", "미설정")),
                    Some(value) => match value.as_str() {
                        Some("low") => Some(tr("Low", "낮음")),
                        Some("medium") => Some(tr("Medium", "보통")),
                        Some("high") => Some(tr("High", "높음")),
                        Some("xhigh") => Some(tr("Extra high", "더 높음")),
                        Some("minimal") if driver == "pi" => Some(tr("Minimal", "최소")),
                        Some("max") if driver == "claudeAgent" => Some(tr("Max", "최대")),
                        Some("off") if driver == "pi" => Some(tr("Off", "끔")),
                        _ => None,
                    },
                }
            }
            _ => None,
        };
        Self {
            mode,
            effort,
            ..Self::default()
        }
    }
}

fn matches_current(
    config: &Value,
    thread: &Value,
    shell: &Value,
    provider: &Value,
    model: &Value,
) -> bool {
    let env = s(&config["environment"], "environmentId");
    let saved = &thread["modelSelection"];
    !(env.trim().is_empty()
        || s(thread, "id").trim().is_empty()
        || s(thread, "projectId").trim().is_empty()
        || [
            "id",
            "projectId",
            "providerInstanceId",
            "modelSelection",
            "updatedAt",
            "runtimeMode",
        ]
        .iter()
        .any(|k| shell[*k] != thread[*k])
        || [thread, shell, saved, model]
            .iter()
            .any(|v| v.get("environmentId").is_some_and(|id| id != env))
        || !eligible(config, provider, s(thread, "projectId")))
}

// A legacy option array is not the editable map. Only describe the value
// recorded on this thread; never turn it into a supported or applied option.
fn saved_effort(
    config: &Value,
    thread: &Value,
    shell: &Value,
    provider: &Value,
    model: &Value,
) -> Option<&'static str> {
    if !matches_current(config, thread, shell, provider, model) {
        return None;
    }
    let saved = &thread["modelSelection"];
    let mut ids = HashSet::new();
    let mut effort = None;
    for row in saved["options"].as_array()? {
        let id = row["id"].as_str()?;
        if id.is_empty() || id.trim() != id || !ids.insert(id) {
            return None;
        }
        match id {
            "reasoningEffort" => effort = Some(row["value"].as_str()?),
            "effort" | "reasoning" | "variant" | "reasoning_effort" | "thinking_level"
            | "thought_level" | "thinking" => return None,
            _ if row["value"].is_boolean()
                || row["value"].as_str().is_some_and(|v| !v.trim().is_empty()) => {}
            _ => return None,
        }
    }
    let driver = s(provider, "driver");
    Some(match effort? {
        "low" => tr("Saved: Low", "저장값: 낮음"),
        "medium" => tr("Saved: Medium", "저장값: 보통"),
        "high" => tr("Saved: High", "저장값: 높음"),
        "xhigh" => tr("Saved: Extra high", "저장값: 더 높음"),
        "minimal" if driver == "pi" => tr("Saved: Minimal", "저장값: 최소"),
        "max" if driver == "claudeAgent" => tr("Saved: Max", "저장값: 최대"),
        "off" if driver == "pi" => tr("Saved: Off", "저장값: 끔"),
        _ => return None,
    })
}

pub(super) fn bounds(view: Rect, anchor: Option<Rect>) -> Rect {
    let room = view.shrink(EDGE);
    let size = room.size().min(vec2(WIDTH, HEIGHT)).max(vec2(2., 2.));
    let origin = if let Some(button) = anchor {
        // ComposerControlsBar uses end alignment. Shift inside the viewport
        // rather than letting a short screen clip the footer or the list.
        let top = if button.center().y > view.center().y {
            button.top() - 4. - size.y
        } else {
            button.bottom() + 4.
        };
        pos2(button.right() - size.x, top)
    } else {
        view.center() - size * 0.5
    };
    Rect::from_min_size(origin.min(room.max - size).max(room.min), size)
}

pub(super) fn popup(id: Id, rect: Rect, pointer: bool, dark: bool) -> egui::Modal {
    let area = egui::Area::new(id)
        .kind(egui::UiKind::Modal)
        .order(egui::Order::Foreground)
        .sense(Sense::hover())
        .default_size(rect.size())
        .fixed_pos(rect.min);
    let frame = egui::Frame::new()
        .corner_radius(8)
        .fill(if dark {
            surface()
        } else {
            Color32::from_gray(253)
        })
        .stroke(Stroke::new(
            1_f32,
            if dark {
                border()
            } else {
                Color32::from_rgb(231, 231, 232)
            },
        ))
        .shadow(egui::epaint::Shadow {
            offset: [0, 12],
            blur: 28,
            spread: 0,
            color: Color32::from_black_alpha(if dark { 100 } else { 64 }),
        });
    let modal = egui::Modal::new(id).area(area).frame(frame);
    if pointer {
        modal.backdrop_color(Color32::TRANSPARENT)
    } else {
        modal
    }
}

fn pane(parent: &mut Ui, id: impl std::hash::Hash, rect: Rect) -> Ui {
    let mut child = parent.new_child(egui::UiBuilder::new().id_salt(id).max_rect(rect));
    child.set_clip_rect(rect.intersect(parent.clip_rect()));
    child
}

fn line(ui: &Ui, a: Pos2, b: Pos2) {
    let color = if ui.visuals().dark_mode {
        border()
    } else {
        Color32::from_rgb(235, 235, 237)
    };
    ui.painter().line_segment([a, b], Stroke::new(1_f32, color));
}

// Keep layout and hit boxes unchanged. The named Latin face
// inherits the app's proportional fallbacks, including its Korean fonts.
// Never elide a previously complete title just to change its typeface.
fn popup_font(ui: &Ui, value: &str, size: f32, width: f32) -> Option<FontId> {
    let style = ui.style();
    if style.override_font_id.is_some()
        || style.override_text_style.is_some()
        || egui::FontSelection::Default.resolve(style) != FontId::proportional(14.)
        || width <= 0.
    {
        return None;
    }
    let font = crate::theme::heading::font(ui.painter(), size, false);
    if !matches!(font.family, egui::FontFamily::Name(_))
        || !ui.fonts(|fonts| {
            let families = &fonts.definitions().families;
            families
                .get(&font.family)
                .zip(families.get(&egui::FontFamily::Proportional))
                .is_some_and(|(named, plain)| named.get(1..) == Some(plain.as_slice()))
        })
    {
        return None;
    }
    let mut job = egui::text::LayoutJob::simple_singleline(value.into(), font.clone(), muted());
    job.wrap.max_width = width;
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let galley = ui.painter().layout_job(job);
    (!galley.elided && galley.size().x <= width).then_some(font)
}

fn label(ui: &Ui, rect: Rect, value: &str, font: FontId, color: Color32) -> (f32, bool) {
    let mut job = egui::text::LayoutJob::simple_singleline(value.into(), font, color);
    job.wrap.max_width = rect.width().max(1.);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let p = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    let text = p.layout_job(job);
    let end = rect.left() + text.size().x;
    let elided = text.elided;
    p.galley(
        pos2(rect.left(), rect.center().y - text.size().y * 0.5),
        text,
        color,
    );
    (end, elided)
}

fn note(ui: &mut Ui, rect: Rect, value: &str, size: f32, right: bool) {
    if !rect.is_positive() {
        return;
    }
    let mut area = pane(
        ui,
        ("summary", rect.min.x.to_bits(), rect.min.y.to_bits()),
        rect,
    );
    let layout = if right {
        egui::Layout::right_to_left(egui::Align::Center)
    } else {
        egui::Layout::left_to_right(egui::Align::Center)
    };
    area.with_layout(layout, |ui| {
        let mut text = RichText::new(value).size(size).color(muted());
        if let Some(font) = popup_font(ui, value, size, rect.width()) {
            text = text.font(font);
        }
        ui.add(egui::Label::new(text).truncate().selectable(false))
            .on_hover_text(value);
    });
}

fn summary(ui: &mut Ui, body: &mut Rect, model: Option<&str>, status: Status) {
    let unavailable = tr("Unavailable", "사용 불가");
    let wide = ui.ctx().content_rect().width() >= 640.;
    let (heading, effort, access) = (
        tr("Effort", "추론 수준"),
        status.effort.unwrap_or(unavailable),
        status.mode.unwrap_or(unavailable),
    );
    let mut footer = *body;
    footer.set_top((body.bottom() - FOOTER).max(body.top() + 90.));
    if footer.is_positive() {
        body.set_bottom(footer.top());
        line(ui, footer.left_top(), footer.right_top());
        let inner = footer.shrink2(vec2(15., 0.));
        if wide {
            note(ui, inner, access, 12., true);
        } else {
            let (left, right) = inner.split_left_right_at_fraction(0.5);
            note(ui, left, &format!("{heading}: {effort}"), 12., false);
            note(ui, right, access, 12., true);
        }
    }
    if !wide {
        return;
    }
    let mut side = *body;
    side.set_left(body.right() - DETAIL);
    body.set_right(side.left());
    line(ui, side.left_top(), side.left_bottom());
    let mut top = side.shrink2(vec2(12., 0.));
    top.set_bottom(top.top() + 42.);
    line(ui, top.left_bottom(), top.right_bottom());
    let split = top.left() + if crate::locale::is_ko() { 68. } else { 49. };
    let mut start = top;
    start.set_right(split);
    note(ui, start, heading, 14., false);
    top.set_left(split);
    if let Some(title) = model {
        note(ui, top, title, 12., true);
    }
    note(
        ui,
        Rect::from_min_size(side.min + vec2(16., 53.), vec2(DETAIL - 32., 32.)),
        effort,
        14.,
        false,
    );
    if let Some(levels) = status.levels {
        levels.draw(ui, side);
    }
}

fn focus(ui: &Ui, rect: Rect) {
    ui.painter()
        .rect_stroke(rect, 5, Stroke::new(1.3_f32, accent()), StrokeKind::Inside);
}

fn star(ui: &Ui, center: Pos2, radius: f32, color: Color32, filled: bool) {
    let mut points = Vec::with_capacity(11);
    let mut fill = egui::Mesh::default();
    fill.colored_vertex(center, color);
    for n in 0..=10 {
        let r = if n % 2 == 0 { radius } else { radius * 0.48 };
        let angle = n as f32 * std::f32::consts::TAU / 10.;
        let point = center + vec2(angle.sin(), -angle.cos()) * r;
        points.push(point);
        fill.colored_vertex(point, color);
        if n != 0 {
            fill.add_triangle(0, n, n + 1);
        }
    }
    if filled {
        ui.painter().add(egui::Shape::mesh(fill));
    }
    ui.painter()
        .add(egui::Shape::line(points, Stroke::new(1.0_f32, color)));
}

// These two drivers otherwise share a C. Only the exact eligible catalogue
// row can supply their mark. Account names, instance ids and slugs cannot.
pub(super) fn driver_mark(config: &Value, provider: &Value) -> Option<ProviderMark> {
    let env = s(&config["environment"], "environmentId");
    if env.trim().is_empty() || provider.get("environmentId").is_some_and(|id| id != env) {
        return None;
    }
    ProviderMark::for_driver(s(provider, "driver"))
}

fn badge(
    ui: &Ui,
    center: Pos2,
    name: &str,
    mark: Option<ProviderMark>,
    radius: f32,
    color: Color32,
) {
    if let Some(mark) = mark {
        mark.paint(
            ui.painter(),
            center,
            if radius > 7. { 20 } else { 16 },
            color,
        );
        return;
    }
    ui.painter().rect_stroke(
        Rect::from_center_size(center, vec2(radius * 2., radius * 2.)),
        4,
        Stroke::new(1_f32, color),
        StrokeKind::Inside,
    );
    let letter = name
        .chars()
        .find(|c| c.is_alphanumeric())
        .unwrap_or('?')
        .to_uppercase()
        .next()
        .unwrap_or('?');
    ui.painter().text(
        center,
        Align2::CENTER_CENTER,
        letter,
        FontId::proportional(radius * 1.36),
        color,
    );
}

pub(super) fn trigger(
    ui: &mut Ui,
    full: &str,
    text: &str,
    provider: Option<(&str, Option<ProviderMark>)>,
    open: bool,
) -> Response {
    let width = ui
        .painter()
        .layout_no_wrap(text.to_string(), FontId::proportional(14.), ink())
        .size()
        .x;
    if ui.layout().main_dir == egui::Direction::RightToLeft && ui.available_width() >= 96. {
        ui.add_space(7.);
    }
    let w = (width.ceil() + 40.)
        .clamp(89., 184.)
        .min(ui.available_width().max(1.));
    let (id, mut rect) = ui.allocate_space(vec2(w, 30.));
    rect.set_height(28.);
    let r = ui.interact(rect, id, Sense::click());
    r.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), full));
    if open || r.hovered() {
        ui.painter().rect_filled(rect, 8, hover_fill());
    }
    if r.has_focus() {
        focus(ui, rect);
    }
    let mut bounds = rect.shrink2(vec2(9., 0.));
    if let Some((name, mark)) = provider
        && rect.width() > 68.
    {
        badge(
            ui,
            rect.left_center() + vec2(17., 0.),
            name,
            mark,
            7.,
            muted(),
        );
        bounds.min.x += 22.;
    }
    // Keep the existing hit box, anchor and fallback for long or
    // qualified names. Only paint a complete title in the medium face.
    let font = crate::theme::heading::font(ui.painter(), 14., true);
    let suitable = !open
        && ui.is_enabled()
        && !text.is_empty()
        && width <= bounds.width()
        && matches!(font.family, egui::FontFamily::Name(_));
    let title = suitable.then(|| {
        let mut job = egui::text::LayoutJob::simple_singleline(text.into(), font, text_color());
        let format = &mut job.sections[0].format;
        format.line_height = Some(20.);
        format.extra_letter_spacing = 0.14; // 0.01 em to compensate native advance rounding.
        ui.painter().layout_job(job)
    });
    if let Some(t) = title.filter(|t| t.size().x <= bounds.width()) {
        let at = Align2::LEFT_CENTER.anchor_size(bounds.left_center(), t.size());
        ui.painter()
            .with_clip_rect(bounds.intersect(ui.clip_rect()))
            .galley(at.min + vec2(0., 1.), t, text_color());
    } else {
        label(ui, bounds, text, FontId::proportional(14.), text_color());
    }
    r.on_hover_text(full).on_disabled_hover_text(tr(
        "Checking the model catalog.",
        "모델 목록을 확인하고 있습니다.",
    ))
}

pub(super) fn tab(
    ui: &mut Ui,
    scope: &Scope,
    selected: bool,
    name: &str,
    mark: Option<ProviderMark>,
) -> Response {
    let (r, response) = ui.allocate_exact_size(vec2(36., 36.), Sense::click());
    if response.hovered() {
        ui.painter().rect_filled(r, 6, hover_fill());
    }
    if response.has_focus() {
        focus(ui, r);
    }
    if selected {
        ui.painter().rect_filled(
            Rect::from_center_size(r.right_center() - vec2(1.5, 0.), vec2(3., 20.)),
            2,
            accent_color(),
        );
    }
    let color = if selected || response.hovered() {
        ink()
    } else {
        text_color()
    };
    match scope {
        Scope::Favorites => star(ui, r.center(), 9., ink(), true),
        Scope::Instance(_, _) => badge(ui, r.center(), name, mark, 9., color),
        Scope::All => {
            for x in [-4., 4.] {
                for y in [-4., 4.] {
                    ui.painter().rect_stroke(
                        Rect::from_center_size(r.center() + vec2(x, y), vec2(6., 6.)),
                        1,
                        Stroke::new(1.2_f32, color),
                        StrokeKind::Inside,
                    );
                }
            }
        }
    }
    response.on_hover_text(name)
}

// The desktop star owns the last 36 points, even when it is not painted.
// Draw this optional keycap in existing free space only. No new responses,
// hit targets, labels for disabled actions, or extra model-name truncation.
fn jump_hint(ui: &Ui, pick: Rect, occupied: f32, text: &str) {
    if !ui.is_enabled()
        || pick.width() < 200.
        || text.is_empty()
        || text.len() > 32
        || text.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return;
    }
    let font = crate::theme::heading::font(ui.painter(), 12., true);
    if !ui.fonts_mut(|f| f.has_glyphs(&font, text)) {
        return;
    }
    let galley = ui.painter().layout_no_wrap(text.to_owned(), font, muted());
    let width = (galley.size().x + 8.).max(20.);
    let key = Rect::from_center_size(
        pick.right_center() - vec2(5. + width / 2., 0.),
        vec2(width, 20.),
    );
    if key.left() < occupied + 6.
        || galley.size().y > key.height()
        || !ui.clip_rect().contains_rect(key)
    {
        return;
    }
    ui.painter().rect_filled(key, 4, ink().gamma_multiply(0.07));
    ui.painter()
        .galley(key.center() - galley.size() * 0.5, galley, muted());
}

pub(super) struct Star {
    pub(super) saved: bool,
    pub(super) editable: bool,
    pub(super) hover_only: bool,
}

pub(super) fn model(
    ui: &mut Ui,
    item: &Item<'_>,
    active: bool,
    highlight: bool,
    qualified: bool,
    Star {
        saved: favorite,
        editable,
        hover_only,
    }: Star,
    jump_label: Option<&str>,
) -> (Response, Response) {
    let (id, r) = ui.allocate_space(vec2(ui.available_width(), 32.));
    // Permanently reserve the right edge; a read-only star is not a model
    // click, and clipping or hovering must never move the target.
    let mut pick = r;
    pick.max.x = (r.right() - 36.).max(r.left());
    let mut action = r;
    action.min.x = pick.right() + 1.;
    let response = ui.interact(pick, id, Sense::click());
    let button = ui.interact(
        action,
        id.with(("star", favorite, editable)),
        if editable {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let label_star = if !editable {
        tr("Favorites are read-only", "즐겨찾기는 읽기 전용입니다")
    } else if favorite {
        tr("Remove from favorites", "즐겨찾기에서 삭제")
    } else {
        tr("Add to favorites", "즐겨찾기에 추가")
    };
    let title = item.title();
    button.widget_info(|| {
        WidgetInfo::labeled(
            WidgetType::Button,
            editable,
            format!("{label_star}: {title} · {}", item.key.slug),
        )
    });
    let mut description = format!("{title} · {}", item.key.slug);
    if favorite {
        description.push_str(tr(" · Favorite", " · 즐겨찾기"));
    }
    response.widget_info(|| {
        WidgetInfo::selected(
            WidgetType::SelectableLabel,
            ui.is_enabled(),
            active,
            &description,
        )
    });
    if ui.is_rect_visible(r) {
        let color = if ui.visuals().dark_mode {
            Color32::from_rgb(58, 59, 65)
        } else {
            Color32::from_gray(232)
        };
        let hover = response.hovered() || button.hovered();
        if highlight || hover {
            ui.painter()
                .rect_filled(r, 4, if highlight { color } else { hover_fill() });
        }
        if response.has_focus() {
            focus(ui, pick);
        } else if button.has_focus() {
            focus(ui, action.shrink(2.));
        }
        badge(
            ui,
            r.left_center() + vec2(16., 0.),
            &item.provider,
            item.mark,
            7.,
            muted(),
        );
        let mut caption = r;
        caption.min.x += 32.;
        caption.max.x = pick.right() - if active { 24. } else { 2. };
        let value = if qualified { &title } else { &item.name };
        let font = popup_font(ui, value, 14., caption.width())
            .unwrap_or_else(|| FontId::proportional(14.));
        let (end, elided) = label(ui, caption, value, font, ink());
        if active {
            let p = pos2(end + 15., r.center().y);
            ui.painter().add(egui::Shape::line(
                vec![p + vec2(-4., 0.), p + vec2(-1., 3.), p + vec2(5., -3.)],
                Stroke::new(1.2_f32, muted()),
            ));
        }
        if !elided && let Some(key) = jump_label {
            jump_hint(ui, pick, end + if active { 20. } else { 0. }, key);
        }
        if (favorite && !hover_only) || highlight || hover || button.has_focus() {
            let color = if favorite {
                Color32::from_rgb(195, 137, 32)
            } else {
                muted()
            };
            star(ui, r.right_center() - vec2(20., 0.), 5., color, favorite);
        }
    }
    (
        response.on_hover_text(description),
        button.on_hover_text(label_star),
    )
}

impl Search {
    pub(super) fn layout(
        &mut self,
        ui: &mut Ui,
        popup: Id,
        entries: &[Item<'_>],
        composing: bool,
        model: Option<&str>,
        status: Status,
    ) -> (Ui, Response) {
        let mut body = ui.available_rect_before_wrap();
        summary(ui, &mut body, model, status);
        #[cfg(test)]
        self.tabs.clear();
        let field_id = popup.with("query");
        if self.query.trim().is_empty() {
            let mut rail = body;
            rail.set_width(RAIL);
            body.set_left(rail.right() + 1.);
            line(ui, rail.right_top(), rail.right_bottom());
            let mut left = pane(ui, "accounts", rail.shrink(4.));
            self.rail(&mut left, entries, composing, field_id);
        }
        let mut header = body.shrink2(vec2(12., 0.));
        header.set_height(42.);
        let c = header.left_center() + vec2(7., 1.);
        let pen = Stroke::new(1.15_f32, muted());
        ui.painter().circle_stroke(c, 5., pen);
        ui.painter()
            .line_segment([c + vec2(3.5, 3.5), c + vec2(6.5, 6.5)], pen);
        let mut field_rect = header;
        field_rect.min.x += 20.;
        let hint = tr("Search models...", "모델 검색...");
        let mut placeholder = RichText::new(hint).color(muted());
        if let Some(font) = popup_font(ui, hint, 14., field_rect.width()) {
            placeholder = placeholder.font(font);
        }
        let field = pane(ui, "input", field_rect)
            .add_sized(
                field_rect.size(),
                egui::TextEdit::singleline(&mut self.query)
                    .id(field_id)
                    .font(FontId::proportional(14.))
                    .frame(false)
                    .vertical_align(egui::Align::Center)
                    .margin(egui::Margin::ZERO)
                    .return_key(None)
                    .desired_width(f32::INFINITY)
                    .hint_text(placeholder),
            )
            .on_hover_text(tr(
                "Search all providers and models",
                "전체 제공자 및 모델 검색",
            ));
        if !self.focused {
            field.request_focus();
            self.focused = true;
        }
        ui.painter().line_segment(
            [header.left_bottom(), header.right_bottom()],
            Stroke::new(
                1_f32,
                if field.has_focus() {
                    accent()
                } else {
                    border()
                },
            ),
        );
        body.set_top(header.bottom() + 11.);
        body.max.y -= 6.;
        let mut list = pane(ui, "models", body.shrink2(vec2(12., 0.)));
        list.spacing_mut().item_spacing.y = 2.;
        (list, field)
    }
}

#[cfg(test)]
mod typography;

#[cfg(test)]
mod jump_hint_tests;
