use super::*;

fn target(service: &str) -> CloudPrompt {
    CloudPrompt {
        provider: service.into(),
        model: "speech".into(),
        environment: "work".into(),
        project: "demo".into(),
        thread: "first".into(),
        generation: 1,
        clock: (23, 7),
    }
}

fn ask(voice: &mut Voice) -> u64 {
    assert!(!voice.cloud_gate(Some(target("a")), None));
    assert!(voice.busy());
    voice.prompt_id
}

#[test]
fn only_the_current_confirmation_can_open_the_gate_once() {
    let mut voice = Voice::default();
    let id = ask(&mut voice);
    assert!(!voice.cloud_gate(Some(target("a")), None));
    assert!(voice.cloud_gate(Some(target("a")), Some(id)));
    assert!(!voice.cloud_gate(Some(target("a")), Some(id)));
    assert!(!voice.busy());
    let next = ask(&mut voice);
    assert!(!voice.cloud_gate(Some(target("a")), Some(id)));
    assert!(voice.cloud_gate(Some(target("a")), Some(next)));
}

#[test]
fn changed_or_unavailable_destination_never_authorizes_a_later_request() {
    let mut voice = Voice::default();
    for changed in [
        None,
        Some(target("b")),
        Some(CloudPrompt {
            model: "other".into(),
            ..target("a")
        }),
        Some(CloudPrompt {
            environment: "other".into(),
            ..target("a")
        }),
        Some(CloudPrompt {
            project: "other".into(),
            ..target("a")
        }),
        Some(CloudPrompt {
            thread: "other".into(),
            ..target("a")
        }),
        Some(CloudPrompt {
            generation: 2,
            ..target("a")
        }),
        Some(CloudPrompt {
            clock: (24, 7),
            ..target("a")
        }),
        Some(CloudPrompt {
            clock: (23, 8),
            ..target("a")
        }),
    ] {
        let id = ask(&mut voice);
        assert!(!voice.cloud_gate(changed, Some(id)));
        assert!(!voice.busy());
        assert!(!voice.cloud_gate(Some(target("a")), Some(id)));
        let next = ask(&mut voice);
        voice.leave_thread();
        let current = ask(&mut voice);
        assert!(!voice.cloud_gate(Some(target("a")), Some(next)));
        assert!(voice.cloud_gate(Some(target("a")), Some(current)));
    }
}

#[test]
fn switching_provider_then_cancelling_and_reopening_cannot_reuse_a_click() {
    use egui::{Event, Modifiers, PointerButton, Pos2, RawInput, Shape};
    let ctx = Context::default();
    let mut voice = Voice::default();
    let frame = |voice: &mut Voice, event: Option<(Pos2, bool)>| {
        let events = event.map_or_else(Vec::new, |(pos, pressed)| {
            vec![
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                },
            ]
        });
        let mut answer = None;
        let out = ctx.run(
            RawInput {
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| answer = voice.confirm_cloud(ui));
            },
        );
        assert!(out.platform_output.commands.is_empty());
        let find = |label: &str| {
            out.shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    Shape::Text(t) if t.galley.text() == label => {
                        Some(t.pos + t.galley.rect.center().to_vec2())
                    }
                    _ => None,
                })
                .unwrap()
        };
        (
            answer,
            find(tr("Start recording", "녹음 시작")),
            find(tr("Cancel", "취소")),
        )
    };
    let first = ask(&mut voice);
    let (_, start, _) = frame(&mut voice, None);
    assert!(frame(&mut voice, Some((start, true))).0.is_none());
    let answer = frame(&mut voice, Some((start, false))).0;
    assert_eq!(answer, Some(first));
    // The settings target changed between drawing A and applying the click.
    assert!(!voice.cloud_gate(Some(target("b")), answer));
    assert!(!voice.cloud_gate(Some(target("b")), None));
    let (_, _, cancel) = frame(&mut voice, None);
    assert!(frame(&mut voice, Some((cancel, true))).0.is_none());
    assert!(frame(&mut voice, Some((cancel, false))).0.is_none());
    assert!(!voice.busy());
    assert!(!voice.cloud_gate(Some(target("a")), Some(first)));

    ask(&mut voice);
    let (_, start, _) = frame(&mut voice, None);
    assert!(frame(&mut voice, Some((start, true))).0.is_none());
    voice.leave_thread();
    let id = ask(&mut voice);
    assert!(frame(&mut voice, Some((start, false))).0.is_none());
    assert!(voice.busy());
    assert!(frame(&mut voice, Some((start, true))).0.is_none());
    assert_eq!(frame(&mut voice, Some((start, false))).0, Some(id));
}
