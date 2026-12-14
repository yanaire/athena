//! A reply link may reveal a row in the read that the existing click already requested.
//! Never reinterpret paths from tools, file changes, plans or agent results.
use pulldown_cmark::{Event, LinkType, Options, Parser, Tag, TagEnd};

pub(super) fn reply(source: &str, file: String) -> (String, Option<u64>) {
    let line = anchor(source, &file);
    (file, line)
}

fn anchor(source: &str, file: &str) -> Option<u64> {
    let (path, digits) = file.split_once("#L")?;
    if path.split('/').any(|part| matches!(part, "" | "." | ".."))
        || !path
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '/' | '.' | '_' | '-'))
        || !digits.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let line = digits.parse::<u32>().ok().filter(|&n| n > 0)?;

    // The Markdown widget returns the clicked destination, including for images.
    // On activation only, require a literal inline link in that same reply.
    let options = Options::ENABLE_TABLES
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_GFM;
    let mut images = 0_u32;
    let mut linked = false;
    for (event, span) in Parser::new_ext(source, options).into_offset_iter() {
        match event {
            Event::Start(Tag::Image { dest_url, .. }) => {
                if dest_url.as_ref() == file {
                    return None;
                }
                images += 1;
            }
            Event::End(TagEnd::Image) => images -= 1,
            Event::Start(Tag::Link {
                link_type,
                dest_url,
                ..
            }) if dest_url.as_ref() == file => {
                if images != 0
                    || link_type != LinkType::Inline
                    || !source
                        .get(span)?
                        .strip_suffix(')')?
                        .strip_suffix(file)?
                        .ends_with("](")
                {
                    return None;
                }
                linked = true;
            }
            _ => {}
        }
    }
    linked.then_some(u64::from(line))
}

#[cfg(test)]
mod tests {
    use super::reply;

    #[test]
    fn selected_literal_link_keeps_the_destination_and_uses_only_its_own_row() {
        let source = "[a](src/a.rs#L99) or [b](src/한글_2-b.rs#L41)";
        for (target, row) in [("src/a.rs#L99", 99), ("src/한글_2-b.rs#L41", 41)] {
            assert_eq!(reply(source, target.into()), (target.into(), Some(row)));
        }
        assert_eq!(reply(source, "src/b.rs#L99".into()).1, None);
    }

    #[test]
    fn unsupported_fragments_do_not_change_the_clicked_destination() {
        for target in [
            "src/a.rs",
            "src/a.rs#L",
            "src/a.rs#L0",
            "src/a.rs#L+9",
            "src/a.rs#l2",
            "src/a.rs#L1C2",
            "src/a.rs#L2-L3",
            "a#L1#L2",
            "src/a.rs#L4294967296",
            "src/a.rs#L9944x",
            "src/a%23b.rs#L9",
            "a.rs?view#L1",
            "file:///a.rs#L1",
            "https://example.invalid/a.rs#L1",
            "cmd:a#L1",
            "#L99",
            "/a.rs#L9",
            "//host/a.rs#L1",
            "a/../b.rs#L2",
            "a\\b.rs#L2",
            "file#name.rs#L3",
        ] {
            assert_eq!(
                reply(&format!("[a]({target})"), target.into()),
                (target.into(), None)
            );
        }
    }

    #[test]
    fn an_image_reference_or_escaped_fragment_is_not_a_literal_link() {
        for source in [
            "![a](a.rs#L99)",
            "[a](a.rs#L99) ![image](a.rs#L99)",
            "[a][destination]\n\n[destination]: a.rs#L99",
            "[a](a.rs&#35;L99)",
            "[a](a.rs\\#L99)",
            "[a](<a.rs#L99>)",
            "a.rs#L99",
            "`[a](a.rs#L99)`",
            "[a](b.rs#L99)",
        ] {
            assert_eq!(reply(source, "a.rs#L99".into()).1, None);
        }
    }
}
