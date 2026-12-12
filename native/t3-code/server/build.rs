use std::path::PathBuf;

fn main() {
    println!("cargo::rustc-check-cfg=cfg(t3_dev_policy)");
    if std::env::var("PROFILE").as_deref() == Ok("debug") {
        println!("cargo::rustc-cfg=t3_dev_policy");
    }
    println!("cargo::rustc-check-cfg=cfg(t3_bundled_web)");
    println!("cargo::rerun-if-env-changed=T3_WEB_DIST");
    let configured = std::env::var_os("T3_WEB_DIST");
    let path = configured
        .as_ref()
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("../target/web-dist"));
    println!("cargo::rerun-if-changed={}", path.display());
    if !path.join("t3_bg.wasm").is_file() && configured.is_none() {
        return;
    }
    let folder = path.canonicalize().expect("web distribution folder");
    for name in ["t3.js", "t3_bg.wasm"] {
        let file = folder.join(name);
        assert!(file.is_file(), "Missing web asset {name}");
        println!("cargo::rerun-if-changed={}", file.display());
    }
    println!("cargo::rustc-env=T3_BUNDLED_WEB={}", folder.display());
    println!("cargo::rustc-cfg=t3_bundled_web");
}
