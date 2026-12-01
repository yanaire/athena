import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { once } from 'node:events';
import { mkdtemp, readFile, rm } from 'node:fs/promises';
import { createServer, get } from 'node:http';
import { createServer as createSecureServer, get as secureGet } from 'node:https';
import { createRequire } from 'node:module';
import { connect } from 'node:net';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';

const requireFromPi = createRequire(import.meta.resolve('@earendil-works/pi-ai'));
const { HttpProxyAgent } = requireFromPi('http-proxy-agent');
const { HttpsProxyAgent } = requireFromPi('https-proxy-agent');

async function listening(t, server) {
  const connections = new Set();
  server.on('connection', socket => {
    connections.add(socket);
    socket.on('close', () => connections.delete(socket));
  });
  server.listen(0, '127.0.0.1');
  await once(server, 'listening');
  t.after(() => new Promise((resolve, reject) => {
    server.close(error => error ? reject(error) : resolve());
    for (const socket of connections) socket.destroy();
  }));
  return server.address().port;
}

function read(url, agent, signal, ca) {
  return new Promise((resolve, reject) => {
    const request = url.startsWith('https:') ? secureGet : get;
    request(url, { agent, signal, ca }, async response => {
      try {
        const chunks = [];
        for await (const chunk of response) chunks.push(chunk);
        resolve({ status: response.statusCode, body: Buffer.concat(chunks).toString('utf8') });
      } catch (error) { reject(error); }
    }).on('error', reject);
  });
}

test('Pi proxy agents preserve Basic credentials for HTTP forwarding and verified HTTPS CONNECT', { timeout: 20_000 }, async t => {
  const work = await mkdtemp(join(tmpdir(), 'athena-proxy-fixture-'));
  t.after(() => rm(work, { recursive: true, force: true }));
  execFileSync('openssl', ['req', '-x509', '-newkey', 'rsa:2048', '-nodes', '-days', '1',
    '-subj', '/CN=localhost', '-addext', 'subjectAltName=DNS:localhost',
    '-keyout', join(work, 'fixture.key'), '-out', join(work, 'fixture.crt')], { stdio: 'ignore', timeout: 12_000 });
  const cert = await readFile(join(work, 'fixture.crt'));
  const key = await readFile(join(work, 'fixture.key'));
  const proxyAuth = 'Basic ' + Buffer.from('athena-fixture:proxy password').toString('base64');
  const requests = [];
  const origin = createSecureServer({ key, cert }, (request, response) => {
    requests.push({ target: request.url, auth: request.headers['proxy-authorization'] });
    response.end('origin fixture');
  });
  const originPort = await listening(t, origin);
  const forwarded = [];
  const tunneled = [];
  const proxy = createServer((request, response) => {
    forwarded.push({ target: request.url, auth: request.headers['proxy-authorization'] });
    response.end('forward proxy fixture');
  });
  proxy.on('connect', (request, socket, head) => {
    tunneled.push({ target: request.url, auth: request.headers['proxy-authorization'] });
    if (request.headers['proxy-authorization'] !== proxyAuth || request.url !== `localhost:${originPort}`) {
      socket.end('HTTP/1.1 407 Proxy Authentication Required\r\n\r\n');
      return;
    }
    const upstream = connect(originPort, '127.0.0.1', () => {
      socket.write('HTTP/1.1 200 Connection Established\r\n\r\n');
      if (head.length) upstream.write(head);
      socket.pipe(upstream).pipe(socket);
    });
    socket.on('close', () => upstream.destroy());
    upstream.on('error', () => socket.destroy());
  });
  const proxyPort = await listening(t, proxy);
  const proxyUrl = `http://athena-fixture:proxy%20password@127.0.0.1:${proxyPort}`;
  const outbound = `http://127.0.0.1:${originPort}/model`;
  const originUrl = `https://localhost:${originPort}/model`;
  const forwardAgent = new HttpProxyAgent(proxyUrl);
  const tunnelAgent = new HttpsProxyAgent(proxyUrl);
  t.after(() => { forwardAgent.destroy(); tunnelAgent.destroy(); });
  assert.deepEqual(await read(outbound, forwardAgent, t.signal), { status: 200, body: 'forward proxy fixture' });
  await assert.rejects(read(originUrl, tunnelAgent, t.signal), { code: 'DEPTH_ZERO_SELF_SIGNED_CERT' });
  assert.deepEqual(await read(originUrl, tunnelAgent, t.signal, cert), { status: 200, body: 'origin fixture' });
  assert.deepEqual(forwarded, [{ target: outbound, auth: proxyAuth }]);
  assert.deepEqual(tunneled, Array.from({ length: 2 }, () => ({ target: `localhost:${originPort}`, auth: proxyAuth })));
  assert.deepEqual(requests, [{ target: '/model', auth: undefined }]);
});
