//! Match the empty-state lane of MessagesTimeline.tsx. Native shortcuts
//! stay available through the existing composer menu, never auto-dispatched.
use super::{RichText, Ui, Value, muted, rows};

pub(super) mod intro;

const EMPTY: &str = "대화를 시작하려면 메시지를 보내세요.";

pub(super) fn idle(detail: &Value) -> bool {
    let thread = &detail["thread"];
    thread["id"].is_string()
        && thread["archivedAt"].is_null()
        && !thread["lineage"]["parentThreadId"].is_string()
        && rows(detail, "turnItems").is_empty()
        && rows(detail, "visibleTurnItems").is_empty()
        && rows(detail, "messages").is_empty()
        && !rows(detail, "runtimeRequests")
            .iter()
            .any(|r| r["status"] == "pending")
        && !rows(detail, "runs")
            .iter()
            .any(|r| r["completedAt"].is_null())
        && !rows(detail, "contextTransfers")
            .iter()
            .any(|t| t["type"] == "merge_back" && t["status"] == "pending")
}

pub(super) fn message(ui: &mut Ui) {
    ui.centered_and_justified(|ui| {
        ui.add(
            egui::Label::new(
                RichText::new(crate::locale::tr(
                    "Send a message to start the conversation.",
                    EMPTY,
                ))
                .size(14.)
                .color(muted()),
            )
            .halign(egui::Align::Center)
            .wrap(),
        );
    });
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Start {
    Draft(&'static str),
    Terminal,
}

pub(super) fn quick_start(ui: &mut Ui) -> Option<Start> {
    ui.separator();
    ui.weak(crate::locale::tr("Quick start", "빠른 시작"));
    for (label, action) in [
        (
            crate::locale::tr("Explore project", "프로젝트 파악"),
            Start::Draft(crate::locale::tr(
                "Explain the project structure and its main entry points.",
                "프로젝트 구조와 주요 진입점을 설명해 주세요.",
            )),
        ),
        (
            crate::locale::tr("Review code", "코드 리뷰"),
            Start::Draft(crate::locale::tr(
                "Check the current changes for bugs or regressions.",
                "현재 변경 내역에서 오류나 회귀 가능성을 찾아 주세요.",
            )),
        ),
        (
            crate::locale::tr("Open terminal", "터미널 열기"),
            Start::Terminal,
        ),
    ] {
        if ui.button(label).clicked() {
            return Some(action);
        }
    }
    None
}

#[cfg(test)]
mod tests;
