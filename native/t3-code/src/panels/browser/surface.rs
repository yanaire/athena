//! The rendered page is a native egui texture. Keep JPEG decoding off
//! the UI thread and acknowledge a frame only after it was consumed.
use super::*;
use crate::locale::tr;
use egui::{
    ColorImage, Event, Key, PointerButton, Pos2, Rect, Sense, TextureHandle, TextureOptions,
};
use t3_server::{BrowserEvent, BrowserView};
use tokio::sync::mpsc;
enum Update {
    Image(ColorImage),
    Event(Value),
}

pub(crate) struct Surface {
    input: mpsc::Sender<Value>,
    output: mpsc::Receiver<Update>,
    texture: Option<TextureHandle>,
    size: egui::Vec2,
    measured: [u32; 2],
    drag: bool,
    pub control: Value,
    pub chooser: Value,
    pub error: String,
    pub focused: bool,
    pub zoom: f32,
    pub pending_prompt: String,
    pub menu: Value,
    pub downloads: Vec<Value>,
    pub app_request: Value,
    pub preferred_height: Option<f32>,
}

impl Surface {
    pub fn new(view: BrowserView, runtime: &tokio::runtime::Handle, ctx: &Context) -> Self {
        let BrowserView { input, mut output } = view;
        let (sender, rx) = mpsc::channel(10);
        let repaint = ctx.clone();
        runtime.spawn(async move {
            loop {
                let item = tokio::select! {_=sender.closed()=>break,item=output.recv()=>item};
                let update = match item {
                    Some(BrowserEvent::Message(v)) => Update::Event(v),
                    Some(BrowserEvent::Image(bytes)) => {
                        let Ok(img) =
                            image::load_from_memory_with_format(&bytes, image::ImageFormat::Jpeg)
                        else {
                            break;
                        };
                        let rgb = img.into_rgb8();
                        Update::Image(ColorImage::from_rgb(
                            [rgb.width() as usize, rgb.height() as usize],
                            &rgb,
                        ))
                    }
                    None => break,
                };
                if sender.send(update).await.is_err() {
                    break;
                }
                repaint.request_repaint();
            }
            repaint.request_repaint();
        });
        Self {
            input,
            output: rx,
            texture: None,
            size: vec2(1280., 800.),
            measured: [0, 0],
            drag: false,
            control: Value::Null,
            chooser: Value::Null,
            error: String::new(),
            focused: false,
            zoom: 1.,
            pending_prompt: String::new(),
            menu: Value::Null,
            downloads: Vec::new(),
            app_request: Value::Null,
            preferred_height: None,
        }
    }
    pub fn event(&self, v: Value) {
        let _ = self.input.try_send(v);
    }
    pub fn mine(&self) -> bool {
        self.control["controller"] == "you"
    }
    pub fn active(&self) -> bool {
        !self.output.is_closed()
    }
    fn in_sync(&self) -> bool {
        self.texture.as_ref().is_some_and(|t| {
            let wh = t.size_vec2();
            (wh.x / wh.y - self.size.x / self.size.y).abs() <= 0.012
        })
    }
    #[cfg(feature = "smoke")]
    pub fn report(&self) -> String {
        format!(
            "{} panel {:?} viewport {:?} image {:?} error {}",
            self.control["controller"],
            self.measured,
            self.size,
            self.texture.as_ref().map(TextureHandle::size),
            self.error
        )
    }
    #[cfg(feature = "smoke")]
    pub fn ready(&self) -> bool {
        self.measured[0] > 0
            && self.measured[0] as f32 == self.size.x
            && self.measured[1] as f32 == self.size.y
            && self.in_sync()
    }
    pub fn tick(&mut self, ctx: &Context) {
        while let Ok(next) = self.output.try_recv() {
            match next {
                Update::Image(rgb) => {
                    if let Some(t) = &mut self.texture {
                        t.set(rgb, TextureOptions::LINEAR);
                    } else {
                        self.texture =
                            Some(ctx.load_texture("browser", rgb, TextureOptions::LINEAR));
                    }
                    self.event(json!({"type":"ack"}));
                }
                Update::Event(value) => match s(&value, "type") {
                    "control" => {
                        if value["dialog"] != self.control["dialog"] {
                            self.pending_prompt = s(&value["dialog"], "defaultValue").into();
                        }
                        self.control = value;
                        if !self.mine() {
                            self.drag = false;
                            self.measured = [0, 0];
                        }
                    }
                    "clipboard" if self.mine() => ctx.copy_text(s(&value, "text").into()),
                    "viewport" => {
                        self.size = vec2(
                            value["width"].as_f64().unwrap_or(1.) as f32,
                            value["height"].as_f64().unwrap_or(1.) as f32,
                        )
                    }
                    "selectMenu" => self.menu = value,
                    "selectMenuClosed" if self.menu["id"] == value["id"] => self.menu = Value::Null,
                    "fileChooser" => self.chooser = value,
                    "fileChooserClosed" => self.chooser = Value::Null,
                    "download" => {
                        if !self.downloads.iter().any(|v| v["id"] == value["id"]) {
                            self.downloads.push(value);
                        }
                    }
                    "downloadSaved" => self.downloads.retain(|v| v["id"] != value["id"]),
                    "appRequest" => self.app_request = value,
                    "appRequestClosed" if value["key"] == self.app_request["key"] => {
                        self.app_request = Value::Null
                    }
                    "pageHeight" => {
                        self.preferred_height = value["height"].as_f64().map(|n| n as f32)
                    }
                    "error" => self.error = s(&value, "message").to_string(),
                    _ => {}
                },
            }
        }
    }
    pub fn files(&mut self, ui: &mut Ui) {
        if !self.mine() {
            return;
        }
        if self.chooser.is_object() {
            let multiple = self.chooser["multiple"] == true;
            Frame::new().fill(side()).corner_radius(8).inner_margin(10).show(ui,|ui|{
                ui.strong(tr(if multiple { "Send files to this page" } else { "Send a file to this page" }, "이 페이지에 파일 보내기"));
                if let Some(filter)=self.chooser["accept"].as_str().filter(|s|!s.is_empty()){caption(ui,filter);}
                ui.horizontal_wrapped(|ui|{
                    if ui.button(tr(if multiple { "Choose files…" } else { "Choose file…" }, "파일 선택…")).clicked(){
                        let picker=rfd::FileDialog::new();
                        let paths=if multiple{picker.pick_files()}else{picker.pick_file().map(|p|vec![p])};
                        if let Some(paths)=paths{
                            self.event(json!({"type":"nativeFiles","id":self.chooser["id"],"paths":paths}));
                        }
                    }
                    if ui.button(tr("Cancel", "취소")).clicked(){self.event(json!({"type":"nativeFiles","id":self.chooser["id"],"paths":[]}));}
                });
            });
        }
        if !self.downloads.is_empty() {
            let mut dismiss = None;
            egui::ScrollArea::vertical()
                .id_salt("browser-downloads")
                .max_height(80.)
                .show(ui, |ui| {
                    for (n, item) in self.downloads.iter().enumerate().rev() {
                        ui.horizontal_wrapped(|ui| {
                            let file = s(item, "fileName");
                            ui.label(file)
                                .on_hover_text(format!("{} B", item["sizeBytes"]));
                            if ui.small_button(tr("Save…", "저장…")).clicked()
                                && let Some(dest) =
                                    rfd::FileDialog::new().set_file_name(file).save_file()
                            {
                                self.event(
                                    json!({"type":"saveDownload","id":item["id"],"path":dest}),
                                );
                            }
                            if ui.small_button(tr("Close", "닫기")).clicked() {
                                dismiss = Some(n);
                            }
                        });
                    }
                });
            if let Some(n) = dismiss {
                self.downloads.remove(n);
            }
        }
    }
    pub fn dialog(&mut self, ui: &mut Ui) {
        if self.menu.is_object() && self.mine() {
            let mut picked = None;
            Frame::new()
                .fill(side())
                .corner_radius(8)
                .inner_margin(10)
                .show(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .max_height(178.)
                        .id_salt("page-options")
                        .show(ui, |ui| {
                            for (n, option) in rows(&self.menu, "options").iter().enumerate() {
                                ui.add_enabled_ui(option["disabled"] != true, |ui| {
                                    if ui
                                        .selectable_label(
                                            self.menu["selectedIndex"] == n,
                                            s(option, "label"),
                                        )
                                        .clicked()
                                    {
                                        picked = Some(n as i64);
                                    }
                                });
                            }
                        });
                    if ui.small_button(tr("Cancel", "취소")).clicked() {
                        picked = Some(-1);
                    }
                });
            if let Some(index) = picked {
                self.event(json!({"type":"selectMenu","id":self.menu["id"],"index":index}));
                self.menu = Value::Null;
            }
        }
        if self.control["dialog"].is_object() {
            let dialog = &self.control["dialog"].clone();
            Frame::new().fill(side()).corner_radius(8).inner_margin(10).show(ui,|ui|{
                ui.strong(tr("Message from this page", "웹페이지 메시지"));
                ui.label(s(dialog,"message"));
                if dialog["type"]=="prompt"{ui.text_edit_singleline(&mut self.pending_prompt);}
                ui.add_enabled_ui(self.mine(),|ui|{
                    ui.horizontal(|ui|{
                        for (accept,label) in [(false,tr("Cancel", "취소")),(true,tr("OK", "확인"))]{
                            if ui.button(label).clicked(){
                                self.event(json!({"type":"dialog","dialogId":dialog["dialogId"],"accept":accept,"promptText":self.pending_prompt}));
                            }
                        }
                    });
                });
            });
        }
    }
    pub fn show(&mut self, ui: &mut Ui, available: egui::Vec2, fill: bool) {
        let available = available.max(vec2(1., 1.));
        if self.mine() && fill {
            let measured = [available.x.round() as u32, available.y.round() as u32];
            if self.measured != measured {
                self.measured = measured;
                self.event(json!({"type":"resize","width":measured[0],"height":measured[1]}));
            }
        }
        let (slot, _) = ui.allocate_exact_size(available, Sense::hover());
        ui.painter().rect_filled(slot, 5, side());
        let scale = (available.x / self.size.x.max(1.)).min(available.y / self.size.y.max(1.));
        let rect = Rect::from_center_size(slot.center(), (self.size * scale).max(vec2(1., 1.)));
        if self.in_sync()
            && let Some(texture) = &self.texture
        {
            ui.painter().image(
                texture.id(),
                rect,
                Rect::from_min_max(Pos2::ZERO, egui::pos2(1., 1.)),
                egui::Color32::WHITE,
            );
        } else {
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                tr("Connecting…", "화면 연결 중…"),
                egui::FontId::proportional(13.),
                muted(),
            );
        }
        let response = ui.interact(
            rect,
            ui.auto_id_with("browser-surface"),
            Sense::click_and_drag(),
        );
        if response.clicked() || response.is_pointer_button_down_on() {
            response.request_focus();
        }
        self.focused = response.has_focus();
        if !self.mine() || !self.in_sync() {
            return;
        }
        let point = |pos: Pos2| ((pos - rect.min) / scale.max(0.01)) / self.zoom;
        let hover = response.hovered() || response.is_pointer_button_down_on();
        let mut cursor = ui
            .input(|i| i.pointer.hover_pos())
            .map(point)
            .unwrap_or_default();
        for event in ui.input(|i| i.events.clone()) {
            match event {
                Event::PointerButton {
                    pos,
                    button,
                    pressed,
                    modifiers,
                } if (hover && rect.contains(pos)) || !pressed && self.drag => {
                    if pressed {
                        response.request_focus();
                    }
                    let (key, bits) = match button {
                        PointerButton::Secondary => ("right", 2),
                        PointerButton::Middle => ("middle", 4),
                        _ => ("left", 1),
                    };
                    cursor = point(pos);
                    self.drag = pressed;
                    self.event(json!({"type":"mouse","button":key,"buttons":if pressed{bits}else{0},"modifiers":mods(modifiers),
                        "action":if pressed{"down"}else{"up"},"x":cursor.x,"y":cursor.y,"clickCount":if response.double_clicked(){2}else{1}}));
                }
                Event::PointerMoved(pos) if hover || self.drag => {
                    cursor = point(pos);
                    self.event(json!({"type":"mouse","action":"move","x":cursor.x,"y":cursor.y,
                        "button":if self.drag{"left"}else{"none"},"buttons":if self.drag{1}else{0}}));
                }
                Event::MouseWheel {
                    delta,
                    unit,
                    modifiers,
                } if hover => {
                    let factor = match unit {
                        egui::MouseWheelUnit::Point => 1.,
                        egui::MouseWheelUnit::Line => 30.,
                        egui::MouseWheelUnit::Page => self.size.y,
                    };
                    self.event(json!({"type":"wheel","x":cursor.x,"y":cursor.y,"deltaX":-factor*delta.x,"deltaY":-factor*delta.y,"modifiers":mods(modifiers)}));
                }
                Event::Text(text)
                | Event::Paste(text)
                | Event::Ime(egui::ImeEvent::Commit(text))
                    if self.focused =>
                {
                    self.event(json!({"type":"text","text":text}));
                }
                Event::Copy | Event::Cut if self.focused => {
                    let key = if matches!(event, Event::Copy) {
                        "c"
                    } else {
                        "x"
                    };
                    self.event(json!({"type":"key","key":key,"modifiers":2}));
                    self.event(json!({"type":"key","key":key,"action":"up","modifiers":2}));
                }
                Event::Key {
                    key,
                    pressed,
                    modifiers,
                    ..
                } if self.focused => {
                    let k = match key {
                        Key::ArrowDown => "ArrowDown",
                        Key::ArrowLeft => "ArrowLeft",
                        Key::ArrowUp => "ArrowUp",
                        Key::ArrowRight => "ArrowRight",
                        Key::Space => " ",
                        _ => key.name(),
                    };
                    if modifiers.command && matches!(key, Key::X | Key::C | Key::V) {
                        continue;
                    }
                    self.event(json!({"type":"key","key":k,"action":if pressed{"down"}else{"up"},"modifiers":mods(modifiers)}));
                }
                _ => {}
            }
        }
    }
}
fn mods(v: egui::Modifiers) -> u8 {
    u8::from(v.alt) | u8::from(v.ctrl) << 1 | u8::from(v.mac_cmd) << 2 | u8::from(v.shift) << 3
}

#[cfg(test)]
mod tests;
