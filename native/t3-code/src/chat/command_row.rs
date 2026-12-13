use super::*;
use crate::locale::{message, tr};

pub(super) mod group;
mod output;

#[derive(Debug, PartialEq)]
enum Failure {
    Reported,
    Exit(i64),
}

// Use the command's structured result, never words in the input, output, or surrounding run.
fn failure(item: &Value) -> Option<Failure> {
    let reported = match s(item, "status") {
        "failed" | "declined" => true,
        "cancelled" | "interrupted" => item["toolNonExecutionKind"] == "declined",
        "completed" => false,
        _ => return None,
    };
    // The original contract is a JS-safe integer. Even zero outranks an output-only flag.
    if let Some(exit) = item["exitCode"].as_i64()
        && exit != 0
        && exit.unsigned_abs() < (1 << 53)
    {
        return Some(Failure::Exit(exit));
    }
    let flagged = item.get("exitCode").is_none() && item["outputIndicatesFailure"] == true;
    (reported || flagged).then_some(Failure::Reported)
}

fn header(ui: &Ui, label: &str, failed: bool) -> egui::WidgetText {
    let command = RichText::new(label.chars().take(84).collect::<String>())
        .monospace()
        .size(13.);
    if !failed {
        return command.into();
    }
    // A single accessible, clickable label. CollapsingHeader otherwise extends the new
    // prefix and command past the viewport on narrow windows.
    let mut job = egui::text::LayoutJob::default();
    let mut warning = tr("Tool call failed", "도구 호출 실패").to_owned();
    if !label.is_empty() {
        warning.push_str(" · ");
    }
    for part in [
        RichText::new(warning).color(error_color()).size(13.),
        command,
    ] {
        part.append_to(
            &mut job,
            ui.style(),
            egui::TextStyle::Button.into(),
            ui.text_valign(),
        );
    }
    let width =
        (ui.available_width() - ui.spacing().indent - ui.spacing().button_padding.x).max(1.);
    egui::WidgetText::from(job)
        .into_galley(
            ui,
            Some(egui::TextWrapMode::Wrap),
            width,
            egui::TextStyle::Button,
        )
        .into()
}

pub(super) fn show(ui: &mut Ui, item: &Value, app: &App) {
    let input = s(item, "input");
    let label = if input.is_empty() {
        s(item, "title")
    } else {
        input
    };
    let failed = failure(item);
    egui::CollapsingHeader::new(header(ui, label, failed.is_some()))
        .id_salt(s(item, "id"))
        .show(ui, |ui| {
            ui.monospace(input);
            output::show(ui, item, app);
            caption(ui, s(item, "status"));
            if let Some(Failure::Exit(exit)) = failed {
                ui.colored_label(error_color(), message!("exit {exit}", "종료 코드 {exit}"));
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_results_take_precedence_over_error_like_text() {
        use Failure::{Exit, Reported};
        let mut item =
            json!({"status":"completed","input":"find Error","output":"command not found"});
        assert_eq!(failure(&item), None);
        item["outputIndicatesFailure"] = json!(true);
        assert_eq!(failure(&item), Some(Reported));
        item["exitCode"] = json!(0);
        assert_eq!(failure(&item), None);
        item["status"] = json!("failed");
        assert_eq!(failure(&item), Some(Reported));
        item["status"] = json!("completed");
        item["exitCode"] = json!(2);
        assert_eq!(failure(&item), Some(Exit(2)));
        for code in [json!("2"), json!(null), json!(1.5), json!(u64::MAX)] {
            item["exitCode"] = code;
            assert_eq!(failure(&item), None);
        }
    }

    #[test]
    fn stopped_is_not_declined_and_a_live_command_is_not_final() {
        for status in ["cancelled", "interrupted"] {
            let mut item = json!({"status":status});
            assert_eq!(failure(&item), None);
            item["toolNonExecutionKind"] = json!("declined");
            assert_eq!(failure(&item), Some(Failure::Reported));
        }
        for status in ["pending", "running", "waiting", "unknown"] {
            assert_eq!(failure(&json!({"status":status,"exitCode":1})), None);
        }
    }
}
