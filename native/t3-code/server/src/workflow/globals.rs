//! The T3 script bindings are native Rust functions. A primitive produces an
//! iterator yielding one operation to the durable driver. The driver's reply
//! becomes the return value of the user's 'yield*' expression.
use super::*;
use boa_engine::{
    Context, JsError, JsNativeError, JsObject, JsResult, JsString, JsSymbol, JsValue,
    NativeFunction, object::builtins::JsArray, property::Attribute,
};
use std::cell::RefCell;

pub struct Definition {
    pub info: Value,
    pub body: JsObject,
    pub on_end: Option<JsObject>,
    pub hooks: Vec<(String, JsObject)>,
}
type Entries = RefCell<Vec<Definition>>;

pub fn entries(ctx: &mut Context) -> Vec<Definition> {
    ctx.remove_data::<Entries>()
        .map(|v| v.into_inner())
        .unwrap_or_default()
}
pub fn err(reason: impl ToString) -> JsError {
    JsNativeError::typ().with_message(reason.to_string()).into()
}
pub fn string(key: &str) -> JsString {
    JsString::from(key)
}
pub fn js<T>(r: JsResult<T>) -> Result<T> {
    r.map_err(|e| anyhow!(e.to_string()))
}
pub fn arg(args: &[JsValue], i: usize) -> JsValue {
    args.get(i).cloned().unwrap_or_else(JsValue::undefined)
}
pub fn data(value: &JsValue, ctx: &mut Context) -> JsResult<Value> {
    let v = value.to_json(ctx)?.unwrap_or_default();
    if v.to_string().len() > 2_097_152 {
        return Err(err("Workflow value exceeds 2 MiB"));
    }
    Ok(v)
}
fn to_string(value: &JsValue, ctx: &mut Context) -> JsResult<String> {
    Ok(value.to_string(ctx)?.to_std_string_escaped())
}
fn object(ctx: &Context) -> JsObject {
    JsObject::with_object_proto(ctx.intrinsics())
}
fn method(
    ctx: &mut Context,
    target: &JsObject,
    key: &str,
    func: NativeFunction,
) -> JsResult<JsObject> {
    let f: JsObject = func.to_js_function(ctx.realm()).into();
    target.set(string(key), f.clone(), true, ctx)?;
    Ok(f)
}
fn bind(ctx: &mut Context, name: &str, target: JsObject) -> JsResult<()> {
    ctx.register_global_property(string(name), target, Attribute::READONLY)
}

fn iterator(_this: &JsValue, _args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let obj = object(ctx);
    obj.set(string("effect"), _this.clone(), true, ctx)?;
    method(
        ctx,
        &obj,
        "next",
        NativeFunction::from_fn_ptr(|this, args, ctx| {
            let it = this.as_object().ok_or_else(|| err("Invalid operation"))?;
            let done = it.get(string("started"), ctx)?.to_boolean();
            let value = if done {
                arg(args, 0)
            } else {
                it.get(string("effect"), ctx)?
            };
            it.set(string("started"), true, true, ctx)?;
            let item = object(ctx);
            item.set(string("done"), done, true, ctx)?;
            item.set(string("value"), value, true, ctx)?;
            Ok(item.into())
        }),
    )?;
    Ok(obj.into())
}

fn operation(kind: &str, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let value = object(ctx);
    let iter = NativeFunction::from_fn_ptr(iterator).to_js_function(ctx.realm());
    value.set(JsSymbol::iterator(), iter, true, ctx)?;
    value.set(string("op"), string(kind), true, ctx)?;
    let params = JsArray::from_iter(args.iter().cloned(), ctx);
    value.set(string("args"), params, true, ctx)?;
    Ok(value.into())
}

fn op(ctx: &mut Context, target: &JsObject, key: &str, kind: &'static str) -> JsResult<JsObject> {
    method(
        ctx,
        target,
        key,
        NativeFunction::from_copy_closure(move |_, args, c| operation(kind, args, c)),
    )
}

fn register(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let name = to_string(&arg(args, 0), ctx)?;
    let options = arg(args, 1)
        .as_object()
        .ok_or_else(|| err("Missing workflow options"))?;
    let body = arg(args, 2)
        .as_callable()
        .ok_or_else(|| err("Expected a workflow generator"))?;
    let on_end = options.get(string("onEnd"), ctx)?.as_callable();
    let mut hooks = vec![];
    if let Some(triggers) = options.get(string("triggers"), ctx)?.as_object() {
        let triggers = JsArray::from_object(triggers)?;
        if triggers.length(ctx)? > 100 {
            return Err(err("Too many triggers"));
        }
        for i in 0..triggers.length(ctx)? {
            let trigger = triggers
                .get(i, ctx)?
                .as_object()
                .ok_or_else(|| err("Invalid trigger"))?;
            if let Some(key) = trigger.get(string("key"), ctx)?.as_callable() {
                let hook_name = trigger.get(string("name"), ctx)?;
                hooks.push((to_string(&hook_name, ctx)?, key));
            }
        }
    }
    let mut info = data(&options.into(), ctx)?;
    if name.trim().is_empty()
        || name.len() > 200
        || name.contains('\0')
        || !info["payload"].is_object()
        || info["version"].as_u64().is_none_or(|n| n > u32::MAX as u64)
    {
        return Err(err(
            "A workflow requires a name, integer version and payload schema",
        ));
    }
    if info.get("concurrency").is_some()
        && !info["concurrency"]
            .as_u64()
            .is_some_and(|n| (1..=4096).contains(&n))
    {
        return Err(err("Workflow concurrency must be a positive integer"));
    }
    info["name"] = json!(name);
    info.as_object_mut().unwrap().remove("onEnd");
    let handle = json!({"name":name,"version":info["version"]});
    let entries = ctx
        .get_data::<Entries>()
        .ok_or_else(|| err("Missing registration context"))?;
    if entries.borrow().len() >= 256 {
        return Err(err("Too many workflow versions"));
    }
    entries.borrow_mut().push(Definition {
        info,
        body,
        on_end,
        hooks,
    });
    JsValue::from_json(&handle, ctx)
}

fn store_entry(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let entry = object(ctx);
    let key = arg(args, 0);
    let schema = arg(args, 1);
    for (key_name, kind) in [("get", "store.get"), ("delete", "store.delete")] {
        let effect = operation(kind, &[key.clone(), schema.clone()], ctx)?;
        entry.set(string(key_name), effect, true, ctx)?;
    }
    for (key_name, kind) in [("set", "store.set"), ("update", "store.update")] {
        let captures = (key.clone(), schema.clone());
        let f = NativeFunction::from_copy_closure_with_captures(
            move |_, args, values, ctx| {
                operation(
                    kind,
                    &[values.0.clone(), values.1.clone(), arg(args, 0)],
                    ctx,
                )
            },
            captures,
        );
        method(ctx, &entry, key_name, f)?;
    }
    Ok(entry.into())
}

fn t3(ctx: &mut Context) -> JsResult<()> {
    let root = object(ctx);
    method(
        ctx,
        &root,
        "workflow",
        NativeFunction::from_fn_ptr(register),
    )?;
    for key in [
        "title",
        "tags",
        "subject",
        "step",
        "ask",
        "wait",
        "agent",
        "sleep",
        "stop",
        "skip",
        "invoke",
        "within",
        "start",
        "runs",
        "cancel",
        "withdraw",
        "signal",
        "signalAll",
    ] {
        let f = op(ctx, &root, key, key)?;
        match key {
            "step" => {
                op(ctx, &f, "try", "step.try")?;
            }
            "agent" => {
                op(ctx, &f, "try", "agent.try")?;
            }
            _ => {}
        }
    }
    let store = object(ctx);
    method(
        ctx,
        &store,
        "entry",
        NativeFunction::from_fn_ptr(store_entry),
    )?;
    op(ctx, &store, "entries", "store.entries")?;
    op(ctx, &store, "transaction", "store.transaction")?;
    root.set(string("store"), store, true, ctx)?;
    for key in ["every", "daily", "webhook"] {
        method(
            ctx,
            &root,
            key,
            NativeFunction::from_copy_closure(move |_, args, c| {
                let first = data(&arg(args, 0), c)?;
                let trigger = match key {
                    "every" => {
                        json!({"kind":"schedule","schedule":{"type":"interval","everyMs":duration(&first).map_err(err)?}})
                    }
                    "daily" => {
                        let mut rec = json!({"kind":"schedule","schedule":{"type":"fixed_time","timeOfDay":first}});
                        let options = data(&arg(args, 1), c)?;
                        if options["weekdays"].is_array() {
                            rec["schedule"]["weekdays"] = options["weekdays"].clone();
                        }
                        rec
                    }
                    _ => json!({"kind":"webhook","name":first}),
                };
                let result = JsValue::from_json(&trigger, c)?;
                if key == "webhook"
                    && let Some(opts) = arg(args, 1).as_object()
                {
                    let f = opts.get(string("key"), c)?;
                    result.as_object().unwrap().set(string("key"), f, true, c)?;
                }
                Ok(result)
            }),
        )?;
    }
    for (key, functions) in [
        (
            "issues",
            &["read", "list", "create", "setState", "comment"][..],
        ),
        (
            "pullRequests",
            &["read", "list", "wait", "act", "comment"][..],
        ),
    ] {
        let forge = object(ctx);
        method(
            ctx,
            &forge,
            "opened",
            NativeFunction::from_copy_closure(move |_, args, c| {
                let mut options = data(&arg(args, 0), c)?;
                if !options.is_object() {
                    return Err(err("Missing project trigger options"));
                }
                options["kind"] = json!(key);
                JsValue::from_json(&options, c)
            }),
        )?;
        for &action in functions {
            method(
                ctx,
                &forge,
                action,
                NativeFunction::from_copy_closure(move |_, args, c| {
                    operation(&format!("{key}.{action}"), args, c)
                }),
            )?;
        }
        root.set(string(key), forge, true, ctx)?;
    }
    for key in [
        "Tick",
        "WebhookRequest",
        "Issue",
        "IssueDetail",
        "PullRequest",
        "PullRequestStanding",
    ] {
        let schema = match key {
            "Tick" => {
                json!({"type":"object","required":["scheduledAt"],"properties":{"scheduledAt":{"type":"string"}}})
            }
            "WebhookRequest" => {
                json!({"type":"object","required":["method","headers","query","body"]})
            }
            _ => json!({"type":"object"}),
        };
        let v = JsValue::from_json(&schema, ctx)?;
        root.set(string(key), v, true, ctx)?;
    }
    bind(ctx, "T3", root)
}

pub fn install(ctx: &mut Context) -> JsResult<()> {
    ctx.insert_data(Entries::default());
    t3(ctx)?;
    let schema = object(ctx);
    for (key, kind) in [
        ("String", "string"),
        ("Number", "number"),
        ("Boolean", "boolean"),
        ("Int", "integer"),
        ("Null", "null"),
        ("Void", "null"),
        ("Unknown", ""),
        ("Json", ""),
        ("Any", ""),
    ] {
        let schema_value = if kind.is_empty() {
            json!({})
        } else {
            json!({"type":kind})
        };
        let v = JsValue::from_json(&schema_value, ctx)?;
        schema.set(string(key), v, true, ctx)?;
    }
    for key in [
        "Struct",
        "Array",
        "Record",
        "Literals",
        "Literal",
        "Union",
        "NullOr",
        "optional",
        "optionalKey",
    ] {
        method(
            ctx,
            &schema,
            key,
            NativeFunction::from_copy_closure(move |_, args, c| {
                let args = args
                    .iter()
                    .map(|arg| data(arg, c))
                    .collect::<JsResult<Vec<_>>>()?;
                let schema = schema::build(key, &args).map_err(err)?;
                JsValue::from_json(&schema, c)
            }),
        )?;
    }
    bind(ctx, "Schema", schema)?;
    let option = object(ctx);
    for key in [
        "isSome",
        "isNone",
        "getOrUndefined",
        "getOrNull",
        "getOrElse",
        "getOrThrow",
        "some",
        "none",
        "fromNullable",
    ] {
        method(
            ctx,
            &option,
            key,
            NativeFunction::from_copy_closure(move |_, args, c| {
                let first = arg(args, 0);
                if matches!(key, "some" | "none" | "fromNullable") {
                    let some =
                        key == "some" || key == "fromNullable" && !first.is_null_or_undefined();
                    let v = object(c);
                    v.set(
                        string("_tag"),
                        string(if some { "Some" } else { "None" }),
                        true,
                        c,
                    )?;
                    if some {
                        v.set(string("value"), first, true, c)?;
                    }
                    return Ok(v.into());
                }
                let v = first.as_object().ok_or_else(|| err("Expected an Option"))?;
                let tag = v.get(string("_tag"), c)?;
                let some = to_string(&tag, c)? == "Some";
                match key {
                    "isSome" => Ok(JsValue::new(some)),
                    "isNone" => Ok(JsValue::new(!some)),
                    _ if some => v.get(string("value"), c),
                    "getOrThrow" => Err(err("Empty option")),
                    "getOrElse" => arg(args, 1)
                        .as_callable()
                        .ok_or_else(|| err("Expected a fallback"))?
                        .call(&JsValue::undefined(), &[], c),
                    "getOrNull" => Ok(JsValue::null()),
                    _ => Ok(JsValue::undefined()),
                }
            }),
        )?;
    }
    bind(ctx, "Option", option)?;
    let effect = object(ctx);
    method(
        ctx,
        &effect,
        "fn",
        NativeFunction::from_fn_ptr(|_, args, _| {
            if let Some(f) = args.iter().find(|v| v.is_callable()) {
                Ok(f.clone())
            } else {
                Err(err("Expected a function"))
            }
        }),
    )?;
    for key in [
        "gen",
        "succeed",
        "fail",
        "sync",
        "suspend",
        "all",
        "map",
        "flatMap",
        "try",
        "promise",
        "tryPromise",
        "catch",
        "catchAll",
        "as",
        "log",
        "forEach",
    ] {
        op(ctx, &effect, key, key)?;
    }
    let unit = operation("succeed", &[], ctx)?;
    effect.set(string("void"), unit, true, ctx)?;
    bind(ctx, "Effect", effect)?;
    let time = object(ctx);
    for (key, unit) in [
        ("millis", 1.),
        ("seconds", 1_000.),
        ("minutes", 60_000.),
        ("hours", 3_600_000.),
        ("days", 86_400_000.),
        ("weeks", 604_800_000.),
    ] {
        method(
            ctx,
            &time,
            key,
            NativeFunction::from_copy_closure(move |_, args, c| {
                Ok(JsValue::new(unit * arg(args, 0).to_number(c)?))
            }),
        )?;
    }
    method(
        ctx,
        &time,
        "toMillis",
        NativeFunction::from_fn_ptr(|_, args, c| {
            Ok(JsValue::new(
                duration(&data(&arg(args, 0), c)?).map_err(err)? as f64,
            ))
        }),
    )?;
    bind(ctx, "Duration", time)?;
    let schedules = object(ctx);
    for key in ["exponential", "spaced", "recurs", "fixed"] {
        method(
            ctx,
            &schedules,
            key,
            NativeFunction::from_copy_closure(move |_, args, c| {
                let v = data(&arg(args, 0), c)?;
                JsValue::from_json(&json!({"kind":key,"value":v}), c)
            }),
        )?;
    }
    bind(ctx, "Schedule", schedules)
}
