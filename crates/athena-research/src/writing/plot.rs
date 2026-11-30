use serde::{Deserialize, Serialize};
use std::fmt::Write;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Spec {
    view: View,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum View {
    InputOrder,
    AscendingRank,
}

pub(super) fn selection(response: &str) -> Option<View> {
    let text = response.trim();
    let text = text
        .strip_prefix("```json")
        .and_then(|s| s.strip_suffix("```"))
        .unwrap_or(text);
    serde_json::from_str::<Spec>(text).ok().map(|s| s.view)
}

/// All coordinates, labels and values originate in the frozen numeric plan.
pub(crate) fn points(view: View, values: &[f64]) -> Vec<(usize, f64)> {
    let mut points: Vec<_> = values
        .iter()
        .enumerate()
        .map(|(index, &value)| (index + 1, value))
        .collect();
    if matches!(view, View::AscendingRank) {
        points.sort_by(|a, b| a.1.total_cmp(&b.1));
    }
    points
}

pub(crate) fn render(view: View, values: &[f64], units: &str) -> String {
    let units: String = units
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '\u{fffe}' | '\u{ffff}'))
        .collect();
    let units = units
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    let points = points(view, values);
    let (title, x_label) = match view {
        View::InputOrder => ("Measurements in input order", "Observation index"),
        View::AscendingRank => ("Measurements in ascending order", "Rank"),
    };
    let min = values.iter().copied().fold(f64::INFINITY, f64::min);
    let max = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let scale = min.abs().max(max.abs()).max(1.0);
    let low = min / scale;
    let high = max / scale;
    let mut svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 680 340" role="img"><title>{title}</title><rect width="680" height="340" fill="white"/><g font-family="sans-serif" fill="#182f3e"><text x="80" y="34" font-size="19">{title}</text><text x="80" y="62" font-size="13">{units}</text><path d="M80 80V270H646" fill="none" stroke="#566878"/>"##
    );
    for (rank, (original, value)) in points.iter().enumerate() {
        let x = if points.len() == 1 {
            363.0
        } else {
            90.0 + 546.0 * rank as f64 / (points.len() - 1) as f64
        };
        let y = if high == low {
            175.0
        } else {
            260.0 - 170.0 * ((value / scale - low) / (high - low))
        };
        write!(svg,r##"<circle cx="{x:.3}" cy="{y:.3}" r="4" fill="#16658a"><title>Observation {}: {value} {units}</title></circle>"##,original).unwrap();
    }
    if min == max {
        write!(
            svg,
            r#"<text x="72" y="180" text-anchor="end">{min:.3e}</text>"#
        )
        .unwrap();
    } else {
        write!(svg,r#"<text x="72" y="95" text-anchor="end">{max:.3e}</text><text x="72" y="265" text-anchor="end">{min:.3e}</text>"#).unwrap();
    }
    if points.len() == 1 {
        svg.push_str(r#"<text x="363" y="290" text-anchor="middle">1</text>"#);
    } else {
        write!(svg,r#"<text x="90" y="290" text-anchor="middle">1</text><text x="636" y="290" text-anchor="middle">{}</text>"#,points.len()).unwrap();
    }
    write!(
        svg,
        r#"<text x="363" y="320" text-anchor="middle">{x_label}</text></g></svg>"#
    )
    .unwrap();
    svg
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn plotter_selects_a_view_and_cannot_supply_points_or_markup() {
        assert!(selection(r#"{"view":"input_order","values":[7]}"#).is_none());
        let view = selection(r#"{"view":"ascending_rank"}"#).unwrap();
        let svg = render(view, &[f64::MAX, -f64::MAX, 0.0], "<m&V>");
        assert!(svg.contains("&lt;m&amp;V&gt;"));
        assert!(svg.find("Observation 2:").unwrap() < svg.find("Observation 1:").unwrap());
        assert!(!svg.contains("NaN") && !svg.contains("inf"));
        assert!(render(View::InputOrder, &[3.0], "mV").contains(r#"cx="363.000" cy="175.000""#));
    }
}
