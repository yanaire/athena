use super::*;
mod driver;
use super::globals::{Definition, data, js, string};
use boa_engine::{
    Context as JsContext, JsValue, Module, Source, builtins::promise::PromiseState,
    module::MapModuleLoader,
};
use oxc::{
    allocator::Allocator,
    ast::ast::Statement,
    codegen::Codegen,
    parser::Parser,
    semantic::SemanticBuilder,
    span::SourceType,
    transformer::{TransformOptions, Transformer},
};
use std::rc::Rc;

pub fn compile(file: &str, source: &str) -> Result<(String, Vec<String>)> {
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
    // Collect runtime imports *after* erasing TypeScript. Type-only imports
    // and local type re-exports do not require any files at execution time.
    let imports = program
        .body
        .iter()
        .filter_map(|statement| {
            let specifier = match statement {
                Statement::ImportDeclaration(v) => &v.source,
                Statement::ExportFromDeclaration(v) => &v.source,
                Statement::ExportAllDeclaration(v) => &v.source,
                _ => return None,
            };
            Some(
                specifier
                    .value
                    .as_str()
                    .map(str::to_owned)
                    .context("Invalid module name"),
            )
        })
        .collect::<Result<Vec<_>>>()?;
    Ok((Codegen::new().build(&program).code, imports))
}
pub struct Runtime {
    ctx: JsContext,
    entries: Vec<Definition>,
}
impl Runtime {
    pub fn load(source: &str) -> Result<Self> {
        Self::load_modules("workflow.ts", source, std::iter::empty())
    }

    pub fn load_modules<'a>(
        name: &str,
        source: &str,
        imports: impl Iterator<Item = (&'a str, &'a str)>,
    ) -> Result<Self> {
        // Boa sees only this definition's previously checked, compiled graph.
        // No module can open a file or fetch a package during journal replay.
        let loader = Rc::new(MapModuleLoader::new());
        let mut ctx = js(JsContext::builder().module_loader(loader.clone()).build())?;
        ctx.runtime_limits_mut().set_loop_iteration_limit(100_000);
        ctx.runtime_limits_mut().set_recursion_limit(160);
        ctx.runtime_limits_mut().set_stack_size_limit(8_192);
        js(globals::install(&mut ctx))?;
        let mut parse = |name: &str, source: &str| {
            let input = Source::from_bytes(source).with_path(Path::new(name));
            let module = js(Module::parse(input, None, &mut ctx))
                .with_context(|| format!("Cannot load workflow module {name}"))?;
            loader.insert(name, module.clone());
            Ok::<_, anyhow::Error>(module)
        };
        for (file, code) in imports {
            parse(file, code)?;
        }
        let module = parse(name, source)?;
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
        // A top-level file may export named helpers without declaring any
        // workflows. An unrelated default export is still a definition error.
        if entries.is_empty() {
            let default = js(module.namespace(&mut ctx).get(string("default"), &mut ctx))?;
            if !default.is_undefined() {
                let empty_list = if let Some(array) = default.as_object().filter(|o| o.is_array()) {
                    js(array.get(string("length"), &mut ctx))?.as_number() == Some(0.)
                } else {
                    false
                };
                ensure!(
                    empty_list,
                    "Expected a workflow or list of workflows as the default export"
                );
            }
        }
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
    fn release_script(guide: &str) -> String {
        // Git may check the guide out with CRLF on Windows.
        guide
            .lines()
            .skip_while(|line| *line != "\x60\x60\x60ts")
            .skip(1)
            .take_while(|line| *line != "\x60\x60\x60")
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn original_release_definition() {
        let guide = include_str!("../../contracts/workflows.md");
        let script = release_script(guide);
        assert!(!script.is_empty(), "No release example found");
        assert_eq!(
            release_script(&guide.lines().collect::<Vec<_>>().join("\r\n")),
            script
        );
        let (code, _) = compile("release.ts", &script).unwrap();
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
