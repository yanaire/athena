#!/usr/bin/env python3
"""Build Athena on a snapshot of the Rust T3 sources. Never edit the other checkout."""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

NATIVE = Path(__file__).resolve().parent
REPO = NATIVE.parents[1]
CACHE = REPO / "target" / "athena-native-fork"
OUT = REPO / "target" / "athena-native-adapter"
EXTRAS = NATIVE / "overlay"


def edit(path: Path, pattern: str, replacement: str):
    data = path.read_text(encoding="utf-8")
    result, count = re.subn(pattern, lambda match: match.expand(replacement), data)
    if count != 1:
        raise RuntimeError(
            f"T3 interface changed at {path.name}, expected one match for {pattern!r}, found {count}. No source checkout was changed."
        )
    path.write_text(result, encoding="utf-8")


def add_dependency(manifest: Path, viewers: bool = False):
    features = ', features = ["viewers"]' if viewers else ""
    dependency = (
        "athena-t3-native = { path = " + json.dumps(str(NATIVE)) + features + " }"
    )
    edit(
        manifest,
        r"(?m)^\[dependencies\]$",
        "[dependencies]\n" + dependency.replace("\\", "\\\\"),
    )


def integrate_claude(server: Path):
    """Use the existing one-turn host transport. Keep generated tools untouched."""
    catalog = server / "mcp/catalog.rs"
    edit(
        catalog,
        r"(?m)^static CATALOG:",
        "use athena_t3_native::provider as athena_tool;\n"
        "static ATHENA:LazyLock<Value>=LazyLock::new(athena_tool::mcp_definition);\n"
        "static CATALOG:",
    )
    edit(
        catalog,
        r"(CATALOG\s*\.iter\(\)\s*\.filter_map\([^\{\};]*?\))\s*\.collect\(\)",
        r"\1"
        + "\n.chain(crate::worker::athena::for_claude(turn).then(|| &*ATHENA)).collect()",
    )
    edit(
        catalog,
        r"(fn\s+lookup\s*\(\s*turn\s*:[^{]+\{)",
        r"\1"
        + "\n    if name==athena_tool::NAME{return crate::worker::athena::for_claude(turn).then(|| &*ATHENA);}",
    )
    edit(
        catalog,
        r"(fn\s+valid\s*\(\s*tool\s*:[^{]+\{)",
        r"\1"
        + '\n    if tool["name"]==athena_tool::NAME{return athena_tool::parse(input).is_ok();}',
    )
    actions = server / "mcp/actions.rs"
    edit(
        actions,
        r"(async fn\s+invoke\s*\(\s*turn\s*:[^{]+\{)",
        r"\1"
        + """
    if name == athena_t3_native::provider::NAME {
        Call::new(turn,name,&input)?.may_write()?;
        return crate::worker::athena::from_claude(turn,&input).await;
    }""",
    )
    claude = server / "worker/claude.rs"
    edit(
        claude,
        r"(let\s+config\s*=\s*turn\.tools\.claude\(\)\?;)",
        """if super::athena::for_claude(turn) {
        args.extend(["--append-system-prompt",athena_t3_native::provider::INSTRUCTIONS]);
    }
    """
        + r"\1",
    )
    # Keep inline data and retrieved text out of Claude's generic command log.
    edit(
        claude,
        r"(fn\s+sensitive\s*\(\s*name\s*:[^{]+\{)",
        r"\1" + '\n    if name=="mcp__t3-code__athena_research"{return true;}',
    )


def integrate(root: Path):
    ui = root / "src"
    server = root / "server/src"
    add_dependency(root / "Cargo.toml", viewers=True)
    add_dependency(root / "server/Cargo.toml", viewers=True)
    deps = [
        "athena-panel = { path = "
        + json.dumps(str(NATIVE.parent / "engine"))
        + ", default-features = false }",
        "athena-storage = { path = "
        + json.dumps(str(REPO / "crates/athena-storage"))
        + " }",
        'rusqlite = { version = "0.43", features = ["bundled"] }',
        'tempfile = "3"',
        'sha2 = "0.10"',
    ]
    edit(
        root / "Cargo.toml",
        r"(?m)^\[dependencies\]$",
        "[dependencies]\n" + "\n".join(deps).replace("\\", "\\\\"),
    )
    (ui / "bin").mkdir(exist_ok=True)
    shutil.copyfile(
        NATIVE / "t3/src/bin/athena-migrate.rs", ui / "bin/athena-migrate.rs"
    )
    binding = (
        (NATIVE / "t3/src/lib.rs")
        .read_text()
        .replace("use t3_server::Workspace;", "use crate::Workspace;")
    )
    (server / "athena.rs").write_text(binding + (EXTRAS / "connect.rs").read_text())
    shutil.copyfile(EXTRAS / "worker.rs", server / "worker/athena.rs")
    edit(server / "lib.rs", r"(?m)^mod worker;", "pub mod athena;\nmod worker;")
    edit(server / "worker.rs", r"(?m)^mod codex;", "pub(crate) mod athena;\nmod codex;")
    integrate_claude(server)
    codex = server / "worker/codex.rs"
    edit(
        codex,
        r"(let\s+method\s*=\s*if\s+let\s+Some\(native\)\s*=\s*&turn\.session)",
        r"super::athena::configure(turn, &mut thread);\n    \1",
    )
    edit(
        codex,
        r"(let\s+method\s*=\s*frame\[\s*\"method\"\s*\]\.as_str\(\);)",
        r"""\1
        if method==Some("item/tool/call") && !frame["id"].is_null() && params["tool"]=="athena_research" {
            let result=super::athena::answer(turn,params,native,turn_id.as_deref()).await;
            process.send(json!({"id":frame["id"],"result":result})).await?;
            continue;
        }""",
    )
    shutil.copyfile(EXTRAS / "window.rs", ui / "athena.rs")
    (ui / "athena").mkdir(exist_ok=True)
    shutil.copyfile(EXTRAS / "reader.rs", ui / "athena/reader.rs")
    shutil.copyfile(EXTRAS / "ui_test.rs", ui / "athena/ui_test.rs")
    edit(ui / "main.rs", r"(?m)^mod app;", "mod app;\nmod athena;")
    edit(ui / "main.rs", r'"\.t3-rust"', '".athena-t3-rust"')
    edit(ui / "main.rs", r'"local\.t3code\.rust"', '"local.athena.t3.rust"')
    edit(ui / "main.rs", r'"T3 Code · Rust \(local fork\)"', '"Athena · T3"')
    edit(
        ui / "jobs.rs",
        r"(?m)^(\s*)runtime\s*:\s*Handle,",
        r"\1pub(crate) runtime: Handle,",
    )
    panels = ui / "panels.rs"
    edit(panels, r"(pub enum Panel\s*\{)", r"\1\n    Research,")
    edit(
        panels,
        r"(pub struct Tools\s*\{)",
        r"\1\n    pub research:crate::athena::ResearchView,",
    )
    edit(
        panels,
        r"(Panel::Side\s*=>\s*self\.refresh_side\(\))",
        r"Panel::Research => self.refresh_research(),\n            \1",
    )
    edit(
        panels, r'(Panel::Side\s*=>\s*"사이드 채팅")', r'Panel::Research => "결과물",\1'
    )
    edit(
        panels,
        r"(Panel::Side\s*=>\s*self\.side_chat\(ui\))",
        r"Panel::Research => self.research_panel(ui),\n                    \1",
    )
    chat = ui / "chat.rs"
    edit(
        chat,
        r"(fn\s+welcome\(\s*&mut self,\s*ui:\s*&mut Ui\s*\)\s*\{)",
        r"\1" + "\n        if self.research_welcome(ui) { return; }",
    )
    app = ui / "app.rs"
    edit(
        app,
        r'(\(\s*Panel::Terminal\s*,\s*Icon::Terminal\s*,\s*"터미널"\s*,?\s*\))',
        r'(Panel::Research,Icon::Archive,"결과물"),\1',
    )
    edit(
        app,
        r"(self\.detail\s*=\s*data;)",
        r"\1\n                self.refresh_research();",
    )
    edit(
        app,
        r"(if\s+self\.tools\.panel\s*!=\s*Panel::None\s*\{\s*self\.side_panel\(ctx\);)",
        r"self.poll_research(ctx);\n        \1",
    )
    fixture = EXTRAS / "fixture.rs"
    if fixture.exists():
        shutil.copyfile(fixture, root / "tests/fixtures/athena.rs")
        shutil.copyfile(
            EXTRAS / "claude_fixture.rs", root / "tests/fixtures/claude_fixture.rs"
        )
        shutil.copyfile(EXTRAS / "chat_test.rs", root / "tests/athena_chat.rs")
        with (root / "Cargo.toml").open("a") as file:
            file.write(
                '\n[[bin]]\nname="athena-offline-peer"\npath="tests/fixtures/athena.rs"\nrequired-features=["smoke"]\ntest=false\nbench=false\n'
            )

    for source, target in [
        ("tests/handoff.rs", "tests/athena_handoff.rs"),
        ("tests/support/chat.rs", "tests/support/chat.rs"),
        ("examples/verify_handoff.rs", "examples/verify_handoff.rs"),
    ]:
        dest = root / target
        dest.parent.mkdir(exist_ok=True)
        dest.write_text(
            (NATIVE / "t3" / source)
            .read_text()
            .replace("athena_native_host::bind", "t3_server::athena::bind")
        )


def hash_tree(base: Path) -> str:
    digest = hashlib.sha256()
    for path in sorted(base.rglob("*")):
        if path.is_file():
            digest.update(str(path.relative_to(base)).encode())
            digest.update(hashlib.sha256(path.read_bytes()).digest())
    return digest.hexdigest()


def snapshot(checkout: Path) -> tuple[Path, str]:
    original = checkout / "native/t3-code"
    if not (original / "server/Cargo.toml").is_file():
        raise RuntimeError("Select a T3 checkout containing native/t3-code with --t3.")
    CACHE.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=CACHE) as temporary:
        temp = Path(temporary)
        base = temp / "snapshot"
        root = base / "native/t3-code"
        # Include source and declared build assets only. Never copy a target
        # directory, a .git folder, credentials, configuration or user state.
        for pattern in (
            "Cargo.*",
            "src/**/*.rs",
            "tests/**/*.rs",
            "server/Cargo.toml",
            "server/src/**/*.rs",
            "server/contracts/*.json",
        ):
            for path in sorted(original.glob(pattern)):
                if (
                    path.is_symlink()
                    or not path.is_file()
                    or path.suffix not in (".rs", ".json", ".toml", ".lock")
                ):
                    continue
                dest = root / path.relative_to(original)
                dest.parent.mkdir(parents=True, exist_ok=True)
                shutil.copyfile(path, dest)
        for pattern in (
            "docs/user/workflows.md",
            "packages/source-control-github/src/server/*.graphql",
            "packages/issue-tracker-linear/src/server/*.graphql",
        ):
            for path in checkout.glob(pattern):
                dest = base / path.relative_to(checkout)
                dest.parent.mkdir(parents=True, exist_ok=True)
                shutil.copyfile(path, dest)
        icon = base / "assets/dev/blueprint-web-icon-192x192.png"
        icon.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(REPO / "assets/icon-light.png", icon)
        # Retain a clean source tree so a tested revision can be reused even
        # if the parallel T3 checkout is in the middle of another change.
        source_id = hash_tree(base)
        clean = CACHE / ("source-" + source_id)
        if not clean.exists():
            raw = temp / "raw"
            shutil.copytree(base, raw)
            raw.rename(clean)
        integrate(root)
        destination = CACHE / hash_tree(base)[:20]
        if not destination.exists():
            base.rename(destination)
        return destination / "native/t3-code", source_id


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "action", choices=("prepare", "check", "test", "build", "run", "migrate")
    )
    source = parser.add_mutually_exclusive_group()
    source.add_argument("--t3", type=Path, default=REPO / "target/athena-t3")
    source.add_argument(
        "--tested",
        action="store_true",
        help="use the T3 source from the most recent successful native test",
    )
    args, extra = parser.parse_known_args()
    if extra and (args.action not in ("run", "migrate") or extra[0] != "--"):
        parser.error("Pass options after 'run --' or 'migrate --'.")
    last = CACHE / "last-tested"
    checkout = args.t3.resolve()
    if args.tested:
        if not last.is_file():
            parser.error("Run fork.py test once before selecting --tested.")
        ref = last.read_text().strip()
        if not re.fullmatch("[0-9a-f]{64}", ref):
            parser.error("Invalid tested revision.")
        checkout = CACHE / ("source-" + ref)
        if not checkout.is_dir() or hash_tree(checkout) != ref:
            parser.error(
                "The tested source is missing or has changed. Run fork.py test again."
            )
    root, source_id = snapshot(checkout)
    print("Athena native source", root, flush=True)
    if args.action == "prepare":
        return
    launch = args.action in ("run", "migrate")
    action = "build" if launch else args.action
    binary = "athena-migrate" if args.action == "migrate" else "t3-code"
    common = [
        "--manifest-path",
        str(root / "Cargo.toml"),
        "--target-dir",
        str(OUT),
        "-p",
        "t3-code",
    ]
    command = ["cargo", action, *common]
    if args.action == "test":
        command.extend(
            [
                "--features",
                "smoke",
                "--bin",
                "athena-migrate",
                "--test",
                "athena_chat",
                "--test",
                "athena_handoff",
            ]
        )
    elif launch:
        command.extend(["--bin", binary])
    else:
        command.append("--bins")
    subprocess.run(command, cwd=root, check=True)
    if args.action == "test":
        subprocess.run(
            [
                "cargo",
                "test",
                *common,
                "--locked",
                "--features",
                "smoke",
                "--bin",
                "t3-code",
                "--",
                "athena::ui_test::",
            ],
            cwd=root,
            check=True,
        )
        subprocess.run(
            [
                "cargo",
                "build",
                *common,
                "--locked",
                "--bin",
                "athena-migrate",
                "--example",
                "verify_handoff",
                "--bin",
                "t3-code",
            ],
            cwd=root,
            check=True,
        )
        with tempfile.NamedTemporaryFile("w", dir=CACHE, delete=False) as marker:
            marker.write(source_id + "\n")
        Path(marker.name).replace(last)
        print(f"Verified T3 source {source_id[:12]} (reuse with --tested)")
    if launch:
        # Resolve project and profile arguments relative to the caller.
        exe = OUT / "debug" / (binary + (".exe" if os.name == "nt" else ""))
        subprocess.run([str(exe), *extra[1:]], check=True)


if __name__ == "__main__":
    try:
        main()
    except (OSError, RuntimeError, subprocess.CalledProcessError) as err:
        sys.exit(str(err))
