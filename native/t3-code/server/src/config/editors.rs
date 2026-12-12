use super::*;
use crate::{flag, required};
use anyhow::{Context, ensure};
use std::{
    path::Path,
    process::{Command, Stdio},
};

fn manager() -> &'static str {
    if cfg!(target_os = "macos") {
        "open"
    } else if cfg!(windows) {
        "explorer"
    } else {
        "xdg-open"
    }
}

const EDITORS: &[(&str, &str)] = &[
    ("cursor", "cursor"),
    ("trae", "trae"),
    ("kiro", "kiro"),
    ("vscode", "code"),
    ("vscode-insiders", "code-insiders"),
    ("vscodium", "codium"),
    ("zed", "zed"),
    ("antigravity", "antigravity"),
    ("idea", "idea"),
    ("aqua", "aqua"),
    ("clion", "clion"),
    ("datagrip", "datagrip"),
    ("dataspell", "dataspell"),
    ("goland", "goland"),
    ("phpstorm", "phpstorm"),
    ("pycharm", "pycharm"),
    ("rider", "rider"),
    ("rubymine", "rubymine"),
    ("rustrover", "rustrover"),
    ("webstorm", "webstorm"),
    ("devin", "devin"),
];

pub(super) fn available() -> Vec<&'static str> {
    let mut out = EDITORS
        .iter()
        .filter_map(|(name, cmd)| executable(cmd).map(|_| *name))
        .collect::<Vec<_>>();
    if executable(manager()).is_some() {
        out.push("file-manager");
    }
    out
}

impl Host {
    pub(crate) fn open_editor(&self, input: &Value) -> Result<Value> {
        let editor = required(input, "editor")?;
        let path = self.roots.resolve(Path::new(required(input, "cwd")?))?;
        let file_manager = editor == "file-manager";
        let name = if file_manager {
            manager()
        } else {
            EDITORS
                .iter()
                .find(|(id, _)| *id == editor)
                .context("Unknown editor")?
                .1
        };
        let executable = executable(name).context("Editor executable not found")?;
        let mut command = Command::new(executable);
        if file_manager {
            if flag(input, "reveal") || path.is_file() {
                if cfg!(target_os = "macos") {
                    command.arg("-R").arg(&path);
                } else if cfg!(windows) {
                    command.arg(format!("/select,{}", path.display()));
                } else {
                    command.arg(path.parent().context("Missing parent directory")?);
                }
            } else {
                command.arg(&path);
            }
        } else if let Some(line) = input["position"]["line"].as_u64() {
            ensure!(line > 0, "Invalid line number");
            let col = input["position"]["column"].as_u64().unwrap_or(1).max(1);
            match editor {
                "zed" => {
                    command.arg(format!("{}:{line}:{col}", path.display()));
                }
                "vscode" | "vscodium" | "vscode-insiders" | "cursor" | "kiro" | "antigravity"
                | "trae" | "devin" => {
                    command
                        .arg("--goto")
                        .arg(format!("{}:{line}:{col}", path.display()));
                }
                _ => {
                    command
                        .arg("--line")
                        .arg(line.to_string())
                        .arg("--column")
                        .arg(col.to_string())
                        .arg(&path);
                }
            }
        } else {
            command.arg(path);
        }
        crate::process::isolate(&mut command);
        let mut child = command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        Ok(Value::Null)
    }
}
