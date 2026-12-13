//! Keep service output and user-supplied names distinct from local UI strings.
//! Nothing here is serialized into the window state.
use crate::locale::{message, tr};
use std::borrow::Cow;

#[derive(Default)]
pub(super) enum Banner {
    #[default]
    Empty,
    Local(&'static str, &'static str),
    SignedIn(String),
    Raw(String),
}

impl Banner {
    pub(super) fn clear(&mut self) {
        *self = Self::Empty;
    }

    pub(super) fn is_empty(&self) -> bool {
        matches!(self, Self::Empty) || matches!(self, Self::Raw(text) if text.is_empty())
    }

    pub(super) fn text(&self) -> Cow<'_, str> {
        match self {
            Self::Empty => "".into(),
            Self::Local(en, ko) => tr(en, ko).into(),
            Self::SignedIn(account) => {
                message!("Signed in as {}.", "{} 계정으로 연결했습니다.", account).into()
            }
            Self::Raw(value) => value.as_str().into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::locale::{Language, activate};

    #[test]
    fn language_switch_only_changes_the_app_label() {
        let saved = if crate::locale::is_ko() {
            Language::Korean
        } else {
            Language::English
        };
        let local = Banner::Local("Changes saved.", "변경 사항이 반영되었습니다.");
        let mut server = Banner::Raw("변경 사항이 반영되었습니다.".into());
        let signed_in = Banner::SignedIn("사용자 {} / Ada".into());
        for (lang, expected, account) in [
            (
                Language::Korean,
                "변경 사항이 반영되었습니다.",
                "사용자 {} / Ada 계정으로 연결했습니다.",
            ),
            (
                Language::English,
                "Changes saved.",
                "Signed in as 사용자 {} / Ada.",
            ),
        ] {
            activate(lang);
            assert_eq!(local.text(), expected);
            assert_eq!(server.text(), "변경 사항이 반영되었습니다.");
            assert_eq!(signed_in.text(), account);
        }
        activate(saved);
        server.clear();
        assert!(server.is_empty());
        assert!(Banner::Raw(String::new()).is_empty());
    }
}
