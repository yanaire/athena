import { execFileSync } from 'node:child_process';
import { join } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { buildEnvironment, resolveDesktopPlatform } from './desktop-platform.mjs';

const root = fileURLToPath(new URL('..', import.meta.url));

export function desktopBuildPlan(args, host = {}) {
  let target;
  let localChatGPT = false;
  let nativeOnly = false;
  for (let index = 0; index < args.length; index++) {
    const arg = args[index];
    if (arg === '--local-chatgpt' && !localChatGPT) localChatGPT = true;
    else if (arg === '--native-only' && !nativeOnly) nativeOnly = true;
    else if (arg === '--target' && target === undefined && args[index + 1] && !args[index + 1].startsWith('--')) target = args[++index];
    else throw new Error('Usage: npm run desktop:build -- [--target <native Rust triple>] [--local-chatgpt | --native-only]');
  }
  if (localChatGPT && nativeOnly) throw new Error('Choose one desktop build profile.');
  const platform = resolveDesktopPlatform({ ...host, ...(target ? { target } : {}) });
  const tauriArgs = ['build', '--target', platform.target, '--bundles', platform.bundle];
  if (localChatGPT) tauriArgs.push('--config', 'src-tauri/tauri.local-chatgpt.conf.json', '--no-sign');
  if (nativeOnly) tauriArgs.push('--config', 'src-tauri/tauri.native-only.conf.json', '--features', 'native-only', '--no-sign');
  tauriArgs.push('--', '--locked');
  if (nativeOnly) tauriArgs.push('--no-default-features');
  return { platform, localChatGPT, nativeOnly, tauriArgs };
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const plan = desktopBuildPlan(process.argv.slice(2));
  const env = { ...buildEnvironment(), ATHENA_DESKTOP_TARGET: plan.platform.target,
    ATHENA_BUILD_CHATGPT_LOCAL: plan.localChatGPT ? '1' : '0',
    ...(plan.nativeOnly ? { CARGO_TARGET_DIR: join(root, 'src-tauri/target/native-only') } : {}) };
  execFileSync(process.execPath, [fileURLToPath(new URL('../node_modules/@tauri-apps/cli/tauri.js', import.meta.url)), ...plan.tauriArgs],
    { cwd: root, env, stdio: 'inherit' });
  const verifier = plan.nativeOnly ? './check-native-desktop-bundle.mjs' : './check-desktop-bundle.mjs';
  execFileSync(process.execPath, [fileURLToPath(new URL(verifier, import.meta.url))],
    { cwd: root, env, stdio: 'inherit' });
}
