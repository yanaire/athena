// Render the wire shapes emitted by the Athena Core desktop schema.
import assert from 'node:assert/strict';
import { readFileSync, writeFileSync } from 'node:fs';

const schema = JSON.parse(readFileSync(new URL('../docs/native-engine/desktop-v1.schema.json', import.meta.url)));
const destination = new URL('../athena-backend-handoff/athena-codex-ui/integrations/native-desktop.d.ts', import.meta.url);
function type(node) {
  if (node === true) return 'unknown';
  if (typeof node.$ref === 'string' && node.$ref.startsWith('#/$defs/')) {
    const target = node.$ref.slice('#/$defs/'.length);
    assert.ok(Object.hasOwn(schema.$defs, target));
    return target;
  }
  if (node.enum) return node.enum.map(value => JSON.stringify(value)).join(' | ');
  if (node.anyOf) return node.anyOf.map(type).join(' | ');
  if (Array.isArray(node.type)) return node.type.map(value => type({type: value})).join(' | ');
  switch (node.type) {
    case 'boolean': case 'null': case 'string': return node.type;
    case 'integer': case 'number': return 'number';
    case 'array': return 'ReadonlyArray<' + type(node.items) + '>';
    case 'object': {
      const required = new Set(node.required);
      const fields = Object.entries(node.properties).map(([name, field]) =>
        '  readonly ' + JSON.stringify(name) + (required.has(name) ? '' : '?') + ': ' + type(field) + ';');
      return '{\n' + fields.join('\n') + '\n}';
    }
    default: throw new Error('Unsupported schema construct ' + JSON.stringify(node));
  }
}
const definitions = [...Object.entries(schema.$defs), [schema.title, schema]];
const declaration = '// Generated from Athena Core by scripts/native-desktop-types.mjs.\n' +
  definitions.map(([name, value]) => '\nexport type ' + name + ' = ' + type(value) + ';\n').join('');
if (process.argv.includes('--check')) {
  assert.equal(readFileSync(destination, 'utf8'), declaration, 'Regenerate desktop types from the Rust schema.');
} else {
  writeFileSync(destination, declaration);
}
