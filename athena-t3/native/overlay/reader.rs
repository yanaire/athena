//! Everything added to the draft is explicit. The paper itself is never sent.
use super::Event;
use anyhow::Result;
use athena_t3_native::views::{Document, Viewer};
use egui::Ui;

pub(super) fn show(file: &mut Document, ui: &mut Ui) -> Result<Event> {
    let mut event = Event::None;
    if ui
        .button(if file.stored {
            "← 프로젝트 서재"
        } else {
            "← 이 대화의 결과"
        })
        .clicked()
    {
        return Ok(Event::Back);
    }
    ui.heading(&file.name);
    if let Some(r) = &file.receipt {
        ui.weak(format!(
            "이 대화에서 생성 · v{} · {}바이트",
            r.version, r.size
        ));
    } else if file.stored {
        ui.weak("프로젝트 서재 · 이 기기에 저장한 개인 사본");
    } else {
        ui.weak(format!(
            "사용자 제공 · 미검증 · {}바이트",
            file.bytes().len()
        ));
    }
    if let Some(message) = &file.warning {
        ui.colored_label(ui.visuals().warn_fg_color, message);
    }
    if let Some(notice) = file.attachment_limit_notice() {
        ui.weak(notice);
    }
    ui.horizontal_wrapped(|ui| -> Result<()> {
        if ui.button("원본 저장").clicked()
            && let Some(path) = rfd::FileDialog::new().set_file_name(&file.name).save_file()
        {
            std::fs::write(path, file.bytes())?;
        }
        if file.can_store() && ui.button("서재에 보관").clicked(){
            event=Event::Store;
        }
        if let Viewer::Paper(p) = &file.viewer
            && ui.button("독서 기록과 내보내기").clicked()
            && let Some(path) = rfd::FileDialog::new()
                .set_file_name(format!("{}.athenabook",p.reading().name)).save_file()
        {
            std::fs::write(path,p.export()?)?;
        }
        if let Some(kind)=file.attachment()
            && ui.button("사본 저장 후 대화에 연결")
                .on_hover_text("이 파일의 사본을 현재 연구에 보관하고 참조를 입력창에 넣습니다. 실행 전에는 다시 승인을 요청합니다.").clicked()
        {
            let version=file.receipt.as_ref().map(|r|format!(" · v{}",r.version)).unwrap_or_default();
            let source=format!("“{}”{version} · {}바이트",file.name.replace(['\n','\r']," "),file.bytes().len());
            event=Event::Pin(kind,file.bytes().to_vec(),source);
        }
        Ok(())
    }).inner?;
    ui.separator();
    match &mut file.viewer {
        Viewer::Paper(p) => {
            let previous = p.reading().clone();
            if let Some(text) = p.show(ui) {
                event = Event::Draft(text);
            }
            if p.reading() != &previous && file.stored {
                p.opened();
                event = Event::Progress;
            }
        }
        Viewer::Cad(model) => {
            let selection = egui::ScrollArea::vertical()
                .id_salt("athena-cad")
                .show(ui, |ui| {
                    model.show(ui);
                    model
                        .selection()
                        .filter(|_| ui.button("두 점과 근사 거리를 입력창에 넣기").clicked())
                })
                .inner;
            if let Some(selection) = selection {
                let version = match &file.receipt {
                    Some(r) => format!(
                        "v{} · {}",
                        r.version,
                        r.sha256.chars().take(12).collect::<String>()
                    ),
                    None => format!(
                        "사용자 제공 · {}",
                        &athena_t3_native::views::digest(file.bytes())[..12]
                    ),
                };
                event = Event::Draft(format!("{} · {version} · {selection}", file.name));
            }
        }
        Viewer::Chart(chart) => {
            egui::ScrollArea::vertical()
                .id_salt("athena-chart")
                .show(ui, |ui| chart.show(ui));
        }
        Viewer::Scores(scores) => scores.show(ui),
        Viewer::Text | Viewer::Markdown => {
            let bytes = file.bytes();
            egui::ScrollArea::vertical()
                .id_salt((&file.name, file.receipt.as_ref().map(|r| r.version)))
                .show(ui, |ui| {
                    if matches!(&file.viewer, Viewer::Markdown)
                        && let Ok(text) = std::str::from_utf8(bytes)
                    {
                        crate::markdown::render(ui, text);
                    } else {
                        let preview =
                            String::from_utf8_lossy(&bytes[..bytes.len().min(128 * 1024)]);
                        ui.monospace(preview);
                        if bytes.len() > 128 * 1024 {
                            ui.weak("앞부분만 표시합니다. 원본을 저장해 전체를 확인하세요.");
                        }
                    }
                });
        }
        Viewer::Download => {
            ui.label("원본을 저장해 전용 프로그램에서 열 수 있습니다.");
        }
    }
    Ok(event)
}
