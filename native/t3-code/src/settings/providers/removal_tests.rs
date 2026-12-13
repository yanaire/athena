//! No provider lookup or mutation: the registration visible at confirmation
//! must still be the one that opened the editor.
use super::*;

fn registration() -> Value {
    json!({
        "providers":[{"instanceId":"local-a", "driver":"codex", "displayName":"Lab"}],
        "settings":{"providerInstances":{"local-a":{"driver":"codex","displayName":"Lab","config":{}}}},
    })
}

#[test]
fn reused_registration_id_and_ambiguous_or_locked_rows_cannot_authorize_removal() {
    let config = registration();
    let editor = Editor::open(&config, &config["providers"][0]);
    assert!(editor.matches_registration(&config));
    let mut renamed = config.clone();
    renamed["providers"][0]["displayName"] = json!("Other");
    let mut replaced = config.clone();
    replaced["settings"]["providerInstances"]["local-a"]["config"]["customModels"] =
        json!(["another"]);
    let mut duplicate = config.clone();
    duplicate["providers"]
        .as_array_mut()
        .unwrap()
        .push(config["providers"][0].clone());
    let mut locked = config.clone();
    locked["managedPolicy"] = json!({"lockedSettings":["providerInstances.local-a"]});
    let mut different = config.clone();
    different["providers"][0]["driver"] = json!("acp");
    for changed in [renamed, replaced, duplicate, locked, different, Value::Null] {
        assert!(!editor.matches_registration(&changed));
    }
    assert_eq!(
        editor.request(true, Policy::from_config(&config)),
        json!({"patch":{},"providerInstanceMutation":{"operation":"remove","instanceId":"local-a"}})
    );
}

#[test]
fn a_custom_registration_without_a_display_name_uses_the_instance_not_a_builtin_title() {
    let mut config = registration();
    config["settings"]["providerInstances"]["local-a"] = json!({"driver":"acpRegistry"});
    config["providers"][0] =
        json!({"driver":"acpRegistry","instanceId":"local-a","displayName":"local-a"});
    let mut editor = Editor::open(&config, &config["providers"][0]);
    assert!(editor.matches_registration(&config));
    editor.name = "different".into();
    assert!(!editor.matches_registration(&config));
    assert!(!Editor::open(&config, &Value::Null).matches_registration(&config));
}
