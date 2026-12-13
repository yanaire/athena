use super::*;
use crate::locale::tr;
use std::collections::BTreeMap;
use zeroize::Zeroize;

#[derive(Default)]
pub(super) struct Secret {
    id: String,
    visit: Option<u64>,
    fields: BTreeMap<String, String>,
    provider: String,
    reference: String,
}
impl Drop for Secret {
    fn drop(&mut self) {
        self.reference.zeroize();
        for v in self.fields.values_mut() {
            v.zeroize();
        }
    }
}

fn field(ui: &mut Ui, req: &str, key: &str, value: &mut String, hint: &str, masked: bool) {
    let mut output = egui::TextEdit::singleline(value)
        .password(masked)
        .char_limit(65536)
        .id_salt(("private-input", req, key))
        .hint_text(hint)
        .desired_width(f32::INFINITY)
        .show(ui);
    // Password mode prevents copy and cut. Also keep the editor's undo
    // history from retaining an answer after the card disappears.
    output.state.clear_undoer();
    output.state.store(ui.ctx(), output.response.id);
}
impl Answers {
    pub(super) fn private_card(
        &mut self,
        ui: &mut Ui,
        item: &Value,
        config: &Value,
        enabled: bool,
    ) -> Option<Value> {
        let request = s(item, "id");
        if self.private.id != request {
            self.private = Default::default();
            self.private.id = request.to_owned();
        }
        let secret = &mut self.private;
        // A new request, thread switch or completed answer resets Secret.
        // A held click / focused button must not follow a replacement,
        // including a return to the same request ID. Never salt with input.
        let visit = *secret
            .visit
            .get_or_insert_with(|| ui.ctx().cumulative_pass_nr());
        let fields = rows(item, "fields");
        let files = item["delivery"] == "file";
        let mut result = None;
        ui.push_id(("private-visit",visit), |ui| card().show(ui,|ui|{
            ui.set_min_width(ui.available_width());
            ui.horizontal_wrapped(|ui|{
                chip(ui,tr("Private input", "비공개 입력"),accent());
                ui.strong(s(item,"label"));
            });
            ui.label(s(item,"reason"));
            if let Some(url)=item["url"].as_str().filter(|url|url.starts_with("https://")||url.starts_with("http://127.0.0.1:")){
                ui.hyperlink(url);
            }
            if files{
                ui.label(RichText::new(tr("The agent’s commands can read this input in private files. Files are scheduled for cleanup after 24 hours.", "에이전트가 실행하는 명령에서 이 값을 읽을 수 있습니다. 파일은 24시간 뒤부터 자동 정리 대상입니다.")).color(accent()));
            }else{
                caption(ui,tr("The value stays out of chat. The agent receives only a one-time reference.", "대화 기록에 값이 저장되지 않습니다. 에이전트에는 일회용 참조만 전달됩니다."));
            }
            let mut valid=true;
            egui::ScrollArea::vertical().id_salt(("private",request)).max_height(210.).show(ui,|ui|{
                ui.set_min_width(ui.available_width());
                if fields.is_empty(){
                    let providers=&config["settings"]["secretProviders"];
                    if let Some(map)=providers.as_object().filter(|m|!m.is_empty()){
                        let label=if secret.provider.is_empty(){tr("Enter manually", "직접 입력")}else{s(&providers[&secret.provider],"label")};
                        egui::ComboBox::from_id_salt(("secret-source",request)).selected_text(label.to_owned()).show_ui(ui,|ui|{
                            ui.selectable_value(&mut secret.provider,String::new(),tr("Enter manually", "직접 입력"));
                            for (key,v) in map{ui.selectable_value(&mut secret.provider,key.clone(),s(v,"label"));}
                        });
                    }
                    if !secret.provider.is_empty(){
                        field(ui,request,"reference",&mut secret.reference,"op://vault/item/field",false);
                        valid= !secret.reference.trim().is_empty();
                    }else{
                        let value=secret.fields.entry(String::new()).or_default();
                        field(ui,request,"secret",value,s(item,"placeholder"),true);
                        valid= !value.trim().is_empty();
                    }
                }else{
                    for f in fields{
                        ui.label(s(f,"label"));
                        let name=s(f,"name");
                        let value=secret.fields.entry(name.to_string()).or_default();
                        field(ui,request,name,value,s(f,"placeholder"),f["secret"]!=false);
                        valid&=!value.trim().is_empty();
                    }
                }
            });
            ui.horizontal(|ui|{
                let text=if files{tr("Share via file", "파일로 전달")}else{tr("Share reference", "참조 전달")};
                if ui.add_enabled(enabled&&valid,egui::Button::new(text).fill(accent())).clicked(){
                    result=Some(if !secret.provider.is_empty(){json!({"type":"reference","reference":{"provider":secret.provider,"reference":secret.reference}})}
                        else if fields.is_empty(){json!({"type":"save","secret":secret.fields[""]})}
                        else{json!({"type":"save","values":secret.fields})});
                }
                if ui.add_enabled(enabled,egui::Button::new(tr("Decline", "거절"))).clicked(){result=Some(json!({"type":"decline"}));}
                if !enabled{ui.spinner();}
            });
        }));
        if result.is_some() {
            self.private = Default::default();
        }
        result
    }
}

#[cfg(test)]
mod tests;
