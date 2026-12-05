// Use the same readiness witness as the existing installed native smoke.
import { createServer } from 'node:http';
import { writeFileSync } from 'node:fs';

const [endpointFile, requestFile] = process.argv.slice(2);
const server = createServer((request, response) => {
  if (request.method === 'GET' && request.url === '/api/tags') {
    response.writeHead(200, { 'Content-Type': 'application/json' })
      .end(JSON.stringify({ models: [{ name: 'athena-native-validation', model: 'athena-native-validation' }] }));
    writeFileSync(requestFile, new Date().toISOString() + '\n');
  } else {
    response.writeHead(404).end();
  }
});
server.listen(0, '127.0.0.1', () => {
  writeFileSync(endpointFile, 'http://127.0.0.1:' + server.address().port);
});
