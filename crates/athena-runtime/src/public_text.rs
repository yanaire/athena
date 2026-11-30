const TAGS: [&str; 4] = ["think", "thinking", "reasoning", "analysis"];

/// Holds an unfinished tag across provider deltas. Dropping the filter at the
/// turn boundary discards partial markup and any unclosed private section.
#[derive(Default)]
pub(crate) struct PublicText {
    pending: String,
    private: Vec<&'static str>,
    tail: Option<TagTail>,
}

struct TagTail {
    tag: &'static str,
    closing: bool,
    quote: Option<char>,
    slash: bool,
}

impl PublicText {
    pub(crate) fn push(&mut self, fragment: &str) -> String {
        let mut visible = String::new();
        for ch in fragment.chars() {
            if let Some(tail) = &mut self.tail {
                if let Some(quote) = tail.quote {
                    if ch == quote {
                        tail.quote = None;
                    }
                } else if ch == '>' {
                    let tail = self.tail.take().unwrap();
                    self.apply(tail.tag, tail.closing, tail.slash);
                } else if !ch.is_ascii_whitespace() {
                    tail.slash = ch == '/';
                    if matches!(ch, '\'' | '"') {
                        tail.quote = Some(ch);
                    }
                }
                continue;
            }
            if ch == '<' {
                self.flush(&mut visible);
                self.pending.push(ch);
                continue;
            }
            if self.pending.is_empty() {
                if self.private.is_empty() {
                    visible.push(ch);
                }
                continue;
            }

            self.pending.push(ch);
            let name = &self.pending[1..];
            let closing = name.starts_with('/');
            let name = name.strip_prefix('/').unwrap_or(name);
            if ch == '>' || ch == '/' || ch.is_ascii_whitespace() {
                let tag = TAGS.into_iter().find(|tag| {
                    name.strip_suffix(ch)
                        .is_some_and(|name| name.eq_ignore_ascii_case(tag))
                });
                if let Some(tag) = tag {
                    self.pending.clear();
                    if ch == '>' {
                        self.apply(tag, closing, false);
                    } else {
                        self.tail = Some(TagTail {
                            tag,
                            closing,
                            quote: None,
                            slash: ch == '/',
                        });
                    }
                    continue;
                }
            }
            if !TAGS.iter().any(|tag| {
                tag.as_bytes()
                    .get(..name.len())
                    .is_some_and(|prefix| prefix.eq_ignore_ascii_case(name.as_bytes()))
            }) {
                self.flush(&mut visible);
            }
        }
        visible
    }

    fn apply(&mut self, tag: &'static str, closing: bool, self_closed: bool) {
        if closing {
            if self.private.last() == Some(&tag) {
                self.private.pop();
            }
        } else if !self_closed {
            self.private.push(tag);
        }
    }

    fn flush(&mut self, visible: &mut String) {
        if self.private.is_empty() {
            visible.push_str(&self.pending);
        }
        self.pending.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::PublicText;

    #[test]
    fn projects_fragmented_tags_at_every_character_boundary() {
        let raw = "안녕<THiNk mode=\">\">hidden<analysis>nested</analysis></think > 2 < 4, <b>bold</b><reasoning/> done";
        let mut filter = PublicText::default();
        let output: String = raw.chars().map(|ch| filter.push(&ch.to_string())).collect();
        assert_eq!(output, "안녕 2 < 4, <b>bold</b> done");
    }

    #[test]
    fn unfinished_markup_or_private_body_never_flushes() {
        for suffix in [
            "<thi",
            "<thinking incomplete",
            "<reasoning>secret",
            "<analysis><think>secret</analysis>still secret",
        ] {
            let mut filter = PublicText::default();
            assert_eq!(filter.push(&format!("public{suffix}")), "public");
        }
    }

    #[test]
    fn preserves_literals_when_a_later_fragment_disambiguates() {
        let mut filter = PublicText::default();
        assert_eq!(filter.push("a<thi"), "a");
        assert_eq!(filter.push("ng> b<<think>hidden</think>"), "<thing> b<");
    }
}
