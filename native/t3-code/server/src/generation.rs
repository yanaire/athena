//! One-shot writing tasks. Start with an empty working directory and an
//! ephemeral session. The only project data supplied is the explicit input.
use crate::{Host, config::providers, process, required};
use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use std::process::Command;
pub(crate) mod api;
pub(crate) mod titles;

pub(crate) fn selection(settings: &Value, key: &str) -> Value {
    [
        &settings[key],
        &settings["textGenerationModelSelection"],
        &settings["defaultModelSelection"],
    ]
    .into_iter()
    .find(|v| v.is_object())
    .cloned()
    .unwrap_or_else(providers::selection)
}
fn clean(output: &str) -> &str {
    let s = output.trim();
    if s.starts_with("\x60\x60\x60")
        && s.ends_with("\x60\x60\x60")
        && let Some((_, rest)) = s.split_once('\n')
    {
        return rest.trim_end_matches('\x60').trim();
    }
    s
}
impl Host {
    pub(crate) fn generate(&self, selection: &Value, prompt: &str) -> Result<String> {
        let instance = selection["instanceId"]
            .as_str()
            .or_else(|| selection["provider"].as_str())
            .context("Select a text generation provider")?;
        let model = required(selection, "model")?;
        ensure!(
            !model.starts_with('-') && model.len() <= 512,
            "Invalid model"
        );
        ensure!(
            prompt.len() <= 1024 * 1024,
            "Text generation input too large"
        );
        let settings = self.database.settings()?;
        if let Some(cfg) = settings["textGenerators"].get(instance) {
            ensure!(cfg["enabled"] != false, "Text generator disabled");
            return api::Api::new(self, instance, cfg, cfg)?.generate(model, prompt);
        }
        let driver = providers::driver(&settings, instance)?;
        let profile = providers::runtime(&self.state, &settings, instance);
        let binary = providers::binary(&driver, &profile)
            .context("Text generation provider is not installed")?;
        let folder = tempfile::tempdir()?;
        let mut cmd = Command::new(binary);
        cmd.current_dir(folder.path())
            .args(crate::policy::launch_args(&driver, &profile)?)
            .env_remove("T3CODE_HOME")
            .env_remove("T3CODE_DEV_AUTH_TOKEN")
            .env_remove("T3CODE_MCP_TOKEN");
        let file = folder.path().join("response.txt");
        match driver.as_str() {
            "codex" => {
                cmd.env_remove("ANTHROPIC_API_KEY")
                    .env_remove("CLAUDE_CODE_OAUTH_TOKEN")
                    .args([
                        "exec",
                        "--ephemeral",
                        "--skip-git-repo-check",
                        "--sandbox",
                        "read-only",
                        "--model",
                        model,
                        "-c",
                        "features.shell_tool=false",
                        "-c",
                        "features.multi_agent=false",
                        "-c",
                        "web_search=\"disabled\"",
                        "-c",
                        "mcp_servers={}",
                        "-c",
                        "approval_policy=\"never\"",
                    ]);
                cmd.args(crate::setup::chatgpt::broker::args(
                    self, instance, &profile,
                )?);
                let effort = selection["options"]["reasoningEffort"]
                    .as_str()
                    .or_else(|| {
                        selection["options"]
                            .as_array()?
                            .iter()
                            .find(|o| o["id"] == "reasoningEffort")?["value"]
                            .as_str()
                    });
                if let Some(value) =
                    effort.filter(|v| matches!(*v, "minimal" | "low" | "medium" | "high" | "xhigh"))
                {
                    cmd.args(["-c", &format!("model_reasoning_effort=\"{value}\"")]);
                }
                cmd.arg("--output-last-message").arg(&file).arg("-");
            }
            "claudeAgent" => {
                cmd.env_remove("CODEX_API_KEY")
                    .env_remove("OPENAI_API_KEY")
                    .args([
                        "-p",
                        "--model",
                        model,
                        "--no-session-persistence",
                        "--output-format",
                        "text",
                        "--strict-mcp-config",
                        "--tools",
                        "",
                        "--permission-mode",
                        "dontAsk",
                    ]);
            }
            "pi" => {
                cmd.args([
                    "--no-session",
                    "--no-tools",
                    "--no-extensions",
                    "--model",
                    model,
                    "-p",
                ]);
            }
            _ => bail!("Choose Codex, Claude or Pi for one-shot text generation"),
        }
        providers::environment(&driver, &profile, &mut cmd)?;
        let data = process::controlled(
            &mut cmd,
            prompt.as_bytes(),
            &[0],
            240,
            1024 * 1024,
            "Text generation",
            Some(&self.shutdown),
        )?;
        let text = if file.is_file() {
            ensure!(
                file.symlink_metadata()?.is_file() && file.metadata()?.len() <= 1024 * 1024,
                "Unexpected output file"
            );
            std::fs::read_to_string(file)?
        } else {
            String::from_utf8(data)?
        };
        let out = clean(&text);
        ensure!(!out.is_empty(), "Empty provider response");
        Ok(out.to_owned())
    }
}
