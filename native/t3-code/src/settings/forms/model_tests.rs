use super::*;
use crate::locale::{Language, activate};
use egui::{RawInput, Rect, Shape, Vec2};

fn config() -> Value {
    json!({"providers":[
        {"instanceId":"demo", "enabled":true, "displayName":"테스트",
         "supportedRuntimeModes":["approval-required","full-access"]},
        {"instanceId":"other", "enabled":true, "displayName":"테스트",
         "supportedRuntimeModes":["auto"]}
    ]})
}

fn form(config: &Value, mode: &str, width: f32) -> (bool, Vec<String>) {
    let mut item = json!({
        "modelSelection":{"instanceId":"demo","model":"원래 이름","options":{"custom":3}},
        "runtimeMode":mode, "interactionMode":"plan"
    });
    let before = item.clone();
    let ctx = Context::default();
    let mut ready = false;
    let out = ctx.run(
        RawInput {
            screen_rect: Some(Rect::from_min_size(
                egui::Pos2::ZERO,
                Vec2::new(width, 650.),
            )),
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                ready = model(ui, config, &mut item);
            });
        },
    );
    assert_eq!(before, item);
    let text = out
        .shapes
        .iter()
        .filter_map(|s| match &s.shape {
            Shape::Text(t) => Some(t.galley.text().to_string()),
            _ => None,
        })
        .collect();
    (ready, text)
}

#[test]
fn emits_bilingual_mode_labels_and_warning_without_editing_the_schedule() {
    for (language, labels, warning) in [
        (
            Language::English,
            [
                "Model",
                "Permissions",
                "Supervised",
                "Full access",
                "Run",
                "Plan",
            ],
            "without asking for approval",
        ),
        (
            Language::Korean,
            ["모델", "권한", "감독", "전체 액세스", "실행", "계획"],
            "추가 승인 없이",
        ),
    ] {
        activate(language);
        for width in [360., 720.] {
            let (ready, text) = form(&config(), "full-access", width);
            assert!(ready);
            for label in labels {
                assert!(text.iter().any(|t| t == label), "{label}: {text:?}");
            }
            assert!(text.iter().any(|t| t.contains(warning)));
            assert!(!text.iter().any(|t| matches!(&**t, "Auto" | "자동")));
        }
    }
    activate(Language::default());
}

#[test]
fn missing_ambiguous_disabled_or_empty_provider_is_not_full_access() {
    activate(Language::English);
    let mut duplicate = config();
    duplicate["providers"][1]["instanceId"] = json!("demo");
    let mut disabled = config();
    disabled["providers"][0]["enabled"] = json!(false);
    let mut empty = config();
    empty["providers"][0]["supportedRuntimeModes"] = json!([]);
    let mut missing = config();
    missing["providers"][0]["supportedRuntimeModes"] = Value::Null;
    for cfg in [json!({}), disabled, duplicate, empty, missing] {
        let (ready, text) = form(&cfg, "full-access", 540.);
        assert!(!ready);
        assert!(!text.iter().any(|t| t == "Full access"));
        assert!(text.iter().any(|t| t.contains("before saving")));
    }
}

#[test]
fn a_changed_mode_or_policy_never_silently_substitutes_another() {
    let mut cfg = config();
    assert!(!form(&cfg, "auto", 600.).0);
    cfg["providers"][0]["supportedRuntimeModes"] =
        json!(["future-mode", "full-access", "approval-required"]);
    assert!(!form(&cfg, "future-mode", 600.).0);
    cfg["managedPolicy"] = json!({"limits":{"maxRuntimeMode":"approval-required"}});
    assert!(!form(&cfg, "full-access", 600.).0);
    assert!(form(&cfg, "approval-required", 600.).0);
}

#[test]
fn a_narrow_permission_row_moves_whole_buttons_instead_of_stacking_letters() {
    let mut config = config();
    config["providers"][0]["supportedRuntimeModes"] = json!([
        "approval-required",
        "auto-accept-edits",
        "auto",
        "full-access"
    ]);
    let mut item = json!({
        "modelSelection":{"instanceId":"demo","model":"Demo"},
        "runtimeMode":"approval-required", "interactionMode":"default"
    });
    let before = item.clone();
    for language in [Language::English, Language::Korean] {
        activate(language);
        let ctx = Context::default();
        crate::theme::apply(&ctx, false, [61, 91, 203]);
        for width in [282., 320., 363., 387., 412., 436., 468., 492., 570., 648.] {
            let out = ctx.run(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(
                        egui::Pos2::ZERO,
                        Vec2::new(width, 650.),
                    )),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        assert!(model(ui, &config, &mut item));
                    });
                },
            );
            for mode in rows(&config["providers"][0], "supportedRuntimeModes") {
                let title = known_mode_label(mode.as_str().unwrap()).unwrap();
                assert!(
                    out.shapes.iter().any(|s| {
                        let Shape::Text(t) = &s.shape else {
                            return false;
                        };
                        t.galley.text() == title
                            && t.galley.rows.len() == 1
                            && s.clip_rect
                                .expand(0.5)
                                .contains_rect(Rect::from_min_size(t.pos, t.galley.size()))
                    }),
                    "{width}: {title} was clipped or split"
                );
            }
            assert_eq!(item, before);
        }
    }
    activate(Language::default());
}
