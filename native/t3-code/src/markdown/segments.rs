//! Map only blocks whose inline text is rendered literally into native
//! selectable labels. Generated numbering, quote chrome, and link targets
//! are not searchable. Never publish a partial mapping of a mixed answer.
use super::{options, web_link};
use pulldown_cmark::{Event, LinkType, Parser, Tag, TagEnd};

pub(super) fn literal(raw: &str, span: &str) -> bool {
    let ticks = raw.len() - raw.trim_start_matches('`').len();
    let edge = &raw[..ticks];
    !(ticks == 0
        || span.trim().is_empty()
        || span.contains(['/', '\\', ':', '#'])
        || raw.strip_prefix(edge).and_then(|s| s.strip_suffix(edge)) != Some(span))
}

pub(super) fn structured(source: &str, completed: bool) -> Option<String> {
    let mut containers = 0_usize;
    let mut text = String::new();
    let mut label = None;
    let mut boundary = false;
    for (event, range) in Parser::new_ext(source, options()).into_offset_iter() {
        // Same top-level restriction as the alert renderer. A nested or
        // unconfirmed marker must never yield a partial result for this reply.
        match &event {
            Event::Start(Tag::BlockQuote(Some(kind)))
                if !completed
                    || containers != 0
                    || !super::alert::marker(*kind, source.get(range.clone())?) =>
            {
                return None;
            }
            Event::Start(Tag::BlockQuote(_) | Tag::List(_)) => containers += 1,
            Event::End(TagEnd::BlockQuote(_) | TagEnd::List(_)) => {
                containers = containers.checked_sub(1)?
            }
            _ => {}
        }
        // Mirror Block::flush, including tight lists with no paragraph tags.
        // A newline separates labels in the index, never in the visual span.
        let span = match event {
            Event::Start(Tag::Heading { .. } | Tag::Item | Tag::List(_) | Tag::BlockQuote(_))
            | Event::End(
                TagEnd::Heading(_)
                | TagEnd::Item
                | TagEnd::List(_)
                | TagEnd::BlockQuote(_)
                | TagEnd::Paragraph,
            ) => {
                boundary = !text.is_empty();
                continue;
            }
            Event::Start(Tag::Paragraph | Tag::Strong | Tag::Emphasis | Tag::Strikethrough)
            | Event::End(TagEnd::Strong | TagEnd::Emphasis | TagEnd::Strikethrough) => continue,
            Event::Start(Tag::Link {
                link_type: LinkType::Inline,
                dest_url,
                ..
            }) if label.is_none() && web_link(&dest_url) => {
                label = Some(false);
                continue;
            }
            Event::End(TagEnd::Link) if label.take()? => continue,
            Event::Text(value) if source.get(range.clone())? == value.as_ref() => value,
            Event::Code(value) if literal(source.get(range.clone())?, &value) => value,
            Event::SoftBreak => " ".into(),
            _ => return None,
        };
        if boundary {
            text.push('\n');
            boundary = false;
        }
        if let Some(got) = &mut label {
            *got |= !span.trim().is_empty();
        }
        text.push_str(&span);
    }
    (label.is_none() && !text.trim().is_empty()).then_some(text)
}
