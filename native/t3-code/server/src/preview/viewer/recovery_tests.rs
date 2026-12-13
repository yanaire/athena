//! No WebSocket, account, listener or external page. Freeze ordinary
//! screencasting so a lost resize refresh is deterministic on all runners.
use super::*;
use crate::{Options, auth, server};

fn fixture(page: Option<Page>) -> Arc<Tab> {
    Arc::new(Tab {
        key: "resize".into(),
        thread: "local".into(),
        profile: String::new(),
        page,
        closed: CancellationToken::new(),
        frames: Frames::default(),
        data: Mutex::new(State {
            snapshot: json!({"viewport":{"_tag":"fill"}}),
            fill: (1280, 800),
            ..Default::default()
        }),
        mutate: AsyncMutex::new(()),
        notifications: broadcast::channel(16).0,
    })
}

fn dimensions(data: &[u8]) -> (u32, u32) {
    image::ImageReader::with_format(std::io::Cursor::new(data), image::ImageFormat::Jpeg)
        .into_dimensions()
        .unwrap()
}

async fn next(view: &mut BrowserView) -> BrowserEvent {
    tokio::time::timeout(Duration::from_secs(6), view.output.recv())
        .await
        .expect("no native frame after fill resize")
        .expect("viewer closed")
}

async fn expect_control(view: &mut BrowserView, control: &str) {
    loop {
        match next(view).await {
            BrowserEvent::Message(v) if v["type"] == "control" && v["controller"] == control => {
                return;
            }
            BrowserEvent::Message(v) => assert_ne!(v["type"], "error", "{v}"),
            BrowserEvent::Image(_) => panic!("image bypassed the acknowledgement gate"),
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_fill_recovers_after_resize_without_republishing_to_observers() -> Result<()> {
    if executable().is_none() {
        return Ok(());
    }
    let _slot = cdp::BROWSER_FIXTURE.lock().await;
    let tmp = tempfile::tempdir()?;
    let project = tmp.path().join("project");
    std::fs::create_dir_all(&project)?;
    let host = server::open_control(
        Options::new(project, tmp.path().join("profile")),
        String::new(),
        &auth::secret(),
        0,
        Default::default(),
    )?;
    let browser = Browser::launch(None, true).await?;
    let page = browser.page().await?;
    page.size(1280, 800, 1.).await?;
    let stale = Bytes::from(STANDARD.decode(page.capture("jpeg", Value::Null).await?)?);
    assert_eq!(dimensions(&stale), (1280, 800));
    let tab = fixture(Some(page));
    *tab.frames.active.lock().await = true;
    tab.frames.tx.send_replace(Some(stale.clone()));
    let mut view = connect(host, tab.clone(), Viewer::desktop(), None)?;
    loop {
        match next(&mut view).await {
            BrowserEvent::Image(data) => {
                assert_eq!(data, stale);
                break;
            }
            BrowserEvent::Message(v) => assert_ne!(v["type"], "error", "{v}"),
        }
    }
    view.input.send(json!({"type":"takeControl"})).await?;
    expect_control(&mut view, "you").await;
    tab.page()?.size(252, 413, 1.).await?;
    lock(&tab.data).fill = (252, 413);
    tab.signal(json!({"type":"viewport","width":252,"height":413}));
    // An old image remains in watch, and the ordinary post-resize
    // screenshot is deliberately missing. No second frame before ack.
    let owner = lock(&tab.data).owner.clone().unwrap();
    let BrowserEvent::Message(v) = next(&mut view).await else {
        panic!("image before viewport")
    };
    assert_eq!(v, json!({"type":"viewport","width":252,"height":413}));
    tokio::time::sleep(Duration::from_millis(300)).await;
    tab.signal(json!({"type":"control"}));
    expect_control(&mut view, "you").await;
    view.input.send(json!({"type":"ack"})).await?;
    let mut resized = true;
    loop {
        match next(&mut view).await {
            BrowserEvent::Image(data) => {
                assert!(resized);
                assert_eq!(dimensions(&data), (252, 413));
                break;
            }
            BrowserEvent::Message(v) => {
                assert_ne!(v["type"], "error", "{v}");
                if v["type"] == "viewport" {
                    resized = v["width"] == 252 && v["height"] == 413;
                }
            }
        }
    }
    assert_eq!(tab.frames.tx.borrow().as_ref(), Some(&stale));
    // A delayed pre-resize frame must not regress the native texture.
    tab.frames.tx.send_replace(Some(stale.clone()));
    view.input.send(json!({"type":"ack"})).await?;
    tokio::time::sleep(Duration::from_millis(80)).await;
    tab.signal(json!({"type":"control"}));
    expect_control(&mut view, "you").await;
    // Recovery never blocks the next normal frame or changes ownership.
    let current = Bytes::from(STANDARD.decode(tab.page()?.capture("jpeg", Value::Null).await?)?);
    tab.frames.tx.send_replace(Some(current.clone()));
    match next(&mut view).await {
        BrowserEvent::Image(data) => assert_eq!(data, current),
        BrowserEvent::Message(v) => panic!("unexpected event {v}"),
    }
    assert!(tab.owns(&owner));
    tab.closed.cancel();
    Ok(())
}

fn jpeg(w: u32, h: u32) -> Vec<u8> {
    let mut bytes = Vec::new();
    image::codecs::jpeg::JpegEncoder::new(&mut bytes)
        .encode_image(&image::RgbImage::new(w, h))
        .unwrap();
    bytes
}
#[test]
fn native_is_never_selected_by_serialized_options() {
    assert!(Viewer::desktop().native);
    assert!(!Viewer::default().native);
    assert!(
        !serde_json::from_value::<Viewer>(json!({"native":true,"interactive":true}))
            .unwrap()
            .native
    );
}
#[test]
fn zoom_and_orientation_changes_only_suppress_known_stale_frames() {
    let tab = fixture(None);
    tab.claim("mine", false).unwrap();
    let mut repair = recovery::Repair::default();
    // Unknown data preserves the normal decoder/error behavior.
    assert!(repair.forward(&tab, "mine", b"not jpeg"));
    assert!(repair.pending());
    assert!(repair.forward(&tab, "mine", &jpeg(128, 80)));
    assert!(!repair.pending());
    assert!(repair.forward(&tab, "mine", &jpeg(161, 100)));
    assert!(!repair.forward(&tab, "mine", &jpeg(162, 100)));
    let stale = jpeg(128, 80);
    lock(&tab.data).fill = (252, 413);
    repair.changed(&tab, "mine");
    assert!(repair.pending());
    assert!(repair.forward(&tab, "mine", &stale));
    assert!(repair.forward(&tab, "mine", &jpeg(126, 206)));
    assert!(!repair.pending());
    assert!(!repair.forward(&tab, "mine", &stale));
}
#[test]
fn loss_of_control_dialog_and_viewport_changes_cancel_work() {
    let tab = fixture(None);
    let mut repair = recovery::Repair::default();
    repair.changed(&tab, "mine");
    assert!(!repair.pending());
    tab.claim("mine", false).unwrap();
    repair.changed(&tab, "mine");
    assert!(repair.pending());
    tab.release("mine");
    tab.claim("mine", false).unwrap();
    assert!(!repair.current(&tab, "mine"));
    repair.changed(&tab, "mine");
    assert!(repair.current(&tab, "mine"));
    lock(&tab.data).dialog = json!({"message":"wait"});
    repair.changed(&tab, "mine");
    assert!(!repair.pending());
    lock(&tab.data).dialog = Value::Null;
    lock(&tab.data).inline = true;
    repair.changed(&tab, "mine");
    assert!(!repair.pending());
    lock(&tab.data).inline = false;
    lock(&tab.data).snapshot["viewport"]["_tag"] = json!("fixed");
    repair.changed(&tab, "mine");
    assert!(!repair.pending());
    lock(&tab.data).snapshot["viewport"]["_tag"] = json!("fill");
    repair.changed(&tab, "mine");
    assert!(repair.pending());
    tab.closed.cancel();
    repair.changed(&tab, "mine");
    assert!(!repair.pending());
}
#[tokio::test]
async fn failed_repair_never_rearms_on_each_bad_frame() {
    let tab = fixture(None);
    tab.claim("mine", false).unwrap();
    let mut repair = recovery::Repair::default();
    repair.changed(&tab, "mine");
    assert!(repair.pending());
    assert!(repair.next(&tab, "mine").await.is_none());
    let stale = jpeg(8, 16);
    for _ in 0..30 {
        assert!(repair.forward(&tab, "mine", &stale));
        assert!(!repair.pending());
    }
    lock(&tab.data).fill = (64, 80);
    repair.changed(&tab, "mine");
    assert!(repair.pending());
}

#[test]
fn healthy_frame_before_control_needs_no_capture() {
    let tab = fixture(None);
    let mut repair = recovery::Repair::default();
    assert!(repair.forward(&tab, "mine", &jpeg(160, 100)));
    tab.claim("mine", false).unwrap();
    repair.changed(&tab, "mine");
    assert!(!repair.pending());
    lock(&tab.data).fill = (640, 400);
    repair.changed(&tab, "mine");
    assert!(!repair.pending());
    assert!(!repair.forward(&tab, "mine", &jpeg(100, 160)));
    lock(&tab.data).fill = (252, 413);
    repair.changed(&tab, "mine");
    assert!(repair.pending());
    // Pausing drops the future. A fresh resume makes a new observation.
    repair = Default::default();
    assert!(!repair.pending());
    repair.changed(&tab, "mine");
    assert!(repair.pending());
    assert!(repair.forward(&tab, "mine", &jpeg(126, 206)));
    assert!(!repair.pending());
}
