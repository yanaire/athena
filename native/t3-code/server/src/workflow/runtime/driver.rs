use super::super::{
    globals::arg,
    journal::{self, Journal, option},
};
use super::*;
use boa_engine::object::builtins::{JsArray, JsPromise};

type Yield = Result<Option<JsValue>>;

impl Runtime {
    fn value(&mut self, v: &Value) -> Result<JsValue> {
        js(JsValue::from_json(v, &mut self.ctx))
    }
    fn data(&mut self, v: &JsValue) -> Result<Value> {
        js(data(v, &mut self.ctx))
    }
    fn call(&mut self, f: &JsValue, args: &[JsValue]) -> Result<JsValue> {
        js(f.as_callable().context("Expected a function")?.call(
            &JsValue::undefined(),
            args,
            &mut self.ctx,
        ))
    }
    fn property(&mut self, v: &JsValue, key: &str) -> Result<JsValue> {
        js(v.as_object()
            .with_context(|| format!("Missing {key}"))?
            .get(string(key), &mut self.ctx))
    }
    fn array(&mut self, v: &JsValue) -> Result<Vec<JsValue>> {
        let a = js(JsArray::from_object(
            v.as_object().context("Expected an array")?,
        ))?;
        let n = js(a.length(&mut self.ctx))?;
        ensure!(n <= 4096, "Workflow array too large");
        (0..n).map(|i| js(a.get(i, &mut self.ctx))).collect()
    }
    fn resolve(&mut self, value: JsValue) -> Result<JsValue> {
        let Some(p) = value
            .as_object()
            .and_then(|v| JsPromise::from_object(v).ok())
        else {
            return Ok(value);
        };
        js(self.ctx.run_jobs())?;
        match p.state() {
            PromiseState::Fulfilled(v) => Ok(v),
            PromiseState::Rejected(e) => bail!(
                "{}",
                js(e.to_string(&mut self.ctx))?.to_std_string_escaped()
            ),
            PromiseState::Pending => bail!("Promise never settled"),
        }
    }
    pub fn hook_key(
        &mut self,
        name: &str,
        version: &Value,
        hook: &str,
        payload: &Value,
    ) -> Result<Option<String>> {
        let f = self
            .entries
            .iter()
            .find(|e| e.info["name"] == name && e.info["version"] == *version)
            .and_then(|e| e.hooks.iter().find(|(key, _)| key == hook))
            .map(|(_, f)| f.clone());
        let Some(f) = f else { return Ok(None) };
        let payload = self.value(payload)?;
        let v = js(f.call(&JsValue::undefined(), &[payload], &mut self.ctx))?;
        Ok(v.as_string().map(|s| s.to_std_string_escaped()))
    }

    pub fn execute(&mut self, j: &mut Journal) -> Result<()> {
        let run = &j.doc["run"];
        let definition = self
            .entries
            .iter()
            .find(|e| e.info["name"] == run["workflow"] && e.info["version"] == run["version"])
            .context("The workflow version is missing")?;
        let body = definition.body.clone();
        let cleanup = definition.on_end.clone();
        let returns = definition.info["returns"].clone();
        let payload = self.value(&j.doc["payload"])?;
        let info = self.value(&json!({"id":run["runId"]}))?;
        if j.doc["run"]["endedAt"].is_null() {
            let task = js(body.call(
                &JsValue::undefined(),
                &[payload.clone(), info],
                &mut self.ctx,
            ))?;
            if let Some(out) = self.drive(j, &task, 0)? {
                let result = self.data(&out)?;
                schema::check(&returns, &result, "result")?;
                journal::finish(&mut j.doc, "completed", result, Value::Null);
            }
        }
        if j.doc["run"]["endedAt"].is_string() && j.doc["cleaned"] != true {
            if let Some(f) = cleanup {
                let run = &j.doc["run"];
                let end = self.value(
                    &json!({"id":run["runId"],"outcome":run["status"],"reason":run["detail"]}),
                )?;
                // T3 represents an absent cancellation reason as null on the
                // wire, but as an optional string in a script's onEnd callback.
                if run["status"] == "cancelled" && run["detail"].is_null() {
                    js(end.as_object().context("Expected an end result")?.set(
                        string("reason"),
                        JsValue::undefined(),
                        true,
                        &mut self.ctx,
                    ))?;
                }
                let started = now();
                let task = js(f.call(&JsValue::undefined(), &[payload, end], &mut self.ctx))?;
                j.call_index = 0;
                self.code(j, &task, 0).context("onEnd")?;
                // Persist the receipt in the same checkpoint as cleaned, never
                // register an executable step or retain the callback's output.
                j.doc["endReceipt"] = json!({"startedAt":started,"endedAt":now()});
            }
            j.doc["cleaned"] = json!(true);
        }
        journal::progress(&mut j.doc);
        Ok(())
    }
    fn drive(&mut self, j: &mut Journal, task: &JsValue, depth: usize) -> Yield {
        ensure!(depth < 32, "Too many nested workflow effects");
        let object = task
            .as_object()
            .context("Expected an Effect or generator")?;
        let next = js(object.get(string("next"), &mut self.ctx))?;
        if let Some(f) = next.as_callable() {
            let mut response = JsValue::undefined();
            loop {
                let result = js(f.call(task, &[response], &mut self.ctx))?;
                let result = self.resolve(result)?;
                let value = self.property(&result, "value")?;
                if self.property(&result, "done")?.to_boolean() {
                    return Ok(Some(value));
                }
                let Some(v) = self.drive(j, &value, depth + 1)? else {
                    return Ok(None);
                };
                response = v;
            }
        }
        j.operations += 1;
        ensure!(j.operations <= 10_000, "Too many workflow operations");
        let op = js(object.get(string("op"), &mut self.ctx))?
            .as_string()
            .context("Unsupported effect")?
            .to_std_string_escaped();
        let args = js(object.get(string("args"), &mut self.ctx))?;
        let args = self.array(&args)?;
        self.operation(j, &op, &args, depth + 1)
    }

    fn code(&mut self, j: &mut Journal, task: &JsValue, depth: usize) -> Result<Value> {
        let store = j.store.clone();
        let count = j.side_effects.len();
        let previous = j.in_code;
        j.in_code = true;
        let result = self
            .drive(j, task, depth)
            .and_then(|v| self.data(&v.context("A code step cannot suspend")?));
        j.in_code = previous;
        if result.is_err() {
            j.store = store;
            j.side_effects.truncate(count);
        }
        result
    }
    fn operation(&mut self, j: &mut Journal, op: &str, args: &[JsValue], depth: usize) -> Yield {
        let a = arg(args, 0);
        let b = arg(args, 1);
        let c = arg(args, 2);
        let done = Some(JsValue::undefined());
        match op {
            "succeed" => return Ok(Some(a)),
            "fail" => bail!("Effect failed: {}", self.data(&a)?),
            "log" => return Ok(done),
            "gen" | "suspend" => {
                let g = self.call(&a, &[])?;
                return self.drive(j, &g, depth);
            }
            "sync" | "try" | "promise" | "tryPromise" => {
                let f = if a.is_callable() {
                    a
                } else {
                    self.property(&a, "try")?
                };
                let result = self.call(&f, &[])?;
                return Ok(Some(self.resolve(result)?));
            }
            "map" | "flatMap" | "as" => {
                let Some(value) = self.drive(j, &a, depth)? else {
                    return Ok(None);
                };
                if op == "as" {
                    return Ok(Some(b));
                }
                let mapped = self.call(&b, &[value])?;
                return if op == "flatMap" {
                    self.drive(j, &mapped, depth)
                } else {
                    Ok(Some(mapped))
                };
            }
            "catch" | "catchAll" => {
                return match self.drive(j, &a, depth) {
                    Ok(v) => Ok(v),
                    Err(e) => {
                        let task = self.call(&b, &[JsValue::from(string(&e.to_string()))])?;
                        self.drive(j, &task, depth)
                    }
                };
            }
            "all" | "forEach" => {
                let opts = self.data(if op == "all" { &b } else { &c })?;
                let limit = if opts["concurrency"] == "unbounded" {
                    4096
                } else {
                    opts["concurrency"].as_u64().unwrap_or(1).clamp(1, 4096)
                };
                let mut active = 0;
                let mut values = Vec::new();
                for (i, value) in self.array(&a)?.into_iter().enumerate() {
                    if active >= limit || j.doc["run"]["endedAt"].is_string() {
                        break;
                    }
                    let task = if op == "forEach" {
                        self.call(&b, &[value, JsValue::new(i as u32)])?
                    } else {
                        value
                    };
                    match self.drive(j, &task, depth)? {
                        Some(v) => values.push(v),
                        None => active += 1,
                    }
                }
                if active != 0 {
                    return Ok(None);
                }
                return Ok(Some(JsArray::from_iter(values, &mut self.ctx).into()));
            }
            "title" | "tags" | "subject" | "stop" | "skip" => {
                ensure!(!j.in_code, "{op} belongs in the workflow body");
                let value = self.data(&a)?;
                match op {
                    "title" => {
                        j.doc["run"]["title"] = json!(
                            value
                                .as_str()
                                .context("Expected a title")?
                                .chars()
                                .take(200)
                                .collect::<String>()
                        )
                    }
                    "tags" => {
                        ensure!(
                            value
                                .as_array()
                                .is_some_and(|a| a.iter().all(Value::is_string)),
                            "Tags must be text"
                        );
                        j.doc["run"]["tags"] = value;
                    }
                    "subject" => {
                        let sub = journal::subject(&value)?;
                        journal::reference(&mut j.doc, sub.clone(), "");
                        j.doc["run"]["subject"] = sub;
                    }
                    _ => {
                        ensure!(value.is_string(), "Expected a reason");
                        journal::finish(
                            &mut j.doc,
                            if op == "stop" { "stopped" } else { "skipped" },
                            Value::Null,
                            value,
                        );
                        return Ok(None);
                    }
                }
                return Ok(done);
            }
            "pullRequests.wait" => {
                let name = a
                    .as_string()
                    .context("Expected a wait name")?
                    .to_std_string_escaped();
                if let Some(v) = j.register(&name, "wait")? {
                    return Ok(Some(self.value(&v)?));
                }
                let address = self.data(&b)?;
                let options = self.data(&c)?;
                ensure!(
                    matches!(
                        options["until"].as_str(),
                        Some("checks" | "merged" | "closed")
                    ),
                    "Invalid pull request wait"
                );
                j.wait(&name, json!({"op":op,"address":address,"options":options}))?;
                return Ok(None);
            }
            _ if op.starts_with("issues.") || op.starts_with("pullRequests.") => {
                ensure!(j.in_code, "Use {op} inside a named step or onEnd");
                let data = args
                    .iter()
                    .map(|arg| self.data(arg))
                    .collect::<Result<Vec<_>>>()?;
                let result = super::super::forge::execute(j, op, &data)?;
                return if result.is_null() {
                    Ok(done)
                } else {
                    Ok(Some(self.value(&result)?))
                };
            }
            "within" => return self.within(j, args, depth),
            _ if op.starts_with("store.") => return self.store(j, op, args, depth),
            "runs" | "start" | "signal" | "signalAll" | "withdraw" | "cancel" => {
                ensure!(j.in_code, "Use {op} inside a named step");
                let args = args
                    .iter()
                    .map(|arg| self.data(arg))
                    .collect::<Result<Vec<_>>>()?;
                if op == "runs" {
                    let filter = args.first().unwrap_or(&Value::Null);
                    let runs = j
                        .runs
                        .iter()
                        .filter(|v| {
                            (filter["workflow"].is_null()
                                || filter["workflow"] == v["workflow"]
                                || filter["workflow"]["name"] == v["workflow"])
                                && (filter["tag"].is_null()
                                    || list(v, "tags").contains(&filter["tag"]))
                                && (filter["status"].is_null() || filter["status"] == v["status"])
                        })
                        .collect::<Vec<_>>();
                    return Ok(Some(self.value(&json!(runs))?));
                }
                let key = id();
                j.side_effects.push(json!({"op":op,"args":args,"id":key}));
                return Ok(Some(self.value(&json!(key))?));
            }
            _ => {}
        }
        let name = a
            .as_string()
            .context("A step needs a name")?
            .to_std_string_escaped();
        let kind = match op {
            "step" | "step.try" | "invoke" => "step",
            "agent" | "agent.try" => "agent",
            "ask" => "ask",
            "sleep" => "sleep",
            "wait" => "wait",
            _ => bail!("Unsupported workflow operation {op}"),
        };
        if let Some(mut v) = j.register(&name, kind)? {
            // invoke() promises a string to the parent for a cancelled child.
            // Adapt the replay value only, leaving the child's saved result alone.
            if op == "invoke" && v["outcome"] == "cancelled" && v["reason"].is_null() {
                v["reason"] = json!("");
            }
            return Ok(Some(self.value(&v)?));
        }
        let options = self.data(&b)?;
        match op {
            "step" | "step.try" => {
                let before = j.store.clone();
                let events = j.side_effects.len();
                j.code_step = Some(name.clone());
                j.call_index = 0;
                let computed = self.code(j, &c, depth);
                j.code_step = None;
                let computed = computed.and_then(|value| {
                    schema::check(&options["returns"], &value, &name)?;
                    Ok(value)
                });
                let (stored, value) = match computed {
                    Ok(data) => {
                        let result = if op == "step.try" {
                            json!({"outcome":"done","value":data})
                        } else {
                            data.clone()
                        };
                        (data, result)
                    }
                    Err(e) => {
                        j.store = before;
                        j.side_effects.truncate(events);
                        let detail = e.to_string();
                        if op == "step.try" {
                            let result = json!({"outcome":"failed","reason":detail});
                            (result.clone(), result)
                        } else {
                            journal::fail(&mut j.doc, &name, &detail)?;
                            return Err(e.context(format!("Step {name} failed: {detail}")));
                        }
                    }
                };
                journal::complete(&mut j.doc, &name, value.clone(), stored)?;
                return Ok(Some(self.value(&value)?));
            }
            "ask" => {
                required(&options, "title")?;
                let choices = list(&options, "choices");
                ensure!(
                    !choices.is_empty()
                        && choices
                            .iter()
                            .all(|v| v.is_string() || v["value"].is_string()),
                    "Invalid question choices"
                );
                if !list(&j.doc, "questions").iter().any(|q| q["name"] == name) {
                    let thread=list(&j.doc,"steps").iter().rev().find(|s|s["threadId"].is_string())
                        .map(|s|json!({"threadId":s["threadId"],"environmentId":s["environmentId"]}));
                    let mut question = json!({"runId":j.doc["run"]["runId"],"name":name,"request":options,"thread":thread,"askedAt":now()});
                    if let Some(kind) = options["kind"].as_str() {
                        question["kind"] = json!(kind);
                    }
                    j.doc["questions"].as_array_mut().unwrap().push(question);
                }
            }
            "invoke" => {
                let payload = self.data(&c)?;
                let extra = self.data(&arg(args, 3))?;
                j.wait(
                    &name,
                    json!({"op":"invoke","workflow":options,"payload":payload,"options":extra}),
                )?;
                return Ok(None);
            }
            "agent" | "agent.try" => {
                required(&options, "brief")?;
            }
            "sleep" => {
                duration(&options)?;
            }
            _ => {}
        }
        let options = if op == "sleep" {
            json!({"timeout":options})
        } else {
            options
        };
        j.wait(&name, json!({"op":op,"options":options}))?;
        Ok(None)
    }

    fn store(&mut self, j: &mut Journal, op: &str, args: &[JsValue], depth: usize) -> Yield {
        ensure!(j.in_code, "Use {op} inside a named step");
        if op == "store.transaction" {
            return self.drive(j, &arg(args, 0), depth);
        }
        let key = arg(args, 0)
            .as_string()
            .context("Expected a store key")?
            .to_std_string_escaped();
        ensure!(key.len() <= 512, "Store key too long");
        let schema = self.data(&arg(args, 1))?;
        if op == "store.entries" {
            let mut values = vec![];
            for (k, v) in j.store.as_object().context("Expected a store")? {
                if k.starts_with(&key) {
                    schema::check(&schema, v, k)?;
                    values.push(json!({"key":k,"value":v}));
                }
            }
            return Ok(Some(self.value(&json!(values))?));
        }
        ensure!(!key.is_empty(), "Expected a store key");
        let old = j.store.get(&key);
        if let Some(v) = old
            && matches!(op, "store.get" | "store.update")
        {
            schema::check(&schema, v, &key)?;
        }
        let input = self.value(&option(old))?;
        let output = match op {
            "store.get" => return Ok(Some(input)),
            "store.delete" => JsValue::undefined(),
            "store.update" => self.call(&arg(args, 2), &[input])?,
            "store.set" => arg(args, 2),
            _ => bail!("Unknown store operation"),
        };
        if output.is_undefined() {
            j.store
                .as_object_mut()
                .context("Missing store")?
                .remove(&key);
        } else {
            let value = self.data(&output)?;
            schema::check(&schema, &value, &key)?;
            j.store[&key] = value;
        }
        if op == "store.update" {
            return Ok(Some(self.value(&option(j.store.get(&key)))?));
        }
        Ok(Some(JsValue::undefined()))
    }

    fn within(&mut self, j: &mut Journal, args: &[JsValue], depth: usize) -> Yield {
        let pool = arg(args, 0)
            .as_string()
            .context("Missing pool name")?
            .to_std_string_escaped();
        ensure!(
            !pool.is_empty() && !j.held.contains(&pool),
            "Invalid or nested pool {pool}"
        );
        let options = self.data(&arg(args, 1))?;
        ensure!(
            options["limit"]
                .as_u64()
                .is_some_and(|n| (1..=4096).contains(&n)),
            "Invalid pool limit"
        );
        let mut name = format!("@pool:{pool}");
        let mut index = 1;
        while j.seen.contains(&name) {
            index += 1;
            name = format!("@pool:{pool}#{index}");
        }
        if let Some(v) = j.register(&name, "queue")? {
            return Ok(Some(self.value(&v)?));
        }
        if j.doc["grants"].get(&name).is_none() {
            j.wait(
                &name,
                json!({"op":"queue","pool":pool,"limit":options["limit"]}),
            )?;
            return Ok(None);
        }
        j.held.push(pool);
        let result = self.drive(j, &arg(args, 2), depth);
        j.held.pop();
        if let Some(value) = result? {
            let v = self.data(&value)?;
            journal::complete(&mut j.doc, &name, v, Value::Null)?;
            j.doc["grants"].as_object_mut().unwrap().remove(&name);
            return Ok(Some(value));
        }
        Ok(None)
    }
}
