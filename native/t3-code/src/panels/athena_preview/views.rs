use crate::{
    locale::tr,
    theme::{accent, border, canvas, ink, muted, surface, text_color},
};
use egui::{
    Align2, Color32, FontId, Pos2, Rect, Response, RichText, Sense, Shape, Stroke, StrokeKind, Ui,
    pos2, vec2,
};

pub(super) fn curve(ui: &mut Ui, points: &[(f32, f32); 9], clickable: bool) -> Response {
    let sense = if clickable {
        Sense::click()
    } else {
        Sense::hover()
    };
    let height = if clickable && ui.ctx().content_rect().height() < 740. {
        118.
    } else {
        166.
    };
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), height), sense);
    let painter = ui.painter_at(rect);
    painter.rect(
        rect,
        8.,
        canvas(),
        Stroke::new(
            1_f32,
            if clickable && response.hovered() {
                accent()
            } else {
                border()
            },
        ),
        StrokeKind::Inside,
    );
    let plot = Rect::from_min_max(rect.min + vec2(39., 24.), rect.max - vec2(24., 27.));
    let map = |(hz, gain): (f32, f32)| {
        pos2(
            plot.left() + plot.width() * ((hz.log10() - 1.) / 3.),
            plot.top() + plot.height() * (-gain / 22.),
        )
    };
    let outline = Stroke::new(1_f32, border());
    let label = |p: Pos2, align: Align2, text: &str| {
        painter.text(p, align, text, FontId::proportional(11.), muted());
    };
    label(rect.min + vec2(11., 5.), Align2::LEFT_TOP, "dB");
    for (value, text) in [(0., "0"), (-10., "−10"), (-20., "−20")] {
        let p = map((10., value));
        painter.hline(plot.x_range(), p.y, outline);
        label(p - vec2(7., 0.), Align2::RIGHT_CENTER, text);
    }
    for (value, text) in [
        (10., "10 Hz"),
        (100., "100"),
        (1000., "1k"),
        (10000., "10k"),
    ] {
        let p = map((value, 0.));
        label(pos2(p.x, plot.bottom() + 6.), Align2::CENTER_TOP, text);
    }
    let marker = map(points[5]);
    painter.vline(marker.x, marker.y..=plot.bottom(), outline);
    painter.add(Shape::line(
        points.iter().copied().map(map).collect(),
        Stroke::new(2_f32, accent()),
    ));
    for &point in points {
        painter.circle_filled(map(point), 2.7, accent());
    }
    painter.circle_filled(marker, 6., surface());
    painter.circle_filled(marker, 4.5, accent());
    painter.text(
        marker - vec2(4., 10.),
        Align2::CENTER_BOTTOM,
        format!("{:.2} dB", points[5].1),
        FontId::proportional(12.),
        ink(),
    );
    if clickable {
        let label = tr("Open frequency data", "주파수 데이터 보기");
        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
        response.on_hover_text(label)
    } else {
        response
    }
}

pub(super) fn data(ui: &mut Ui, points: &[(f32, f32); 9]) {
    curve(ui, points, false);
    ui.add_space(10.);
    ui.label(
        RichText::new(tr(
            "Computed response, not measurements.",
            "실측값이 아닌 계산 결과입니다.",
        ))
        .color(muted())
        .size(12.),
    );
    ui.add_space(6.);
    egui::Grid::new("sample-csv")
        .min_col_width((ui.available_width() / 2. - 10.).max(70.))
        .striped(true)
        .show(ui, |ui| {
            ui.strong(tr("Frequency (Hz)", "주파수 (Hz)"));
            ui.strong(tr("Gain (dB)", "이득 (dB)"));
            ui.end_row();
            for &(hz, gain) in points {
                let color = if hz == 1000. { accent() } else { text_color() };
                ui.label(RichText::new(format!("{hz:.0}")).monospace().color(color));
                ui.label(RichText::new(format!("{gain:.6}")).monospace().color(color));
                ui.end_row();
            }
        });
}

pub(super) fn article(
    ui: &mut Ui,
    report: &str,
    section: &mut usize,
    anchor: Option<egui::Id>,
) -> Option<String> {
    let parts = report.trim().split("\n## ").collect::<Vec<_>>();
    *section = (*section).min(parts.len() - 1);
    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new(tr("Section", "구간"))
                .color(muted())
                .size(12.),
        );
        for i in 0..parts.len() {
            ui.selectable_value(section, i, (i + 1).to_string());
        }
    });
    ui.add_space(8.);
    let (title, body) = parts[*section].split_once("\n\n")?;
    ui.label(
        RichText::new(title.trim_start_matches("# "))
            .strong()
            .size(18.)
            .color(ink()),
    );
    ui.add_space(6.);
    let mut excerpt = None;
    for para in body.split("\n\n") {
        let line = para.replace('\n', " ");
        if line != "Draft · Synthetic example" && excerpt.is_none() {
            excerpt = Some(line.clone());
        }
        ui.label(
            RichText::new(line)
                .size(14.)
                .line_height(Some(20.))
                .color(text_color()),
        );
        ui.add_space(8.);
    }
    let excerpt = excerpt?;
    let insert = ui
        .push_id((anchor, *section), |ui| {
            ui.add_enabled(
                anchor.is_some(),
                egui::Button::new(tr("Quote in draft", "초안에 인용")),
            )
        })
        .inner;
    if insert
        .on_hover_text(tr(
            "Append the first passage. Nothing is sent.",
            "첫 문단을 입력창에 덧붙입니다. 전송되지 않습니다.",
        ))
        .clicked()
    {
        return Some(format!(
            "> {excerpt}\n\n[manuscript-draft.md · §{}]",
            *section + 1
        ));
    }
    None
}

// This depicts the bounds of the built-in plate, not a general CAD viewer.
pub(super) fn plate(ui: &mut Ui, [x, y, z]: [f32; 3]) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 200.), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect(
        rect,
        8.,
        canvas(),
        Stroke::new(1_f32, border()),
        StrokeKind::Inside,
    );
    let scale = ((rect.width() - 45.) / (x + y)).min((rect.height() - 42.) / (0.47 * (x + y) + z));
    let a = vec2(x, 0.47 * x) * scale;
    let b = vec2(-y, 0.47 * y) * scale;
    let c = vec2(0., z) * scale;
    let p = rect.center() - (a + b + c) * 0.5;
    let edge = Stroke::new(1_f32, Color32::from_rgb(40, 87, 150));
    for (face, color) in [
        (
            [p + a, p + a + b, p + a + b + c, p + a + c],
            Color32::from_rgb(59, 106, 167),
        ),
        (
            [p + b, p + a + b, p + a + b + c, p + b + c],
            Color32::from_rgb(86, 143, 201),
        ),
        (
            [p, p + a, p + a + b, p + b],
            Color32::from_rgb(169, 207, 241),
        ),
    ] {
        painter.add(Shape::convex_polygon(face.to_vec(), color, edge));
    }
    ui.add_space(10.);
    ui.label(
        RichText::new(format!("{x} × {y} × {z} mm"))
            .size(17.)
            .strong()
            .color(ink()),
    );
    ui.label(
        RichText::new(tr(
            "Bounding box from the sample STEP file. No CAD engine is running.",
            "예시 STEP 파일의 외곽 치수로 그린 그림입니다. CAD 엔진은 실행하지 않습니다.",
        ))
        .color(muted())
        .size(13.),
    );
}
