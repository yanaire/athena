//! Offline stream controls. No runtime, recorder, device or filesystem is attached.
use super::*;
use crate::locale::{Language::*, activate};

fn labels(ctx: &egui::Context, view: &mut View, width: f32) -> Vec<String> {
    ctx.run(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 560.))),
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| view.paint(ui));
        },
    )
    .shapes
    .into_iter()
    .filter_map(|clip| match clip.shape {
        egui::Shape::Text(t) => Some(t.galley.job.text.clone()),
        _ => None,
    })
    .collect()
}

#[test]
fn stream_controls_retranslate_only_local_notices_and_never_send_input_on_redraw() {
    let ctx = egui::Context::default();
    let (input, mut received) = mpsc::channel(1);
    let (_frames, frames) = watch::channel(None);
    let (fail, results) = mpsc::channel(1);
    let (paused, _state) = watch::channel(false);
    let mut view = View {
        session: json!({"platform":"android"}),
        input,
        frames,
        results,
        texture: None,
        latest: None,
        gesture: None,
        text: String::new(),
        error: Some(Failure::Busy),
        paused,
    };
    let korean = "기기에서 이전 동작을 처리하고 있습니다.";
    for width in [340., 460.] {
        for (lang, required) in [
            (
                English,
                [
                    "Pause",
                    "Copy image",
                    "Save PNG",
                    "Home",
                    "Back",
                    "Delete",
                    "The device is still processing a previous action.",
                ],
            ),
            (
                Korean,
                [
                    "일시 정지",
                    "화면 복사",
                    "PNG 저장",
                    "홈",
                    "뒤로",
                    "삭제",
                    korean,
                ],
            ),
        ] {
            activate(lang);
            let seen = labels(&ctx, &mut view, width);
            for word in required {
                assert!(seen.iter().any(|s| s == word), "{word}: {seen:?}");
            }
        }
    }
    view.session["platform"] = json!("ios");
    view.text = "입력 전용".to_owned();
    activate(English);
    fail.try_send(korean.into()).unwrap();
    view.paused.send_replace(true);
    let seen = labels(&ctx, &mut view, 460.);
    assert!(seen.iter().any(|s| s == korean));
    assert!(seen.iter().any(|s| s == "Resume"));
    assert!(
        !seen
            .iter()
            .any(|s| matches!(s.as_str(), "Back" | "Enter" | "Delete"))
    );
    assert_eq!(view.text, "입력 전용");
    assert!(matches!(
        received.try_recv(),
        Err(mpsc::error::TryRecvError::Empty)
    ));
}
