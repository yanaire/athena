//! Keep consent to disconnect associated with the originally displayed
//! account. Exercise real egui responses only, without a workspace or RPC.
use super::*;
use crate::locale::{Language, activate};
use egui::{Event, PointerButton, Pos2};

fn sample(name: &str) -> Value {
    json!({"linked":true,"cloudUserId":name,"authorized":true,"origin":"local-instance"})
}

#[test]
fn identical_polls_preserve_the_prompt_but_account_and_request_replacement_do_not() {
    let mut page = Page::default();
    page.accept_info(sample("one"));
    page.confirm = true;
    page.logout = true;
    let mut same = sample("one");
    same["connectionCount"] = json!(3);
    page.accept_info(same);
    assert!(page.confirm && page.logout);
    page.accept_info(sample("two"));
    page.accept_info(sample("one"));
    assert!(!page.confirm && !page.logout);
    page.accept_info(json!({"hostRequest":{"requestId":"a","status":"pending"}}));
    page.intent.pressed = Some(egui::Id::new("cancel request"));
    page.accept_info(json!({"hostRequest":{"requestId":"b","status":"pending"}}));
    assert!(page.intent.pressed.is_none());
}

#[derive(Default)]
struct Dialog {
    ctx: Context,
    page: Page,
    scope: Option<egui::Id>,
}
impl Dialog {
    fn draw(&mut self, input: Option<(Pos2, bool)>) -> (Option<Request>, Vec<(String, Pos2)>) {
        let mut data = egui::RawInput::default();
        if let Some((pos, pressed)) = input {
            data.events = vec![
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    pressed,
                    button: PointerButton::Primary,
                    modifiers: Default::default(),
                },
            ];
        }
        let mut issued = None;
        let shown = self.ctx.run(data, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                self.page.observe(ui, self.scope);
                issued = self.page.disconnect(ui);
            });
        });
        let mut labels = vec![];
        for item in shown.shapes {
            if let egui::Shape::Text(t) = item.shape {
                labels.push((t.galley.text().to_owned(), t.pos + t.galley.size() * 0.5));
            }
        }
        (issued, labels)
    }
    fn press(&mut self, label: &str) -> Pos2 {
        assert!(self.draw(None).0.is_none());
        let (issued, labels) = self.draw(None);
        assert!(issued.is_none());
        let pos = labels
            .into_iter()
            .find(|(text, _)| text == label)
            .unwrap()
            .1;
        assert!(self.draw(Some((pos, true))).0.is_none());
        pos
    }
    fn arm(&mut self) {
        let pos = self.press("Disconnect account");
        assert!(self.draw(Some((pos, false))).0.is_none());
        assert!(self.page.confirm);
    }
}

#[test]
fn a_held_confirmation_does_not_move_to_a_new_or_returned_account() {
    activate(Language::English);
    let mut dialog = Dialog {
        scope: Some(egui::Id::new("first")),
        ..Default::default()
    };
    dialog.page.accept_info(sample("one"));
    for case in 0..3 {
        dialog.arm();
        let pos = dialog.press("Confirm disconnect");
        match case {
            0 => dialog.page.accept_info(sample("two")),
            1 => {
                dialog.page.accept_info(sample("one"));
                dialog.page.accept_info(sample("two"));
            }
            _ => dialog.scope = Some(egui::Id::new("second")),
        }
        assert!(dialog.draw(Some((pos, false))).0.is_none());
        assert!(!dialog.page.confirm);
    }
    dialog.arm();
    let pos = dialog.press("Confirm disconnect");
    assert_eq!(
        dialog.draw(Some((pos, false))).0,
        Some(("desktop.connect.disconnect", json!({})))
    );
}
