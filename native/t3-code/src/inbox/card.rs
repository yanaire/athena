//! Default 16 px sidebar layout: 8 pt inset, 20 pt project line, 4+20 pt
//! title, optional 2+16 pt metadata. Compact mode keeps the old single row.
use super::*;
use crate::theme::ProviderMark;
use chrome::labels::{Face, line};
use egui::{Align2, FontId, Rect, Response, Sense, Stroke, WidgetInfo, WidgetType, pos2};

#[derive(Clone, Copy)]
pub(super) enum Timing {
    Activity,
    Status,
    Working,
    Waiting,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Badge {
    Icon(ProviderMark),
    Initial(&'static str),
}

pub(super) struct Layout<'a> {
    project: &'a str,
    pub branch_source: Option<&'a App>,
    pub now: i64,
    search: bool,
    pub(super) inline_search: bool,
    environment: &'a str,
    portable: bool,
    provider: Option<Badge>,
    local: bool,
    unsent: bool,
    scope: Option<&'a str>,
}

// Call only after checking the current environment and checkout.
pub(super) fn environment(config: &Value) -> (&str, bool) {
    let env = &config["environment"];
    let id = s(env, "environmentId");
    let settings = &config["settings"];
    let label = [s(settings, "environmentName"), s(env, "label")]
        .into_iter()
        .map(str::trim)
        .find(|label| !label.is_empty() && *label != id && !label.contains(['/', '\\', '\n', '\r']))
        .unwrap_or_default();
    let portable = settings["environmentIcon"]
        .as_str()
        .unwrap_or_else(|| s(&env["platform"], "machine"))
        == "laptop";
    (label, portable)
}

impl<'a> Layout<'a> {
    pub fn new(shell: &'a Value, t: &'a Value, now: i64, search: bool) -> Self {
        let id = s(t, "projectId");
        let mut projects = rows(shell, "projects")
            .iter()
            .filter(|p| !id.is_empty() && p["id"] == id);
        let project = projects
            .next()
            .filter(|p| projects.next().is_none() && p["deletedAt"].is_null());
        let scope = project.and_then(|p| {
            let mut scope = None;
            for row in [shell, p, t] {
                if let Some(env) = row.get("environmentId") {
                    let env = env.as_str().filter(|id| !id.trim().is_empty())?;
                    if scope.is_some_and(|id| id != env) {
                        return None;
                    }
                    scope = Some(env);
                }
            }
            Some(scope)
        });
        Self {
            project: project
                .filter(|_| scope.is_some())
                .map_or(tr("Project", "프로젝트"), chrome::paint::project_name),
            now,
            branch_source: None,
            search,
            inline_search: false,
            provider: None,
            environment: "",
            portable: false,
            local: scope.is_some(),
            unsent: false,
            scope: scope.flatten(),
        }
    }

    pub fn with_unsent(mut self, unsent: bool) -> Self {
        self.unsent = unsent && self.local && !self.search;
        self
    }

    /// Native snapshots can omit the local environment id. A conflict,
    /// invalid explicit id or unknown project cannot inherit local metadata.
    pub fn with_config(mut self, config: &'a Value, t: &Value) -> Self {
        let env = &config["environment"];
        let id = s(env, "environmentId");
        if !self.local || id.trim().is_empty() || self.scope.is_some_and(|e| e != id) {
            self.local = false;
            return self;
        }
        (self.environment, self.portable) = environment(config);
        // A missing runtime selection can use the model. An explicit
        // malformed value must not borrow another account's mark.
        let runtime = &t["runtime"];
        if !runtime.is_null() && !runtime.is_object() {
            return self;
        }
        let instance = match &runtime["providerInstanceId"] {
            Value::Null => s(&t["modelSelection"], "instanceId"),
            Value::String(value) => value.as_str(),
            _ => return self,
        };
        if !instance.is_empty() && instance == instance.trim() {
            let mut providers = rows(config, "providers")
                .iter()
                .filter(|p| p["instanceId"] == instance);
            if let Some(p) = providers.next().filter(|p| {
                providers.next().is_none()
                    && p.get("environmentId").is_none_or(|e| e == id)
                    && p.get("enabled").is_none_or(|value| value == true)
            }) {
                let driver = s(p, "driver");
                self.provider = match driver {
                    "gemini" => Some(Badge::Initial("G")),
                    "opencode" => Some(Badge::Initial("O")),
                    "pi" => Some(Badge::Initial("π")),
                    _ => ProviderMark::for_driver(driver).map(Badge::Icon),
                };
            }
        }
        self
    }
}

pub(super) struct Details<'a> {
    pub project: &'a str,
    pub unsent: bool,
    project_pin: bool,
    inline_search: bool,
    pub description: String,
    pub links: String,
    top: String,
    status: bool,
    pub environment: &'a str,
    portable: bool,
    provider: Option<Badge>,
}

// Only counts are displayed. Never print a repository, tracker key, URL,
// provider identifier or a workspace path as a missing label.
fn linked_counts(t: &Value) -> String {
    let links = rows(t, "pullRequests");
    let visible =
        |v: &Value| v["source"] != "stack-dismissed" && v["number"].as_u64().is_some_and(|n| n > 0);
    // An explicit empty list means unlinked, not a missing legacy field.
    let mut pr = if t.get("pullRequests").is_none() {
        usize::from(visible(&t["linkedPullRequest"]))
    } else {
        links.iter().filter(|v| visible(v)).count()
    };
    let branch = &t["branchPullRequest"];
    if pr == 0
        && visible(branch)
        && !links.iter().any(|link| {
            link["source"] == "stack-dismissed"
                && (link["url"]
                    .as_str()
                    .is_some_and(|url| url.eq_ignore_ascii_case(s(branch, "url")))
                    || (link["number"] == branch["number"]
                        && link["repository"] == branch["repository"]
                        && link["host"] == branch["host"]))
        })
    {
        pr = 1;
    }
    let issues = rows(t, "issues")
        .iter()
        .filter(|v| !s(v, "displayKey").is_empty())
        .count();
    let mut counts = Vec::new();
    if pr > 0 {
        counts.push(if is_ko() {
            format!("PR {pr}개")
        } else if pr == 1 {
            "1 PR".to_owned()
        } else {
            format!("{pr} PRs")
        });
    }
    if issues > 0 {
        counts.push(if is_ko() {
            format!("이슈 {issues}개")
        } else if issues == 1 {
            "1 issue".to_owned()
        } else {
            format!("{issues} issues")
        });
    }
    counts.join("  ")
}

impl<'a> Details<'a> {
    pub fn new(t: &Value, layout: Layout<'a>, caption: &str, mode: Timing) -> Self {
        let (relative, activity) =
            activity::last(t, layout.now, !layout.search && awareness::settled(t));
        let status = !layout.search && !matches!(mode, Timing::Activity);
        let elapsed = match mode {
            Timing::Waiting | Timing::Working => {
                activity::elapsed(t, layout.now, matches!(mode, Timing::Waiting))
            }
            _ => None,
        };
        let notice = match elapsed {
            Some(time) => format!("{caption} {time}"),
            None => caption.to_owned(),
        };
        let description = [notice.as_str(), activity.as_str()]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        Self {
            project: layout.project,
            inline_search: layout.inline_search
                && layout.search
                && layout.local
                && caption.is_empty()
                && matches!(s(t, "status"), "idle" | "completed")
                && t.get("archivedAt").is_some_and(Value::is_null)
                && t.get("activeRunId").is_some_and(Value::is_null)
                && t["pendingRuntimeRequest"].is_null()
                && ["pendingGuestMessageCount", "runningSubagentCount"]
                    .iter()
                    .all(|k| t[*k].is_null() || t[*k] == 0)
                && t["handoff"].is_null()
                && t["guestShare"].is_null()
                && !awareness::unread(t)
                && t.get("tags")
                    .is_none_or(|v| v.is_null() || v.as_array().is_some_and(Vec::is_empty)),
            unsent: layout.unsent && t["archivedAt"].is_null(),
            project_pin: layout.local
                && !layout.search
                && t["archivedAt"].is_null()
                && !s(t, "pinnedAt").trim().is_empty()
                && !awareness::settled(t),
            description,
            top: if status { notice } else { relative },
            status,
            links: linked_counts(t),
            environment: layout.environment,
            portable: layout.portable,
            provider: layout.provider,
        }
    }
}

// One painted indicator, not a second target or an unpin action.
fn pin(p: &egui::Painter, center: egui::Pos2) {
    let p = p.with_clip_rect(Rect::from_center_size(center, vec2(12., 12.)));
    if !p.clip_rect().is_positive() {
        return;
    }
    let at = |x, y| center + vec2(x, y);
    let pen = Stroke::new(1.15_f32, muted().gamma_multiply(0.65));
    p.add(egui::Shape::closed_line(
        vec![
            at(-3., -4.5),
            at(3., -4.5),
            at(2., -1.),
            at(4., 1.5),
            at(-4., 1.5),
            at(-2., -1.),
        ],
        pen,
    ));
    p.line_segment([at(0., 1.5), at(0., 5.)], pen);
}

// Passive overlay in the existing 20pt time/status slot. An ellipsized
// shortcut can advertise the wrong key; keep the ordinary text instead.
fn keycap(p: &egui::Painter, slot: Rect, key: egui::KeyboardShortcut) -> Option<f32> {
    let font = crate::theme::heading::font(p, 12., true);
    let mac = cfg!(target_os = "macos");
    let supported = |s: &str| p.ctx().fonts_mut(|f| f.has_glyphs(&font, s));
    // egui's global fallback checks all Mac symbols. A font may support
    // the actual Cmd+digit chord without supporting Option or Control.
    let symbols = mac.then(|| key.format(&egui::ModifierNames::SYMBOLS, true));
    let label = if let Some(symbols) = symbols.filter(|s| supported(s)) {
        symbols
    } else {
        let fallback = key.format(&egui::ModifierNames::NAMES, mac);
        if !supported(&fallback) {
            return None;
        }
        fallback
    };
    let galley = p.layout_no_wrap(label, font, muted());
    let width = (galley.size().x + 8.).max(20.);
    if width > slot.width() || galley.size().y > slot.height() {
        return None;
    }
    let rect = Rect::from_min_max(pos2(slot.right() - width, slot.top()), slot.max);
    if !p.clip_rect().contains_rect(rect) {
        return None;
    }
    p.rect_filled(rect, 4, ink().gamma_multiply(0.07));
    let text = Align2::CENTER_CENTER.anchor_size(rect.center(), galley.size());
    p.with_clip_rect(rect).galley(text.min, galley, muted());
    Some(rect.left())
}

pub(super) const FULL_HEIGHT: f32 = 60.;

// Fit the entire project, title and timestamp using the same Inter/CJK
// layout as line(). Reserve both title weights so selection cannot move a hit.
fn inline_offset(ui: &Ui, card: &Details<'_>, title: &str) -> Option<f32> {
    if !card.inline_search
        || !card.links.is_empty()
        || card.top.is_empty()
        || card.project == tr("Project", "프로젝트")
        || card.project == tr("No project", "프로젝트 없음")
        || [card.project, title]
            .iter()
            .any(|s| s.len() > 256 || s.contains(char::is_control))
    {
        return None;
    }
    let p = ui.painter();
    let width =
        |face: Face, text: &str| p.layout_job(face.job(p, text, muted())).size().x.ceil() + 2.;
    let offset = width(Face::Small(false), card.project) + 10.;
    let title_width = width(Face::Title(false), title).max(width(Face::Title(true), title));
    let time_width = width(Face::Small(false), &card.top).max(32.);
    // Outer gutters, monogram, separator before the time, right inset.
    let total = 20. + 23. + offset + title_width + 6. + time_width + 1.;
    (total <= ui.available_width()).then_some(offset)
}

pub(super) fn show(
    ui: &mut Ui,
    active: bool,
    ic: Icon,
    title: &str,
    row: &ThreadDecoration<'_>,
    card: &Details<'_>,
    navigation: Option<&navigation::Frame>,
) -> Response {
    let footer = row.workers > 0
        || !card.links.is_empty()
        || !card.environment.is_empty()
        || card.provider.is_some();
    let offset = if ic == Icon::Chat && row.dot.is_none() && row.workers == 0 {
        inline_offset(ui, card, title)
    } else {
        None
    };
    let lift = if offset.is_some() { 24. } else { 0. };
    let height = (if footer { 78. } else { FULL_HEIGHT }) - lift;
    let (_, rect) = ui.allocate_space(vec2(ui.available_width(), height));
    if offset.is_none() {
        // The outer search scope adds its own spacing after this 5pt gap.
        ui.add_space((5. - ui.spacing().item_spacing.y).max(0.));
    }
    let r = ui.interact(rect, row.id, Sense::click());
    let pinned = card.project_pin && ic == Icon::Pin;
    r.widget_info(|| {
        let mut info = WidgetInfo::selected(
            WidgetType::SelectableLabel,
            r.enabled(),
            active,
            row.description,
        );
        if pinned && let Some(label) = &mut info.label {
            label.push('\n');
            label.push_str(tr("Pinned", "고정됨"));
        }
        info
    });
    let r = r.on_hover_cursor(egui::CursorIcon::PointingHand);
    if !ui.is_rect_visible(rect) {
        return r;
    }
    let p = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    if card.unsent && !active {
        let alpha = if r.hovered() { 20 } else { 10 };
        p.rect_filled(
            rect,
            6,
            Color32::from_rgba_unmultiplied(217, 148, 45, alpha),
        );
    } else if active || r.hovered() {
        p.rect_filled(rect, 6, if active { surface() } else { hover_fill() });
        if active {
            p.rect_stroke(
                rect,
                6,
                Stroke::new(1_f32, border().gamma_multiply(0.7)),
                egui::StrokeKind::Inside,
            );
        }
    }
    if r.has_focus() {
        p.rect_stroke(
            rect,
            6,
            Stroke::new(1_f32, accent()),
            egui::StrokeKind::Inside,
        );
    }
    let band = |top: f32, h: f32| {
        Rect::from_min_max(
            rect.left_top() + vec2(10., top),
            rect.right_top() + vec2(-10., top + h),
        )
    };
    let mut header = band(8., 20.);
    let at = header.left_center() + vec2(8., 0.);
    if ic == Icon::Chat {
        chrome::paint::monogram(&p, at, card.project, 16.);
    } else if !pinned {
        icon(ui, at, ic, muted());
    }
    // A 1pt inset at either edge keeps the small Inter labels inside the card gutter.
    header.min.x += 23.;
    header.max.x -= 1.;
    let slot = Rect::from_min_max(pos2(header.left() + 22., header.top()), header.max);
    let label = muted();
    let tone = if card.status { text_color() } else { label };
    let left = navigation
        .filter(|_| ui.is_enabled())
        .and_then(|frame| frame.hint(ui.ctx()))
        .and_then(|key| keycap(&p, slot, key))
        .unwrap_or_else(|| line(&p, slot, &card.top, Face::Small(false), tone, true));
    header.max.x = left - 6.;
    if let Some(color) = row.dot {
        p.circle_filled(header.right_center() - vec2(3.5, 0.), 3.5, color);
        header.max.x -= 13.;
    }
    // Reserve the status and unread dot first. If even the pin won't
    // fit beside the project mark, keep the original single pin instead.
    if pinned {
        if header.width() >= 12. {
            if p.clip_rect()
                .intersects(Rect::from_center_size(at, vec2(16., 16.)))
            {
                chrome::paint::monogram(&p, at, card.project, 16.);
            }
            let center = at + vec2(20., 0.);
            pin(&p, center);
            header.min.x = center.x + 12.; // half the mark, then the 6 pt gap
        } else {
            icon(ui, at, ic, muted());
        }
    }
    // A 12 pt, non-interactive pen. Never displace the status, pin or jump key.
    if card.unsent && !active && header.width() >= 18. {
        let at = header.left_center() + vec2(6., 0.);
        let color = if ui.visuals().dark_mode {
            Color32::from_rgb(237, 179, 81)
        } else {
            Color32::from_rgb(153, 95, 11)
        };
        let pos = |x, y| at + vec2(x, y);
        let pen = Stroke::new(1.2_f32, color);
        p.add(egui::Shape::line(
            vec![
                pos(0., -4.),
                pos(-5., -4.),
                pos(-5., 5.),
                pos(4., 5.),
                pos(4., 0.),
            ],
            pen,
        ));
        p.line_segment([pos(-1.5, 1.5), pos(4., -4.)], Stroke::new(2_f32, color));
        header.min.x += 18.;
    }
    line(&p, header, card.project, Face::Small(false), label, false);
    let title_area = if let Some(dx) = offset {
        header.min.x += dx;
        header
    } else {
        band(32., 20.)
    };
    line(
        &p,
        title_area,
        title,
        Face::Title(active),
        if active || r.hovered() || r.has_focus() {
            ink()
        } else {
            ink().gamma_multiply(0.75)
        },
        false,
    );
    if footer {
        let mut bottom = band(54. - lift, 16.);
        if !card.links.is_empty() {
            let mut area = bottom;
            if row.workers > 0 {
                area.min.x += 48.;
            }
            bottom.max.x = line(
                &p,
                area,
                &card.links,
                Face::Small(false),
                text_color(),
                true,
            ) - 8.;
        }
        if row.workers > 0 {
            worker_badge(&p, bottom, row.workers);
        } else {
            if let Some(badge) = card.provider
                && bottom.width() >= 18.
            {
                let c = bottom.right_center() - vec2(7., 0.);
                let clip = Rect::from_center_size(c, vec2(14., 14.));
                match badge {
                    Badge::Icon(icon) => {
                        icon.paint(&p.with_clip_rect(clip), c, 14, muted().gamma_multiply(0.60))
                    }
                    Badge::Initial(letter) => {
                        p.rect_stroke(
                            clip.shrink(0.75),
                            6,
                            Stroke::new(1_f32, muted().gamma_multiply(0.50)),
                            egui::StrokeKind::Inside,
                        );
                        p.with_clip_rect(clip).text(
                            c,
                            Align2::CENTER_CENTER,
                            letter,
                            FontId::monospace(9.),
                            muted().gamma_multiply(0.85),
                        );
                    }
                }
                bottom.max.x -= 20.;
            }
            if !card.environment.is_empty() && bottom.width() >= 36. {
                chrome::paint::card_machine(&p, bottom.left_center() + vec2(7., 0.), card.portable);
                bottom.min.x += 20.;
                line(
                    &p,
                    bottom,
                    card.environment,
                    Face::Small(false),
                    label,
                    false,
                );
            }
        }
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    fn details(config: &Value, shell: &Value) -> (String, String, Option<Badge>, bool) {
        let t = &shell["threads"][0];
        let layout = Layout::new(shell, t, 0, false).with_config(config, t);
        let d = Details::new(t, layout, "", Timing::Activity);
        (
            d.project.into(),
            d.environment.into(),
            d.provider,
            d.portable,
        )
    }

    #[test]
    fn local_metadata_resolves_runtime_before_model_and_never_displays_server_keys() {
        let mut config = json!({"environment":{"environmentId":"private-env","label":"Render scenarios","platform":{"machine":"laptop"}},
                              "providers":[{"instanceId":"private-1","driver":"codex"},{"instanceId":"private-2","driver":"gemini"}]});
        let mut shell = json!({"projects":[{"id":"private-p","title":"Sample Project"}],
                             "threads":[{"id":"private-t","projectId":"private-p","modelSelection":{"instanceId":"private-1"}}]});
        assert_eq!(
            details(&config, &shell),
            (
                "Sample Project".into(),
                "Render scenarios".into(),
                Some(Badge::Icon(ProviderMark::Codex)),
                true
            )
        );
        shell["threads"][0]["runtime"] = json!({"providerInstanceId":"private-2"});
        config["settings"] = json!({"environmentName":" 로컬 ","environmentIcon":"server"});
        assert_eq!(
            details(&config, &shell),
            (
                "Sample Project".into(),
                "로컬".into(),
                Some(Badge::Initial("G")),
                false
            )
        );
        config["settings"]["environmentName"] = json!(" /private/root ");
        config["environment"]["label"] = json!("private-env");
        assert_eq!(details(&config, &shell).1, "");
        config["providers"][1]["environmentId"] = json!("other");
        assert_eq!(details(&config, &shell).2, None);
        config["providers"][1]["environmentId"] = json!("private-env");
        let duplicate = config["providers"][1].clone();
        config["providers"].as_array_mut().unwrap().push(duplicate);
        assert_eq!(details(&config, &shell).2, None);
    }

    #[test]
    fn a_mark_needs_an_explicit_usable_account_and_never_a_guessed_provider() {
        let mut config = json!({"environment":{"environmentId":"a","label":"Studio"},
            "providers":[{"instanceId":"private","driver":"codex","enabled":true}]});
        let mut shell =
            json!({"projects":[{"id":"p","title":"Demo"}],"threads":[{"id":"t","projectId":"p"}]});
        assert_eq!(details(&config, &shell).2, None);
        shell["threads"][0]["modelSelection"] = json!({"instanceId":"private"});
        for invalid in [
            json!(false),
            json!({"providerInstanceId":0}),
            json!({"providerInstanceId":" "}),
            json!({"providerInstanceId":"missing"}),
        ] {
            shell["threads"][0]["runtime"] = invalid;
            assert_eq!(details(&config, &shell).2, None);
        }
        shell["threads"][0]["runtime"] = json!({"providerInstanceId":null});
        assert_eq!(
            details(&config, &shell).2,
            Some(Badge::Icon(ProviderMark::Codex))
        );
        config["providers"][0]["driver"] = json!("claudeAgent");
        assert_eq!(
            details(&config, &shell).2,
            Some(Badge::Icon(ProviderMark::Claude))
        );
        config["providers"][0]["driver"] = json!("codex");
        for enabled in [json!(false), json!("true"), Value::Null] {
            config["providers"][0]["enabled"] = enabled;
            let (_, env, mark, _) = details(&config, &shell);
            assert_eq!(env, "Studio");
            assert_eq!(mark, None);
        }
    }

    #[test]
    fn project_pin_is_only_for_live_non_search_cards_with_a_resolved_project() {
        let config = json!({"environment":{"environmentId":"here"}});
        let shell = json!({"projects":[{"id":"p","title":"Study"}]});
        let row = json!({"projectId":"p","pinnedAt":"now"});
        let pair = |t: &Value, search| {
            let layout = Layout::new(&shell, t, 0, search).with_config(&config, t);
            Details::new(t, layout, "", Timing::Activity).project_pin
        };
        assert!(pair(&row, false));
        assert!(!pair(&row, true));
        for (key, value) in [
            ("environmentId", "other"),
            ("projectId", "missing"),
            ("pinnedAt", " "),
            ("settledOverride", "settled"),
            ("archivedAt", "then"),
        ] {
            let mut t = row.clone();
            t[key] = json!(value);
            assert!(!pair(&t, false));
        }
    }

    #[test]
    fn explicit_foreign_or_unknown_sources_cannot_borrow_local_metadata() {
        let config = json!({"environment":{"environmentId":"local","label":"내 환경"},"providers":[{"instanceId":"team","driver":"codex"}]});
        let shell = json!({"projects":[{"id":"p","title":"작업"}],
                         "threads":[{"id":"t","projectId":"p","modelSelection":{"instanceId":"team"}}]});
        for replacement in [json!("next"), Value::Null, json!(""), json!(3)] {
            for at in ["", "/projects/0", "/threads/0"] {
                let mut invalid = shell.clone();
                invalid.pointer_mut(at).unwrap()["environmentId"] = replacement.clone();
                let (_, env, driver, _) = details(&config, &invalid);
                assert!(env.is_empty() && driver.is_none());
            }
        }
        for projects in [
            json!([]),
            json!([{"id":"p"},{"id":"p"}]),
            json!([{"id":"p","deletedAt":"yesterday"}]),
        ] {
            let mut invalid = shell.clone();
            invalid["projects"] = projects;
            let (_, env, driver, _) = details(&config, &invalid);
            assert!(env.is_empty() && driver.is_none());
        }
    }
}
