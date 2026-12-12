use super::*;

fn preferences(settings: &Value) -> Value {
    let style = &settings["sourceControlWritingStyle"];
    let instructions = s(style, "customInstructions");
    json!({"defaultThreadEnvMode":settings["defaultThreadEnvMode"].as_str().unwrap_or("local"),
        "newWorktreesStartFromOrigin":settings["newWorktreesStartFromOrigin"]!=false,
        "enableProviderUpdateChecks":settings["enableProviderUpdateChecks"]!=false,
        "backgroundActivity":{"profile":settings["backgroundActivity"]["profile"].as_str().unwrap_or("balanced")},
        "sourceControlWritingStyle":{"mode":style["mode"].as_str().unwrap_or("repo_conventions"),
        "followChangeRequestTemplates":style["followChangeRequestTemplates"]!=false,
        "customInstructions":instructions.chars().take(2000).collect::<String>(),"truncated":instructions.chars().count()>2000}})
}
fn for_agent(v: &Value) -> Value {
    if flag(v, "sensitive") || flag(v, "valueRedacted") {
        json!({"stored":flag(v,"valueRedacted")})
    } else {
        v["value"].clone()
    }
}
fn server_view(config: &Value, project: Option<&str>) -> Value {
    let source = project
        .map(|p| &config["projectSettingsOverrides"][p])
        .unwrap_or(config);
    let mut servers = json!({});
    for (name, entry) in entries(source, "mcpServers") {
        let t = &entry["transport"];
        let mut result = merged(
            pick(entry, &["enabled"]),
            pick(t, &["command", "args", "url"]),
        );
        for group in ["headers", "env"] {
            for variable in rows(t, group) {
                result[group][s(variable, "name")] = for_agent(variable);
            }
        }
        if let Some(oauth) = t.get("oauth") {
            result["oauth"] = pick(oauth, &["clientId"]);
            if let Some(secret) = oauth.get("clientSecret") {
                result["oauth"]["clientSecret"] = for_agent(secret);
            }
        }
        servers[name] = result;
    }
    json!({"servers":servers})
}
impl Call<'_> {
    fn variable(&self, v: &Value) -> Result<Value> {
        if v["stored"] == true {
            return Ok(json!({"value":"","sensitive":true,"valueRedacted":true}));
        }
        if let Some(text) = v.as_str() {
            return Ok(json!({"value":text,"sensitive":false}));
        }
        let reference = required(v, "secretRef")?;
        Ok(json!({"secretRef":reference,"prefix":s(v,"prefix"),"sensitive":true}))
    }
    fn server_config(&self, project: Option<&str>) -> Result<Value> {
        let server = &self.input["server"];
        if server.is_null() {
            return Ok(Value::Null);
        }
        let mut config = json!({"enabled":server["enabled"]!=false});
        let command = server["command"].is_string();
        ensure!(
            !(command && server["url"].is_string()),
            "Set either command or url"
        );
        if !command && !server["url"].is_string() {
            ensure!(
                project.is_some() && server["enabled"].is_boolean(),
                "Missing server command or URL"
            );
            return Ok(config);
        }
        let mut t = if command {
            json!({"type":"stdio","command":server["command"],"args":rows(server,"args")})
        } else {
            json!({"type":"http","url":server["url"]})
        };
        let field = if command { "env" } else { "headers" };
        let mut values = Vec::new();
        for (name, val) in entries(server, field) {
            values.push(merged(self.variable(val)?, json!({"name":name})));
        }
        t[field] = Value::Array(values);
        if let Some(oauth) = server.get("oauth") {
            t["oauth"] = pick(oauth, &["clientId"]);
            if let Some(secret) = oauth.get("clientSecret") {
                t["oauth"]["clientSecret"] = self.variable(secret)?;
            }
        }
        config["transport"] = t;
        Ok(config)
    }
    fn update_mcp(&self) -> Result<Value> {
        self.full()?;
        let mut config = self.host.database.settings()?;
        let project = self.input["projectId"].as_str();
        if let Some(pid) = project {
            self.host.project(pid)?;
        }
        if self.name == "t3_mcp_server_update" {
            let name = required(self.input, "name")?;
            ensure!(settings::name_valid(name), "Invalid server name");
            let value = self.server_config(project)?;
            let patch = if let Some(pid) = project {
                let mut overrides = config["projectSettingsOverrides"][pid].clone();
                if !overrides.is_object() {
                    overrides = json!({});
                }
                if value.is_null() {
                    if let Some(map) = overrides["mcpServers"].as_object_mut() {
                        map.remove(name);
                    } else {
                        overrides["mcpServers"] = json!({});
                    }
                } else {
                    overrides["mcpServers"][name] = value;
                }
                json!({"projectSettingsOverrides":{(pid):overrides}})
            } else {
                json!({"mcpServers":{(name):value}})
            };
            let _lock = self
                .host
                .config_lock
                .lock()
                .map_err(|_| anyhow!("Cannot update the configuration"))?;
            config = self.host.database.update_settings(
                self.host,
                &patch,
                Some(required(&self.caller, "projectId")?),
            )?;
        }
        Ok(server_view(&config, project))
    }
    fn theme(&self) -> Result<Value> {
        let input = self.input;
        let catalog = self.host.database.list("ui-themes")?;
        let builtins = ["default", "light", "dark", "system"];
        let config = self.host.database.settings()?;
        if self.name == "t3_theme_read" {
            let mut result = json!({"current":config["defaultTheme"].as_str().unwrap_or("default"),"builtIn":builtins,
                "published":catalog.iter().map(|v|json!({"id":v["id"],"name":v["theme"]["name"],"hasCss":v["theme"]["css"].is_string(),"hasBackground":false})).collect::<Vec<_>>(),
                "themesDir":self.host.state,"guide":"The native color roles are canvas, accent and appearance (light or dark). CSS is only used by web clients."});
            if let Some(theme) = input["themeId"].as_str() {
                result["theme"] = catalog
                    .iter()
                    .find(|v| v["id"] == theme)
                    .context("Unknown published theme")?["theme"]
                    .clone();
            }
            return Ok(result);
        }
        self.full()?;
        let mut update = json!({});
        let mut result = pick(input, &["appearance", "themeId"]);
        result["published"] = json!(false);
        if let Some(theme) = input.get("theme") {
            let name = required(theme, "name")?;
            let id = input["themeId"]
                .as_str()
                .map(String::from)
                .unwrap_or_else(|| format!("custom-{}", &digest(name)[..16]));
            ensure!(
                id.len() <= 64 && !builtins.contains(&id.as_str()),
                "Invalid theme ID"
            );
            self.host
                .database
                .put("ui-themes", &id, &json!({"id":id,"theme":theme}))?;
            result["themeId"] = json!(id);
            result["published"] = json!(true);
            update["defaultTheme"] = json!(id);
        } else if let Some(id) = input["themeId"].as_str() {
            ensure!(
                builtins.contains(&id) || catalog.iter().any(|v| v["id"] == id),
                "Unknown theme"
            );
            update["defaultTheme"] = json!(id);
        }
        if let Some(appearance) = input.get("appearance") {
            update["defaultAppearance"] = appearance.clone();
        }
        ensure!(update != json!({}), "No theme changes requested");
        self.host.update_config(&json!({"patch":update}))?;
        Ok(result)
    }
    pub(super) fn projects(&self) -> Result<Value> {
        let input = self.input;
        let db = &self.host.database;
        match self.name {
            "t3_project_list" => {
                let mut result = paged("projects", rows(&db.shell(false)?, "projects"), input);
                if let Some(projects) = result["projects"].as_array_mut() {
                    for project in projects {
                        self.host.identify_project(project);
                    }
                }
                Ok(result)
            }
            "t3_project_read" => self.host.project(required(input, "projectId")?),
            "t3_project_clone" => {
                self.full()?;
                self.host.forge_api("sourceControl.cloneRepository", input)
            }
            "t3_project_create" | "t3_project_update" | "t3_project_delete" => {
                self.full()?;
                let mut fields = pick(
                    input,
                    &[
                        "workspaceRoot",
                        "title",
                        "defaultModelSelection",
                        "scripts",
                        "autoPull",
                        "projectIcon",
                        "faviconPath",
                        "archived",
                        "pinned",
                        "trackedFolders",
                        "defaultThreadEnvMode",
                        "force",
                        "createWorkspaceRootIfMissing",
                    ],
                );
                let mut action = match self.name {
                    "t3_project_create" => "project.create",
                    "t3_project_delete" => "project.delete",
                    _ => "project.update",
                };
                let project = if action == "project.create" {
                    if fields["workspaceRoot"].is_string() {
                        derived_id(&self.key, "project")
                    } else {
                        action = "project.update";
                        let created = self.host.workspace(
                            "projects.createNew",
                            &json!({"name":required(input,"title")?}),
                        )?;
                        required(&created, "projectId")?.to_owned()
                    }
                } else {
                    required(input, "projectId")?.to_owned()
                };
                fields["projectId"] = json!(project);
                fields["type"] = json!(action);
                fields["commandId"] = json!(self.key);
                self.host.request("projects.mutate", &fields)
            }
            "t3_environment_read" => {
                let mut env = pick(
                    &self.host.environment(),
                    &["environmentId", "label", "serverVersion", "platform"],
                );
                env["preferences"] = preferences(&db.settings()?);
                if let Ok(v) = self.host.request("server.getHostResources", &json!({})) {
                    let gib = |k: &str| v[k].as_f64().unwrap_or(0.) / 1_073_741_824.;
                    env["machine"] = json!({"cpuCount":v["cpuCount"],"cpuUsedPercent":v["cpuUsedPercent"],"memoryTotalGb":gib("totalMemoryBytes"),
                        "memoryAvailableGb":gib("availableMemoryBytes"),"diskFreeGb":v["diskFreeGb"],"pressure":v["pressure"]});
                }
                Ok(env)
            }
            "t3_environment_preferences_update" => {
                self.full()?;
                let mut patch = pick(
                    input,
                    &[
                        "defaultThreadEnvMode",
                        "newWorktreesStartFromOrigin",
                        "enableProviderUpdateChecks",
                    ],
                );
                let config = db.settings()?;
                for key in ["sourceControlWritingStyle", "backgroundActivity"] {
                    if let Some(v) = input.get(key) {
                        patch[key] = merged(config[key].clone(), v.clone());
                    }
                }
                Ok(preferences(
                    &self.host.update_config(&json!({"patch":patch}))?,
                ))
            }
            "t3_mcp_servers_read" | "t3_mcp_server_update" => self.update_mcp(),
            "t3_theme_read" | "t3_theme_set" => self.theme(),
            "t3_worktree_status" => {
                let project = self.host.project(required(&self.caller, "projectId")?)?;
                Ok(
                    json!({"attached":self.caller["worktreePath"].is_string(),"worktreePath":self.caller["worktreePath"],
                    "branch":self.caller["branch"],"projectWorkspaceRoot":project["workspaceRoot"],
                    "defaultStartFromOrigin":db.settings()?["newWorktreesStartFromOrigin"]!=false}),
                )
            }
            "t3_worktree_list" => {
                let cwd = self.host.database.read(|db| {
                    self.host
                        .thread_cwd(db, &Projection::load(db, self.thread_id())?)
                })?;
                self.host
                    .request("vcs.listRefs", &merged(input.clone(), json!({"cwd":cwd})))
            }
            _ => bail!("Unknown project tool"),
        }
    }
}
