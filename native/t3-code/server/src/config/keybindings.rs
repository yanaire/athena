use super::*;
use crate::required;
use anyhow::{Context, bail, ensure};
use std::{fs, io::Write};

fn shortcut(raw: &str) -> Result<Value> {
    ensure!(!raw.is_empty() && raw.len() <= 128, "Invalid key sequence");
    let lower = raw.to_lowercase();
    let mut tokens = lower.split('+').map(str::trim).collect::<Vec<_>>();
    if tokens.ends_with(&["", ""]) {
        tokens.truncate(tokens.len() - 2);
        tokens.push("+");
    }
    let mut result = json!({"key":null,"metaKey":false,"ctrlKey":false,"shiftKey":false,"altKey":false,"modKey":false});
    for token in tokens {
        let field = match token {
            "cmd" | "meta" => "metaKey",
            "ctrl" | "control" => "ctrlKey",
            "alt" | "option" => "altKey",
            "shift" => "shiftKey",
            "mod" => "modKey",
            key => {
                ensure!(
                    !key.is_empty()
                        && !key.contains(char::is_whitespace)
                        && result["key"].is_null(),
                    "Expected one non-modifier key"
                );
                result["key"] = json!(match key {
                    "space" => " ",
                    "esc" => "escape",
                    s => s,
                });
                continue;
            }
        };
        result[field] = json!(true);
    }
    ensure!(result["key"].is_string(), "Missing key");
    Ok(result)
}

struct When<'a>(&'a str, usize);

impl When<'_> {
    fn take(&mut self, token: &str) -> bool {
        self.0 = self.0.trim_start();
        if let Some(tail) = self.0.strip_prefix(token) {
            self.0 = tail;
            true
        } else {
            false
        }
    }
    fn atom(&mut self, level: usize) -> Result<Value> {
        self.1 += 1;
        ensure!(level <= 32 && self.1 <= 64, "Key condition is too complex");
        if self.take("!") {
            return Ok(json!({"type":"not","node":self.atom(level+1)?}));
        }
        if self.take("(") {
            let result = self.either(level + 1)?;
            ensure!(self.take(")"), "Missing closing parenthesis");
            return Ok(result);
        }
        let len = self
            .0
            .bytes()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == b'_' || *c == b'.')
            .count();
        ensure!(len > 0, "Missing key condition");
        let (name, rest) = self.0.split_at(len);
        self.0 = rest;
        Ok(json!({"type":"identifier","name":name}))
    }
    fn both(&mut self, level: usize) -> Result<Value> {
        let mut left = self.atom(level)?;
        while self.take("&&") {
            left = json!({"type":"and","left":left,"right":self.atom(level)?});
        }
        Ok(left)
    }
    fn either(&mut self, level: usize) -> Result<Value> {
        let mut left = self.both(level)?;
        while self.take("||") {
            left = json!({"type":"or","left":left,"right":self.both(level)?});
        }
        Ok(left)
    }
}

fn resolve(rule: &Value) -> Result<Value> {
    let command = required(rule, "command")?;
    ensure!(
        command.len() <= 256 && !command.contains(char::is_whitespace),
        "Invalid command"
    );
    let mut binding = json!({"command":command,"shortcut":shortcut(required(rule,"key")?)?});
    if let Some(when) = rule["when"].as_str() {
        ensure!(when.len() <= 1024, "Key condition too long");
        let mut parser = When(when, 0);
        let expr = parser.either(0)?;
        ensure!(
            parser.0.trim().is_empty(),
            "Unexpected characters in key condition"
        );
        binding["whenAst"] = expr;
    }
    Ok(binding)
}

impl Host {
    fn read_bindings(&self) -> Result<Vec<Value>> {
        let path = self.state.join("keybindings.json");
        if !path.try_exists()? {
            return Ok(Vec::new());
        }
        let metadata = fs::symlink_metadata(&path)?;
        ensure!(
            metadata.is_file() && metadata.len() <= 1024 * 1024,
            "Invalid keybindings file"
        );
        let data: Vec<Value> = json5::from_str(&fs::read_to_string(&path)?)
            .context("Cannot parse keybindings.json")?;
        ensure!(data.len() <= 1024, "Too many keybindings");
        Ok(data)
    }

    pub(super) fn bindings(&self) -> (Vec<Value>, Vec<Value>) {
        let mut entries = KEYBINDINGS.as_array().unwrap().clone();
        let mut issues = vec![];
        match self.read_bindings() {
            Ok(custom) => {
                for (i, rule) in custom.iter().enumerate() {
                    match resolve(rule){
                    Ok(binding)=>{
                        entries.retain(|b|b["shortcut"]!=binding["shortcut"]||b["whenAst"]!=binding["whenAst"]);
                        entries.push(binding);
                    }
                    Err(e)=>issues.push(json!({"kind":"keybindings.invalid-entry","index":i,"message":e.to_string()})),
                }
                }
            }
            Err(e) => {
                issues.push(json!({"kind":"keybindings.malformed-config","message":e.to_string()}))
            }
        }
        (entries, issues)
    }

    pub(crate) fn keybinding(&self, method: &str, input: &Value) -> Result<Value> {
        let _guard = self
            .config_lock
            .lock()
            .map_err(|_| anyhow::anyhow!("Settings lock unavailable"))?;
        let mut entries = self.read_bindings()?;
        let target = resolve(input)?;
        let old = if input["replace"].is_object() {
            Some(resolve(&input["replace"])?)
        } else {
            None
        };
        let mut found = false;
        entries.retain(|rule| {
            let Ok(existing) = resolve(rule) else {
                return true;
            };
            let same = existing == target || old.as_ref() == Some(&existing);
            found |= same;
            !same
        });
        if method == "server.upsertKeybinding" {
            let mut rule = json!({"key":input["key"],"command":input["command"]});
            if input["when"].is_string() {
                rule["when"] = input["when"].clone();
            }
            entries.push(rule);
        } else if !found {
            bail!("Only custom shortcuts can be removed");
        }
        ensure!(entries.len() <= 1024, "Too many shortcuts");
        let mut file = tempfile::NamedTempFile::new_in(&self.state)?;
        serde_json::to_writer_pretty(&mut file, &entries)?;
        writeln!(file)?;
        file.as_file().sync_all()?;
        file.persist(self.state.join("keybindings.json"))?;
        self.database.config_changes.send_modify(|n| *n += 1);
        let (bindings, issues) = self.bindings();
        Ok(json!({"keybindings":bindings,"issues":issues}))
    }

    pub(crate) fn custom_shortcuts(&self) -> Result<Value> {
        Ok(json!({"bindings":self.read_bindings()?}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn modifiers_and_boolean_precedence() {
        let rule=resolve(&json!({"command":"chat.new","key":"mod+shift++","when":"!terminalFocus && (isMac || editableFocus)"})).unwrap();
        assert_eq!(rule["shortcut"]["key"], "+");
        assert_eq!(rule["shortcut"]["shiftKey"], true);
        assert_eq!(rule["whenAst"]["left"]["type"], "not");
        assert_eq!(rule["whenAst"]["right"]["type"], "or");
        assert!(shortcut("ctrl+shift+").is_err());
        assert!(resolve(&json!({"command":"chat.new","key":"ctrl+k","when":"x &&"})).is_err());
    }
}
