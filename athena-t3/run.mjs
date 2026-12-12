// Materialize a local T3 fork without tracking its whole monorepo in Athena.
import {
  copyFileSync,
  cpSync,
  existsSync,
  mkdirSync,
  readFileSync,
  readdirSync,
  renameSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { homedir } from "node:os";
import { delimiter, join, resolve } from "node:path";

const source = import.meta.dirname;
const root = resolve(source, "..");
const target = join(root, "target");
const checkout = join(target, "athena-t3");
const upstream = "https://github.com/pingdotgg/t3code.git";
const revision = "4a68c84103da3859d8b363a009216590b1b795ed";
const patch = join(source, "upstream.patch");
const previous = join(target, "athena-t3.applied.patch");
const stamp = join(target, "athena-t3.build");
const toolchain = join(target, "athena-toolchain");
const bin = join(toolchain, "node_modules/.bin");
const node = join(bin, process.platform === "win32" ? "node.exe" : "node");
const server = join(checkout, "apps/server");
const web = join(checkout, "apps/web");
const addon = join(server, "athena-panel.node");
const cli = join(server, "dist/bin.mjs");
const command = process.argv[2] ?? "start";
const environment = {
  ...process.env,
  T3CODE_TELEMETRY_ENABLED: "false",
  PATH: [bin, join(checkout, "node_modules/.bin"), process.env.PATH].join(delimiter),
};

function run(exe, args, cwd = checkout, extra = {}) {
  const result = spawnSync(exe, args, { cwd, env: environment, stdio: "inherit", ...extra });
  if (result.error) throw result.error;
  if (result.status !== 0)
    throw new Error(exe + " failed (" + (result.signal ?? result.status) + ")");
  return result.stdout?.toString().trim();
}
function canApply(file, reverse = false) {
  return (
    spawnSync("git", ["apply", "--check", ...(reverse ? ["--reverse"] : []), file], {
      cwd: checkout,
      stdio: "ignore",
    }).status === 0
  );
}
function prepareFork() {
  if (!existsSync(checkout)) {
    run(
      "git",
      [
        "clone",
        "--depth",
        "1",
        "--single-branch",
        "--branch",
        "v0.1.15",
        "--origin",
        "upstream",
        upstream,
        checkout,
      ],
      target,
    );
    run("git", ["switch", "-c", "athena"]);
  }
  const head = run("git", ["rev-parse", "HEAD"], checkout, { stdio: "pipe" });
  if (head !== revision) {
    // The native host is developed alongside this fork. Permit commits limited
    // to that subtree while still pinning every file used by the web patch.
    const clean = (args) => spawnSync("git", args, { cwd: checkout, stdio: "ignore" }).status === 0;
    if (
      !clean(["merge-base", "--is-ancestor", revision, head]) ||
      !clean(["diff", "--quiet", revision, head, "--", ".", ":(exclude)native/t3-code/**"])
    ) {
      throw new Error(
        "Unexpected T3 web revision in " +
          checkout +
          ". Your edits are preserved. Use a checkout based on " +
          revision +
          ".",
      );
    }
  }
  if (!canApply(patch, true)) {
    if (canApply(patch)) run("git", ["apply", patch]);
    else if (existsSync(previous) && canApply(previous, true)) {
      run("git", ["apply", "--reverse", previous]);
      try {
        run("git", ["apply", patch]);
      } catch (error) {
        run("git", ["apply", previous]);
        throw error;
      }
    } else
      throw new Error(
        "Local T3 edits conflict with " + patch + ". Your changes have been preserved.",
      );
  }
  copyFileSync(patch, previous);
}
function installed(name, version) {
  const path = join(toolchain, "node_modules", name, "package.json");
  return existsSync(path) && JSON.parse(readFileSync(path, "utf8")).version === version;
}
function fingerprint() {
  const hash = createHash("sha256")
    .update(revision)
    .update(process.platform + process.arch);
  function add(path) {
    hash.update(path).update(readFileSync(path));
  }
  function tree(dir) {
    for (const entry of readdirSync(dir, { withFileTypes: true }).sort((a, b) =>
      a.name.localeCompare(b.name),
    )) {
      const path = join(dir, entry.name);
      if (entry.isDirectory()) tree(path);
      else if (entry.isFile()) add(path);
    }
  }
  for (const name of [
    "run.mjs",
    "upstream.patch",
    "engine/Cargo.lock",
    "engine/Cargo.toml",
    "engine/build.rs",
  ])
    add(join(source, name));
  tree(join(source, "src"));
  tree(join(source, "engine/src"));
  add(join(root, "assets/icon-light.png"));
  for (const match of readFileSync(join(source, "engine/Cargo.lock"), "utf8").matchAll(
    /^name = "(athena-[\w-]+)"$/gm,
  )) {
    if (match[1] === "athena-panel") continue;
    const crate = join(root, "crates", match[1]);
    add(join(crate, "Cargo.toml"));
    tree(join(crate, "src"));
  }
  return hash.digest("hex");
}
function build() {
  prepareFork();
  if (!installed("node", "26.14.0") || !installed("pnpm", "12.26.0") || !existsSync(node)) {
    run(
      "npm",
      [
        "install",
        "--prefix",
        toolchain,
        "--no-audit",
        "--no-fund",
        "--save-exact",
        "node@26.14.0",
        "pnpm@12.26.0",
      ],
      root,
    );
  }
  const packages = [
    "@t3tools/monorepo",
    "@t3tools/web...",
    "t3...",
    "@t3tools/scripts...",
    "@t3tools/oxlint-plugin-t3code",
  ];
  run("pnpm", [
    ...packages.flatMap((name) => ["--filter", name]),
    "install",
    "--frozen-lockfile",
    "--reporter=append-only",
  ]);
  rmSync(join(web, "src/components/athena/StudyView.tsx"), { force: true });
  cpSync(join(source, "src"), join(web, "src/components/athena"), { recursive: true });
  cpSync(join(web, "node_modules/occt-import-js/dist"), join(web, "public/athena-occt"), {
    recursive: true,
  });
  copyFileSync(join(root, "assets/icon-light.png"), join(web, "public/athena.png"));
  const out = join(target, "athena-engine");
  run(
    "cargo",
    [
      "build",
      "--locked",
      "--manifest-path",
      join(source, "engine/Cargo.toml"),
      "--target-dir",
      out,
    ],
    root,
  );
  const library =
    process.platform === "darwin"
      ? "libathena_panel.dylib"
      : process.platform === "win32"
        ? "athena_panel.dll"
        : "libathena_panel.so";
  copyFileSync(join(out, "debug", library), addon + ".new");
  renameSync(addon + ".new", addon);
  run("vp", ["pack"], server);
  run("vp", ["build"], web);
}
mkdirSync(target, { recursive: true });
const nativeOut = join(target, "athena-native-adapter");
const portable = (name, dir) =>
  run(
    "cargo",
    [
      "test",
      "--locked",
      "--manifest-path",
      join(source, name, "Cargo.toml"),
      "--target-dir",
      dir,
      ...(name === "engine" ? ["--no-default-features"] : ["--all-features"]),
    ],
    root,
  );
if (command === "rust-test") {
  portable("engine", join(target, "athena-engine"));
  portable("native", nativeOut);
  process.exit(0);
}
const key = fingerprint();
if (
  command === "build" ||
  ![stamp, node, addon, cli, join(web, "dist/index.html")].every((file) => existsSync(file)) ||
  readFileSync(stamp, "utf8") !== key
) {
  build();
  writeFileSync(stamp, key);
}
if (command === "native-test") {
  portable("native", nativeOut);
  run(
    process.platform === "win32" ? "python" : "python3",
    [
      join(source, "native/fork.py"),
      "test",
      ...(process.argv.includes("--tested") ? ["--tested"] : []),
    ],
    root,
  );
  run(node, [join(source, "tests/integration.mjs"), "--verify-handoff", "--native-turn"], root);
} else if (command === "test") {
  run("effect-tsgo", ["tsrs", "--noEmit"], server);
  run("effect-tsgo", ["tsrs", "--noEmit"], web);
  run(node, [join(source, "tests/integration.mjs")], root);
} else if (command === "start") {
  const baseDir = resolve(process.env.ATHENA_T3_HOME || join(homedir(), ".athena-t3"));
  const port = Number(process.env.ATHENA_T3_PORT || "38750");
  if (!Number.isInteger(port) || port < 1024 || port > 65535)
    throw new Error("Invalid ATHENA_T3_PORT.");
  const args = [
    cli,
    "--host",
    "127.0.0.1",
    "--base-dir",
    baseDir,
    "--port",
    String(port),
    "--auto-bootstrap-project-from-cwd",
  ];
  if (process.argv.includes("--no-browser")) args.push("--no-browser");
  const project = resolve(process.env.ATHENA_T3_PROJECT || root);
  process.chdir(project);
  if (process.execve) process.execve(node, [node, ...args], environment);
  else run(node, args, project);
}
