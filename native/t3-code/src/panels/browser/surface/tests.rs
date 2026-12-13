//! Drive the desktop JPEG decoder and surface without opening a browser,
//! granting control or talking to a server.
use super::*;
use crate::locale::{Language, activate};

fn frame(w: u32, h: u32) -> BrowserEvent {
    let mut bytes = Vec::new();
    image::codecs::jpeg::JpegEncoder::new(&mut bytes)
        .encode_image(&image::RgbImage::new(w, h))
        .unwrap();
    BrowserEvent::Image(bytes.into())
}

async fn queued(view: &Surface, count: usize) {
    tokio::time::timeout(Duration::from_secs(5), async {
        while view.output.len() < count {
            assert!(!view.output.is_closed());
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("desktop decoder stopped");
}

fn draw(ctx: &Context, view: &mut Surface, events: Vec<Event>) -> egui::FullOutput {
    let input = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(314., 499.))),
        events,
        ..Default::default()
    };
    ctx.run(input, |ctx| {
        view.tick(ctx);
        egui::CentralPanel::default().show(ctx, |ui| {
            view.show(ui, vec2(252., 413.), true);
        });
    })
}

fn label(output: &egui::FullOutput, text: &str) -> bool {
    output
        .shapes
        .iter()
        .any(|entry| matches!(&entry.shape,egui::Shape::Text(t) if t.galley.text()==text))
}

#[tokio::test]
async fn stale_frame_waits_in_both_languages_and_only_matching_frames_unlock_input() {
    let ctx = Context::default();
    let (input, mut actions) = mpsc::channel(8);
    let (send, output) = mpsc::channel(8);
    let mut view = Surface::new(
        BrowserView { input, output },
        &tokio::runtime::Handle::current(),
        &ctx,
    );
    send.send(BrowserEvent::Message(
        json!({"type":"control","controller":"you"}),
    ))
    .await
    .unwrap();
    send.send(BrowserEvent::Message(
        json!({"type":"viewport","width":252,"height":413}),
    ))
    .await
    .unwrap();
    send.send(frame(1280, 800)).await.unwrap();
    queued(&view, 3).await;
    assert!(actions.is_empty());
    activate(Language::English);
    assert!(label(&draw(&ctx, &mut view, vec![]), "Connecting…"));
    assert_eq!(actions.try_recv().unwrap(), json!({"type":"ack"}));
    assert_eq!(
        actions.try_recv().unwrap(),
        json!({"type":"resize","width":252,"height":413})
    );
    assert!(!view.in_sync());
    activate(Language::Korean);
    let pointer = || vec![Event::PointerMoved(egui::pos2(64., 75.))];
    let waiting = draw(&ctx, &mut view, pointer());
    activate(Language::English);
    assert!(label(&waiting, "화면 연결 중…"));
    assert!(actions.is_empty());
    send.send(frame(252, 413)).await.unwrap();
    queued(&view, 1).await;
    assert!(actions.is_empty());
    assert!(!label(&draw(&ctx, &mut view, pointer()), "Connecting…"));
    assert!(view.in_sync());
    assert_eq!(actions.try_recv().unwrap(), json!({"type":"ack"}));
    let moved = actions.try_recv().unwrap();
    assert_eq!(moved["type"], "mouse");
    assert_eq!(moved["action"], "move");
    assert!(actions.is_empty());
    send.send(BrowserEvent::Message(
        json!({"type":"control","controller":"another-viewer"}),
    ))
    .await
    .unwrap();
    queued(&view, 1).await;
    let _ = draw(&ctx, &mut view, pointer());
    assert!(actions.is_empty());
}
