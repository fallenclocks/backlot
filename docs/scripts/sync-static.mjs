import { copyFileSync, existsSync, mkdirSync, readdirSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const __dirname = dirname(fileURLToPath(import.meta.url));
const docsRoot = resolve(__dirname, '..');
const repoRoot = resolve(docsRoot, '..');
const publicDir = resolve(docsRoot, 'public');
const publicSchemasDir = resolve(publicDir, 'schemas');

mkdirSync(publicDir, { recursive: true });
mkdirSync(publicSchemasDir, { recursive: true });

for (const name of ['llms.txt', 'llms-full.txt']) {
  const src = resolve(docsRoot, name);
  if (existsSync(src)) {
    copyFileSync(src, resolve(publicDir, name));
  }
}

const schemasDir = resolve(repoRoot, 'schemas');
if (existsSync(schemasDir)) {
  for (const entry of readdirSync(schemasDir)) {
    if (entry.endsWith('.schema.json')) {
      copyFileSync(resolve(schemasDir, entry), resolve(publicSchemasDir, entry));
    }
  }
}

console.log('Synced llms*.txt and schemas/*.schema.json into docs/public/');
