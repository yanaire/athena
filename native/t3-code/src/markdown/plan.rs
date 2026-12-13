//! A simple first heading becomes the plan title. Never remove a rich
//! heading, an indented code block, or a reference definition to imitate it.
//! Actions continue to receive the complete original Markdown.
use super::*;

mod preview;

struct View<'a> {
    title: &'a str,
    body: &'a str,
}

fn leading(mut source: &str) -> Option<(&str, &str)> {
    loop {
        let (first, rest) = source.split_once('\n').unwrap_or((source, ""));
        if first.trim().is_empty() {
            if rest.is_empty() {
                return None;
            }
            source = rest;
            continue;
        }
        let raw = first.strip_suffix('\r').unwrap_or(first);
        let heading = raw.trim_start_matches(' ');
        if raw.len() - heading.len() > 3 {
            return None;
        }
        let line = heading.trim_start_matches('#');
        if !(1..=6).contains(&(heading.len() - line.len())) || !line.starts_with([' ', '\t']) {
            return None;
        }
        let line = line.trim_end_matches([' ', '\t']);
        let without = line.trim_end_matches('#');
        let title = if without.ends_with([' ', '\t']) {
            without
        } else {
            line
        }
        .trim();
        if title.is_empty()
            || title.contains(['\\', '*', '[', ']', '_', '~', '<', '>', '&', '\x60', '\r'])
        {
            return None;
        }
        return Some((title, rest));
    }
}

fn view(source: &str) -> View<'_> {
    let source = source.strip_prefix('\u{feff}').unwrap_or(source);
    let Some((title, body)) = leading(source) else {
        return View {
            title: tr("Proposed plan", "제안된 계획"),
            body: source,
        };
    };
    let body = match leading(body) {
        Some((heading, rest)) if heading.eq_ignore_ascii_case("summary") => rest,
        _ => body,
    };
    View { title, body }
}

// Heading extraction leaves the blank lines before the first paragraph.
// They have no glyphs, but they would invalidate the exact text-to-layout
// map. Never strip indentation or trim an unmapped code block or link.
fn displayed(source: &str) -> View<'_> {
    let mut plan = view(source);
    let body = plan.body.trim_start_matches(['\n', '\r']);
    let without_tail = body.trim_end_matches(['\n', '\r']);
    plan.body = if body[without_tail.len()..]
        .bytes()
        .filter(|c| *c == b'\n')
        .nth(1)
        .is_some()
        && reply_text(without_tail).is_some()
    {
        without_tail
    } else {
        body
    };
    plan
}

pub(crate) fn searchable(source: &str) -> Option<Cow<'_, str>> {
    if source.trim().is_empty() {
        return None;
    }
    let View { title, body } = displayed(source);
    if body.trim().is_empty() {
        return Some(Cow::Borrowed(title));
    }
    let text = reply_text(body)?;
    Some(Cow::Owned(format!("{title}\n{text}")))
}

pub(crate) fn show(
    ui: &mut Ui,
    source: &str,
    mut mark: Mark<'_>,
    owner: Option<egui::Id>,
    interactive: bool,
) -> Option<String> {
    let View { title, body } = displayed(source);
    let reveal = mark.selected();
    if mark.active() {
        let own = mark.take_paragraph(title, 0);
        marked_label(
            ui,
            Label::new(RichText::new(title).strong())
                .selectable(true)
                .wrap(),
            own,
        );
    } else {
        ui.strong(title);
    }
    if let Some(owner) = owner {
        preview::show(ui, source, body, owner, mark, reveal, interactive)
    } else {
        render_with_prose(ui, body, None, None, mark)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn blank_heading_separators_preserve_prose_and_do_not_trim_fenced_content() {
        let source = "# Summary of review\n\n## Summary\n\n첫 줄\n나중\n\n";
        assert_eq!(
            searchable(source).as_deref(),
            Some("Summary of review\n첫 줄 나중")
        );
        assert_eq!(
            displayed("# Plan\r\n\r\n~~~~\r\ncode\r\n\r\n").body,
            "~~~~\r\ncode\r\n\r\n"
        );
        assert_eq!(
            displayed("# Plan\n\n    indented code\n\n").body,
            "    indented code\n\n"
        );
    }
    #[test]
    fn an_ordinary_title_moves_once_without_rewriting_the_body() {
        let first = view("\n  # C# 작업 ###\r\n## SUMMARY\r\n\r\n**What**\r\n");
        assert_eq!(first.title, "C# 작업");
        assert_eq!(first.body, "\r\n**What**\r\n");
        for source in [
            "    # code",
            "###no delimiter",
            "  # **strong**",
            "####### title",
            "not a heading\n# Title",
            "# [title](file)",
            "## ###",
        ] {
            assert_eq!(view(source).body, source);
        }
        let source = "## Title\n## Summary extra\nNext\n";
        assert_eq!(view(source).body, "## Summary extra\nNext\n");
    }
}
