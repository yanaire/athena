#[cfg(not(any(feature = "legacy-sidecar", feature = "native-only")))]
compile_error!("Build with default features for the dual-engine desktop, or select native-only");

fn main() {
    println!("cargo:rerun-if-env-changed=TAURI_CONFIG");
    println!("cargo:rerun-if-changed=tauri.native-only.conf.json");
    let configuration: serde_json::Value = std::env::var("TAURI_CONFIG")
        .map(|value| serde_json::from_str(&value).expect("Invalid TAURI_CONFIG"))
        .unwrap_or(serde_json::Value::Null);
    let expected: serde_json::Value =
        serde_json::from_str(include_str!("tauri.native-only.conf.json")).unwrap();
    let is_native_frontend =
        configuration["build"]["frontendDist"] == expected["build"]["frontendDist"];
    if cfg!(feature = "native-only") {
        assert!(
            is_native_frontend
                && configuration["build"]["beforeBuildCommand"]
                    == expected["build"]["beforeBuildCommand"]
                && configuration["bundle"]["externalBin"] == expected["bundle"]["externalBin"]
                && configuration["bundle"]["resources"] == expected["bundle"]["resources"],
            "Build the native-only executable and payload together with npm run desktop:build:native"
        );
    } else {
        assert!(
            !is_native_frontend,
            "The native-only payload requires the native-only Cargo feature"
        );
    }
    tauri_build::build();
}
