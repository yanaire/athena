use egui::{
    Color32, FontFamily, FontId, Pos2, Rect, Response, RichText, Sense, Stroke, Ui, Vec2, pos2,
    vec2,
};
use std::path::PathBuf;

pub(crate) mod heading;
mod provider_mark;
pub(crate) use provider_mark::ProviderMark;

pub fn setup(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    let mut candidates = Vec::<PathBuf>::new();
    if let Some(path) = std::env::var_os("T3_CJK_FONT") {
        candidates.push(path.into());
    }
    candidates.extend(
        [
            "/System/Library/Fonts/AppleSDGothicNeo.ttc",
            "C:/Windows/Fonts/malgun.ttf",
            "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/truetype/nanum/NanumGothic.ttf",
        ]
        .map(PathBuf::from),
    );
    for path in candidates {
        if let Ok(bytes) = std::fs::read(&path) {
            let mut data = egui::FontData::from_owned(bytes);
            if path.ends_with("NotoSansCJK-Regular.ttc") {
                data.index = 1;
            }
            fonts.font_data.insert("korean".to_string(), data.into());
            for family in [FontFamily::Proportional, FontFamily::Monospace] {
                fonts
                    .families
                    .entry(family)
                    .or_default()
                    .push("korean".into());
            }
            break;
        }
    }
    heading::install(&mut fonts);
    ctx.set_fonts(fonts);
}

pub fn apply(ctx: &egui::Context, dark: bool, tint: [u8; 3]) {
    DARK.set(dark);
    TINT.set(Color32::from_rgb(tint[0], tint[1], tint[2]));
    ctx.set_theme(if dark {
        egui::Theme::Dark
    } else {
        egui::Theme::Light
    });
    ctx.set_visuals(if dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    });
    ctx.style_mut(|style| {
        style.visuals.window_corner_radius = 10.into();
        style.visuals.window_stroke = Stroke::new(1_f32, border());
        style.visuals.panel_fill = canvas();
        style.visuals.window_fill = surface();
        style.visuals.override_text_color = Some(ink());
        style.visuals.faint_bg_color = side();
        style.visuals.extreme_bg_color = surface();
        style.visuals.selection.bg_fill = mix(accent(), surface(), if dark { 0.24 } else { 0.17 });
        style.visuals.selection.stroke = Stroke::new(1_f32, accent());
        style.visuals.hyperlink_color = accent();
        style.visuals.widgets.inactive.weak_bg_fill = side();
        style.visuals.widgets.hovered.weak_bg_fill = hover_fill();
        style.visuals.widgets.noninteractive.bg_stroke = Stroke::new(1_f32, border());
        style.visuals.widgets.inactive.bg_stroke = Stroke::new(1_f32, border());
        style.visuals.widgets.hovered.bg_stroke = Stroke::new(1_f32, muted());
        style.visuals.widgets.active.bg_stroke = Stroke::new(1_f32, accent());
        style.visuals.widgets.noninteractive.fg_stroke = Stroke::new(1_f32, text_color());
        style.visuals.widgets.inactive.fg_stroke = Stroke::new(1_f32, text_color());
        style
            .text_styles
            .insert(egui::TextStyle::Body, FontId::proportional(14.));
        style
            .text_styles
            .insert(egui::TextStyle::Button, FontId::proportional(13.5));
        style
            .text_styles
            .insert(egui::TextStyle::Monospace, FontId::monospace(13.));
        style.spacing.interact_size = vec2(30., 30.);
        style.spacing.text_edit_width = 238.;
        style.visuals.text_edit_bg_color = Some(side());
        style.visuals.widgets.inactive.corner_radius = 6.into();
        style.visuals.widgets.active.corner_radius = 6.into();
        style.visuals.widgets.hovered.corner_radius = 6.into();
        style.visuals.widgets.noninteractive.corner_radius = 6.into();
        style.spacing.button_padding = vec2(10., 5.);
        style.spacing.item_spacing = vec2(8., 7.);
    });
}

#[derive(Clone, Copy, PartialEq)]
pub enum Icon {
    Clock,
    Mic,
    Listen,
    Device,
    Globe,
    Settings,
    Issue,
    Pull,
    Clone,
    Plus,
    Folder,
    Chat,
    Search,
    Files,
    Branch,
    Terminal,
    Arrow,
    Stop,
    Back,
    Refresh,
    Close,
    Check,
    Paperclip,
    Pin,
    Archive,
    Send,
    More,
}

pub fn icon(ui: &Ui, center: Pos2, shape: Icon, color: Color32) {
    let p = ui.painter();
    let pen = Stroke::new(1.45_f32, color);
    let pt = |x: f32, y: f32| center + vec2(x, y);
    let line = |a, b| {
        p.line_segment([a, b], pen);
    };
    let path = |coords: &[(f32, f32)]| {
        p.add(egui::Shape::line(
            coords.iter().map(|&(x, y)| pt(x, y)).collect(),
            pen,
        ));
    };
    let circle = |x, y, r| {
        p.circle_stroke(pt(x, y), r, pen);
    };
    let rect = |x, y, w, h| {
        p.rect_stroke(
            Rect::from_min_size(pt(x, y), vec2(w, h)),
            2,
            pen,
            egui::StrokeKind::Middle,
        );
    };
    match shape {
        Icon::Device => {
            rect(-5., -7.5, 10., 15.);
            line(pt(-1.4, 5.), pt(1.4, 5.));
        }
        Icon::Globe => {
            circle(0., 0., 7.);
            line(pt(-7., 0.), pt(7., 0.));
            p.add(egui::Shape::ellipse_stroke(center, vec2(3.1, 7.), pen));
        }
        Icon::Settings => {
            for (x, y) in [(4., -5.), (-3., 0.), (1., 5.)] {
                line(pt(-7., y), pt(x - 2., y));
                line(pt(x + 2., y), pt(7., y));
                circle(x, y, 1.9);
            }
        }
        Icon::Issue => {
            circle(0., 0., 6.5);
            p.circle_filled(center, 1.65, color);
        }
        Icon::Pull => {
            circle(-5., -5., 1.7);
            circle(-5., 5., 1.7);
            circle(5., 5., 1.7);
            line(pt(-5., -3.), pt(-5., 3.));
            path(&[(5., 3.), (5., -2.), (3., -4.), (0., -4.)]);
            path(&[(2., -6.), (0., -4.), (2., -2.)]);
        }
        Icon::Clone => {
            line(pt(0., -7.), pt(0., 2.));
            path(&[(-4., -2.), (0., 2.), (4., -2.)]);
            path(&[(-7., 2.), (-7., 6.), (7., 6.), (7., 2.)]);
        }
        Icon::Plus => {
            line(pt(-6., 0.), pt(6., 0.));
            line(pt(0., -6.), pt(0., 6.));
        }
        Icon::Search => {
            circle(-1.5, -1.5, 5.);
            line(pt(2., 2.), pt(6.5, 6.5));
        }
        Icon::Chat => {
            path(&[
                (-6., -5.),
                (6., -5.),
                (6., 4.),
                (-2., 4.),
                (-6., 7.),
                (-6., -5.),
            ]);
        }
        Icon::Files => {
            rect(-4., -5., 10., 12.);
            path(&[(-7., 4.), (-7., -8.), (2., -8.)]);
        }
        Icon::Folder => {
            path(&[
                (-7., -5.),
                (-2., -5.),
                (0., -3.),
                (7., -3.),
                (7., 5.),
                (-7., 5.),
                (-7., -5.),
            ]);
        }
        Icon::Branch => {
            circle(-4., -5., 1.8);
            circle(-4., 5., 1.8);
            circle(4., -4., 1.8);
            line(pt(-4., -3.), pt(-4., 3.));
            path(&[(4., -2.), (4., 0.), (-4., 3.)]);
        }
        Icon::Terminal => {
            rect(-8., -6., 16., 12.);
            path(&[(-5., -2.5), (-2., 0.), (-5., 2.5)]);
            line(pt(0., 3.), pt(4., 3.));
        }
        Icon::Arrow => {
            line(pt(-6., 0.), pt(6., 0.));
            path(&[(2., -4.), (6., 0.), (2., 4.)]);
        }
        Icon::Send => {
            line(pt(0., 6.), pt(0., -6.));
            path(&[(-5., -1.), (0., -6.), (5., -1.)]);
        }
        Icon::Mic => {
            p.rect_stroke(
                Rect::from_center_size(pt(0., -2.5), vec2(6.2, 10.)),
                3.,
                pen,
                egui::StrokeKind::Middle,
            );
            path(&[
                (-6., -2.),
                (-6., 0.),
                (-5., 2.7),
                (-3., 4.4),
                (0., 5.),
                (3., 4.4),
                (5., 2.7),
                (6., 0.),
                (6., -2.),
            ]);
            line(pt(0., 5.), pt(0., 8.));
            line(pt(-3., 8.), pt(3., 8.));
        }
        Icon::Listen => {
            path(&[
                (-7., -2.5),
                (-4., -2.5),
                (0., -6.),
                (0., 6.),
                (-4., 2.5),
                (-7., 2.5),
                (-7., -2.5),
            ]);
            path(&[(3., -3.), (4., -1.), (4., 1.), (3., 3.)]);
            path(&[(5., -5.5), (7., -2.), (7., 2.), (5., 5.5)]);
        }
        Icon::Stop => {
            p.rect_filled(Rect::from_center_size(center, vec2(10., 10.)), 2, color);
        }
        Icon::Back => {
            path(&[(3., -5.), (-2., 0.), (3., 5.)]);
        }
        Icon::Refresh => {
            path(&[
                (5., -5.),
                (0., -6.),
                (-5., -4.),
                (-6., 1.),
                (-3., 5.),
                (1., 6.),
                (5., 4.),
                (6., 1.),
            ]);
            path(&[(5., -8.), (5., -4.), (1., -4.)]);
        }
        Icon::Check => path(&[(-6., 0.), (-1., 5.), (6., -5.)]),
        Icon::Clock => {
            circle(0., 0., 7.);
            path(&[(0., -4.), (0., 0.), (3., 2.)]);
        }
        Icon::Close => {
            line(pt(-4.5, -4.5), pt(4.5, 4.5));
            line(pt(4.5, -4.5), pt(-4.5, 4.5));
        }
        Icon::Paperclip => path(&[
            (-3., 2.),
            (3., -4.),
            (5., -2.),
            (-2., 5.),
            (-5., 5.),
            (-7., 2.),
            (-7., 0.),
            (1., -8.),
            (5., -8.),
            (8., -5.),
            (8., -2.),
            (0., 6.),
        ]),
        Icon::Archive => {
            rect(-7., -6., 14., 4.);
            rect(-6., -2., 12., 8.);
            line(pt(-2., 1.), pt(2., 1.));
        }
        Icon::Pin => {
            line(pt(0., 2.), pt(0., 7.));
            path(&[
                (-4., -6.),
                (4., -6.),
                (3., -1.),
                (6., 2.),
                (-6., 2.),
                (-3., -1.),
                (-4., -6.),
            ]);
        }
        Icon::More => {
            for x in [-5., 0., 5.] {
                p.circle_filled(pt(x, 0.), 1.2, color);
            }
        }
    }
}

pub(crate) fn button_width(ui: &Ui, label: &str) -> f32 {
    let size = ui
        .painter()
        .layout_no_wrap(label.to_owned(), FontId::proportional(13.5), ink())
        .size();
    if label.is_empty() {
        30.
    } else {
        size.x.ceil() + 44.
    }
}
pub fn button(ui: &mut Ui, ic: Icon, label: &str, selected: bool) -> Response {
    let width = button_width(ui, label);
    // Only the icon-only attachment and idle voice buttons use the
    // composer artwork. Rows, navigation glyphs and recording stay as-is.
    let kind = if !selected && label.is_empty() && matches!(ic, Icon::Paperclip | Icon::Mic) {
        Control::ComposerTool
    } else {
        Control::Normal
    };
    decorated(ui, ic, label, vec2(width, 31.), selected, kind, None)
}
pub fn row(ui: &mut Ui, ic: Icon, label: &str, selected: bool) -> Response {
    decorated(
        ui,
        ic,
        label,
        vec2(ui.available_width(), 34.),
        selected,
        Control::Normal,
        None,
    )
}
pub fn primary(ui: &mut Ui, ic: Icon, label: &str) -> Response {
    let w = if label.is_empty() {
        34.
    } else {
        ui.available_width()
    };
    decorated(ui, ic, label, vec2(w, 35.), true, Control::Primary, None)
}

enum Control {
    Normal,
    Primary,
    ComposerTool,
}

pub(crate) struct ThreadDecoration<'a> {
    pub id: egui::Id,
    pub dot: Option<Color32>,
    pub workers: u64,
    pub description: &'a str,
}

pub(crate) fn thread_row(
    ui: &mut Ui,
    ic: Icon,
    label: &str,
    selected: bool,
    thread: Option<ThreadDecoration<'_>>,
) -> Response {
    decorated(
        ui,
        ic,
        label,
        vec2(ui.available_width(), 34.),
        selected,
        Control::Normal,
        thread,
    )
}

// Paint instead of adding another widget: clicks, keyboard focus, and
// secondary clicks over the badge all belong to the enclosing thread.
pub(crate) fn worker_badge(p: &egui::Painter, area: Rect, count: u64) -> f32 {
    let color = text_color();
    let layout = |size| p.layout_no_wrap(count.to_string(), FontId::proportional(size), color);
    let mut number = layout(12.);
    // Keep the full count, even for an unusually long number at minimum width.
    let limit = (area.width() - 40.).max(12.);
    if number.size().x > limit {
        number = layout(12. * limit / number.size().x);
    }
    let x = area.right() - number.size().x;
    p.galley(
        pos2(x, area.center().y - number.size().y / 2.),
        number,
        color,
    );

    // 14 pt Bot icon, matching the web row, with 4 pt before the count.
    let center = pos2(x - 11., area.center().y);
    let pen = Stroke::new(1.2_f32, muted());
    let pt = |x: f32, y: f32| center + vec2(x, y);
    p.rect_stroke(
        Rect::from_center_size(pt(0., 1.), vec2(9.4, 7.6)),
        1.8,
        pen,
        egui::StrokeKind::Middle,
    );
    p.add(egui::Shape::line(
        vec![pt(-1.8, -5.4), pt(0., -5.4), pt(0., -2.8)],
        pen,
    ));
    for dx in [-6., -1.8, 1.8, 6.] {
        p.line_segment([pt(dx, 0.), pt(dx, 1.8)], pen);
    }
    center.x - 13.
}

// The compact symbols sit inside the same native hit targets. Account
// for the wider gap before Send with a visual inset, not a layout change.
fn composer_tool(p: &egui::Painter, center: Pos2, ic: Icon, color: Color32) {
    let pen = Stroke::new(1.25_f32, color);
    let bend = |at: Pos2, radius: f32, start: f32| {
        (0..=8).map(move |i| {
            at + Vec2::angled((start + i as f32 / 8.) * std::f32::consts::PI) * radius
        })
    };
    let mut path = Vec::with_capacity(29);
    if ic == Icon::Mic {
        let at = center - vec2(4., 1.);
        p.rect_stroke(
            Rect::from_center_size(at - vec2(0., 2.25), vec2(4., 8.5)),
            2,
            pen,
            egui::StrokeKind::Middle,
        );
        path.push(at + vec2(4.6, -1.4));
        path.extend(bend(at, 4.6, 0.));
        path.push(at + vec2(-4.6, -1.4));
        p.line_segment([at + vec2(0., 4.6), at + vec2(0., 6.5)], pen);
    } else {
        // Three nested half turns form the paperclip.
        path.push(center + vec2(6.4, -0.35));
        path.extend(bend(center + vec2(-2., 2.), 4.35, 0.25));
        path.extend(bend(center + vec2(1.9, -3.55), 2.85, 1.25));
        path.extend(bend(center + vec2(-2.1, 2.35), 1.35, 0.25));
        path.push(center + vec2(2.1, -4.));
    }
    p.add(egui::Shape::line(path, pen));
}

fn decorated(
    ui: &mut Ui,
    ic: Icon,
    label: &str,
    size: Vec2,
    selected: bool,
    kind: Control,
    thread: Option<ThreadDecoration<'_>>,
) -> Response {
    let (rect, response) = if let Some(row) = &thread {
        let (_, rect) = ui.allocate_space(size);
        (rect, ui.interact(rect, row.id, Sense::click()))
    } else {
        ui.allocate_exact_size(size, Sense::click())
    };
    let primary = matches!(kind, Control::Primary);
    let hover = response.hovered();
    let color = if primary {
        primary_label()
    } else if selected {
        accent()
    } else if hover {
        ink()
    } else {
        text_color()
    };
    let fill = if primary {
        if hover {
            accent_color().gamma_multiply(0.84)
        } else {
            accent_color()
        }
    } else if selected {
        pale()
    } else if hover {
        hover_fill()
    } else {
        Color32::TRANSPARENT
    };
    let p = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    p.rect_filled(rect, 7, fill);
    if thread.is_some() && response.has_focus() {
        p.rect_stroke(
            rect,
            7,
            Stroke::new(1_f32, accent()),
            egui::StrokeKind::Inside,
        );
    }
    let center = if label.is_empty() && thread.is_none() {
        rect.center()
    } else {
        pos2(rect.left() + 17., rect.center().y)
    };
    if matches!(kind, Control::ComposerTool) {
        let tint = if hover || response.has_focus() {
            color
        } else {
            muted()
        };
        composer_tool(&p, center, ic, tint);
    } else {
        icon(ui, center, ic, color);
    }
    let mut area = rect;
    area.min.x += 33.;
    area.max.x -= 6.;
    if let Some(row) = &thread {
        if let Some(dot) = row.dot {
            p.circle_filled(rect.right_center() - vec2(11., 0.), 3.5, dot);
            area.max.x -= 16.;
        }
        if row.workers > 0 {
            area.max.x = worker_badge(&p, area, row.workers);
        }
    }
    if !label.is_empty() {
        let mut job = egui::text::LayoutJob::simple_singleline(
            label.to_owned(),
            FontId::proportional(13.5),
            color,
        );
        job.wrap.max_width = area.width().max(5.);
        job.wrap.max_rows = 1;
        job.wrap.break_anywhere = true;
        let galley = p.layout_job(job);
        p.galley(
            pos2(area.left(), area.center().y - galley.size().y / 2.),
            galley,
            color,
        );
    }
    response.widget_info(|| {
        if let Some(row) = &thread {
            egui::WidgetInfo::selected(
                egui::WidgetType::SelectableLabel,
                ui.is_enabled(),
                selected,
                row.description,
            )
        } else {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
        }
    });
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

pub fn caption(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).size(12.).color(muted()));
}
pub fn chip(ui: &mut Ui, text: &str, color: Color32) {
    egui::Frame::new()
        .fill(color.gamma_multiply(0.09))
        .corner_radius(6)
        .inner_margin(egui::Margin::symmetric(7, 3))
        .show(ui, |ui| {
            ui.label(RichText::new(text).size(12.).color(color));
        });
}

// All native widgets are painted on eframe's UI thread. Using the same
// palette in custom painters and standard controls keeps live preview exact.
thread_local! {
    static DARK:std::cell::Cell<bool>=const{std::cell::Cell::new(false)};
    static TINT:std::cell::Cell<Color32>=const{std::cell::Cell::new(Color32::from_rgb(61,91,203))};
}
fn mix(a: Color32, b: Color32, ratio: f32) -> Color32 {
    let rgb = |a: u8, b: u8| (a as f32 * ratio + b as f32 * (1. - ratio)).round() as u8;
    Color32::from_rgb(rgb(a.r(), b.r()), rgb(a.g(), b.g()), rgb(a.b(), b.b()))
}

fn shade(light: [u8; 3], dark: [u8; 3]) -> Color32 {
    let [r, g, b] = if DARK.get() { dark } else { light };
    Color32::from_rgb(r, g, b)
}

pub fn surface() -> Color32 {
    shade([255, 255, 255], [31, 32, 36])
}
pub fn canvas() -> Color32 {
    shade([252, 252, 252], [19, 20, 23])
}
pub fn side() -> Color32 {
    shade([249, 249, 249], [26, 27, 31])
}
pub fn ink() -> Color32 {
    shade([24, 24, 27], [241, 241, 244])
}
pub fn text_color() -> Color32 {
    shade([63, 63, 70], [209, 211, 220])
}
pub fn muted() -> Color32 {
    shade([113, 113, 123], [157, 162, 178])
}
pub fn border() -> Color32 {
    shade([228, 228, 231], [49, 52, 59])
}
pub fn accent_color() -> Color32 {
    TINT.get()
}
pub fn accent() -> Color32 {
    if DARK.get() {
        mix(TINT.get(), Color32::WHITE, 0.55)
    } else {
        mix(TINT.get(), Color32::BLACK, 0.9)
    }
}
fn pale_ratio() -> f32 {
    if DARK.get() { 0.22 } else { 0.11 }
}
pub fn pale() -> Color32 {
    mix(accent(), canvas(), pale_ratio())
}
pub(crate) fn pale_overlay() -> Color32 {
    accent().gamma_multiply(pale_ratio())
}
pub fn success() -> Color32 {
    shade([23, 123, 89], [100, 209, 162])
}
pub fn error_color() -> Color32 {
    shade([181, 55, 65], [247, 123, 131])
}
pub(crate) fn hover_fill() -> Color32 {
    shade([241, 241, 243], [46, 48, 53])
}
fn primary_label() -> Color32 {
    let c = accent_color();
    if u32::from(c.r()) * 299 + u32::from(c.g()) * 587 + u32::from(c.b()) * 114 > 155000 {
        Color32::BLACK
    } else {
        Color32::WHITE
    }
}
