use super::*;
use crate::locale::tr;
use egui::{ColorImage, Pos2, Rect, Sense, TextureHandle, TextureOptions};
use std::{sync::Arc, time::Instant};
use tokio::sync::{mpsc, watch};

struct FrameData {
    image: ColorImage,
    png: Vec<u8>,
}
// Local notices follow the current UI language. Messages from a device or
// the host are opaque, even when completely identical to a local notice.
enum Failure {
    Busy,
    Message(String),
}

impl Failure {
    fn label(&self) -> &str {
        match self {
            Self::Busy => tr(
                "The device is still processing a previous action.",
                "기기에서 이전 동작을 처리하고 있습니다.",
            ),
            Self::Message(text) => text,
        }
    }
}

pub(super) struct View {
    pub session: Value,
    input: mpsc::Sender<Value>,
    frames: watch::Receiver<Option<Result<Arc<FrameData>, String>>>,
    results: mpsc::Receiver<String>,
    texture: Option<TextureHandle>,
    latest: Option<Arc<FrameData>>,
    gesture: Option<(Pos2, Instant)>,
    text: String,
    error: Option<Failure>,
    paused: watch::Sender<bool>,
}
impl View {
    pub fn new(session: Value, jobs: &crate::jobs::Jobs, ctx: &Context) -> Self {
        let (input, mut commands) = mpsc::channel::<Value>(16);
        let (send, results) = mpsc::channel(8);
        let (send_frame, frames) = watch::channel(None);
        let (paused, mut pause) = watch::channel(false);
        let mut config = jobs.workspace.device_changes();
        let workspace = jobs.workspace.clone();
        let target = session.clone();
        let repaint = ctx.clone();
        jobs.runtime.spawn(async move {
            loop {
                if *pause.borrow_and_update() {
                    if pause.changed().await.is_err() {
                        return;
                    }
                    continue;
                }
                let shot = tokio::select! {
                    _=send_frame.closed()=>return,
                    data=workspace.device_frame(&target)=>data,
                };
                let data = tokio::task::spawn_blocking(move || -> anyhow::Result<_> {
                    let png = shot?;
                    let pixels =
                        image::load_from_memory_with_format(&png, image::ImageFormat::Png)?
                            .to_rgb8();
                    let image = ColorImage::from_rgb(
                        [pixels.width() as usize, pixels.height() as usize],
                        &pixels,
                    );
                    Ok(Arc::new(FrameData { image, png }))
                })
                .await;
                let Ok(data) = data else {
                    return;
                };
                let delay = if data.is_ok() { 160 } else { 1600 };
                if send_frame
                    .send(Some(data.map_err(|e| e.to_string())))
                    .is_err()
                {
                    return;
                }
                repaint.request_repaint();
                tokio::select! {
                    _=send_frame.closed()=>return,
                    _=pause.changed()=>{},
                    _=config.changed()=>{},
                    _=tokio::time::sleep(Duration::from_millis(delay))=>{}
                }
            }
        });
        let workspace = jobs.workspace.clone();
        let repaint = ctx.clone();
        let target = session.clone();
        jobs.runtime.spawn(async move {
            while let Some(mut event) = commands.recv().await {
                if commands.is_closed() {
                    return;
                }
                for key in ["threadId", "deviceId", "hostId"] {
                    event[key] = target[key].clone();
                }
                if let Err(err) = workspace.call("desktop.device.input", event).await {
                    let _ = send.try_send(err.to_string());
                    repaint.request_repaint();
                }
            }
        });
        Self {
            session,
            input,
            frames,
            results,
            texture: None,
            latest: None,
            gesture: None,
            text: String::new(),
            error: None,
            paused,
        }
    }
    fn dispatch(&mut self, v: Value) {
        if self.input.try_send(v).is_err() {
            self.error = Some(Failure::Busy);
        }
    }
    pub fn ready(&self) -> bool {
        self.texture.is_some()
    }
    fn read(&mut self, ctx: &Context) {
        if self.frames.has_changed().unwrap_or(false)
            && let Some(result) = self.frames.borrow_and_update().clone()
        {
            match result {
                Ok(frame) => {
                    if let Some(texture) = self.texture.as_mut() {
                        texture.set(frame.image.clone(), TextureOptions::LINEAR);
                    } else {
                        self.texture = Some(ctx.load_texture(
                            "device-stream",
                            frame.image.clone(),
                            TextureOptions::LINEAR,
                        ));
                    }
                    self.latest = Some(frame);
                }
                Err(e) => {
                    self.error = Some(Failure::Message(e));
                    self.texture = None;
                }
            }
        }
        while let Ok(e) = self.results.try_recv() {
            self.error = Some(Failure::Message(e));
        }
    }
    pub fn paint(&mut self, ui: &mut Ui) {
        self.read(ui.ctx());
        if let Some(label) = self
            .error
            .as_ref()
            .map(Failure::label)
            .filter(|s| !s.is_empty())
        {
            let dismiss = ui
                .horizontal_wrapped(|ui| {
                    let clicked = button(ui, Icon::Close, "", false).clicked();
                    if !clicked {
                        ui.colored_label(error_color(), label);
                    }
                    clicked
                })
                .inner;
            if dismiss {
                self.error = None;
            }
        }
        let paused = *self.paused.borrow();
        ui.horizontal_wrapped(|ui| {
            if ui
                .button(if paused {
                    tr("Resume", "재생")
                } else {
                    tr("Pause", "일시 정지")
                })
                .clicked()
            {
                self.paused.send_replace(!paused);
            }
            if ui
                .add_enabled(
                    self.ready(),
                    egui::Button::new(tr("Copy image", "화면 복사")),
                )
                .clicked()
                && let Some(frame) = &self.latest
            {
                ui.ctx().copy_image(frame.image.clone());
            }
            if ui
                .add_enabled(self.ready(), egui::Button::new(tr("Save PNG", "PNG 저장")))
                .clicked()
                && let Some(frame) = &self.latest
                && let Some(path) = rfd::FileDialog::new()
                    .set_file_name("device.png")
                    .add_filter("PNG", &["png"])
                    .save_file()
                && let Err(e) = std::fs::write(path, &frame.png)
            {
                self.error = Some(Failure::Message(e.to_string()));
            }
            if let Some(t) = &self.texture {
                ui.small(format!("{} × {}", t.size()[0], t.size()[1]));
            }
        });
        ui.add_space(5.);
        let size = vec2(
            ui.available_width().max(1.),
            (ui.available_height() - 78.).max(106.),
        );
        let (area, _) = ui.allocate_exact_size(size, Sense::hover());
        ui.painter().rect_filled(area, 9, canvas());
        if let Some(texture) = &self.texture {
            let original = texture.size_vec2();
            let ratio = ((area.width() - 12.) / original.x)
                .min((area.height() - 12.) / original.y)
                .max(0.01);
            let screen = Rect::from_center_size(area.center(), original * ratio);
            ui.painter()
                .rect_filled(screen.expand(3.), 6, egui::Color32::BLACK);
            ui.painter().image(
                texture.id(),
                screen,
                Rect::from_min_max(Pos2::ZERO, egui::pos2(1., 1.)),
                egui::Color32::WHITE,
            );
            let hit = ui
                .interact(screen, ui.id().with("device"), Sense::click_and_drag())
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            let coords = |pos: Pos2| {
                let p = (pos - screen.min) / ratio;
                (
                    p.x.clamp(0., original.x - 1.) as u32,
                    p.y.clamp(0., original.y - 1.) as u32,
                )
            };
            if !paused {
                if hit.clicked()
                    && let Some(pos) = hit.interact_pointer_pos()
                {
                    let (x, y) = coords(pos);
                    self.dispatch(json!({"type":"tap","x":x,"y":y}));
                }
                if hit.drag_started()
                    && let Some(start) = ui.input(|i| i.pointer.press_origin())
                {
                    self.gesture = Some((start, Instant::now()));
                }
                if hit.drag_stopped()
                    && let Some((start, time)) = self.gesture.take()
                    && let Some(end) = hit.interact_pointer_pos()
                {
                    let (x, y) = coords(start);
                    let (dx, dy) = coords(end);
                    self.dispatch(json!({"type":"swipe","x":x,"y":y,"endX":dx,"endY":dy,"duration":time.elapsed().as_millis().min(5000) as u64}));
                }
            }
        } else {
            ui.put(area, egui::Spinner::new());
        }
        ui.add_space(4.);
        ui.add_enabled_ui(!paused && self.ready(), |ui| {
            ui.horizontal_wrapped(|ui| {
                for (key, name) in [
                    ("home", tr("Home", "홈")),
                    ("back", tr("Back", "뒤로")),
                    ("enter", "Enter"),
                    ("delete", tr("Delete", "삭제")),
                ] {
                    if self.session["platform"] == "ios" && key != "home" {
                        continue;
                    }
                    if ui.button(name).clicked() {
                        self.dispatch(json!({"type":"key","key":key}));
                    }
                }
            });
            ui.horizontal(|ui| {
                let input = ui.add(
                    egui::TextEdit::singleline(&mut self.text)
                        .hint_text(tr("Enter text for the device", "기기에 텍스트 입력"))
                        .desired_width((ui.available_width() - 56.).max(70.)),
                );
                if (input.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))
                    || button(ui, Icon::Send, "", false)
                        .on_hover_text(tr("Send to device", "기기에 입력"))
                        .clicked())
                    && !self.text.is_empty()
                {
                    let text = std::mem::take(&mut self.text);
                    self.dispatch(json!({"type":"text","text":text}));
                }
            });
        });
    }
}

#[cfg(test)]
mod tests;
