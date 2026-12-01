// Capture only the smoke-test app's own top-level window. Hosted runners can
// deny screen recording, so record capture failures independently of startup.
import { promisify } from 'node:util';
import { execFile } from 'node:child_process';
import { createHash } from 'node:crypto';
import { mkdir, readFile, rm, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

const run = promisify(execFile);

export async function captureInstalledWindow(pid, directory) {
  await mkdir(directory, { recursive: true });
  const image = 'installed-native.png';
  const path = join(directory, image);
  const record = { entry: 'installed native Tauri WebView', platform: process.platform, arch: process.arch,
    session: 'isolated test workspace with controlled model catalog' };
  try {
    if (process.platform === 'darwin') {
      const script = `
        import CoreGraphics
        import Foundation
        guard let pid = Int(CommandLine.arguments[1]),
          let windows = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID) as? [[String: Any]],
          let window = windows.first(where: {
            $0[kCGWindowOwnerPID as String] as? Int == pid && $0[kCGWindowLayer as String] as? Int == 0
          }), let id = window[kCGWindowNumber as String] as? Int else { exit(1) }
        print(id)
      `;
      const { stdout } = await run('/usr/bin/swift', ['-e', script, String(pid)], { timeout: 60_000 });
      const id = stdout.trim();
      if (!/^\d+$/.test(id)) throw new Error('The installed app window was unavailable.');
      await run('/usr/sbin/screencapture', ['-x', '-o', '-l', id, path], { timeout: 15_000 });
    } else {
      await run('pwsh', ['-NoProfile', '-NonInteractive', '-File',
        fileURLToPath(new URL('capture-installed-window.ps1', import.meta.url)), String(pid), path], { timeout: 25_000 });
    }
    const bytes = await readFile(path);
    if (bytes.length < 5000 || !bytes.subarray(0, 8).equals(Buffer.from('89504e470d0a1a0a', 'hex'))) {
      throw new Error('The compositor did not supply a usable PNG.');
    }
    Object.assign(record, { status: 'captured', image, bytes: bytes.length,
      width: bytes.readUInt32BE(16), height: bytes.readUInt32BE(20), sha256: createHash('sha256').update(bytes).digest('hex') });
  } catch (error) {
    await rm(path, { force: true });
    Object.assign(record, { status: 'unavailable', reason: 'Window capture failed on this runner',
      code: String(error.code ?? error.name) });
    console.warn(record.reason, record.code);
  }
  await writeFile(join(directory, 'native-window.json'), JSON.stringify(record, null, 2) + '\n');
}
