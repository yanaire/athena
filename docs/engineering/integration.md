# Engineering SDK integration baseline

Audit date 2026-11-30 (Asia/Seoul). The supplied `athena-1` checkout points at a different repository. Engineering development uses a separate `yanaire/athena` clone on `feat/athena-engineering-ecosystem`.

| Source | Status at audit | Revision |
| --- | --- | --- |
| `main` | Includes merged research workflow PRs #32 and #33 | `de1b59050d3a8501672412e8e049f131a0d9e04e` |
| [#44](https://github.com/yanaire/athena/pull/44) | Open draft, selected integration base | `4d8250d7c2a5851d43aeb57d022d179322333af4` |
| [#42](https://github.com/yanaire/athena/pull/42) | Open, second parent of the #44 merge | `5631c019c5d4af9faa3e4d5faf1f2f446be666f9` |
| [#43](https://github.com/yanaire/athena/pull/43) | Open, first parent of the #44 merge | `65e7e30037e0e888f3868f49f8c5530b70f530ff` |
| [#28](https://github.com/yanaire/athena/pull/28) | Open, branch is outside #44 history | `ff922e1e47` |
| [#29](https://github.com/yanaire/athena/pull/29) | Open, fixed FreeCAD API procedure adapted in #44 | `0f3eb98f15` |
| [#30](https://github.com/yanaire/athena/pull/30) | Open, GUI procedure branch is outside #44 history | `206f634973` |
| [#31](https://github.com/yanaire/athena/pull/31) | Open, native QuickJS support exists in #44 independently of this branch | `342de79ec8` |

The engineering branch subsequently integrated #44 at `fa4807c731dd5d4a387ba32e53ca5462ed4c9900`. This fast-moving upstream revision adds scoped native analysis, figure viewing, research knowledge, legacy artifact migration and live research acceptance. The engineering bridge uses its figure viewer.

The #44 candidate contains the Antigravity Team, Flow, Results and Tools layout, the native Tauri bridge, the scoped provider loop, the run journal, SQLite publications with SHA-256, local research workflows, declarative skills, a managed MCP registry and bounded WASI and QuickJS. It exposes fixed local FreeCAD and ngspice actions. The MATLAB batch procedure is available in the native CLI. Its [integration ledger](../integration/implementation-status.md) identifies the upstream responsibilities. GitHub showed no later PR replacing this integration or an independent merged Surface Engine.

## Local baseline

- Linux x86_64 on Debian 13, Rust 1.99.1, Node 24.22.3 and CPython 3.12.14.
- `cargo +1.99.1 test --locked --workspace` passed at the selected base. Ignored tests require separately prepared WASI guests or live programs.
- `cargo +1.99.1 fmt --all --check` found two upstream differences, corrected in the baseline commit.
- `npm run check` passed. The first `npm test` run reported 326 pass, 20 fail and 7 skipped before preparing the existing WASI runner. The raw log is `/tmp/athena-baseline-node.log` in the execution environment.
- FreeCAD's Python module and KiCad 9.0.2 were already present. ngspice 44.2 was obtained in a task-local directory. This environment has no macOS or Windows installation and no licensed MATLAB.
