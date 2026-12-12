//! Check delegation at the source as well as at the destination. Instance
//! names are host-local: only the destination can confirm an alias's driver.
use super::*;
use crate::{config::providers, policy};

pub(super) fn ceiling(runtime: &str) -> &str {
    if policy::mode_allowed(runtime) {
        runtime
    } else {
        policy::active()
            .and_then(|p| p.summary["limits"]["maxRuntimeMode"].as_str())
            .unwrap_or("approval-required")
    }
}

fn instance(row: &Value) -> Option<&str> {
    let target = &row["target"];
    target["providerInstanceId"]
        .as_str()
        .or(target["driverKind"].as_str())
        .or(row["modelSelection"]["instanceId"].as_str())
        .or(row["modelSelection"]["provider"].as_str())
        .or(row["providerInstanceId"].as_str())
}

// A runtime cap also excludes legacy ACP drivers that cannot enforce it.
fn needs_confirmation() -> bool {
    policy::active().is_some_and(|policy| {
        let limits = &policy.summary["limits"];
        limits["providers"]["allowedDrivers"].is_array() || limits["maxRuntimeMode"].is_string()
    })
}

pub(super) fn check_selection(host: &Host, row: &Value) -> Result<()> {
    if let Some(mode) = row["runtimeMode"].as_str().filter(|v| *v != "inherit") {
        policy::check_mode(mode)?;
    }
    if let Some(kind) = row["target"]["driverKind"].as_str() {
        policy::check_driver(kind)?;
    }
    if needs_confirmation()
        && let Some(id) = instance(row)
    {
        let settings = host.database.read(providers::stored)?;
        if providers::built_in(id) || id == "acp" || settings["providerInstances"].get(id).is_some()
        {
            providers::driver(&settings, id)?;
        }
    }
    Ok(())
}

fn confirmed_driver<'a>(capabilities: &'a Value, row: &Value) -> Result<&'a str> {
    let selected = instance(row)
        .or(capabilities["inheritedProviderInstanceId"].as_str())
        .context("Cannot verify the linked environment's default provider")?;
    let mut matching = rows(capabilities, "providers")
        .iter()
        .filter(|entry| entry["providerInstanceId"] == selected);
    let entry = matching
        .next()
        .context("Cannot verify the linked environment's provider")?;
    ensure!(
        matching.next().is_none(),
        "Ambiguous provider on linked environment"
    );
    required(entry, "driverKind")
}

pub(super) async fn check_call(
    host: &Host,
    id: &str,
    name: &str,
    args: &Value,
    runtime: &str,
    interaction: &str,
) -> Result<()> {
    if !needs_confirmation() {
        return Ok(());
    }
    let thread;
    let requests = match name {
        "t3_thread_launch" | "t3_thread_import" => std::slice::from_ref(args),
        "t3_thread_configure" if args["modelSelection"].is_object() => std::slice::from_ref(args),
        "create_threads" => rows(args, "threads"),
        "t3_thread_send" | "t3_thread_send_attachments" => {
            let target = required(args, "threadId")?;
            let info = tools::send(
                host,
                id,
                "t3_thread_read",
                json!({"threadId":target,"beforePosition":0,"limit":1,"maxCharsPerItem":1,"runLimit":1}),
                runtime,
                interaction,
                None,
            )
            .await?;
            thread = info["thread"].clone();
            ensure!(
                thread["threadId"] == target && thread["providerInstanceId"].is_string(),
                "Cannot verify the destination thread provider"
            );
            std::slice::from_ref(&thread)
        }
        _ => return Ok(()),
    };
    for row in requests {
        check_selection(host, row)?;
    }
    // No message, attachment or model configuration accompanies discovery.
    let capabilities = tools::send(
        host,
        id,
        "orchestrator_capabilities",
        json!({}),
        runtime,
        interaction,
        None,
    )
    .await?;
    for row in requests {
        policy::check_driver(confirmed_driver(&capabilities, row)?)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn remote_provider_is_confirmed_by_instance_and_never_guessed() {
        let caps = json!({"inheritedProviderInstanceId":"default",
            "providers":[{"providerInstanceId":"default","driverKind":"codex"},
            {"providerInstanceId":"lab","driverKind":"pi"}]});
        assert_eq!(confirmed_driver(&caps, &json!({})).unwrap(), "codex");
        assert_eq!(
            confirmed_driver(
                &caps,
                &json!({"target":{"providerInstanceId":"lab"},
            "modelSelection":{"instanceId":"default"}})
            )
            .unwrap(),
            "pi"
        );
        assert!(confirmed_driver(&caps, &json!({"modelSelection":{"provider":"unset"}})).is_err());
        let duplicate = json!({"providers":[caps["providers"][0], caps["providers"][0]]});
        assert!(confirmed_driver(&duplicate, &json!({"providerInstanceId":"default"})).is_err());
    }
}
