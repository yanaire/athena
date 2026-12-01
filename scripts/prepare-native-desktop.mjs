import { copyFile, mkdir, mkdtemp, readdir, rename, rm, writeFile } from 'node:fs/promises';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { resolveDesktopPlatform } from './desktop-platform.mjs';
import { nativeFrontend, payloadFiles, verifyNativeHost, verifyPayloadInventory } from './native-desktop-payload.mjs';
import { prepareAnalysis } from './prepare-analysis.mjs';
import { prepareWindowsStorage } from './prepare-windows-storage.mjs';

const root = fileURLToPath(new URL('..', import.meta.url));
const generated = join(root, 'src-tauri', 'desktop-generated');
const platform = resolveDesktopPlatform();
await mkdir(generated, { recursive: true });
const work = await mkdtemp(join(generated, 'prepare-native-'));

try {
  const frontend = join(work, 'frontend');
  const host = join(work, 'host');
  const bin = join(work, 'bin');
  const licenses = join(host, 'licenses');
  const wasi = join(root, 'docs/m42/notices/wasi');
  await mkdir(bin);
  for (const asset of nativeFrontend) {
    const output = join(frontend, asset);
    await mkdir(dirname(output), { recursive: true });
    await copyFile(join(root, 'src-tauri/frontend', asset), output);
  }
  await verifyPayloadInventory(frontend, await payloadFiles(frontend), nativeFrontend.map(path => ({ path })));

  await mkdir(join(licenses, 'wasi'), { recursive: true });
  await copyFile(join(root, 'LICENSE'), join(licenses, 'Athena-LICENSE'));
  for (const license of await readdir(wasi)) {
    if (license !== 'README.md') await copyFile(join(wasi, license), join(licenses, 'wasi', license));
  }

  const helper = await prepareWindowsStorage(join(host, 'runtime'));
  const sandbox = join(bin, `athena-sandbox-${platform.target}${platform.exe}`);
  await prepareAnalysis(join(host, 'analysis-runtime'), sandbox);
  const provenance = { profile: 'native-only', target: platform.target, ...(helper && { windowsStorage: helper }) };
  await writeFile(join(host, 'provenance.json'), JSON.stringify(provenance, null, 2) + '\n');
  await verifyNativeHost(host, platform);

  const output = join(generated, 'native-only');
  await rm(output, { force: true, recursive: true });
  await rename(work, output);
  console.log(`Prepared the native-only desktop payload for ${platform.target}.`);
} finally {
  await rm(work, { force: true, recursive: true });
}
