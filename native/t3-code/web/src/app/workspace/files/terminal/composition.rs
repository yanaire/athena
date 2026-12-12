//! The terminal's hidden textarea is an IME input buffer. Its preedit
//! text must never reach the PTY; compositionend may be the *only* commit.
use super::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

#[derive(Default)]
pub(super) struct Composition {
    active: Cell<bool>,
    // Some engines deliver one more composition input after compositionend.
    // Do not suppress a new ordinary input of the same Korean syllable.
    echo: RefCell<Option<(String, Timeout)>>,
}

impl Composition {
    pub(super) fn active(&self) -> bool {
        self.active.get()
    }

    pub(super) fn attach(
        self: &Rc<Self>,
        field: &HtmlTextAreaElement,
        send: Callback<String>,
    ) -> [EventListener; 2] {
        let start = self.clone();
        let end = self.clone();
        [
            EventListener::new(field, "compositionstart", move |_| {
                start.echo.take();
                start.active.set(true);
            }),
            EventListener::new(field, "compositionend", move |event| {
                end.active.set(false);
                let field = event.target_unchecked_into::<HtmlTextAreaElement>();
                // The last input mutation can trail compositionend. Its data is
                // authoritative: an empty commit cancels a still-visible preedit.
                let text = event
                    .dyn_ref::<web_sys::CompositionEvent>()
                    .and_then(|event| event.data())
                    .unwrap_or_else(|| field.value());
                field.set_value("");
                if text.is_empty() {
                    return;
                }
                let weak = Rc::downgrade(&end);
                let timeout = Timeout::new(100, move || {
                    if let Some(state) = weak.upgrade() {
                        state.echo.take();
                    }
                });
                end.echo.replace(Some((text.clone(), timeout)));
                send.emit(text);
            }),
        ]
    }

    pub(super) fn input(&self, event: InputEvent) -> Option<String> {
        if self.active() || event.is_composing() {
            return None;
        }
        let field = event.target_unchecked_into::<HtmlTextAreaElement>();
        let mut text = field.value();
        if text.is_empty() {
            text = event.data().unwrap_or_default();
        }
        field.set_value("");
        let echoed = self.echo.take().is_some_and(|(last, _)| {
            last == text
                && matches!(
                    event.input_type().as_str(),
                    "" | "insertFromComposition" | "insertCompositionText"
                )
        });
        (!echoed && !text.is_empty()).then_some(text)
    }
}
