use super::{Approval, OutputIndex, Receipt};
use egui::{RichText, Ui};
use std::collections::HashSet;

/// T3 owns the active turn. A running checkpoint by itself can belong to a
/// previous, interrupted conversation and cannot prove a worker is active.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TurnActivity {
    Idle,
    Running,
    AwaitingApproval,
}

/// Returns an explicit decision only on click. Dropping an unanswered prompt declines it.
pub fn approval_panel(ui: &mut Ui, request: &Approval) -> Option<bool> {
    let mut decision = None;
    ui.group(|ui| {
        ui.strong("아테나 실행 승인");
        ui.label(request.message());
        ui.horizontal_wrapped(|ui| {
            if ui.button("거절").clicked() {
                decision = Some(false)
            }
            if ui.button("이번 실행 승인").clicked() {
                decision = Some(true)
            }
        });
    });
    decision
}

fn row(ui: &mut Ui, r: &Receipt) -> bool {
    let label = match r.name.as_str() {
        "manuscript.md" => "논문 원고",
        "manuscript-draft.md" => "검토가 필요한 초안",
        "literature.md" => "검색한 논문",
        "project.athena" => "연구 묶음",
        "comparison.md" => "비교 실험 보고서",
        "literature_review.md" => "문헌 검토",
        "research_gap.md" => "연구 질문",
        "references.bib" => "참고문헌",
        "rc_response.csv" | "rc_sweep.csv" => "주파수 응답",
        "rc_simulation.json" => "계단 응답",
        "rc_measurements.json" => "필터 측정값",
        "rc_design.md" => "필터 설계 보고서",
        "observations-analysis.json" => "열별 통계",
        "signal_rms.json" => "신호 측정값",
        "AthenaModel.step" => "STEP 모델",
        _ => &r.name,
    };
    ui.button(format!(
        "{label}  ·  v{}  ·  {} KB",
        r.version,
        r.size.div_ceil(1024)
    ))
    .on_hover_text(format!("{} · {}", r.name, r.sha256))
    .clicked()
}

/// Synchronous egui view. Fetch the index outside the frame loop. The caller
/// opens a selected receipt asynchronously and chooses a viewer by media type.
pub fn results_panel(ui: &mut Ui, index: &OutputIndex) -> Option<Receipt> {
    results_for_turn(ui, index, TurnActivity::Idle)
}

pub fn results_for_turn(
    ui: &mut Ui,
    index: &OutputIndex,
    activity: TurnActivity,
) -> Option<Receipt> {
    egui::ScrollArea::vertical()
        .id_salt("research-results")
        .show(ui, |ui| render_results(ui, index, activity))
        .inner
}
fn featured(index: &OutputIndex, first: usize) -> Vec<&Receipt> {
    let mut seen = HashSet::new();
    let completed = index
        .study
        .as_ref()
        .is_some_and(|s| s.status == "completed");
    let mut files = index.outputs[first..]
        .iter()
        .rev()
        .filter(|r| {
            let name = r.name.as_str();
            if name == "manuscript-draft.md" && completed {
                return false;
            }
            (matches!(
                name,
                "manuscript.md"
                    | "manuscript-draft.md"
                    | "comparison.md"
                    | "literature.md"
                    | "research_gap.md"
                    | "literature_review.md"
                    | "project.athena"
                    | "references.bib"
                    | "rc_design.md"
                    | "rc_response.csv"
                    | "rc_sweep.csv"
                    | "rc_simulation.json"
                    | "signal_rms.json"
                    | "observations-analysis.json"
            ) || name.ends_with("_measurements.json")
                || r.media_type == "application/pdf"
                || matches!(name.rsplit('.').next(), Some("stl" | "step" | "stp")))
                && seen.insert(name)
        })
        .collect::<Vec<_>>();
    files.sort_by_key(|r| match r.name.as_str() {
        "manuscript.md" | "manuscript-draft.md" => 0,
        "project.athena" => 2,
        _ => 1,
    });
    files
}

fn render_results(ui: &mut Ui, index: &OutputIndex, activity: TurnActivity) -> Option<Receipt> {
    let mut selected = None;
    ui.heading("이 대화의 결과");
    if activity == TurnActivity::AwaitingApproval {
        ui.strong("승인 대기 · 대화에서 실행 여부를 선택하세요.");
    }
    let mut first = 0;
    if let Some(s) = &index.study {
        first = s.first_output.min(index.outputs.len());
        let status = match s.status.as_str() {
            "completed" => "완료",
            "needs_revision" => "초안 검토 필요",
            "expired" => "실행 한도 도달",
            "paused" => "일시 정지",
            "cancelled" => "취소됨",
            _ if activity == TurnActivity::AwaitingApproval => "일시 대기",
            _ if activity == TurnActivity::Running => "진행 중",
            _ if s.pending.is_some() => "이전 실행 확인 필요",
            _ => "재개 가능",
        };
        ui.label(format!(
            "{status}  ·  문헌 검색 {}회  ·  실험 {}회",
            s.searches, s.experiments
        ));
        if !matches!(s.status.as_str(), "completed" | "cancelled") {
            ui.weak(format!(
                "남은 시간 {}분 {:02}초 · 남은 단계 {}개",
                s.remaining_seconds / 60,
                s.remaining_seconds % 60,
                s.remaining_steps
            ));
            if s.pending.is_some() && activity == TurnActivity::Idle {
                ui.label("이전 작업의 종료를 확인하지 못했습니다. 저장된 결과를 먼저 확인하세요.");
            }
        }
        if let Some(goal) = &s.goal {
            ui.label(goal);
        }
        if s.sources > 0 {
            ui.label(format!(
                "문헌 {}편 · 발췌문 확보 {}편 · {}",
                s.sources,
                s.with_excerpts,
                if s.reviewed {
                    "검토함"
                } else {
                    "검토 전"
                }
            ));
        }
        for finding in s.findings.iter().rev().take(2) {
            ui.label(&finding.summary_ko);
        }
        if s.status == "completed"
            && index.outputs[first..]
                .iter()
                .any(|r| r.name == "manuscript.md")
        {
            ui.weak("원고 해석은 모델이 작성했습니다. 독립 동료 심사 전입니다.");
        }
        if let Some(issue) = &s.revision {
            ui.label(RichText::new(issue).color(ui.visuals().warn_fg_color));
        }
        if let Some(err) = &s.last_error {
            ui.label(RichText::new(err).color(ui.visuals().warn_fg_color));
        }
        for v in &s.trials {
            ui.group(|ui| {
                ui.label(format!("합성 데이터  ·  시드 {}", v.seed));
                ui.strong(format!(
                    "균형 정확도 {:.2}% → {:.2}%  ({:+.2}%p)",
                    v.baseline * 100.,
                    v.proposed * 100.,
                    v.improvement * 100.
                ));
                ui.label(if !v.reproduced {
                    "독립 재현 불일치"
                } else if v.supported {
                    "독립 재현 일치 · 가설 지지"
                } else {
                    "독립 재현 일치 · 기준 미달"
                });
                if ui.button("검증 차트 보기").clicked() {
                    selected = Some(v.receipt.clone())
                }
            });
        }
    }
    if index.outputs.is_empty() && index.study.is_none() && activity == TurnActivity::Idle {
        ui.label("연구 주제를 대화에 입력하면 여기에 결과가 표시됩니다.");
    }
    {
        let current = &index.outputs[first..];
        for r in featured(index, first) {
            ui.push_id((&r.name, r.version), |ui| {
                if row(ui, r) {
                    selected = Some(r.clone())
                }
            });
        }
        for (label, files) in [
            ("모든 산출물", current),
            ("이전 연구", &index.outputs[..first]),
        ] {
            if files.is_empty() {
                continue;
            }
            ui.collapsing(label, |ui| {
                for r in files.iter().rev() {
                    ui.push_id((&r.name, r.version), |ui| {
                        if row(ui, r) {
                            selected = Some(r.clone())
                        }
                    });
                }
            });
        }
    }
    selected
}
