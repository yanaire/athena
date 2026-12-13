//! Display built-in shortcut names even for commands outside the palette.
//! This table deliberately does not register actions or confer availability.
pub(super) fn names(id: &str) -> Option<(&'static str, &'static str)> {
    Some(match id {
        "commandPalette.toggle" => ("Toggle command palette", "명령 팔레트 전환"),
        "composer.branch" => ("Composer: Branch", "작성창: 브랜치"),
        "composer.effort" => ("Composer: Reasoning effort", "작성창: 추론 수준"),
        "composer.host" => ("Composer: Host", "작성창: 호스트"),
        "composer.previousWorktree" => ("Composer: Previous worktree", "작성창: 이전 워크트리"),
        "composer.sendAlternate" => (
            "Switch between queue and steer",
            "대기열과 현재 실행에 지시 전환",
        ),
        "composer.sendAndNewThread" => ("Send and start a new thread", "보낸 뒤 새 대화 시작"),
        "composer.sendAndNextThread" => ("Send and go to next thread", "보낸 뒤 다음 대화로 이동"),
        "composer.sendBackground" => ("Start in background", "백그라운드에서 시작"),
        "modelPicker.nextProvider" => ("Model picker: Next provider", "모델 선택기: 다음 제공자"),
        "modelPicker.previousProvider" => (
            "Model picker: Previous provider",
            "모델 선택기: 이전 제공자",
        ),
        "pullRequest.copyNumber" => ("Copy pull request number", "풀 요청 번호 복사"),
        "rightPanel.close" => ("Close right panel", "오른쪽 패널 닫기"),
        "rightPanel.new" => ("New right panel", "새 오른쪽 패널"),
        "themeEditor.toggle" => ("Toggle theme editor", "테마 편집기 전환"),
        "thread.editQueuedMessage" => ("Edit last queued message", "마지막 대기 메시지 편집"),
        "thread.steerQueuedMessage" => ("Send first queued message", "첫 번째 대기 메시지 보내기"),
        "thread.undo" => ("Undo in thread", "대화에서 실행 취소"),
        "threadPanel.toggle" => ("Toggle thread panel", "대화 패널 전환"),
        "usage.cost" => ("Usage: Cost", "사용량: 비용"),
        "usage.limits" => ("Usage: Limits", "사용량: 한도"),
        "usage.period.day" => ("Usage: Past 24 hours", "사용량: 지난 24시간"),
        "usage.period.month" => ("Usage: Past 30 days", "사용량: 지난 30일"),
        "usage.period.quarter" => ("Usage: Past 90 days", "사용량: 지난 90일"),
        "usage.period.week" => ("Usage: Past 7 days", "사용량: 지난 7일"),
        "usage.tokens" => ("Usage: Tokens", "사용량: 토큰"),
        "view.reopenClosed" => ("Reopen closed tab", "닫은 탭 다시 열기"),
        "workspace.focusNext" => (
            "Focus next workspace area",
            "다음 작업 영역으로 포커스 이동",
        ),
        "workspace.focusPrevious" => (
            "Focus previous workspace area",
            "이전 작업 영역으로 포커스 이동",
        ),
        "thread.jump.1" => ("Jump to thread 1", "대화 1번으로 이동"),
        "modelPicker.jump.1" => ("Model picker: Jump to 1", "모델 선택기: 1번으로 이동"),
        "thread.jump.2" => ("Jump to thread 2", "대화 2번으로 이동"),
        "modelPicker.jump.2" => ("Model picker: Jump to 2", "모델 선택기: 2번으로 이동"),
        "thread.jump.3" => ("Jump to thread 3", "대화 3번으로 이동"),
        "modelPicker.jump.3" => ("Model picker: Jump to 3", "모델 선택기: 3번으로 이동"),
        "thread.jump.4" => ("Jump to thread 4", "대화 4번으로 이동"),
        "modelPicker.jump.4" => ("Model picker: Jump to 4", "모델 선택기: 4번으로 이동"),
        "thread.jump.5" => ("Jump to thread 5", "대화 5번으로 이동"),
        "modelPicker.jump.5" => ("Model picker: Jump to 5", "모델 선택기: 5번으로 이동"),
        "thread.jump.6" => ("Jump to thread 6", "대화 6번으로 이동"),
        "modelPicker.jump.6" => ("Model picker: Jump to 6", "모델 선택기: 6번으로 이동"),
        "thread.jump.7" => ("Jump to thread 7", "대화 7번으로 이동"),
        "modelPicker.jump.7" => ("Model picker: Jump to 7", "모델 선택기: 7번으로 이동"),
        "thread.jump.8" => ("Jump to thread 8", "대화 8번으로 이동"),
        "modelPicker.jump.8" => ("Model picker: Jump to 8", "모델 선택기: 8번으로 이동"),
        "thread.jump.9" => ("Jump to thread 9", "대화 9번으로 이동"),
        "modelPicker.jump.9" => ("Model picker: Jump to 9", "모델 선택기: 9번으로 이동"),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use crate::{
        commands::{binding_title, palette_commands},
        locale::{Language, activate},
    };
    use serde_json::Value;

    #[test]
    fn stock_bindings_have_names_in_both_languages_without_additional_actions() {
        let defaults: Vec<Value> =
            serde_json::from_str(include_str!("../../server/contracts/keybindings.json")).unwrap();
        for language in [Language::English, Language::Korean] {
            activate(language);
            for entry in &defaults {
                let id = entry["command"].as_str().unwrap();
                let name = binding_title(id, "Ctrl+K", "").unwrap();
                assert_ne!(name, id);
                assert_eq!(
                    binding_title(id, "Ctrl+K", &name.to_lowercase()),
                    Some(name)
                );
                assert_eq!(binding_title(id, "Ctrl+K", &id.to_lowercase()), Some(name));
                if super::names(id).is_some() {
                    assert!(!palette_commands("").any(|(action, _)| action == id));
                }
            }
        }
        activate(Language::default());
    }

    #[test]
    fn bilingual_lookup_preserves_freeform_ids_and_excludes_lookalikes() {
        for (language, label) in [
            (Language::English, "Toggle command palette"),
            (Language::Korean, "명령 팔레트 전환"),
        ] {
            activate(language);
            for q in [
                "command palette",
                "명령 팔레트",
                "commandpalette.toggle ctrl+k",
            ] {
                assert_eq!(
                    binding_title("commandPalette.toggle", "Ctrl+K", q),
                    Some(label)
                );
            }
        }
        for id in [
            "thread.jump.0",
            "modelPicker.jump.12",
            "usage.period.week.extra",
            "외부.custom",
        ] {
            assert_eq!(binding_title(id, "", ""), Some(id));
        }
        activate(Language::default());
    }
}
