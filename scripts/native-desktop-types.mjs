// Render the wire shapes emitted by the Athena Core desktop schema.
import assert from 'node:assert/strict';
import { readFileSync, writeFileSync } from 'node:fs';

function type(node, definitions) {
  const render = field => type(field, definitions);
  if (node === true) return 'unknown';
  if (typeof node.$ref === 'string' && node.$ref.startsWith('#/$defs/')) {
    const target = node.$ref.slice('#/$defs/'.length);
    assert.ok(Object.hasOwn(definitions, target));
    return target;
  }
  if (node.enum) return node.enum.map(value => JSON.stringify(value)).join(' | ');
  if (node.oneOf) return node.oneOf.map(render).join(' | ');
  if (node.anyOf) return node.anyOf.map(render).join(' | ');
  if (Array.isArray(node.type)) return node.type.map(value => render({type: value})).join(' | ');
  switch (node.type) {
    case 'boolean': case 'null': case 'string': return node.type;
    case 'integer': case 'number': return 'number';
    case 'array': return 'ReadonlyArray<' + render(node.items) + '>';
    case 'object': {
      if (!node.properties && node.additionalProperties) {
        return 'Readonly<Record<string, ' + render(node.additionalProperties) + '>>';
      }
      const required = new Set(node.required);
      const fields = Object.entries(node.properties).map(([name, field]) =>
        '  readonly ' + JSON.stringify(name) + (required.has(name) ? '' : '?') + ': ' + render(field) + ';');
      return '{\n' + fields.join('\n') + '\n}';
    }
    default: throw new Error('Unsupported schema construct ' + JSON.stringify(node));
  }
}
for (const [source, name] of [
  ['native-engine/desktop-v1.schema.json', 'native-desktop'],
  ['engineering/engineering-v1.schema.json', 'native-engineering'],
]) {
  const schema = JSON.parse(readFileSync(new URL('../docs/' + source, import.meta.url)));
  const destination = new URL('../athena-backend-handoff/athena-codex-ui/integrations/' + name + '.d.ts', import.meta.url);
  const definitions = [...Object.entries(schema.$defs), [schema.title, schema]];
  const declaration = '// Generated from Athena Core by scripts/native-desktop-types.mjs.\n' +
    definitions.map(([name, value]) => '\nexport type ' + name + ' = ' + type(value, schema.$defs) + ';\n').join('');
  if (process.argv.includes('--check')) {
    assert.equal(readFileSync(destination, 'utf8'), declaration, 'Regenerate ' + name + ' types from the Rust schema.');
  } else {
    writeFileSync(destination, declaration);
  }
}
