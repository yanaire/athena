//! Only the built-in example can reach the preview. This is a projection of
//! Athena's OutputIndex v1 without study, live run IDs or external payloads.
//! The UI has no Workspace, file, URL, provider or command handle.
use super::sample;
use serde::Deserialize;
use std::sync::OnceLock;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Kind {
    Report,
    Data,
    Model,
}

impl Kind {
    pub(super) const ALL: [Self; 3] = [Self::Report, Self::Data, Self::Model];

    pub(super) fn bytes(self) -> &'static str {
        match self {
            Self::Report => sample::REPORT,
            Self::Data => sample::CSV,
            Self::Model => sample::STEP,
        }
    }

    fn specification(self) -> (&'static str, &'static str) {
        match self {
            Self::Report => ("manuscript-draft.md", "text/markdown"),
            Self::Data => ("rc_response.csv", "text/csv"),
            Self::Model => ("AthenaModel.step", "model/step"),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Index<'a> {
    #[serde(rename = "contractVersion")]
    version: u32,
    #[serde(borrow)]
    outputs: [Receipt<'a>; 3],
}

// Only null session/run IDs belong to this fixture.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Receipt<'a> {
    project: &'a str,
    pub(super) name: &'a str,
    pub(super) version: u32,
    media_type: &'a str,
    #[serde(rename = "session")]
    _session: (),
    #[serde(rename = "run")]
    _run: (),
    pub(super) sha256: &'a str,
    pub(super) size: usize,
}

pub(super) struct Sample<'a> {
    pub(super) receipts: [Receipt<'a>; 3],
    pub(super) points: [(f32, f32); 9],
    pub(super) size_mm: [f32; 3],
}

// Receipt order in the index is not the order of the presentation.
fn project(raw: &str) -> Option<Sample<'_>> {
    let mut index = serde_json::from_str::<Index<'_>>(raw).ok()?;
    if index.version != 1 {
        return None;
    }
    for (slot, kind) in Kind::ALL.into_iter().enumerate() {
        let pos = index.outputs.iter().position(|r| {
            r.project == "athena-preview"
                && r.version == 1
                && (r.name, r.media_type) == kind.specification()
                && r.size == kind.bytes().len()
                && r.sha256.len() == 64
                && r.sha256
                    .bytes()
                    .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
        })?;
        index.outputs.swap(slot, pos);
    }
    Some(Sample {
        receipts: index.outputs,
        points: series(sample::CSV)?,
        size_mm: fixture_bounds(sample::STEP)?,
    })
}

fn series(data: &str) -> Option<[(f32, f32); 9]> {
    let mut rows = data.lines();
    if rows.next()? != "frequency_hz,gain_db" {
        return None;
    }
    let mut points = [(0_f32, 0_f32); 9];
    let mut previous = 0.;
    for point in &mut points {
        let (x, y) = rows.next()?.split_once(',')?;
        *point = (x.parse().ok()?, y.parse().ok()?);
        if !(10.0..=10_000.0).contains(&point.0)
            || point.0 <= previous
            || !(-24.0..=0.0).contains(&point.1)
        {
            return None;
        }
        previous = point.0;
    }
    (rows.next().is_none() && points[5].0 == 1000.).then_some(points)
}

// Not a STEP parser: only the known axis-aligned synthetic plate is shown.
// Ignore 2D trim parameters and check all eight 3D corners before drawing.
fn fixture_bounds(step: &str) -> Option<[f32; 3]> {
    let mut size = [0_f32; 3];
    let mut corners = 0_u8;
    for line in step.lines() {
        let Some((_, coords)) = line.split_once("CARTESIAN_POINT('',(") else {
            continue;
        };
        let mut coords = coords.strip_suffix("));")?.split(',');
        let (x, y) = (coords.next()?, coords.next()?);
        let Some(z) = coords.next() else { continue };
        if coords.next().is_some() {
            return None;
        }
        let mut mask = 0;
        for (axis, value) in [x, y, z].into_iter().enumerate() {
            let v = value.parse::<f32>().ok()?;
            if v == 0. {
                continue;
            }
            if !(0.1..=1000.).contains(&v) || (size[axis] != 0. && size[axis] != v) {
                return None;
            }
            mask |= 1 << axis;
            size[axis] = v;
        }
        corners |= 1 << mask;
    }
    (corners == u8::MAX).then_some(size)
}

pub(super) fn sample() -> Option<&'static Sample<'static>> {
    static INDEX: OnceLock<Option<Sample<'static>>> = OnceLock::new();
    INDEX.get_or_init(|| project(sample::INDEX)).as_ref()
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};

    #[test]
    fn fixed_receipts_match_bytes_and_response_values() {
        let view = sample().unwrap();
        for (kind, receipt) in Kind::ALL.into_iter().zip(&view.receipts) {
            assert_eq!(
                format!("{:x}", Sha256::digest(kind.bytes().as_bytes())),
                receipt.sha256
            );
        }
        for (hz, gain) in view.points {
            assert!((gain + 10. * (1. + (hz / 1000.).powi(2)).log10()).abs() < 0.00001);
        }
        assert_eq!(view.size_mm, [60., 40., 4.]);
        assert!(series(&sample::CSV.replace("1000,", "NaN,")).is_none());
        assert!(fixture_bounds(&sample::STEP.replace("60.,40.,4.", "60.,40.,0.")).is_none());
    }

    #[test]
    fn only_the_expected_fixture_can_be_projected() {
        for (before, after) in [
            ("\"contractVersion\": 1", "\"contractVersion\": 2"),
            ("athena-preview", "someone-else"),
            ("\"run\": null", "\"run\": \"live\""),
            ("750", "749"),
            ("text/csv", "application/json"),
            ("\"version\": 1", "\"version\": 0"),
            ("rc_response.csv", "../rc_response.csv"),
        ] {
            let changed = sample::INDEX.replacen(before, after, 1);
            assert_ne!(changed, sample::INDEX);
            assert!(project(&changed).is_none());
        }
        let mut index: serde_json::Value = serde_json::from_str(sample::INDEX).unwrap();
        let items = index["outputs"].as_array_mut().unwrap();
        items.swap(0, 2);
        assert_eq!(
            project(&index.to_string()).unwrap().receipts[0].name,
            "manuscript-draft.md"
        );
        index["outputs"][1] = index["outputs"][0].clone();
        assert!(project(&index.to_string()).is_none());
    }
}
