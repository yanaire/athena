//! Viewer selection never upgrades a local file to a verified experiment.
use super::{Chart, Model, Paper, Shelf};
use crate::{Artifact, AttachmentType, Receipt, Trial};
use anyhow::{Result, ensure};
use egui::Ui;
use serde_json::Value;

#[derive(Debug)]
pub struct Comparison {
    baseline: f64,
    proposed: f64,
    minimum: Option<f64>,
    conflict: bool,
    verification: Option<(bool, bool)>,
}

fn probability(value: &Value) -> Option<f64> {
    value.as_f64().filter(|v| (0.0..=1.0).contains(v))
}

impl Comparison {
    fn imported(bytes: &[u8]) -> Option<Self> {
        let data: Value = serde_json::from_slice(bytes).ok()?;
        let baseline = probability(&data["baseline_balanced_accuracy"])?;
        let proposed = probability(&data["proposed_balanced_accuracy"])?;
        let minimum = probability(&data["minimum_improvement"]);
        let change = proposed - baseline;
        let conflict = data.get("minimum_improvement").is_some() && minimum.is_none()
            || data
                .get("improvement")
                .is_some_and(|v| v.as_f64().is_none_or(|n| (n - change).abs() > 1e-9))
            || minimum.is_some_and(|limit| {
                (data["supported"] == true && change + f64::EPSILON < limit)
                    || (data["supported"] == false
                        && data["reproduced"] == true
                        && change + f64::EPSILON >= limit)
            });
        Some(Self {
            baseline,
            proposed,
            minimum,
            conflict,
            verification: None,
        })
    }
    fn verified(v: Trial) -> Self {
        Self {
            baseline: v.baseline,
            proposed: v.proposed,
            minimum: Some(v.minimum),
            conflict: false,
            verification: Some((v.reproduced, v.supported)),
        }
    }
    pub fn show(&self, ui: &mut Ui) {
        for (name, score) in [("기준", self.baseline), ("제안", self.proposed)] {
            ui.label(format!("{name} · {:.2}%", score * 100.));
            ui.add(egui::ProgressBar::new(score as f32));
        }
        let gain = self.proposed - self.baseline;
        ui.strong(format!("균형 정확도 변화 {:+.2}%p", gain * 100.));
        if let Some(limit) = self.minimum {
            ui.label(format!(
                "최소 개선폭 {:.2}%p · {}",
                limit * 100.,
                if gain + f64::EPSILON >= limit {
                    "기준 충족"
                } else {
                    "기준 미달"
                }
            ));
        } else {
            ui.label("최소 개선폭이 없어 판정할 수 없습니다.");
        }
        if self.conflict {
            ui.colored_label(
                ui.visuals().warn_fg_color,
                "파일의 판정이나 기재된 값이 계산과 맞지 않습니다.",
            );
        }
        if let Some((reproduced, supported)) = self.verification {
            ui.label(if !reproduced {
                "독립 재현 불일치"
            } else if supported {
                "독립 재현 일치 · 가설 지지"
            } else {
                "독립 재현 일치 · 가설 미지지"
            });
        } else {
            ui.weak("이 파일의 독립 재현 여부는 확인할 수 없습니다.");
        }
    }
}

pub enum Viewer {
    Cad(Model),
    Chart(Chart),
    Scores(Comparison),
    Paper(Box<Paper>),
    Markdown,
    Text,
    Download,
}

pub struct Document {
    pub name: String,
    pub receipt: Option<Receipt>,
    pub viewer: Viewer,
    pub warning: Option<String>,
    pub stored: bool,
    raw: Vec<u8>,
}
impl Document {
    pub fn output(a: Artifact) -> Self {
        let mut d = if let Some(trial) = a.trial {
            Self {
                name: a.receipt.name.clone(),
                receipt: None,
                viewer: Viewer::Scores(Comparison::verified(trial)),
                warning: None,
                stored: false,
                raw: a.bytes,
            }
        } else {
            Self::open(&a.receipt.name, a.bytes)
        };
        d.receipt = Some(a.receipt);
        d
    }
    pub fn book(paper: Paper) -> Self {
        Self {
            name: paper.reading().name.clone(),
            receipt: None,
            viewer: Viewer::Paper(Box::new(paper)),
            stored: true,
            raw: Vec::new(),
            warning: None,
        }
    }
    pub fn open(name: &str, raw: Vec<u8>) -> Self {
        let lower = name.to_ascii_lowercase();
        let ext = lower.rsplit('.').next().unwrap_or("");
        let text = matches!(
            ext,
            "txt" | "csv" | "tsv" | "md" | "markdown" | "json" | "log"
        );
        let view = match ext {
            "stp" | "step" | "stl" => Model::load(&lower, &raw).map(Viewer::Cad),
            "json" if raw.len() <= 8 * 1024 * 1024 => match Comparison::imported(&raw) {
                Some(c) => Ok(Viewer::Scores(c)),
                None => Chart::load(&lower, &raw).map(Viewer::Chart),
            },
            "csv" | "tsv" => Chart::load(&lower, &raw).map(Viewer::Chart),
            "pdf" => Paper::load(name, raw.clone()).map(|paper| Viewer::Paper(Box::new(paper))),
            "md" | "markdown" if raw.len() <= 2 * 1024 * 1024 => Ok(Viewer::Markdown),
            _ if text => Ok(Viewer::Text),
            _ => Ok(Viewer::Download),
        };
        let (viewer, warning) = match view {
            Ok(v) => (v, None),
            Err(err) => (
                if text { Viewer::Text } else { Viewer::Download },
                Some(err.to_string()),
            ),
        };
        let raw = if matches!(viewer, Viewer::Paper(_)) {
            Vec::new()
        } else {
            raw
        };
        Self {
            name: name.to_string(),
            viewer,
            receipt: None,
            raw,
            stored: false,
            warning,
        }
    }
    pub fn bytes(&self) -> &[u8] {
        match &self.viewer {
            Viewer::Paper(p) => p.bytes(),
            _ => &self.raw,
        }
    }
    pub fn attachment(&self) -> Option<AttachmentType> {
        if self.warning.is_some() {
            return None;
        }
        match self.name.to_ascii_lowercase().rsplit('.').next()? {
            "csv" if self.bytes().len() <= 1024 * 1024 => Some(AttachmentType::Csv),
            "step" | "stp" if self.bytes().len() <= 4 * 1024 * 1024 => Some(AttachmentType::Step),
            _ => None,
        }
    }
    pub fn attachment_limit_notice(&self) -> Option<&'static str> {
        let size = self.bytes().len();
        match self.name.to_ascii_lowercase().rsplit('.').next()? {
            "csv" if size > 1024 * 1024 => {
                Some("분석용 CSV는 1 MiB까지 연결됩니다. 파일을 전송하지 않았습니다.")
            }
            "step" | "stp" if size > 4 * 1024 * 1024 => {
                Some("해석용 STEP은 4 MiB까지 연결됩니다. 파일을 전송하지 않았습니다.")
            }
            _ => None,
        }
    }
    pub fn can_store(&self) -> bool {
        !self.stored
            && self.bytes().len() <= 64 * 1024 * 1024
            && (matches!(&self.viewer, Viewer::Paper(_) | Viewer::Markdown)
                || self.name.to_ascii_lowercase().ends_with(".txt"))
    }
    pub fn save_to(&self, shelf: &Shelf) -> Result<Self> {
        ensure!(self.can_store(), "서재에 보관할 수 없는 파일입니다.");
        let paper = if let Viewer::Paper(p) = &self.viewer {
            Paper::with_reading(p.reading().clone(), p.bytes().to_vec())?
        } else {
            Paper::load(&self.name, self.raw.clone())?
        };
        Ok(Self::book(shelf.store(paper)?))
    }
}

#[test]
fn self_reported_success_is_not_evidence() {
    let file = br#"{"baseline_balanced_accuracy":0.8,"proposed_balanced_accuracy":0.6,
        "minimum_improvement":0.10,"improvement":0.2,"supported":true,"reproduced":true}"#
        .to_vec();
    let output = Document::open("trial.json", file);
    let Viewer::Scores(c) = output.viewer else {
        panic!()
    };
    assert!(c.conflict && c.verification.is_none() && c.proposed < c.baseline);
    assert!(
        Document::open("log.csv", b"x,y\n0,2\n1,3".to_vec()).attachment()
            == Some(AttachmentType::Csv)
    );
}
