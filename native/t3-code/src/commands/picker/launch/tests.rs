use super::*;

fn fixture() -> Value {
    let provider = |id| {
        json!({"instanceId":id,"driver":"codex","displayName":"Same",
            "enabled":true,"installed":true,"status":"ready",
            "models":[{"slug":"first"},{"slug":"shared"}]})
    };
    json!({"environment":{"environmentId":"env"},
        "settings":{"providerInstances":{"home":{"driver":"codex"},"lab":{"driver":"codex"}},
            "defaultModelSelection":{"instanceId":"home","model":"first"},
            "projectSettingsOverrides":{"p":{"defaultModelSelection":{
                "instanceId":"lab","model":"shared",
                "options":[{"id":"reasoningEffort","value":"high"},{"id":"fast","value":false}]}}}},
        "providers":[provider("home"),provider("lab")]})
}

fn model(instance: &str, slug: &str) -> Value {
    json!({"instanceId":instance,"model":slug})
}

#[test]
fn exact_project_account_even_with_identical_names_and_slugs() {
    let config = fixture();
    let before = config.clone();
    let row = json!({"defaultModelSelection":model("home","shared")});
    let chosen = select(&config, "p", &row, &Value::Null).unwrap();
    assert_eq!(
        chosen,
        json!({"instanceId":"lab","model":"shared","options":{"reasoningEffort":"high","fast":false}})
    );
    assert_eq!(config, before);
    assert_eq!(
        select(&config, "q", &Value::Null, &Value::Null),
        Some(model("home", "first"))
    );
}

#[test]
fn null_resets_defaults_but_absence_inherits_until_folded_or_locked() {
    let mut config = fixture();
    let row = json!({"defaultModelSelection":model("lab","first")});
    let carry = json!({"provider":"home","model":"shared","options":{"fast":false}});
    config["settings"]["projectSettingsOverrides"]["p"][MODEL] = Value::Null;
    assert_eq!(
        select(&config, "p", &row, &carry),
        Some(json!({"instanceId":"home","model":"shared","options":{"fast":false}}))
    );
    config["settings"]["projectSettingsOverrides"]["p"] = json!({});
    assert_eq!(
        select(&config, "p", &row, &carry),
        Some(model("lab", "first"))
    );
    config["settings"]["projectSettingsFolded"] = json!(true);
    assert_eq!(
        select(&config, "p", &row, &carry),
        Some(model("home", "first"))
    );
    config["settings"]["projectSettingsFolded"] = json!(false);
    config["managedPolicy"] = json!({"organization":"Lab","lockedSettings":[MODEL]});
    assert_eq!(
        select(&config, "p", &row, &carry),
        Some(model("home", "first"))
    );
    config["settings"]["projectSettingsOverrides"]["p"][MODEL] = model("lab", "shared");
    assert_eq!(
        select(&config, "p", &row, &carry),
        Some(model("home", "first"))
    );
}

#[test]
fn only_the_project_instance_can_restore_its_hidden_custom_model() {
    let mut config = fixture();
    let row = json!({"defaultModelSelection":model("home","shared")});
    config["settings"]["providerModelPreferences"]["lab"]["hiddenModels"] = json!(["shared"]);
    config["settings"]["providerInstances"]["home"]["config"]["customModels"] = json!(["shared"]);
    assert_eq!(
        select(&config, "p", &row, &Value::Null),
        Some(model("home", "first"))
    );
    config["providers"][1]["models"][1]["isCustom"] = json!(true);
    for custom in [json!("shared"), json!({"slug":"shared"})] {
        config["settings"]["providerInstances"]["lab"]["config"]["customModels"] = json!([custom]);
        assert_eq!(
            select(&config, "p", &row, &Value::Null).unwrap()["instanceId"],
            "lab"
        );
    }
    let scope = &mut config["settings"]["projectSettingsOverrides"]["p"];
    scope["providerInstances"]["lab"]["enabled"] = json!(false);
    assert_eq!(
        select(&config, "p", &row, &Value::Null),
        Some(model("home", "first"))
    );
    config["settings"]["providerInstances"]["home"]["enabled"] = json!(false);
    assert!(select(&config, "p", &row, &Value::Null).is_none());
}

#[test]
fn ambiguous_unavailable_or_foreign_does_not_silently_switch_accounts() {
    for change in 0..10 {
        let mut config = fixture();
        let mut row = json!({});
        match change {
            0 => config["providers"][1]["installed"] = json!(false),
            1 => config["providers"][1]["status"] = json!("checking"),
            2 => config["providers"][1]["environmentId"] = json!("other"),
            3 => config["providers"][0]["instanceId"] = json!("lab"),
            4 => config["providers"][1]["models"][0]["slug"] = json!("shared"),
            5 => config["providers"][1]["models"][1]["isUnavailable"] = json!(true),
            6 => {
                config["settings"]["projectSettingsOverrides"]["p"][MODEL] =
                    json!({"instanceId":null,"provider":"home","model":"first"})
            }
            7 => row["environmentId"] = json!("other"),
            8 => config["providers"][1]["auth"] = json!({"status":"unauthenticated"}),
            _ => config["providers"][1]["models"] = json!([]),
        }
        assert!(
            select(&config, "p", &row, &model("home", "first")).is_none(),
            "{change}"
        );
    }
}

#[test]
fn automatic_discovery_is_only_for_an_unseeded_session() {
    let mut config = fixture();
    config["settings"]["projectSettingsOverrides"]["p"][MODEL] = Value::Null;
    config["settings"]["projectSettingsOverrides"]["p"]["providerInstances"]["home"]["enabled"] =
        json!(false);
    assert_eq!(
        select(&config, "p", &Value::Null, &Value::Null),
        Some(model("lab", "first"))
    );
    assert!(select(&config, "p", &Value::Null, &model("home", "first")).is_none());
}
