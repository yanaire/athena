/// Visible, plain text only. Never fall back to a raw provider prompt for context records.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Body<'a> {
    Text(&'a str),
    Structured,
}

#[derive(Clone, Copy, Default)]
pub enum Creator<'a> {
    #[default]
    Human,
    Agent,
    ServerAgent,
    Scheduled,
    /// Already approved and incorporated in the transcript. Use the guest's own words.
    Guest {
        name: &'a str,
        words: &'a str,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role<'a> {
    User,
    Assistant,
    Guest { name: &'a str },
    Agent,
    T3Code,
    Automation,
}

#[derive(Clone, Copy)]
pub enum Sender<'a> {
    Assistant { streaming: bool, cancelled: bool },
    User { creator: Creator<'a>, steer: bool },
}

#[derive(Clone, Copy)]
pub struct Message<'a> {
    pub id: &'a str,
    pub sender: Sender<'a>,
    pub content: Body<'a>,
    pub attachments: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bubble<'a> {
    pub delivery: Option<super::Delivery>,
    pub role: Role<'a>,
    pub body: Body<'a>,
    pub attachments: bool,
    pub streaming: bool,
    pub steer: bool,
    pub grouped_with_previous: bool,
    pub grouped_with_next: bool,
    pub continues_steer: bool,
}

const ATTACHMENT_PROMPT: &str = "[User attached one or more files without additional text. Respond using the conversation context and the attached files.]";

// JS trim and \s include the BOM, but not the Unicode NEXT LINE control.
fn js_space(ch: char) -> bool {
    (ch.is_whitespace() && ch != '\u{0085}') || ch == '\u{feff}'
}

fn bootstrap(text: &str) -> bool {
    const PREFIX: &str = "Ultrathink:";
    let without_effort = text
        .split_at_checked(PREFIX.len())
        .filter(|(head, _)| head.eq_ignore_ascii_case(PREFIX))
        .map_or(text, |(_, tail)| tail.trim_start_matches(js_space));
    without_effort == ATTACHMENT_PROMPT
}

fn scheduled_id(id: &str) -> bool {
    let Some(id) = id.strip_prefix("scheduled-task-message:") else {
        return false;
    };
    let Some((prefix, "scheduled" | "manual")) = id.rsplit_once(':') else {
        return false;
    };
    prefix.rsplit_once(':').is_some_and(|(task, stamp)| {
        !task.is_empty()
            && !task.contains(['\r', '\n', '\u{2028}', '\u{2029}'])
            && !stamp.is_empty()
            && stamp.bytes().all(|b| b.is_ascii_digit())
    })
}

fn scheduled_body(text: &str) -> Option<&str> {
    let (line, rest) = text.split_once('\n')?;
    let name = line
        .strip_suffix('\r')
        .unwrap_or(line)
        .strip_prefix("[Triggered by schedule task: ")?
        .strip_suffix(']')?;
    if name.is_empty() || name.contains('\r') {
        return None;
    }
    rest.strip_prefix("\r\n")
        .or_else(|| rest.strip_prefix('\n'))
}

impl<'a> Message<'a> {
    pub(super) fn is_compaction(self) -> bool {
        matches!(self.sender, Sender::User { .. })
            && !self.attachments
            && self.has_compaction_text()
    }

    pub(super) fn has_compaction_text(self) -> bool {
        matches!(self.content, Body::Text(text) if text.trim_matches(js_space).eq_ignore_ascii_case("/compact"))
    }

    fn user_body(self, creator: Creator<'a>) -> (Role<'a>, Body<'a>) {
        match creator {
            Creator::Guest { name, words } => return (Role::Guest { name }, Body::Text(words)),
            Creator::Scheduled => return (Role::Automation, self.content),
            _ => {}
        }
        if let Body::Text(text) = self.content
            && (!matches!(creator, Creator::Human) || scheduled_id(self.id))
            && let Some(words) = scheduled_body(text)
        {
            return (Role::Automation, Body::Text(words));
        }
        let role = match creator {
            Creator::Agent => Role::Agent,
            Creator::ServerAgent => Role::T3Code,
            _ => Role::User,
        };
        let body = match self.content {
            Body::Text(text) if bootstrap(text) => Body::Text(""),
            body => body,
        };
        (role, body)
    }

    pub(super) fn present(self) -> Option<Bubble<'a>> {
        let (role, body, streaming, steer) = match self.sender {
            Sender::Assistant {
                streaming,
                cancelled,
            } => {
                if cancelled && self.content == Body::Text("") && !self.attachments {
                    return None;
                }
                (Role::Assistant, self.content, streaming, false)
            }
            Sender::User { creator, steer } => {
                let (role, body) = self.user_body(creator);
                (role, body, false, steer)
            }
        };
        Some(Bubble {
            delivery: None,
            role,
            body,
            streaming,
            steer,
            attachments: self.attachments,
            grouped_with_previous: false,
            grouped_with_next: false,
            continues_steer: false,
        })
    }
}
