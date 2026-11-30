// Check the locked legacy model inventory in memory, without using saved credentials.
import { readFile } from 'node:fs/promises';
import { ModelRuntime } from '@earendil-works/pi-coding-agent';
import { InMemoryCredentialStore } from '@earendil-works/pi-ai';

const runtime = await ModelRuntime.create({
  credentials: new InMemoryCredentialStore(),
  modelsPath: null,
  refreshOnCreate: false,
});
const rows = [];
const providers = runtime.getProviders().map(provider => provider.id).sort();
for (const provider of providers) {
  rows.push(...runtime.getModels(provider).map(model => [provider, model.id, model.api].join('\t')).sort());
}
const baseline = new URL('../docs/native-engine/legacy-model-catalog.tsv', import.meta.url);
if (rows.join('\n') + '\n' !== await readFile(baseline, 'utf8')) {
  throw new Error('The legacy provider/model/API inventory changed. Review the native parity matrix.');
}
const zeroModels = providers.filter(provider => runtime.getModels(provider).length === 0);
if (providers.length !== 43 || zeroModels.join() !== 'typesafe') {
  throw new Error('The legacy provider registry changed. Review providers without static model entries.');
}
console.log(`Verified ${providers.length} providers and ${rows.length} model entries.`);
