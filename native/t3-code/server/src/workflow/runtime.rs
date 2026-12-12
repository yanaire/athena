use super::*;
mod driver;
use super::globals::{Definition, data, js, string};
use boa_engine::{
    Context as JsContext, JsValue, Module, Source, builtins::promise::PromiseState,
    module::IdleModuleLoader,
};
use oxc::{
    allocator::Allocator,
    codegen::Codegen,
    parser::Parser,
    semantic::SemanticBuilder,
    span::SourceType,
    transformer::{TransformOptions, Transformer},
};
use std::rc::Rc;

pub fn compile(file: &str, source: &str) -> Result<String> {
    ensure!(
        source.len() <= 512 * 1024,
        "Definitions can be up to 512 KiB"
    );
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, source, SourceType::ts()).parse();
    if let Some(e) = parsed.diagnostics.first() {
        bail!("{e}");
    }
    let mut program = parsed.program;
    let result = SemanticBuilder::new()
        .with_excess_capacity(2.0)
        .build(&program);
    if let Some(e) = result.diagnostics.first() {
        bail!("{e}");
    }
    let options = TransformOptions::default();
    let result = Transformer::new(&allocator, Path::new(file), &options)
        .build_with_scoping(result.semantic.into_scoping(), &mut program);
    if let Some(e) = result.diagnostics.first() {
        bail!("{e}");
    }
    Ok(Codegen::new().build(&program).code)
}
pub struct Runtime {
    ctx: JsContext,
    entries: Vec<Definition>,
}
impl Runtime {
    pub fn load(source: &str) -> Result<Self> {
        let mut ctx = js(JsContext::builder()
            .module_loader(Rc::new(IdleModuleLoader))
            .build())?;
        ctx.runtime_limits_mut().set_loop_iteration_limit(100_000);
        ctx.runtime_limits_mut().set_recursion_limit(160);
        ctx.runtime_limits_mut().set_stack_size_limit(8_192);
        js(globals::install(&mut ctx))?;
        let module = js(Module::parse(Source::from_bytes(source), None, &mut ctx))?;
        let result = module.load_link_evaluate(&mut ctx);
        js(ctx.run_jobs())?;
        match result.state() {
            PromiseState::Fulfilled(_) => {}
            PromiseState::Rejected(e) => {
                bail!("{}", js(e.to_string(&mut ctx))?.to_std_string_escaped())
            }
            PromiseState::Pending => bail!("Definition module did not finish loading"),
        }
        let entries = globals::entries(&mut ctx);
        ensure!(!entries.is_empty(), "No workflows were declared");
        Ok(Self { ctx, entries })
    }

    pub fn definitions(&self) -> Vec<Value> {
        self.entries
            .iter()
            .map(|entry| entry.info.clone())
            .collect()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn original_release_definition() {
        let guide = include_str!("../../contracts/workflows.md");
        let script = guide
            .split_once("\x60\x60\x60ts\n")
            .unwrap()
            .1
            .split("\x60\x60\x60")
            .next()
            .unwrap();
        let code = compile("release.ts", script).unwrap();
        let runtime = Runtime::load(&code).unwrap();
        let defs = runtime.definitions();
        assert_eq!(defs[0]["name"], "release");
        assert_eq!(defs[0]["payload"]["properties"]["name"]["type"], "string");
        let doc = journal::create(&defs[0], &json!({"name":"v2"}), None, "test").unwrap();
        let mut j = journal::Journal::new(doc, json!({}), vec![]);
        let mut runtime = runtime;
        runtime.execute(&mut j).unwrap();
        assert_eq!(j.doc["run"]["title"], "Release v2");
        assert_eq!(j.doc["run"]["status"], "waiting");
        assert_eq!(
            j.doc["questions"][0]["request"]["title"],
            "Ship v2? 3 fixes"
        );
        let answer = json!({"choice":"Ship"});
        journal::complete(&mut j.doc, "ship", journal::option(Some(&answer)), answer).unwrap();
        let mut after = journal::Journal::new(j.doc, j.store, vec![]);
        let mut runtime = Runtime::load(&code).unwrap();
        runtime.execute(&mut after).unwrap();
        assert_eq!(after.doc["run"]["status"], "completed");
        assert_eq!(after.doc["run"]["result"]["shipped"], "v2");
        assert_eq!(after.doc["steps"][0]["attempts"], 1);
    }
}
