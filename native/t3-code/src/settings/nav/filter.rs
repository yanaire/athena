//! Only index public labels. Never read profile values or share the shortcut
//! editor's query; typing in this filter must not open a page.
use super::{Icon, Id, LABELS, Sense, Ui, WidgetInfo, WidgetType, clicked, font, theme, tr, vec2};
use egui::{Context, Event, ImeEvent, Key, Modifiers, Rect, TextEdit, Vec2};

fn id() -> Id {
    Id::new("preferences-section-filter")
}

#[derive(Clone, Default)]
struct Input {
    query: String,
    page: usize,
    composing: bool,
    blocked_press: bool,
}

pub(in crate::settings) fn clear(ctx: &Context) {
    let field = id();
    if ctx.data_mut(|d| d.remove_temp::<Input>(field)).is_some() {
        ctx.data_mut(|d| d.remove::<egui::text_edit::TextEditState>(field));
        ctx.memory_mut(|m| m.surrender_focus(field));
    }
}

pub(super) struct Filter {
    sections: [bool; LABELS.len()],
    pub(super) blocked: bool,
    pub(super) changed: bool,
}

impl Filter {
    pub(super) fn matches(&self, tab: usize) -> bool {
        self.sections[tab]
    }
}

// Section hits still win, including partial names such as "shortcut".
// As in settingsSearch.ts, every token must belong to ONE option. Only
// index controls that are always present on the two native pages.
fn sections(query: &str) -> [bool; LABELS.len()] {
    let needle = query.trim().to_ascii_lowercase();
    if needle.is_empty() {
        return [true; LABELS.len()];
    }
    let mut found =
        LABELS.map(|(en, ko)| en.to_ascii_lowercase().contains(&needle) || ko.contains(&needle));
    if !found.contains(&true) {
        let matches = |option: &str| needle.split_whitespace().all(|word| option.contains(word));
        found[0] = [
            "thread notifications response finishes background 대화 알림 스레드 응답 완료",
            "interface language english korean locale 언어 영어 한국어 로캘",
            "send shortcut shift + enter return multiline new line 전송 단축키 보내기 여러 줄 줄바꿈",
        ].into_iter().any(matches);
        found[4] = [
            "themes color scheme system light dark mode 테마 색 구성표 시스템 밝게 어둡게 라이트 다크 모드",
            "accent color 강조색",
            "zoom 화면 배율",
            "terminal font size 터미널 글꼴 크기",
            "chat width default wide full width messages composer 대화 폭 기본 넓게 전체 채팅 너비 메시지 입력창",
            "group threads by project sidebar 프로젝트별로 대화 묶기 사이드바 그룹화",
            "compact sidebar 간결한 사이드바",
            "default diff file state collapsed expanded changes 변경 파일 기본 상태 접힘 펼침",
        ].into_iter().any(matches);
    }
    found
}

pub(super) fn show(ui: &mut Ui, active: usize) -> Filter {
    let field = id();
    let mut state = ui.data(|d| d.get_temp::<Input>(field)).unwrap_or_default();
    if state.page != active {
        clear(ui.ctx());
        state = Input {
            page: active,
            ..Default::default()
        };
    }
    let owned = ui.memory(|m| m.has_focus(field) || m.had_focus_last_frame(field));
    let (reserved, down, repeat) = ui.input(|i| {
        let mut reserved = state.composing || !i.focused;
        let mut repeat = false;
        for event in &i.events {
            match event {
                Event::Ime(ImeEvent::Preedit(text)) => {
                    state.composing = owned && !text.is_empty();
                    reserved |= state.composing;
                }
                Event::Ime(ImeEvent::Disabled) => state.composing = false,
                Event::Ime(ImeEvent::Commit(_)) => {
                    state.composing = false;
                    reserved |= owned;
                }
                Event::Key {
                    key: Key::Escape,
                    pressed: true,
                    repeat: true,
                    ..
                } => repeat = true,
                _ => {}
            }
        }
        (reserved, i.pointer.primary_down(), repeat)
    });
    let mut changed = false;
    if owned
        && (reserved || repeat || !state.query.is_empty())
        && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape))
    {
        if !reserved && !repeat {
            state.query.clear();
            changed = true;
        }
        ui.memory_mut(|m| m.request_focus(field));
    }
    let (_, row) = ui.allocate_space(vec2(ui.available_width(), 32.));
    let mut edit = row;
    edit.min.x += 28.;
    edit.max.x -= 28.;
    let p = ui.painter();
    if ui.memory(|m| m.has_focus(field)) || ui.rect_contains_pointer(row) {
        p.rect_filled(row, 6, theme::surface());
    }
    theme::icon(
        ui,
        row.left_center() + vec2(16., 0.),
        Icon::Search,
        theme::muted(),
    );
    let response = ui.place(
        edit,
        TextEdit::singleline(&mut state.query)
            .id(field)
            .frame(false)
            .font(font(p, 14., true))
            .desired_width(f32::INFINITY)
            .hint_text(tr("Search sections", "항목 검색"))
            .char_limit(96)
            .return_key(None),
    );
    // Enter in this filter never opens a section or submits a form behind it.
    if response.has_focus() {
        ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
    }
    changed |= response.changed();
    if !response.has_focus() {
        state.composing = false;
    }
    // The IME may commit on pointer-down. Its matching release must not open
    // whichever section moved underneath the pointer in the meantime.
    let blocked = reserved || changed || state.blocked_press;
    state.blocked_press = blocked && down;
    if !state.query.is_empty() {
        let close = Rect::from_center_size(row.right_center() - vec2(14., 0.), Vec2::splat(24.));
        let name = tr("Clear search", "검색 지우기");
        let clear = ui
            .interact(close, field.with("clear"), Sense::click())
            .on_hover_text(name);
        clear.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), name));
        if clear.hovered() || clear.has_focus() {
            ui.painter().rect_filled(close, 5, theme::hover_fill());
        }
        theme::icon(ui, close.center(), Icon::Close, theme::muted());
        if !blocked && clicked(&clear) {
            state.query.clear();
            changed = true;
            response.request_focus();
        }
    }
    let sections = sections(&state.query);
    ui.data_mut(|d| d.insert_temp(field, state));
    Filter {
        sections,
        blocked: blocked || changed,
        changed,
    }
}
