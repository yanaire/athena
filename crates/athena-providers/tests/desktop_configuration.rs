use athena_core::{Message, ModelDelta, ModelRequest, Role};
use athena_providers::{desktop_provider, ConfiguredProvider};
use std::process::Command;

#[test]
fn trusted_launcher_configuration_binds_the_provider_and_never_falls_back_after_an_error() {
    const CHILD: &str = "ATHENA_DESKTOP_PROVIDER_TEST_CASE";
    if let Ok(case) = std::env::var(CHILD) {
        match case.as_str() {
            "legacy" => assert!(matches!(
                desktop_provider().unwrap(),
                ConfiguredProvider::Ollama(_)
            )),
            "compatible" => {
                let provider = desktop_provider().unwrap();
                assert_eq!(provider.adapter().id(), "openai-compatible");
                assert_eq!(provider.binding_id().len(), 64);
            }
            "mismatch" => assert_eq!(
                desktop_provider().err().unwrap().code,
                "credential_origin_mismatch"
            ),
            "unknown" => assert_eq!(desktop_provider().err().unwrap().code, "invalid_provider"),
            _ => unreachable!(),
        }
        return;
    }
    for case in ["legacy", "compatible", "mismatch", "unknown"] {
        let mut child = Command::new(std::env::current_exe().unwrap());
        child.args(["--exact","trusted_launcher_configuration_binds_the_provider_and_never_falls_back_after_an_error"]).env(CHILD,case);
        for variable in [
            "ATHENA_NATIVE_PROVIDER",
            "ATHENA_NATIVE_PROVIDER_ENDPOINT",
            "ATHENA_NATIVE_API_KEY_ENV",
            "ATHENA_NATIVE_API_KEY_ORIGIN",
            "ATHENA_OLLAMA_ENDPOINT",
        ] {
            child.env_remove(variable);
        }
        match case {
            "legacy" => {
                child.env("ATHENA_OLLAMA_ENDPOINT", "http://127.0.0.1:11438");
            }
            "compatible" => {
                child
                    .env("ATHENA_NATIVE_PROVIDER", "openai-compatible")
                    .env(
                        "ATHENA_NATIVE_PROVIDER_ENDPOINT",
                        "http://127.0.0.1:11438/v1",
                    );
            }
            "mismatch" => {
                child
                    .env("ATHENA_NATIVE_PROVIDER", "openai-compatible")
                    .env(
                        "ATHENA_NATIVE_PROVIDER_ENDPOINT",
                        "https://one.example.test/v1",
                    )
                    .env("ATHENA_NATIVE_API_KEY_ORIGIN", "https://two.example.test")
                    .env("ATHENA_NATIVE_API_KEY_ENV", "ATHENA_DESKTOP_TEST_KEY")
                    .env("ATHENA_DESKTOP_TEST_KEY", "fixture");
            }
            "unknown" => {
                child.env("ATHENA_NATIVE_PROVIDER", "unknown");
            }
            _ => unreachable!(),
        }
        let output = child.output().unwrap();
        assert!(
            output.status.success(),
            "{case}: {}",
            String::from_utf8_lossy(&output.stdout)
        );
    }
}

/// An opt-in smoke with an explicitly selected model. The ordinary suite uses HTTP fixtures.
#[tokio::test]
#[ignore = "requires a real local model via ATHENA_NATIVE_LIVE_MODEL and a localhost provider"]
async fn live_desktop_model_discovery_and_stream() {
    let model = std::env::var("ATHENA_NATIVE_LIVE_MODEL").unwrap();
    let provider = desktop_provider().unwrap();
    assert!(provider.models().await.unwrap().contains(&model));
    assert!(provider.capabilities(&model).await.unwrap().streaming());
    let input = ModelRequest {
        model,
        tools: vec![],
        messages: vec![Message::text(Role::User, "Write the exact word cobalt.")],
    };
    let mut result = String::new();
    let terminal = provider
        .adapter()
        .stream(&input, &mut |ModelDelta::Text(part)| {
            result.push_str(&part);
            Ok(())
        })
        .await
        .unwrap();
    assert!(terminal.tool_calls.is_empty());
    assert!(
        result.to_lowercase().contains("cobalt"),
        "Expected the requested word"
    );
}

#[test]
fn profile_secrets_preserve_the_same_destination_and_authentication_rules() {
    use athena_providers::ProviderKind;

    for &kind in ProviderKind::ALL {
        assert_eq!(kind.id().parse::<ProviderKind>().unwrap(), kind);
        if let Some(origin) = kind.official_origin() {
            assert!(origin.starts_with("https://"));
            ConfiguredProvider::validate_profile(kind, None, None, false).unwrap();
            assert_eq!(
                ConfiguredProvider::with_secret(kind, None, None, None)
                    .err()
                    .unwrap()
                    .code,
                "invalid_credentials"
            );
            let provider =
                ConfiguredProvider::with_secret(kind, None, Some("synthetic-value"), None).unwrap();
            assert_eq!(provider.adapter().id(), kind.id());
            assert_eq!(
                ConfiguredProvider::with_secret(
                    kind,
                    Some("http://127.0.0.1:9"),
                    Some("synthetic-value"),
                    None
                )
                .err()
                .unwrap()
                .code,
                "invalid_endpoint"
            );
        }
    }
    let generic = ProviderKind::OpenAiCompatible;
    let endpoint = Some("https://one.example.test/v1");
    let matching_origin = Some("https://one.example.test");
    ConfiguredProvider::validate_profile(generic, endpoint, matching_origin, true).unwrap();
    assert_eq!(
        ConfiguredProvider::with_secret(
            generic,
            endpoint,
            Some("synthetic-value"),
            Some("https://two.example.test")
        )
        .err()
        .unwrap()
        .code,
        "credential_origin_mismatch"
    );
    assert!(ConfiguredProvider::with_secret(ProviderKind::LmStudio, None, None, None).is_ok());
    assert!(ConfiguredProvider::new(ProviderKind::LmStudio, None, None, None).is_err());
}
