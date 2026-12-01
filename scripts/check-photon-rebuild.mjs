import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { once } from 'node:events';
import { readFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { createRequire } from 'node:module';
import { dirname, join } from 'node:path';
import { resizeImage } from '@earendil-works/pi-coding-agent';
import { streamSimple } from '@earendil-works/pi-ai/api/openai-completions';

const [inventoryPath] = process.argv.slice(2);
assert.ok(inventoryPath && process.argv.length === 3, 'Supply the rebuild inventory from the isolated test installation.');
const inventory = JSON.parse(await readFile(inventoryPath, 'utf8'));
const require = createRequire(import.meta.url);
const moduleName = '@silvia-odwyer/photon-node';
const installed = dirname(require.resolve(moduleName));
for (const [name, expected] of Object.entries(inventory.artifacts)) {
  assert.equal(createHash('sha256').update(await readFile(join(installed, name))).digest('hex'), expected);
}
const photon = require(moduleName);
const stripe = Uint8Array.from(Array.from({ length: 64 * 32 * 4 }, (_, i) => i % 4 === 3 ? 255 : (i * 13) % 256));
const original = new photon.PhotonImage(stripe, 64, 32);
const png = original.get_bytes();
const jpeg = original.get_bytes_jpeg(80);
assert.deepEqual([...original.get_raw_pixels()], [...stripe]);
photon.fliph(original);
assert.deepEqual([...original.get_raw_pixels().slice(0, 4)], [...stripe.slice(63 * 4, 64 * 4)]);
photon.flipv(original);
const probe = photon.resize(original, 32, 16, photon.SamplingFilter.Lanczos3);
assert.deepEqual([probe.get_width(), probe.get_height()], [32, 16]);
probe.free();
original.free();

let image;
for (const [bytes, mimeType] of [[png, 'image/png'], [jpeg, 'image/jpeg']]) {
  const result = await resizeImage(bytes, mimeType, { maxWidth: 24, maxHeight: 24, maxBytes: 4096 });
  assert.ok(result?.wasResized);
  assert.deepEqual([result.originalWidth, result.originalHeight, result.width, result.height], [64, 32, 24, 12]);
  const decoded = photon.PhotonImage.new_from_byteslice(Buffer.from(result.data, 'base64'));
  assert.deepEqual([decoded.get_width(), decoded.get_height()], [24, 12]);
  decoded.free();
  image = { type: 'image', data: result.data, mimeType: result.mimeType };
}

const requests = [];
const server = createServer(async (request, response) => {
  const chunks = [];
  for await (const chunk of request) chunks.push(chunk);
  requests.push({ url: request.url, authorization: request.headers.authorization, body: JSON.parse(Buffer.concat(chunks)) });
  response.writeHead(200, { 'Content-Type': 'text/event-stream' });
  response.end('data: ' + JSON.stringify({ id: 'vision-test', object: 'chat.completion.chunk',
    choices: [{ index: 0, delta: { content: 'image accepted' }, finish_reason: 'stop' }] })
    + '\n\ndata: [DONE]\n\n');
});
server.listen(0, '127.0.0.1');
await once(server, 'listening');
try {
  const model = {
    api: 'openai-completions', provider: 'openai', id: 'vision-fixture', name: 'Offline vision fixture',
    baseUrl: `http://127.0.0.1:${server.address().port}/v1`, input: ['text', 'image'],
    reasoning: false, contextWindow: 8_192, maxTokens: 64,
    cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0 },
  };
  const stream = streamSimple(model, { messages: [
    { role: 'user', timestamp: Date.now(), content: [{ type: 'text', text: 'Image fixture' }, image] },
  ] }, { apiKey: 'offline-vision-fixture', signal: AbortSignal.timeout(8_000) });
  const result = await stream.result();
  assert.equal(requests.length, 1);
  const request = requests[0];
  assert.equal(request.url, '/v1/chat/completions');
  assert.equal(request.authorization, 'Bearer offline-vision-fixture');
  assert.equal(request.body.messages[0].content.find(item => item.type === 'image_url')?.image_url.url,
    `data:${image.mimeType};base64,${image.data}`);
  assert.equal(result.content[0]?.text, 'image accepted');
  console.log('Verified rebuilt Photon exports, Pi PNG/JPEG resizing and a credentialed loopback multimodal request.');
} finally {
  server.closeAllConnections();
  await new Promise(resolve => server.close(resolve));
}
