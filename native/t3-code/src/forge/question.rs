//! Render a confirmation from its original target, not from the current
//! selection. Only the interface text changes when the language changes.
use crate::locale::{message, tr};

pub(super) enum Question {
    Publish {
        repo: String,
        public: bool,
    },
    Disconnect(String),
    Reviewer {
        login: String,
        remove: bool,
    },
    Submit {
        repo: String,
        number: String,
        comments: usize,
    },
    Action {
        repo: String,
        number: String,
        stack: Option<String>,
        label: (&'static str, &'static str),
    },
}

impl Question {
    pub(super) fn text(&self) -> String {
        match self {
            Self::Publish { repo, public } => {
                let visibility = if *public {
                    tr("public", "공개")
                } else {
                    tr("private", "비공개")
                };
                message!(
                    "Create {repo} as a {visibility} repository and push the current branch?",
                    "{repo} 저장소를 {visibility}로 만들고 현재 브랜치를 푸시할까요?"
                )
            }
            Self::Disconnect(account) => message!(
                "Remove the saved key and project links for {account}?",
                "{account} 계정의 저장된 키와 프로젝트 연결을 삭제할까요?"
            ),
            Self::Reviewer {
                login,
                remove: true,
            } => message!(
                "Cancel the review request for {login}?",
                "{login} 리뷰 요청을 취소할까요?"
            ),
            Self::Reviewer {
                login,
                remove: false,
            } => message!(
                "Request a review from {login}?",
                "{login} 리뷰 요청을 등록할까요?"
            ),
            Self::Submit {
                repo,
                number,
                comments,
            } => message!(
                "Submit the review for {repo} #{number}?   ·   Code comments: {comments}",
                "{repo} #{number}에 리뷰를 제출할까요?   ·   코드 댓글 {comments}개"
            ),
            Self::Action {
                repo,
                number,
                stack,
                label,
            } => {
                let stack = stack
                    .as_ref()
                    .map(|value| message!(" · Stack #{value}", " · 스택 #{value}"))
                    .unwrap_or_default();
                let label = tr(label.0, label.1);
                message!(
                    "Run ‘{label}’ on {repo} #{number}{stack}?",
                    "{repo} #{number}{stack}에서 ‘{label}’ 작업을 실행할까요?"
                )
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::locale::{Language, activate};

    #[test]
    fn retitle_only_the_original_operation_on_a_language_switch() {
        let previous = if crate::locale::is_ko() {
            Language::Korean
        } else {
            Language::English
        };
        let repo = "한글/Private {test}";
        let action = Question::Action {
            repo: repo.into(),
            number: "14".into(),
            stack: Some("7".into()),
            label: ("Merge", "병합"),
        };
        let publish = Question::Publish {
            repo: repo.into(),
            public: false,
        };
        let detach = Question::Disconnect(repo.into());
        let reviewer = Question::Reviewer {
            login: repo.into(),
            remove: true,
        };
        let request = Question::Reviewer {
            login: repo.into(),
            remove: false,
        };
        let review = Question::Submit {
            repo: repo.into(),
            number: "14".into(),
            comments: 3,
        };
        for lang in [Language::English, Language::Korean, Language::English] {
            activate(lang);
            let ko = lang == Language::Korean;
            for question in [&action, &publish, &detach, &reviewer, &request, &review] {
                assert_eq!(question.text().matches(repo).count(), 1);
            }
            assert_eq!(
                action.text(),
                if ko {
                    "한글/Private {test} #14 · 스택 #7에서 ‘병합’ 작업을 실행할까요?"
                } else {
                    "Run ‘Merge’ on 한글/Private {test} #14 · Stack #7?"
                }
            );
            assert!(publish.text().contains(if ko {
                "비공개"
            } else {
                "a private repository"
            }));
            assert!(detach.text().contains(if ko {
                "저장된 키와 프로젝트 연결"
            } else {
                "saved key and project links"
            }));
            assert!(reviewer.text().contains(if ko { "취소" } else { "Cancel" }));
            assert!(
                request
                    .text()
                    .contains(if ko { "등록" } else { "Request a review" })
            );
            assert!(
                review
                    .text()
                    .ends_with(if ko { "댓글 3개" } else { "comments: 3" })
            );
        }
        activate(previous);
    }
}
