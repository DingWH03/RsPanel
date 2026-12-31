#!/usr/bin/env node
// Generate TypeScript API surface from docs/api/openapi.json.
// Usage: node scripts/generate-api.mjs [--check]
import { readFileSync, writeFileSync, existsSync, mkdirSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const here = dirname(fileURLToPath(import.meta.url));
const root = resolve(here, '..', '..');
const openapiPath = resolve(root, 'docs/api/openapi.json');
const outPath = resolve(here, '..', 'src/api/generated/openapi.ts');
const check = process.argv.includes('--check');

if (!existsSync(openapiPath)) {
  console.error(`missing ${openapiPath}; run: cargo run -p rspanel-ctl -- export-openapi`);
  process.exit(1);
}
const doc = JSON.parse(readFileSync(openapiPath, 'utf8'));
const paths = Object.keys(doc.paths ?? {}).sort();
const schemas = Object.keys(doc.components?.schemas ?? {}).sort();
const lines = [
  '// AUTO-GENERATED from docs/api/openapi.json by web/scripts/generate-api.mjs. Do not edit.',
  `export const OPENAPI_VERSION = ${JSON.stringify(doc.info?.version ?? '0.0.0')};`,
  `export const API_PATHS = ${JSON.stringify(paths, null, 2)} as const;`,
  `export type ApiPath = (typeof API_PATHS)[number];`,
  `export const SCHEMA_NAMES = ${JSON.stringify(schemas, null, 2)} as const;`,
  `export type SchemaName = (typeof SCHEMA_NAMES)[number];`,
  '',
];
const content = lines.join('\n');
if (check) {
  if (!existsSync(outPath) || readFileSync(outPath, 'utf8') !== content) {
    console.error('generated OpenAPI client is out of date; run pnpm run generate-api');
    process.exit(1);
  }
  console.log(`OpenAPI generation in sync (${paths.length} paths, ${schemas.length} schemas)`);
} else {
  mkdirSync(dirname(outPath), { recursive: true });
  writeFileSync(outPath, content);
  console.log(`wrote ${outPath} (${paths.length} paths, ${schemas.length} schemas)`);
}
