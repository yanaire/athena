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
        let mut result = None;
        let settings = &detail["settings"];
        let ios = d["platform"] == "ios";
        let remote = matches!(s(host, "kind"), "simlock" | "eas");
        ui.set_width(ui.available_width());
        ui.add_space(7.);
        ui.horizontal_wrapped(|ui| {
            ui.strong(s(d, "name"));
            caption(ui, &format!("{} · {}", host_name(host), s(d, "version")));
        });
        ui.add_enabled_ui(!busy,|ui|{
            ui.add_space(6.);
            ui.strong("화면 모드");
            select(ui,&settings["appearance"],"setAppearance",&[("light","라이트"),("dark","다크")],&mut result);
            if !remote{
                ui.strong("글자 크기");
                select(ui,&settings["textSize"],"setTextSize",&[("small","작게"),("default","기본"),("large","크게"),("extra-large","더 크게")],&mut result);
                if ios{
                    ui.strong("유리 효과");
                    select(ui,&settings["liquidGlass"],"setLiquidGlass",&[("clear","투명"),("tinted","색조")],&mut result);
                    ui.strong("색상 필터");
                    select(ui,&settings["colorFilter"],"setColorFilter",&[("none","없음"),("grayscale","회색조"),("red-green","적록"),("green-red","녹적"),("blue-yellow","청황")],&mut result);
                }else{
                    ui.strong("화면 방향");
                    select(ui,&settings["orientation"],"setOrientation",&[("portrait","세로"),("landscape_left","가로 왼쪽"),("portrait_upside_down","거꾸로"),("landscape_right","가로 오른쪽")],&mut result);
                }
                ui.horizontal_wrapped(|ui|{
                    for (key,label) in [("reduceMotion","동작 줄이기"),("increaseContrast","대비 높이기"),("reduceTransparency","투명도 줄이기"),("showBorders","테두리 표시"),("voiceOver","VoiceOver"),("networkEnabled","네트워크")]{
                        if key!="reduceMotion"&&ios==(key=="networkEnabled"){continue;}
                        let mut on=settings[key].as_bool().unwrap_or(key=="networkEnabled");
                        if ui.checkbox(&mut on,label).changed(){result=Some(json!({"type":"setToggle","setting":key,"value":on}));}
                    }
                });
                if ios||d["physical"]!=true{
                    ui.collapsing("위치 시뮬레이션",|ui|{
                        let loc=&settings["location"];
                        if !self.location&&loc.is_object(){
                            self.lat=loc["latitude"].as_f64().unwrap_or(0.);self.lon=loc["longitude"].as_f64().unwrap_or(0.);
                        }
                        ui.horizontal_wrapped(|ui|{
                            ui.label("위도");
                            self.location|=ui.add(egui::DragValue::new(&mut self.lat).range(-90.0..=90.).speed(0.001).fixed_decimals(5)).changed();
                            ui.label("경도");
                            self.location|=ui.add(egui::DragValue::new(&mut self.lon).range(-180.0..=180.).speed(0.001).fixed_decimals(5)).changed();
                        });
                        ui.horizontal(|ui|{
                            if ui.button("위치 적용").clicked(){result=Some(json!({"type":"setLocation","latitude":self.lat,"longitude":self.lon}));}
                            if ios&&ui.button("위치 해제").clicked(){result=Some(json!({"type":"clearLocation"}));}
                        });
                    });
                }
            }
            ui.add_space(4.);ui.separator();
            ui.strong("앱과 딥 링크");
            if let Some(foreground)=detail["foregroundApp"]["id"].as_str()&&ui.link(format!("현재 앱  {foreground}")).clicked(){self.app=foreground.to_string();}
            ui.add(egui::TextEdit::singleline(&mut self.link).hint_text("URL 또는 딥 링크").desired_width(f32::INFINITY));
            if ui.add_enabled(!self.link.trim().is_empty(),egui::Button::new("링크 열기")).clicked(){
                result=Some(json!({"type":"openUrl","url":self.link.trim()}));
            }
            ui.add(egui::TextEdit::singleline(&mut self.app).hint_text(if ios{"번들 ID"}else{"패키지 ID"}).desired_width(f32::INFINITY));
            ui.add_enabled_ui(!self.app.trim().is_empty(),|ui|{
                ui.horizontal(|ui|{
                    for (kind,label) in [("launchApp","앱 실행"),("terminateApp","앱 종료")]{
                        if ui.button(label).clicked(){result=Some(json!({"type":kind,"appId":self.app.trim()}));}
                    }
                });
                if remote{return;}
                ui.collapsing("앱 권한",|ui|{
                    ui.horizontal_wrapped(|ui|{
                        for (key,label) in [("camera","카메라"),("microphone","마이크"),("location","위치"),("photos","사진"),("calendar","캘린더"),
                            ("contacts","연락처"),("notifications","알림"),("motion","동작"),("reminders","미리 알림"),("faceid","Face ID"),("media-library","미디어")]{
                            if ios||!matches!(key,"reminders"|"faceid"|"media-library"){ui.selectable_value(&mut self.permission,key.into(),label);}
                        }
                    });
                    ui.separator();
                    ui.horizontal_wrapped(|ui|{
                        for (choice,label) in [("grant","허용"),("revoke","차단"),("reset","초기화")]{
                            if (ios||choice!="reset")&&ui.button(label).clicked(){
                                result=Some(json!({"type":"setPermission","appId":self.app.trim(),"permission":self.permission,"decision":choice}));
                            }
                        }
                    });
                });
                if ios{
                    ui.collapsing("푸시 알림 테스트",|ui|{
                        ui.add(egui::TextEdit::multiline(&mut self.push).desired_rows(3).hint_text("알림 내용 또는 JSON"));
                        if ui.add_enabled(!self.push.trim().is_empty(),egui::Button::new("기기에 알림 보내기")).clicked(){
                            result=Some(json!({"type":"sendPush","appId":self.app.trim(),"payload":self.push}));
                        }
                    });
                }
            });
        });
        result
    }
}
