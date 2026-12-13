use super::*;
pub(super) struct Actions {
    app: String,
    link: String,
    permission: String,
    push: String,
    lat: f64,
    lon: f64,
    location: bool,
}
impl Default for Actions {
    fn default() -> Self {
        Self {
            app: String::new(),
            link: String::new(),
            permission: "camera".into(),
            push: String::new(),
            lat: 0.,
            lon: 0.,
            location: false,
        }
    }
}
fn select(
    ui: &mut Ui,
    current: &Value,
    kind: &str,
    options: &[(&str, &str)],
    result: &mut Option<Value>,
) {
    ui.horizontal_wrapped(|ui| {
        for (key, label) in options {
            if ui.selectable_label(current == key, *label).clicked() {
                *result = Some(json!({"type":kind,"value":key}));
            }
        }
    });
}
impl Actions {
    pub fn show(
        &mut self,
        ui: &mut Ui,
        d: &Value,
        host: &Value,
        detail: &Value,
        busy: bool,
    ) -> Option<Value> {
        use crate::locale::{message, tr};
        let mut result = None;
        let settings = &detail["settings"];
        let ios = d["platform"] == "ios";
        let remote = matches!(s(host, "kind"), "simlock" | "eas");
        ui.set_width(ui.available_width());
        ui.add_space(7.);
        ui.horizontal_wrapped(|ui| {
            ui.strong(s(d, "name"));
            caption(
                ui,
                &format!("{} · {}", options::host_title(host), s(d, "version")),
            );
        });
        ui.add_enabled_ui(!busy,|ui|{
            ui.add_space(6.);
            ui.strong(tr("Appearance", "화면 모드"));
            select(ui,&settings["appearance"],"setAppearance",&[("light",tr("Light", "라이트")),("dark",tr("Dark", "다크"))],&mut result);
            if !remote{
                ui.strong(tr("Text size", "글자 크기"));
                select(ui,&settings["textSize"],"setTextSize",&[("small",tr("Small", "작게")),("default",tr("Default", "기본")),("large",tr("Large", "크게")),("extra-large",tr("Extra large", "더 크게"))],&mut result);
                if ios{
                    ui.strong(tr("Liquid Glass", "유리 효과"));
                    select(ui,&settings["liquidGlass"],"setLiquidGlass",&[("clear",tr("Clear", "투명")),("tinted",tr("Tinted", "색조"))],&mut result);
                    ui.strong(tr("Color filter", "색상 필터"));
                    select(ui,&settings["colorFilter"],"setColorFilter",&[("none",tr("None", "없음")),("grayscale",tr("Grayscale", "회색조")),("red-green",tr("Red / green (protanopia)", "적록")),("green-red",tr("Green / red (deuteranopia)", "녹적")),("blue-yellow",tr("Blue / yellow (tritanopia)", "청황"))],&mut result);
                }else{
                    ui.strong(tr("Orientation", "화면 방향"));
                    select(ui,&settings["orientation"],"setOrientation",&[("portrait",tr("Portrait", "세로")),("landscape_left",tr("Landscape left", "가로 왼쪽")),("portrait_upside_down",tr("Upside down", "거꾸로")),("landscape_right",tr("Landscape right", "가로 오른쪽"))],&mut result);
                }
                ui.horizontal_wrapped(|ui|{
                    for (key,label) in [("reduceMotion",tr("Reduce Motion", "동작 줄이기")),("increaseContrast",tr("Increase Contrast", "대비 높이기")),("reduceTransparency",tr("Reduce Transparency", "투명도 줄이기")),("showBorders",tr("Show Borders", "테두리 표시")),("voiceOver","VoiceOver"),("networkEnabled",tr("Network", "네트워크"))]{
                        if key!="reduceMotion"&&ios==(key=="networkEnabled"){continue;}
                        let mut on=settings[key].as_bool().unwrap_or(key=="networkEnabled");
                        if ui.checkbox(&mut on,label).changed(){result=Some(json!({"type":"setToggle","setting":key,"value":on}));}
                    }
                });
                if ios||d["physical"]!=true{
                    egui::CollapsingHeader::new(tr("Simulate location", "위치 시뮬레이션")).id_salt("위치 시뮬레이션").show(ui, |ui|{
                        let loc=&settings["location"];
                        if !self.location&&loc.is_object(){
                            self.lat=loc["latitude"].as_f64().unwrap_or(0.);self.lon=loc["longitude"].as_f64().unwrap_or(0.);
                        }
                        ui.horizontal_wrapped(|ui|{
                            ui.label(tr("Latitude", "위도"));
                            self.location|=ui.add(egui::DragValue::new(&mut self.lat).range(-90.0..=90.).speed(0.001).fixed_decimals(5)).changed();
                            ui.label(tr("Longitude", "경도"));
                            self.location|=ui.add(egui::DragValue::new(&mut self.lon).range(-180.0..=180.).speed(0.001).fixed_decimals(5)).changed();
                        });
                        ui.horizontal(|ui|{
                            if ui.button(tr("Set location", "위치 적용")).clicked(){result=Some(json!({"type":"setLocation","latitude":self.lat,"longitude":self.lon}));}
                            if ios&&ui.button(tr("Clear location", "위치 해제")).clicked(){result=Some(json!({"type":"clearLocation"}));}
                        });
                    });
                }
            }
            ui.add_space(4.);ui.separator();
            ui.strong(tr("Apps and deep links", "앱과 딥 링크"));
            if let Some(foreground)=detail["foregroundApp"]["id"].as_str()&&ui.link(message!("Foreground app  {foreground}", "현재 앱  {foreground}")).clicked(){self.app=foreground.to_string();}
            ui.add(egui::TextEdit::singleline(&mut self.link).hint_text(tr("URL or deep link", "URL 또는 딥 링크")).desired_width(f32::INFINITY));
            if ui.add_enabled(!self.link.trim().is_empty(),egui::Button::new(tr("Open link", "링크 열기"))).clicked(){
                result=Some(json!({"type":"openUrl","url":self.link.trim()}));
            }
            ui.add(egui::TextEdit::singleline(&mut self.app).hint_text(if ios{tr("Bundle ID", "번들 ID")}else{tr("Package ID", "패키지 ID")}).desired_width(f32::INFINITY));
            ui.add_enabled_ui(!self.app.trim().is_empty(),|ui|{
                ui.horizontal(|ui|{
                    for (kind,label) in [("launchApp",tr("Launch app", "앱 실행")),("terminateApp",tr("Terminate app", "앱 종료"))]{
                        if ui.button(label).clicked(){result=Some(json!({"type":kind,"appId":self.app.trim()}));}
                    }
                });
                if remote{return;}
                egui::CollapsingHeader::new(tr("App permissions", "앱 권한")).id_salt("앱 권한").show(ui, |ui|{
                    ui.horizontal_wrapped(|ui|{
                        for (key,label) in [("camera",tr("Camera", "카메라")),("microphone",tr("Microphone", "마이크")),("location",tr("Location", "위치")),("photos",tr("Photos", "사진")),("calendar",tr("Calendar", "캘린더")),
                            ("contacts",tr("Contacts", "연락처")),("notifications",tr("Notifications", "알림")),("motion", tr(if ios { "Motion" } else { "Physical activity" }, "동작")),("reminders",tr("Reminders", "미리 알림")),("faceid","Face ID"),("media-library",tr("Media library", "미디어"))]{
                            if ios||!matches!(key,"reminders"|"faceid"|"media-library"){ui.selectable_value(&mut self.permission,key.into(),label);}
                        }
                    });
                    ui.separator();
                    ui.horizontal_wrapped(|ui|{
                        for (choice,label) in [("grant",tr("Grant", "허용")),("revoke",tr("Revoke", "차단")),("reset",tr("Reset", "초기화"))]{
                            if (ios||choice!="reset")&&ui.button(label).clicked(){
                                result=Some(json!({"type":"setPermission","appId":self.app.trim(),"permission":self.permission,"decision":choice}));
                            }
                        }
                    });
                });
                if ios{
                    egui::CollapsingHeader::new(tr("Test push notification", "푸시 알림 테스트")).id_salt("푸시 알림 테스트").show(ui, |ui|{
                        ui.add(egui::TextEdit::multiline(&mut self.push).desired_rows(3).hint_text(tr("Alert text or JSON", "알림 내용 또는 JSON")));
                        if ui.add_enabled(!self.push.trim().is_empty(),egui::Button::new(tr("Send notification to device", "기기에 알림 보내기"))).clicked(){
                            result=Some(json!({"type":"sendPush","appId":self.app.trim(),"payload":self.push}));
                        }
                    });
                }
            });
        });
        result
    }
}
