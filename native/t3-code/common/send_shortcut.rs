//! Browser-independent rules for the three v0.1.15 composer send modes.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum SendShortcut {
    #[default]
    #[serde(rename = "enter")]
    Enter,
    #[serde(rename = "mod-enter-multiline")]
    Multiline,
    #[serde(rename = "mod-enter")]
    Modified,
}

impl SendShortcut {
    pub fn parse(key: &str) -> Self {
        match key {
            "mod-enter" => Self::Modified,
            "mod-enter-multiline" => Self::Multiline,
            _ => Self::Enter,
        }
    }
    pub fn key(self) -> &'static str {
        match self {
            Self::Enter => "enter",
            Self::Multiline => "mod-enter-multiline",
            Self::Modified => "mod-enter",
        }
    }
    pub fn requires_modifier(self, prompt: &str) -> bool {
        self == Self::Modified || self == Self::Multiline && prompt.contains(['\r', '\n'])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_single_newline_switches_only_the_hybrid_mode() {
        for mode in [
            SendShortcut::Enter,
            SendShortcut::Multiline,
            SendShortcut::Modified,
        ] {
            assert_eq!(SendShortcut::parse(mode.key()), mode);
            for text in ["", "한글", "길게 쓴 한 줄 🌎"] {
                assert_eq!(mode.requires_modifier(text), mode == SendShortcut::Modified);
            }
            for text in ["내용\n두 번째 줄", "\r", "한글\r\n", "\n테스트"] {
                assert_eq!(mode.requires_modifier(text), mode != SendShortcut::Enter);
            }
        }
        assert_eq!(SendShortcut::parse("unknown"), SendShortcut::Enter);
    }
}
